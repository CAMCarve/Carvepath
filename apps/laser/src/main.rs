//! Carvepath Laser: sends a G-code file to a GRBL laser (the xTool D1 Pro first) over USB.
//!
//! The protocol, the checks and the connection loop are `carvepath-sender`'s; this is the
//! window round them. The connection runs on a thread of its own and talks to the window
//! through channels, so a slow redraw never starves the laser of lines.
//!
//! The window is laid out as a Mac app: a sidebar the full height of the window with the
//! window buttons on it, a unified toolbar, the menu bar holding every command with its key,
//! a separate Settings window, and alerts for what can't be undone.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod menu;
mod preview;
mod serial;
mod theme;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use carvepath_sender::gcode::{self, Limits, Program, Severity};
use carvepath_sender::grbl::{self, Status};
use carvepath_sender::machine::{self, Command, Event, JobKind, Options, Port};
use carvepath_sender::sim::{SimConfig, SimGrbl};
use carvepath_sender::stream::Mode;
use eframe::egui::{
    self, Align, CornerRadius, FontId, Layout, Margin, Rangef, Rect, RichText, Sense, Stroke, UiBuilder, ViewportCommand, pos2, vec2,
};
use menu::Action;
use serde::{Deserialize, Serialize};
use theme::{AlertButton, Icon, Kind};

const SIMULATED: &str = "Simulated laser";
const BAUDS: [u32; 4] = [115_200, 230_400, 250_000, 921_600];
const LOG_LINES: usize = 1000;
/// The unified toolbar's height, which the window buttons sit in the middle of.
const TOOLBAR: f32 = 52.0;
/// Where the close button sits from the window's left edge.
const LIGHTS_LEFT: f32 = 20.0;
/// The room the three window buttons take, from the window's left edge.
const LIGHTS_ROOM: f32 = 84.0;
/// The pointer goes off by itself after this long.
const POINTER_TIMEOUT: Duration = Duration::from_secs(10 * 60);

fn main() -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Carvepath Laser")
        .with_app_id("Carvepath Laser")
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([920.0, 600.0])
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false);
    // The Dock icon while it runs: eframe puts its own there otherwise, over the bundle's.
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../icon/icon_1024.png")) {
        viewport = viewport.with_icon(icon);
    }
    let mut options = eframe::NativeOptions { viewport, ..Default::default() };
    // The menu bar is ours (see menu.rs), not winit's stand-in.
    options.event_loop_builder = Some(Box::new(|b| {
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            b.with_default_menu(false);
        }
        let _ = b;
    }));
    // `carvepath-laser [--sim] [file]`: open a file, and with --sim connect to the simulated laser.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let sim = args.iter().any(|a| a == "--sim");
    let file = args.iter().find(|a| !a.starts_with("--")).map(PathBuf::from);
    eframe::run_native(
        "Carvepath Laser",
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            let saved = cc.storage.and_then(|s| eframe::get_value::<Saved>(s, eframe::APP_KEY)).unwrap_or_default();
            let mut app = App::new(saved, menu::Menus::install(&cc.egui_ctx));
            if let Some(f) = file {
                app.load(f);
            }
            if sim {
                app.port = SIMULATED.to_string();
                app.connect(&cc.egui_ctx);
            }
            Ok(Box::new(app))
        }),
    )
}

struct Conn {
    name: String,
    tx: Sender<Command>,
    rx: Receiver<Event>,
}

struct Loaded {
    path: PathBuf,
    name: String,
    program: Program,
}

struct Run {
    kind: JobKind,
    acked: usize,
    total: usize,
    started: Instant,
    /// The controller refused a line: what it said.
    halted: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    s_max: f64,
    area: [f64; 2],
    frame_feed: f64,
    /// Frame power, % of full (0: laser off, the head just moves).
    frame_power: f64,
    jog_step: f64,
    jog_feed: f64,
    fill_buffer: bool,
    /// The pointer's power, % of full: enough to see the dot, not to mark.
    pointer_power: f64,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            s_max: 1000.0,
            area: [432.0, 406.0],
            frame_feed: 3000.0,
            frame_power: 0.0,
            jog_step: 10.0,
            jog_feed: 3000.0,
            fill_buffer: false,
            pointer_power: 1.0,
        }
    }
}

/// What the app remembers between launches.
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    settings: Settings,
    port: String,
    baud: u32,
    all_ports: bool,
    sidebar: bool,
    log: bool,
}

impl Default for Saved {
    fn default() -> Saved {
        Saved { settings: Settings::default(), port: String::new(), baud: BAUDS[0], all_ports: false, sidebar: true, log: false }
    }
}

/// The alert showing, if any.
#[derive(Clone, Copy, PartialEq)]
enum Alert {
    /// The file looks like a router program.
    Dangerous,
    /// Closing the window would end a running job.
    Quit,
    /// Disconnecting would end a running job.
    Disconnect,
}

struct App {
    ports: Vec<serial::Found>,
    port: String,
    baud: u32,
    all_ports: bool,
    conn: Option<Conn>,
    settings: Settings,
    file: Option<Loaded>,
    /// The person has said to send a program the checks call dangerous.
    confirmed: bool,
    status: Option<Status>,
    wco: Option<[f64; 3]>,
    alarm: Option<u32>,
    run: Option<Run>,
    log: VecDeque<String>,
    console: String,
    /// When the pointer (the laser lit at low power, standing still) was turned on.
    pointer: Option<Instant>,
    menus: Option<menu::Menus>,
    show_sidebar: bool,
    show_log: bool,
    show_settings: bool,
    settings_focused: bool,
    settings_frames: u8,
    alert: Option<Alert>,
    /// Something went wrong that the person should see without opening the log.
    notice: Option<String>,
    /// The window may close: the person has agreed to stop the job.
    closing: bool,
    title: String,
}

impl App {
    fn new(saved: Saved, menus: Option<menu::Menus>) -> App {
        let mut app = App {
            ports: Vec::new(),
            port: saved.port,
            baud: if BAUDS.contains(&saved.baud) { saved.baud } else { BAUDS[0] },
            all_ports: saved.all_ports,
            conn: None,
            settings: saved.settings,
            file: None,
            confirmed: false,
            status: None,
            wco: None,
            alarm: None,
            run: None,
            log: VecDeque::new(),
            console: String::new(),
            pointer: None,
            menus,
            show_sidebar: saved.sidebar,
            show_log: saved.log,
            show_settings: false,
            settings_focused: false,
            settings_frames: 0,
            alert: None,
            notice: None,
            closing: false,
            title: String::new(),
        };
        app.refresh_ports();
        app
    }

    fn say(&mut self, line: impl Into<String>) {
        self.log.push_back(line.into());
        while self.log.len() > LOG_LINES {
            self.log.pop_front();
        }
    }

    /// Logs a problem and shows it over the drawing until dismissed.
    fn warn(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.say(format!("! {text}"));
        self.notice = Some(text);
    }

    fn refresh_ports(&mut self) {
        self.ports = serial::ports(self.all_ports);
        if !self.ports.iter().any(|p| p.path == self.port) && self.port != SIMULATED {
            self.port = self.ports.first().map(|p| p.path.clone()).unwrap_or_else(|| SIMULATED.to_string());
        }
    }

    fn limits(&self) -> Limits {
        Limits { s_max: self.settings.s_max, area: self.settings.area, ..Limits::default() }
    }

    // ------------------------------------------------------------------ state ----

    fn connected(&self) -> bool {
        self.conn.is_some()
    }

    /// Connected and nothing running: manual commands may go.
    fn ready(&self) -> bool {
        self.connected() && self.run.is_none()
    }

    /// Ready and no alarm: the head may move.
    fn idle(&self) -> bool {
        self.ready() && self.alarm.is_none()
    }

    fn can_frame(&self) -> bool {
        self.idle() && self.file.as_ref().is_some_and(|f| f.program.frame_bounds().is_some())
    }

    fn can_start(&self) -> bool {
        self.idle() && self.file.as_ref().is_some_and(|f| !f.program.lines.is_empty())
    }

    fn held(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.base() == "Hold") || self.run.as_ref().is_some_and(|r| r.halted.is_some())
    }

    fn can_pause(&self) -> bool {
        self.connected() && (self.run.is_some() || self.held())
    }

    // ------------------------------------------------------------- connection ----

    fn connect(&mut self, ctx: &egui::Context) {
        let mut port: Box<dyn Port> = if self.port == SIMULATED {
            Box::new(SimGrbl::new(SimConfig { ms_per_block: 15, ..SimConfig::default() }))
        } else {
            match serial::Serial::open(&self.port, self.baud) {
                Ok(p) => Box::new(p),
                Err(e) => {
                    self.warn(format!("Couldn't connect: {e}"));
                    return;
                }
            }
        };
        let (tx, crx) = channel();
        let (etx, rx) = channel();
        let opts = Options {
            mode: if self.settings.fill_buffer { Mode::CharCount { rx_buffer: 127 } } else { Mode::SendWait },
            poll: Duration::from_millis(200),
        };
        let ctx = ctx.clone();
        let spawned = thread::Builder::new().name("laser".into()).spawn(move || {
            machine::run(port.as_mut(), &crx, &etx, &opts);
            ctx.request_repaint();
        });
        if let Err(e) = spawned {
            self.warn(format!("Couldn't start the connection: {e}"));
            return;
        }
        let name = if self.port == SIMULATED { SIMULATED.to_string() } else { format!("{} at {}", short_port(&self.port), self.baud) };
        self.say(format!("Connected to {name}"));
        self.conn = Some(Conn { name, tx, rx });
        self.alarm = None;
        self.status = None;
        self.notice = None;
    }

    fn disconnect(&mut self) {
        if self.run.is_some() {
            self.send(Command::Stop);
        }
        self.send(Command::Close);
    }

    fn send(&mut self, c: Command) {
        if let Some(conn) = &self.conn
            && conn.tx.send(c).is_err()
        {
            self.warn("The connection has closed.");
            self.conn = None;
        }
    }

    fn start(&mut self, kind: JobKind, lines: Vec<String>) {
        if self.run.is_some() {
            return;
        }
        let total = lines.len();
        if kind != JobKind::Manual {
            self.run = Some(Run { kind, acked: 0, total, started: Instant::now(), halted: None });
        }
        self.send(Command::Send { kind, lines });
    }

    fn manual(&mut self, line: &str) {
        let line = line.trim().to_string();
        if !line.is_empty() {
            self.start(JobKind::Manual, vec![line]);
        }
    }

    fn events(&mut self) {
        let Some(conn) = &self.conn else { return };
        let events: Vec<Event> = conn.rx.try_iter().collect();
        for e in events {
            match e {
                Event::Status(s) => {
                    if s.wco.is_some() {
                        self.wco = s.wco;
                    }
                    if s.base() != "Alarm" {
                        self.alarm = None;
                    }
                    self.status = Some(s);
                }
                Event::Said(t) => self.say(format!("< {t}")),
                Event::Sent(t) => self.say(format!("> {t}")),
                Event::Progress { kind, acked, total } => {
                    if let Some(r) = self.run.as_mut().filter(|r| r.kind == kind) {
                        r.acked = acked;
                        r.total = total;
                    }
                }
                Event::Finished { kind } => {
                    if let Some(r) = self.run.take_if(|r| r.kind == kind) {
                        self.say(format!("{} finished in {}", what(kind), clock(r.started.elapsed())));
                    }
                }
                Event::Halted { kind, index, line, code } => {
                    let file_line =
                        if kind == JobKind::Program { self.file.as_ref().and_then(|f| f.program.file_lines.get(index).copied()) } else { None };
                    let at = file_line.map(|n| format!("file line {n}")).unwrap_or_else(|| format!("line {}", index + 1));
                    let text = format!("Error {code} on {at} ({line}): {}", grbl::error_text(code));
                    self.say(format!("! {text}. Held: Continue or Stop."));
                    if let Some(r) = self.run.as_mut() {
                        r.halted = Some(text);
                    }
                }
                Event::Aborted { kind, why } => {
                    if kind != JobKind::Manual {
                        self.run = None;
                    }
                    self.warn(format!("{} ended: {why}", what(kind)));
                }
                Event::Alarm { code } => {
                    self.alarm = Some(code);
                    self.pointer = None;
                    self.say(format!("! ALARM {code}: {}. Home, or Unlock to go on.", grbl::alarm_text(code)));
                }
                Event::Refused(t) => self.warn(format!("Not sent: {t}")),
                Event::Closed(err) => {
                    match err {
                        Some(e) => self.warn(format!("The connection was lost: {e}")),
                        None => self.say("Disconnected"),
                    }
                    self.conn = None;
                    self.run = None;
                    self.status = None;
                    self.pointer = None;
                }
            }
        }
    }

    // ------------------------------------------------------------------- file ----

    fn open(&mut self) {
        let mut dialog = rfd::FileDialog::new().add_filter("G-code", &["gcode", "nc", "gc", "ngc", "tap", "txt"]);
        if let Some(dir) = self.file.as_ref().and_then(|f| f.path.parent()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.load(path);
        }
    }

    fn load(&mut self, path: PathBuf) {
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let program = gcode::read(&text, &self.limits());
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                self.say(format!("Opened {name}: {} lines", program.lines.len()));
                self.file = Some(Loaded { path, name, program });
                self.confirmed = false;
            }
            Err(e) => self.warn(format!("Couldn't read {}: {e}", path.display())),
        }
    }

    fn reload(&mut self) {
        if let Some(path) = self.file.as_ref().map(|f| f.path.clone()) {
            self.load(path);
        }
    }

    // ---------------------------------------------------------------- actions ----

    /// Runs a command from the menu bar, the toolbar or a key.
    fn act(&mut self, a: Action, ctx: &egui::Context) {
        match a {
            Action::Settings => {
                if self.show_settings {
                    ctx.send_viewport_cmd_to(settings_id(), ViewportCommand::Focus);
                }
                self.show_settings = true;
            }
            Action::Quit => ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close),
            Action::Close => {
                if self.show_settings && self.settings_focused {
                    self.show_settings = false;
                } else {
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close);
                }
            }
            Action::Open if self.run.is_none() => self.open(),
            Action::Reload if self.run.is_none() => self.reload(),
            Action::Connect => {
                if self.connected() {
                    if self.run.is_some() {
                        self.alert = Some(Alert::Disconnect);
                    } else {
                        self.disconnect();
                    }
                } else {
                    self.connect(ctx);
                }
            }
            Action::Frame if self.can_frame() => self.frame(),
            Action::Start if self.can_start() => self.start_job(),
            Action::Pause if self.can_pause() => {
                if self.held() {
                    if let Some(r) = self.run.as_mut() {
                        r.halted = None;
                    }
                    self.send(Command::Resume);
                } else {
                    self.send(Command::Hold);
                }
            }
            Action::Stop if self.connected() => self.stop(),
            Action::Pointer if self.idle() => {
                let on = self.pointer.is_some();
                self.set_pointer(!on);
            }
            Action::LaserOff if self.ready() => {
                self.pointer = None;
                self.manual("M5");
            }
            Action::Home if self.ready() => {
                let mut lines = Vec::new();
                if self.pointer.take().is_some() {
                    lines.extend(gcode::pointer_off_lines());
                }
                lines.push("$H".to_string());
                self.start(JobKind::Manual, lines);
            }
            Action::Unlock if self.ready() => self.manual("$X"),
            Action::Sidebar => self.show_sidebar = !self.show_sidebar,
            Action::Log => self.show_log = !self.show_log,
            _ => {}
        }
    }

    fn frame(&mut self) {
        let Some(b) = self.file.as_ref().and_then(|f| f.program.frame_bounds()) else { return };
        let lines = if self.pointer.is_some() {
            // With the pointer on: traced at its power, and still on at the end.
            gcode::frame_with_pointer(&b, self.settings.frame_feed, self.pointer_s())
        } else {
            gcode::frame_lines(&b, self.settings.frame_feed, self.settings.frame_power / 100.0 * self.settings.s_max)
        };
        self.start(JobKind::Frame, lines);
    }

    /// Starts the program, asking first when the checks found it dangerous.
    fn start_job(&mut self) {
        let Some(f) = &self.file else { return };
        if f.program.needs_confirmation() && !self.confirmed {
            self.alert = Some(Alert::Dangerous);
            return;
        }
        let mut lines = f.program.lines.clone();
        if self.pointer.take().is_some() {
            lines.insert(0, "M5S0".to_string());
        }
        self.say("Program started");
        self.notice = None;
        self.start(JobKind::Program, lines);
    }

    /// The pointer's power as an S value.
    fn pointer_s(&self) -> f64 {
        (self.settings.pointer_power.clamp(0.1, 3.0) / 100.0 * self.settings.s_max).max(1.0)
    }

    fn set_pointer(&mut self, on: bool) {
        if on {
            let lines = gcode::pointer_on_lines(self.pointer_s());
            self.pointer = Some(Instant::now());
            self.start(JobKind::Manual, lines);
        } else {
            self.pointer = None;
            self.start(JobKind::Manual, gcode::pointer_off_lines());
        }
    }

    fn stop(&mut self) {
        self.pointer = None;
        self.send(Command::Stop);
        self.say("! STOP: reset sent");
    }

    fn menu_state(&self) -> menu::State {
        menu::State {
            can_open: self.run.is_none(),
            can_reload: self.run.is_none() && self.file.is_some(),
            connected: self.connected(),
            can_connect: !self.port.is_empty(),
            can_frame: self.can_frame(),
            can_start: self.can_start(),
            can_pause: self.can_pause(),
            paused: self.held(),
            can_stop: self.connected(),
            can_pointer: self.idle(),
            pointer: self.pointer.is_some(),
            ready: self.ready(),
            sidebar: self.show_sidebar,
            log: self.show_log,
        }
    }

    // ---------------------------------------------------------------- toolbar ----

    /// The empty parts of the title bar move the window, and a double click zooms it.
    fn drag_area(ui: &mut egui::Ui, rect: Rect, id: &str) {
        let r = ui.interact(rect, egui::Id::unique(id), Sense::click_and_drag());
        if r.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if r.double_clicked() {
            let max = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
            ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!max));
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, lead: f32) -> Vec<Action> {
        let mut acts = Vec::new();
        let rect = ui.max_rect();
        Self::drag_area(ui, rect, "toolbar-drag");
        let p = theme::pal(ui);
        let inner = Rect::from_min_max(pos2(rect.left() + lead, rect.top()), pos2(rect.right() - 10.0, rect.bottom()));
        ui.scope_builder(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if !self.show_sidebar
                && theme::toolbar_item(ui, Icon::Sidebar, "Sidebar", true, None, false).on_hover_text("Show the sidebar (⌃⌘S)").clicked()
            {
                acts.push(Action::Sidebar);
            }
            ui.add_space(8.0);
            // The window's title: the file, and what it is under it, in the middle of the bar.
            let (title, sub) = match &self.file {
                Some(f) => {
                    let size = |b: gcode::Bounds| format!("{:.0} × {:.0} mm", b.width(), b.height());
                    let sub = match (f.program.material, f.program.frame_bounds()) {
                        (Some(m), _) => format!("Material {}", size(m)),
                        (None, Some(b)) => format!("{:.1} × {:.1} mm", b.width(), b.height()),
                        (None, None) => String::new(),
                    };
                    (f.name.clone(), sub)
                }
                None => ("Carvepath Laser".to_string(), "No file open".to_string()),
            };
            let painter = ui.painter();
            let t = painter.layout_no_wrap(title, FontId::new(13.0, egui::FontFamily::Name(theme::SEMIBOLD.into())), p.label);
            let st = painter.layout_no_wrap(sub, FontId::proportional(11.0), p.secondary);
            let x = ui.cursor().left();
            let top = rect.center().y - (t.size().y + st.size().y) / 2.0;
            let w = t.size().x.max(st.size().x);
            painter.galley(pos2(x, top), t.clone(), p.label);
            painter.galley(pos2(x, top + t.size().y), st, p.secondary);
            ui.add_space(w.min(320.0));

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if theme::toolbar_item(ui, Icon::Log, "Log", true, None, self.show_log).on_hover_text("Show the log and console (⇧⌘C)").clicked()
                {
                    acts.push(Action::Log);
                }
                ui.add_space(10.0);
                let red = Some(p.red);
                if theme::toolbar_item(ui, Icon::Stop, "Stop", self.connected(), red, false)
                    .on_hover_text("Stop everything now and turn the laser off (⌘. or Esc)")
                    .clicked()
                {
                    acts.push(Action::Stop);
                }
                let (icon, label) = if self.held() { (Icon::Play, "Resume") } else { (Icon::Pause, "Pause") };
                if theme::toolbar_item(ui, icon, label, self.can_pause(), None, false)
                    .on_hover_text("Hold the job: the head stops and the laser goes off (⇧⌘P)")
                    .clicked()
                {
                    acts.push(Action::Pause);
                }
                if theme::toolbar_item(ui, Icon::Play, "Start", self.can_start(), Some(p.green), false)
                    .on_hover_text("Run the file on the laser (⌘↩)")
                    .clicked()
                {
                    acts.push(Action::Start);
                }
                if theme::toolbar_item(ui, Icon::Frame, "Frame", self.can_frame(), None, false)
                    .on_hover_text("Trace the job's outline so you can check where it lands (⌘J)")
                    .clicked()
                {
                    acts.push(Action::Frame);
                }
                ui.add_space(10.0);
                self.status_capsule(ui);
            });
        });
        acts
    }

    /// The machine's state, in the middle of the toolbar.
    fn status_capsule(&self, ui: &mut egui::Ui) {
        let p = theme::pal(ui);
        let (colour, text) = match (&self.conn, &self.status) {
            (None, _) => (p.tertiary, "Not Connected".to_string()),
            (Some(_), None) => (p.orange, "Connecting…".to_string()),
            (Some(_), Some(s)) => {
                let (c, t) = match s.base() {
                    "Idle" => (p.green, "Ready"),
                    "Run" => (p.accent, "Running"),
                    "Jog" => (p.accent, "Jogging"),
                    "Home" => (p.accent, "Homing"),
                    "Hold" => (p.orange, "Paused"),
                    "Alarm" => (p.red, "Alarm"),
                    "Door" => (p.orange, "Door Open"),
                    other => (p.red, other),
                };
                (c, t.to_string())
            }
        };
        let pos = self.status.as_ref().and_then(|s| s.mpos).map(|m| format!("X {:.1}  Y {:.1}", m[0], m[1]));
        let fill = if p.dark { egui::Color32::from_white_alpha(14) } else { egui::Color32::from_black_alpha(10) };
        // Laid out by hand: a fixed-size capsule in a right-to-left bar.
        let painter = ui.painter().clone();
        let mut parts = vec![(painter.layout_no_wrap(text, FontId::proportional(13.0), p.label), p.label)];
        if self.pointer.is_some() {
            parts.push((painter.layout_no_wrap("Pointer on".into(), FontId::proportional(13.0), p.red), p.red));
        }
        if let Some(pos) = pos {
            parts.push((painter.layout_no_wrap(pos, FontId::monospace(11.5), p.secondary), p.secondary));
        }
        let gap = 8.0;
        let width = 12.0 + 8.0 + gap + parts.iter().map(|(g, _)| g.size().x + gap).sum::<f32>() + 4.0;
        let (rect, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());
        painter.rect_filled(rect, CornerRadius::same(7), fill);
        let mut x = rect.left() + 12.0;
        painter.circle_filled(pos2(x + 4.0, rect.center().y), 4.0, colour);
        x += 8.0 + gap;
        for (g, c) in parts {
            let w = g.size().x;
            painter.galley(pos2(x, rect.center().y - g.size().y / 2.0), g, c);
            x += w + gap;
        }
    }

    // ---------------------------------------------------------------- sidebar ----

    fn sidebar(&mut self, ui: &mut egui::Ui) -> Vec<Action> {
        let mut acts = Vec::new();
        let p = theme::pal(ui);
        // The title bar part: the window buttons, and the button that hides the sidebar.
        let (top, _) = ui.allocate_exact_size(vec2(ui.available_width(), TOOLBAR), Sense::hover());
        Self::drag_area(ui, top, "sidebar-drag");
        let button = Rect::from_center_size(pos2(top.right() - 24.0, top.center().y), vec2(40.0, 30.0));
        if ui
            .put(button, |ui: &mut egui::Ui| theme::toolbar_item(ui, Icon::Sidebar, "", true, None, false))
            .on_hover_text("Hide the sidebar (⌃⌘S)")
            .clicked()
        {
            acts.push(Action::Sidebar);
        }

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(2.0);
            self.connection_section(ui, &mut acts);
            self.job_section(ui, &mut acts);
            self.position_section(ui, &mut acts);
            self.pointer_section(ui);
            ui.add_space(12.0);
            ui.label(RichText::new("Wear laser safety glasses, and never leave the laser running unwatched.").size(11.0).color(p.secondary));
            ui.add_space(12.0);
        });
        acts
    }

    fn connection_section(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        theme::section(ui, "Laser");
        let connected = self.connected();
        theme::group(ui, |ui| {
            theme::row(ui, "Port", |ui| {
                ui.add_enabled_ui(!connected, |ui| {
                    let label = self.ports.iter().find(|p| p.path == self.port).map(|p| p.label.clone()).unwrap_or_else(|| self.port.clone());
                    let combo = egui::ComboBox::from_id_salt("port").width(150.0).selected_text(label).show_ui(ui, |ui| {
                        for p in &self.ports {
                            ui.selectable_value(&mut self.port, p.path.clone(), &p.label);
                        }
                        ui.selectable_value(&mut self.port, SIMULATED.to_string(), SIMULATED);
                    });
                    // The list is fresh every time it opens: the laser may just have been plugged in.
                    if combo.response.clicked() {
                        self.refresh_ports();
                    }
                });
            });
            theme::divider(ui);
            ui.horizontal(|ui| {
                ui.set_min_height(24.0);
                let p = theme::pal(ui);
                match &self.conn {
                    Some(c) => {
                        ui.label(RichText::new(&c.name).color(p.secondary));
                    }
                    None if self.ports.is_empty() => {
                        ui.label(RichText::new("No USB laser found").color(p.secondary));
                    }
                    None => {
                        ui.label(RichText::new("Not connected").color(p.secondary));
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (text, kind) = if connected { ("Disconnect", Kind::Push) } else { ("Connect", Kind::Default) };
                    if theme::button(ui, text, kind, true).on_hover_text("⌘K").clicked() {
                        acts.push(Action::Connect);
                    }
                });
            });
        });
    }

    fn job_section(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        theme::section(ui, "Job");
        let s_max = self.settings.s_max.max(1.0);
        let can_open = self.run.is_none();
        let Some(f) = &self.file else {
            theme::group(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(24.0);
                    ui.label(theme::secondary(ui, "No file open"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::button(ui, "Open…", Kind::Push, can_open).on_hover_text("⌘O, or drop a file on the window").clicked() {
                            acts.push(Action::Open);
                        }
                    });
                });
            });
            return;
        };
        let p = &f.program;
        theme::group(ui, |ui| {
            if let Some(m) = p.material {
                theme::value_row(ui, "Material", format!("{:.1} × {:.1} mm", m.width(), m.height()));
                theme::divider(ui);
            }
            if let Some(b) = p.frame_bounds() {
                theme::value_row(ui, "Cut size", format!("{:.1} × {:.1} mm", b.width(), b.height()));
                theme::divider(ui);
                theme::value_row(ui, "Starts at", format!("X {:.1}  Y {:.1}", b.min[0], b.min[1]));
                theme::divider(ui);
            }
            theme::value_row(ui, "Highest power", format!("{:.0}%  (S{:.0})", 100.0 * p.max_s / s_max, p.max_s));
            theme::divider(ui);
            theme::value_row(ui, "Time", format!("about {}", clock(Duration::from_secs_f64(p.seconds))));
            theme::divider(ui);
            theme::value_row(ui, "Lines", p.lines.len().to_string());
        });
        if !p.checks.is_empty() {
            ui.add_space(6.0);
            theme::group(ui, |ui| {
                let pal = theme::pal(ui);
                for (i, c) in p.checks.iter().enumerate() {
                    if i > 0 {
                        theme::divider(ui);
                    }
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                        match c.severity {
                            Severity::Danger => theme::paint_icon(ui.painter(), Icon::Caution, r, pal.label),
                            Severity::Warning => {
                                ui.painter().circle_filled(r.center(), 5.0, pal.orange);
                            }
                            Severity::Note => {
                                ui.painter().circle_filled(r.center(), 3.0, pal.tertiary);
                            }
                        }
                        let colour = if c.severity == Severity::Danger { pal.red } else { pal.label };
                        ui.add(egui::Label::new(RichText::new(&c.text).size(12.0).color(colour)).wrap());
                    });
                }
            });
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if theme::button(ui, "Open…", Kind::Push, can_open).on_hover_text("⌘O").clicked() {
                acts.push(Action::Open);
            }
            if theme::button(ui, "Reload", Kind::Push, can_open).on_hover_text("Read the file again after exporting it anew (⌘R)").clicked() {
                acts.push(Action::Reload);
            }
        });
    }

    fn position_section(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        theme::section(ui, "Position");
        let can_jog = self.idle();
        let ready = self.ready();
        let mut jog = None;
        theme::group(ui, |ui| {
            let p = theme::pal(ui);
            let pos = self.status.as_ref().and_then(|s| s.mpos);
            ui.horizontal(|ui| {
                ui.set_min_height(24.0);
                for (axis, i) in [("X", 0), ("Y", 1)] {
                    ui.label(RichText::new(axis).color(p.secondary));
                    let v = pos.map(|m| format!("{:8.2}", m[i])).unwrap_or_else(|| "     –  ".to_string());
                    ui.label(RichText::new(v).font(FontId::monospace(14.0)).color(p.label));
                    ui.add_space(6.0);
                }
                ui.label(RichText::new("mm").color(p.secondary));
            });
            theme::divider(ui);
            ui.add_space(4.0);
            // The jog pad, with Home in the middle.
            let size = 34.0;
            let gap = 6.0;
            let width = size * 3.0 + gap * 2.0;
            ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
                let (area, _) = ui.allocate_exact_size(vec2(width, width), Sense::hover());
                let cell =
                    |c: f32, r: f32| Rect::from_min_size(pos2(area.left() + c * (size + gap), area.top() + r * (size + gap)), vec2(size, size));
                let step = self.settings.jog_step;
                let pad = [
                    (Icon::Up, 1.0f32, 0.0f32, "Jog Y+", (0.0, step)),
                    (Icon::Left, 0.0, 1.0, "Jog X−", (-step, 0.0)),
                    (Icon::Right, 2.0, 1.0, "Jog X+", (step, 0.0)),
                    (Icon::Down, 1.0, 2.0, "Jog Y−", (0.0, -step)),
                ];
                for (icon, c, r, name, d) in pad {
                    if ui.put(cell(c, r), |ui: &mut egui::Ui| theme::icon_button(ui, icon, size, can_jog, name)).on_hover_text(name).clicked() {
                        jog = Some(d);
                    }
                }
                if ui
                    .put(cell(1.0, 1.0), |ui: &mut egui::Ui| theme::icon_button(ui, Icon::Home, size, ready, "Home"))
                    .on_hover_text("Home the laser ($H, ⇧⌘H)")
                    .clicked()
                {
                    acts.push(Action::Home);
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let options: [(f64, &str); 4] = [(0.1, "0.1"), (1.0, "1"), (10.0, "10"), (50.0, "50")];
                let w = 4.0 * 34.0;
                ui.add_space(((ui.available_width() - w - 30.0) / 2.0).max(0.0));
                theme::segmented(ui, &mut self.settings.jog_step, &options, true).on_hover_text("How far each jog moves");
                ui.label(RichText::new("mm").color(p.secondary));
            });
            ui.add_space(4.0);
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if theme::button(ui, "Unlock", Kind::Push, ready).on_hover_text("Clear an alarm without homing ($X)").clicked() {
                acts.push(Action::Unlock);
            }
            if theme::button(ui, "Laser Off", Kind::Push, ready).on_hover_text("M5").clicked() {
                acts.push(Action::LaserOff);
            }
        });
        if let Some((dx, dy)) = jog {
            let line = gcode::jog_line(dx, dy, self.settings.jog_feed);
            self.manual(&line);
        }
    }

    fn pointer_section(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, "Pointer");
        let can = self.idle();
        let mut set = None;
        theme::group(ui, |ui| {
            theme::row(ui, "Locating pointer", |ui| {
                let mut on = self.pointer.is_some();
                if theme::switch(ui, &mut on, can, "Locating pointer").on_hover_text("⇧⌘L").changed() {
                    set = Some(on);
                }
            });
            theme::divider(ui);
            theme::row(ui, "Power", |ui| {
                let r = ui.add(egui::Slider::new(&mut self.settings.pointer_power, 0.1..=3.0).suffix("%").fixed_decimals(1).show_value(true));
                if r.drag_stopped() && self.pointer.is_some() && can {
                    set = Some(true);
                }
            });
        });
        ui.add_space(3.0);
        ui.label(RichText::new("Lights the laser at low power so you can see where the head is. Jog it into place, then Frame. It turns off on Start, Stop, Home, or after 10 minutes.").size(11.0).color(theme::pal(ui).secondary));
        if let Some(on) = set {
            self.set_pointer(on);
        }
    }

    // -------------------------------------------------------------- statusbar ----

    fn status_bar(&self, ui: &mut egui::Ui) {
        let p = theme::pal(ui);
        ui.horizontal_centered(|ui| match &self.run {
            Some(r) => {
                let frac = if r.total > 0 { r.acked as f32 / r.total as f32 } else { 0.0 };
                let (bar, _) = ui.allocate_exact_size(vec2(180.0, 6.0), Sense::hover());
                ui.painter().rect_filled(bar, CornerRadius::same(3), p.track);
                let mut done = bar;
                done.set_width(bar.width() * frac);
                ui.painter().rect_filled(done, CornerRadius::same(3), p.accent);
                ui.label(
                    RichText::new(format!("{}: {} of {} lines · {}", what(r.kind), r.acked, r.total, clock(r.started.elapsed())))
                        .size(11.0)
                        .color(p.secondary),
                );
            }
            None => {
                let text = match (&self.conn, &self.file) {
                    (None, _) => "Not connected".to_string(),
                    (Some(c), None) => format!("Connected to {}", c.name),
                    (Some(c), Some(f)) => format!("Connected to {} · {} ready", c.name, f.name),
                };
                ui.label(RichText::new(text).size(11.0).color(p.secondary));
            }
        });
    }

    // ------------------------------------------------------------------ log ----

    fn console(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal(ui);
        let ready = self.ready();
        egui::Panel::bottom("console-line").show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin::symmetric(0, 6))).show(
            ui,
            |ui| {
                ui.horizontal(|ui| {
                    let edit = ui.add_enabled(
                        ready,
                        egui::TextEdit::singleline(&mut self.console)
                            .hint_text("Send a line to the laser, such as $I or $$")
                            .font(FontId::monospace(11.5))
                            .desired_width(ui.available_width() - 80.0),
                    );
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (theme::button(ui, "Send", Kind::Push, ready).clicked() || enter) && ready {
                        let line = std::mem::take(&mut self.console);
                        self.manual(&line);
                        edit.request_focus();
                    }
                });
            },
        );
        egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for l in &self.log {
                let colour = if l.starts_with('!') {
                    p.red
                } else if l.starts_with('>') {
                    p.secondary
                } else {
                    p.label
                };
                ui.label(RichText::new(l).font(FontId::monospace(11.5)).color(colour));
            }
        });
    }

    // ---------------------------------------------------------------- content ----

    /// The notices over the drawing: an alarm, a refused line, a problem.
    fn banners(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        let p = theme::pal(ui);
        if let Some(a) = self.alarm {
            theme::banner(ui, p.red, &format!("Alarm {a}: {}", grbl::alarm_text(a)), |ui| {
                if theme::button(ui, "Unlock", Kind::Push, true).clicked() {
                    acts.push(Action::Unlock);
                }
                if theme::button(ui, "Home", Kind::Default, true).clicked() {
                    acts.push(Action::Home);
                }
            });
            ui.add_space(6.0);
        }
        if let Some(h) = self.run.as_ref().and_then(|r| r.halted.clone()) {
            theme::banner(ui, p.orange, &format!("{h}. The job is held."), |ui| {
                if theme::button(ui, "Stop", Kind::Push, true).clicked() {
                    acts.push(Action::Stop);
                }
                if theme::button(ui, "Continue", Kind::Default, true).clicked() {
                    acts.push(Action::Pause);
                }
            });
            ui.add_space(6.0);
        }
        if let Some(n) = self.notice.clone() {
            let mut dismiss = false;
            theme::banner(ui, p.orange, &n, |ui| {
                dismiss = theme::button(ui, "OK", Kind::Push, true).clicked();
            });
            if dismiss {
                self.notice = None;
            }
            ui.add_space(6.0);
        }
    }

    fn alerts(&mut self, ctx: &egui::Context) {
        let Some(alert) = self.alert else { return };
        let cancel = AlertButton { text: "Cancel", kind: Kind::Default };
        let answer = match alert {
            Alert::Dangerous => {
                let why: Vec<String> = self
                    .file
                    .as_ref()
                    .map(|f| f.program.checks.iter().filter(|c| c.severity == Severity::Danger).map(|c| c.text.clone()).collect())
                    .unwrap_or_default();
                let message = format!("{}\n\nStart it only if you are sure it was made for the laser.", why.join("\n"));
                theme::alert(
                    ctx,
                    "alert-dangerous",
                    "This file may not be for a laser",
                    &message,
                    &[cancel, AlertButton { text: "Start Anyway", kind: Kind::Destructive }],
                )
            }
            Alert::Quit => theme::alert(
                ctx,
                "alert-quit",
                "A job is running",
                "Closing the window stops the laser and ends the job.",
                &[cancel, AlertButton { text: "Stop and Quit", kind: Kind::Destructive }],
            ),
            Alert::Disconnect => theme::alert(
                ctx,
                "alert-disconnect",
                "A job is running",
                "Disconnecting stops the laser and ends the job.",
                &[cancel, AlertButton { text: "Stop and Disconnect", kind: Kind::Destructive }],
            ),
        };
        match answer {
            Some(0) => self.alert = None,
            Some(_) => {
                self.alert = None;
                match alert {
                    Alert::Dangerous => {
                        self.confirmed = true;
                        self.start_job();
                    }
                    Alert::Quit => {
                        self.stop();
                        self.closing = true;
                        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Close);
                    }
                    Alert::Disconnect => self.disconnect(),
                }
            }
            None => {}
        }
    }

    // --------------------------------------------------------------- settings ----

    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            self.settings_frames = 0;
            return;
        }
        // It opens in front, and is drawn with the main window: draw both a few times while it opens.
        if self.settings_frames < 4 {
            if self.settings_frames == 1 {
                ctx.send_viewport_cmd_to(settings_id(), ViewportCommand::Focus);
            }
            self.settings_frames += 1;
            ctx.request_repaint();
        }
        let builder = egui::ViewportBuilder::default()
            .with_title("Settings")
            .with_inner_size([460.0, 470.0])
            .with_resizable(false)
            .with_minimize_button(false)
            .with_maximize_button(false);
        ctx.show_viewport_immediate(settings_id(), builder, |ui, _class| {
            let p = theme::pal(ui);
            if ui.input(|i| i.viewport().close_requested()) || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.show_settings = false;
            }
            self.settings_focused = ui.input(|i| i.viewport().focused.unwrap_or(false));
            egui::CentralPanel::default().frame(egui::Frame::new().fill(p.chrome).inner_margin(Margin::symmetric(20, 12))).show(ui, |ui| {
                let mut changed = false;
                let connected = self.conn.is_some();
                let s = &mut self.settings;
                theme::section(ui, "Laser");
                theme::group(ui, |ui| {
                    theme::row(ui, "Full power", |ui| {
                        changed |= ui.add(egui::DragValue::new(&mut s.s_max).range(1.0..=100_000.0).prefix("S")).on_hover_text("GRBL's $30: 1000 on the D1 Pro").changed();
                    });
                    theme::divider(ui);
                    theme::row(ui, "Work area", |ui| {
                        ui.label(theme::secondary(ui, "mm"));
                        changed |= ui.add(egui::DragValue::new(&mut s.area[1]).range(10.0..=2000.0)).changed();
                        ui.label("×");
                        changed |= ui.add(egui::DragValue::new(&mut s.area[0]).range(10.0..=2000.0)).changed();
                    });
                });
                theme::section(ui, "Framing");
                theme::group(ui, |ui| {
                    theme::row(ui, "Speed", |ui| {
                        ui.add(egui::DragValue::new(&mut s.frame_feed).range(100.0..=12000.0).suffix(" mm/min").speed(50.0));
                    });
                    theme::divider(ui);
                    theme::row(ui, "Power", |ui| {
                        ui.add(egui::DragValue::new(&mut s.frame_power).range(0.0..=5.0).suffix("%").speed(0.1))
                            .on_hover_text("0% keeps the laser off and the head just traces the outline. A little power draws a faint line: never leave it on paper unwatched.");
                    });
                });
                theme::section(ui, "Jogging");
                theme::group(ui, |ui| {
                    theme::row(ui, "Speed", |ui| {
                        ui.add(egui::DragValue::new(&mut s.jog_feed).range(100.0..=12000.0).suffix(" mm/min").speed(50.0));
                    });
                });
                theme::section(ui, "Connection");
                theme::group(ui, |ui| {
                    theme::row(ui, "Baud rate", |ui| {
                        ui.add_enabled_ui(!connected, |ui| {
                            egui::ComboBox::from_id_salt("baud").width(100.0).selected_text(self.baud.to_string()).show_ui(ui, |ui| {
                                for b in BAUDS {
                                    ui.selectable_value(&mut self.baud, b, b.to_string());
                                }
                            });
                        });
                    });
                    theme::divider(ui);
                    theme::row(ui, "Show all serial ports", |ui| {
                        if theme::switch(ui, &mut self.all_ports, true, "Show all serial ports").changed() {
                            self.ports = serial::ports(self.all_ports);
                        }
                    });
                    theme::divider(ui);
                    theme::row(ui, "Fill the controller's buffer", |ui| {
                        theme::switch(ui, &mut s.fill_buffer, !connected, "Fill the controller's buffer");
                    });
                });
                ui.add_space(3.0);
                ui.label(
                    RichText::new("Filling the buffer streams more smoothly on many short moves. Off, each line waits for the laser's answer, which is always safe. Change it before connecting.")
                        .size(11.0)
                        .color(p.secondary),
                );
                if changed {
                    self.reload();
                }
            });
        });
    }
}

fn settings_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("settings")
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.events();
        let ctx = ui.ctx().clone();
        if self.conn.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        // Commands from the menu bar. The Edit ones go to egui first, so the text field being
        // typed in gets them this frame.
        let (edits, mut acts): (Vec<Action>, Vec<Action>) =
            self.menus.as_ref().map(|m| m.actions()).unwrap_or_default().into_iter().partition(|a| a.is_edit());
        for a in edits {
            if let Some(e) = edit_event(a) {
                ctx.input_mut(|i| i.events.push(e));
            }
        }
        // Escape stops the laser, as the big red button would, unless it is closing an alert.
        if self.conn.is_some() && self.alert.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            acts.push(Action::Stop);
        }
        if self.run.is_none() && self.pointer.is_some_and(|t| t.elapsed() > POINTER_TIMEOUT) {
            self.set_pointer(false);
            self.say("Pointer off: on for 10 minutes");
        }
        // A file dropped on the window opens.
        if self.run.is_none()
            && let Some(path) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()))
        {
            self.load(path);
        }
        // Never close with a job running without asking.
        if ctx.input(|i| i.viewport().close_requested()) && self.run.is_some() && !self.closing {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.alert = Some(Alert::Quit);
        }
        let title = self.file.as_ref().map(|f| format!("{} — Carvepath Laser", f.name)).unwrap_or_else(|| "Carvepath Laser".to_string());
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        let p = theme::pal(ui);
        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        if !fullscreen {
            frame.set_traffic_lights_position(&ctx, Rangef::new(0.0, TOOLBAR), LIGHTS_LEFT);
        }
        let hairline = Stroke::new(0.5, p.separator);

        if self.show_sidebar {
            let r = egui::Panel::left("sidebar")
                .resizable(true)
                .default_size(290.0)
                .size_range(260.0..=380.0)
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(p.sidebar).inner_margin(Margin { left: 12, right: 12, top: 0, bottom: 0 }))
                .show(ui, |ui| self.sidebar(ui));
            acts.extend(r.inner);
            let edge = r.response.rect.right();
            ui.painter().vline(edge - 0.25, r.response.rect.y_range(), hairline);
        }
        let lead = if self.show_sidebar || fullscreen { 8.0 } else { LIGHTS_ROOM };
        let r = egui::Panel::top("toolbar")
            .exact_size(TOOLBAR)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.chrome))
            .show(ui, |ui| self.toolbar(ui, lead));
        acts.extend(r.inner);
        let bar = r.response.rect;
        ui.painter().hline(bar.x_range(), bar.bottom() - 0.25, hairline);
        let r = egui::Panel::bottom("statusbar")
            .exact_size(26.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.chrome).inner_margin(Margin::symmetric(12, 0)))
            .show(ui, |ui| self.status_bar(ui));
        ui.painter().hline(r.response.rect.x_range(), r.response.rect.top() + 0.25, hairline);
        if self.show_log {
            let r = egui::Panel::bottom("log")
                .resizable(true)
                .default_size(180.0)
                .size_range(90.0..=420.0)
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(p.field).inner_margin(Margin { left: 12, right: 12, top: 8, bottom: 0 }))
                .show(ui, |ui| self.console(ui));
            ui.painter().hline(r.response.rect.x_range(), r.response.rect.top() + 0.25, hairline);
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.canvas).inner_margin(Margin::same(12))).show(ui, |ui| {
            self.banners(ui, &mut acts);
            let head = self.status.as_ref().and_then(|s| s.mpos).map(|m| [m[0], m[1]]);
            let done = self.run.as_ref().filter(|r| r.kind == JobKind::Program).map(|r| r.acked);
            let view = preview::View { program: self.file.as_ref().map(|f| &f.program), done_lines: done, area: self.settings.area, head };
            preview::show(ui, &view);
        });

        self.settings_window(&ctx);
        self.alerts(&ctx);
        for a in acts {
            self.act(a, &ctx);
        }
        let state = self.menu_state();
        if let Some(m) = self.menus.as_mut() {
            m.sync(&state);
        }
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        theme::pal_for(visuals.dark_mode).chrome.to_normalized_gamma_f32()
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let saved = Saved {
            settings: self.settings.clone(),
            port: self.port.clone(),
            baud: self.baud,
            all_ports: self.all_ports,
            sidebar: self.show_sidebar,
            log: self.show_log,
        };
        eframe::set_value(storage, eframe::APP_KEY, &saved);
    }

    fn on_exit(&mut self) {
        // Never leave a job streaming half-way with nobody watching.
        if self.run.is_some() {
            self.send(Command::Stop);
        }
        self.send(Command::Close);
    }
}

/// What egui would have had from the keyboard for an Edit menu command.
fn edit_event(a: Action) -> Option<egui::Event> {
    let key = |key, shift| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers { shift, ..egui::Modifiers::COMMAND },
    };
    match a {
        Action::Copy => Some(egui::Event::Copy),
        Action::Cut => Some(egui::Event::Cut),
        Action::Paste => arboard::Clipboard::new().ok()?.get_text().ok().map(egui::Event::Paste),
        Action::SelectAll => Some(key(egui::Key::A, false)),
        Action::Undo => Some(key(egui::Key::Z, false)),
        Action::Redo => Some(key(egui::Key::Z, true)),
        _ => None,
    }
}

fn what(k: JobKind) -> &'static str {
    match k {
        JobKind::Program => "Job",
        JobKind::Frame => "Frame",
        JobKind::Manual => "Command",
    }
}

fn clock(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn short_port(path: &str) -> &str {
    path.strip_prefix("/dev/").unwrap_or(path)
}
