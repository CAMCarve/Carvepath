//! Carvepath Laser: sends a G-code file to a GRBL laser (the xTool D1 Pro first) over USB.
//!
//! The protocol, the checks and the connection loop are `carvepath-sender`'s; this is the
//! window round them. The connection runs on a thread of its own and talks to the window
//! through channels, so a slow redraw never starves the laser of lines.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod preview;
mod serial;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use carvepath_sender::gcode::{self, Limits, Program, Severity};
use carvepath_sender::grbl::{self, Status};
use carvepath_sender::machine::{self, Command, Event, JobKind, Options, Port};
use carvepath_sender::sim::{SimConfig, SimGrbl};
use carvepath_sender::stream::Mode;
use eframe::egui::{self, Color32, RichText};

const SIMULATED: &str = "Simulated laser";
const BAUDS: [u32; 4] = [115_200, 230_400, 250_000, 921_600];
const LOG_LINES: usize = 1000;

fn main() -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default().with_title("Carvepath Laser").with_inner_size([1180.0, 760.0]).with_min_inner_size([900.0, 560.0]);
    // The Dock icon while it runs: eframe puts its own there otherwise, over the bundle's.
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../icon/icon_1024.png")) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    // `carvepath-laser [--sim] [file]`: open a file, and with --sim connect to the simulated laser.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let sim = args.iter().any(|a| a == "--sim");
    let file = args.iter().find(|a| !a.starts_with("--")).map(PathBuf::from);
    eframe::run_native(
        "Carvepath Laser",
        options,
        Box::new(move |cc| {
            let mut app = App::new();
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

/// The pointer goes off by itself after this long.
const POINTER_TIMEOUT: Duration = Duration::from_secs(10 * 60);

struct App {
    ports: Vec<serial::Found>,
    all_ports: bool,
    port: String,
    baud: u32,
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
}

impl App {
    fn new() -> App {
        let mut app = App {
            ports: Vec::new(),
            all_ports: false,
            port: String::new(),
            baud: BAUDS[0],
            conn: None,
            settings: Settings { s_max: 1000.0, area: [432.0, 406.0], frame_feed: 3000.0, frame_power: 0.0, jog_step: 10.0, jog_feed: 3000.0, fill_buffer: false, pointer_power: 1.0 },
            file: None,
            confirmed: false,
            status: None,
            wco: None,
            alarm: None,
            run: None,
            log: VecDeque::new(),
            console: String::new(),
            pointer: None,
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

    fn refresh_ports(&mut self) {
        self.ports = serial::ports(self.all_ports);
        if !self.ports.iter().any(|p| p.path == self.port) && self.port != SIMULATED {
            self.port = self.ports.first().map(|p| p.path.clone()).unwrap_or_else(|| SIMULATED.to_string());
        }
    }

    fn limits(&self) -> Limits {
        Limits { s_max: self.settings.s_max, area: self.settings.area, ..Limits::default() }
    }

    // ------------------------------------------------------------- connection ----

    fn connect(&mut self, ctx: &egui::Context) {
        let mut port: Box<dyn Port> = if self.port == SIMULATED {
            Box::new(SimGrbl::new(SimConfig { ms_per_block: 15, ..SimConfig::default() }))
        } else {
            match serial::Serial::open(&self.port, self.baud) {
                Ok(p) => Box::new(p),
                Err(e) => {
                    self.say(format!("! {e}"));
                    return;
                }
            }
        };
        let (tx, crx) = channel();
        let (etx, rx) = channel();
        let opts = Options { mode: if self.settings.fill_buffer { Mode::CharCount { rx_buffer: 127 } } else { Mode::SendWait }, poll: Duration::from_millis(200) };
        let ctx = ctx.clone();
        let spawned = thread::Builder::new().name("laser".into()).spawn(move || {
            machine::run(port.as_mut(), &crx, &etx, &opts);
            ctx.request_repaint();
        });
        if let Err(e) = spawned {
            self.say(format!("! can't start the connection: {e}"));
            return;
        }
        let name = if self.port == SIMULATED { SIMULATED.to_string() } else { format!("{} at {}", self.port, self.baud) };
        self.say(format!("Connected to {name}"));
        self.conn = Some(Conn { name, tx, rx });
        self.alarm = None;
        self.status = None;
    }

    fn send(&mut self, c: Command) {
        if let Some(conn) = &self.conn
            && conn.tx.send(c).is_err()
        {
            self.say("! the connection has closed");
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
                    let file_line = if kind == JobKind::Program { self.file.as_ref().and_then(|f| f.program.file_lines.get(index).copied()) } else { None };
                    let at = file_line.map(|n| format!("file line {n}")).unwrap_or_else(|| format!("line {}", index + 1));
                    let text = format!("error {code} on {at} ({line}): {}", grbl::error_text(code));
                    self.say(format!("! {text}. Held: Continue or Stop."));
                    if let Some(r) = self.run.as_mut() {
                        r.halted = Some(text);
                    }
                }
                Event::Aborted { kind, why } => {
                    if kind != JobKind::Manual {
                        self.run = None;
                    }
                    self.say(format!("! {} ended: {why}", what(kind)));
                }
                Event::Alarm { code } => {
                    self.alarm = Some(code);
                    self.pointer = None;
                    self.say(format!("! ALARM {code}: {}. Home, or Unlock to go on.", grbl::alarm_text(code)));
                }
                Event::Refused(t) => self.say(format!("! not sent: {t}")),
                Event::Closed(err) => {
                    self.say(match err {
                        Some(e) => format!("! connection lost: {e}"),
                        None => "Disconnected".to_string(),
                    });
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
            Err(e) => self.say(format!("! can't read {}: {e}", path.display())),
        }
    }

    fn reload(&mut self) {
        if let Some(path) = self.file.as_ref().map(|f| f.path.clone()) {
            self.load(path);
        }
    }

    // --------------------------------------------------------------------- ui ----

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let connected = self.conn.is_some();
            ui.add_enabled_ui(!connected, |ui| {
                let label = self.ports.iter().find(|p| p.path == self.port).map(|p| p.label.clone()).unwrap_or_else(|| self.port.clone());
                egui::ComboBox::from_id_salt("port").width(280.0).selected_text(label).show_ui(ui, |ui| {
                    for p in &self.ports {
                        ui.selectable_value(&mut self.port, p.path.clone(), &p.label);
                    }
                    ui.selectable_value(&mut self.port, SIMULATED.to_string(), SIMULATED);
                });
                if ui.button("Refresh").clicked() {
                    self.refresh_ports();
                }
                if ui.checkbox(&mut self.all_ports, "All ports").changed() {
                    self.refresh_ports();
                }
                egui::ComboBox::from_id_salt("baud").width(90.0).selected_text(self.baud.to_string()).show_ui(ui, |ui| {
                    for b in BAUDS {
                        ui.selectable_value(&mut self.baud, b, b.to_string());
                    }
                });
            });
            if connected {
                if ui.button("Disconnect").clicked() {
                    if self.run.is_some() {
                        self.send(Command::Stop);
                    }
                    self.send(Command::Close);
                }
            } else if ui.button(RichText::new("Connect").strong()).clicked() {
                let ctx = ui.ctx().clone();
                self.connect(&ctx);
            }
            ui.separator();
            match (&self.conn, &self.status) {
                (None, _) => {
                    ui.label(RichText::new("Not connected").color(Color32::GRAY));
                }
                (Some(c), None) => {
                    ui.label(format!("{}: waiting for the laser…", c.name));
                }
                (Some(_), Some(s)) => {
                    let colour = match s.base() {
                        "Idle" => Color32::from_rgb(40, 140, 60),
                        "Run" | "Jog" | "Home" => Color32::from_rgb(40, 90, 200),
                        "Hold" => Color32::from_rgb(210, 140, 20),
                        _ => Color32::from_rgb(200, 40, 40),
                    };
                    ui.label(RichText::new(&s.state).strong().color(colour));
                    if let Some(m) = s.mpos {
                        ui.label(format!("X {:.2}  Y {:.2}", m[0], m[1]));
                    }
                    if let (Some(f), Some(p)) = (s.feed, s.power) {
                        ui.label(RichText::new(format!("F {f:.0}  S {p:.0}")).color(Color32::GRAY));
                    }
                }
            }
        });
    }

    fn job_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Job");
        ui.horizontal(|ui| {
            if ui.add_enabled(self.run.is_none(), egui::Button::new("Open…")).clicked() {
                self.open();
            }
            if ui.add_enabled(self.run.is_none() && self.file.is_some(), egui::Button::new("Reload")).on_hover_text("Read the file again, after exporting it anew").clicked() {
                self.reload();
            }
        });
        let Some(f) = &self.file else {
            ui.label(RichText::new("No file open").color(Color32::GRAY));
            return;
        };
        ui.label(RichText::new(&f.name).strong());
        let p = &f.program;
        egui::Grid::new("job").num_columns(2).spacing([12.0, 2.0]).show(ui, |ui| {
            ui.label("Lines");
            ui.label(p.lines.len().to_string());
            ui.end_row();
            if let Some(b) = p.frame_bounds() {
                ui.label("Size");
                ui.label(format!("{:.1} x {:.1} mm", b.width(), b.height()));
                ui.end_row();
                ui.label("From");
                ui.label(format!("X {:.1}  Y {:.1}", b.min[0], b.min[1]));
                ui.end_row();
            }
            ui.label("Power");
            ui.label(format!("up to S{:.0} ({:.0}%)", p.max_s, 100.0 * p.max_s / self.settings.s_max.max(1.0)));
            ui.end_row();
            ui.label("About");
            ui.label(clock(Duration::from_secs_f64(p.seconds)));
            ui.end_row();
        });
        for c in &p.checks {
            let (colour, mark) = match c.severity {
                Severity::Danger => (Color32::from_rgb(200, 30, 30), "⚠"),
                Severity::Warning => (Color32::from_rgb(190, 110, 0), "!"),
                Severity::Note => (Color32::GRAY, "·"),
            };
            ui.label(RichText::new(format!("{mark} {}", c.text)).color(colour));
        }
        if p.needs_confirmation() {
            ui.checkbox(&mut self.confirmed, RichText::new("Send it anyway: I have checked this file is for the laser").color(Color32::from_rgb(200, 30, 30)));
        }
    }

    fn run_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Run");
        let connected = self.conn.is_some();
        let idle = connected && self.run.is_none() && self.alarm.is_none();
        let has_file = self.file.as_ref().is_some_and(|f| !f.program.lines.is_empty());
        let allowed = self.file.as_ref().is_some_and(|f| !f.program.needs_confirmation() || self.confirmed);
        let frame_box = self.file.as_ref().and_then(|f| f.program.frame_bounds());

        ui.horizontal(|ui| {
            ui.label("Frame at");
            ui.add(egui::DragValue::new(&mut self.settings.frame_feed).range(100.0..=12000.0).suffix(" mm/min").speed(50.0));
            ui.add(egui::DragValue::new(&mut self.settings.frame_power).range(0.0..=5.0).suffix(" %").speed(0.1)).on_hover_text("0: the laser stays off and the head traces the box. A little power shows a faint line; never leave it on paper unattended.");
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(idle && frame_box.is_some(), egui::Button::new("Frame")).on_hover_text("Trace the job's box so you can check where it lands").clicked()
                && let Some(b) = frame_box
            {
                let lines = if self.pointer.is_some() {
                    // With the pointer on: traced at its power, and still on at the end.
                    gcode::frame_with_pointer(&b, self.settings.frame_feed, self.pointer_s())
                } else {
                    gcode::frame_lines(&b, self.settings.frame_feed, self.settings.frame_power / 100.0 * self.settings.s_max)
                };
                self.start(JobKind::Frame, lines);
            }
            let start = egui::Button::new(RichText::new("Start").strong().color(Color32::WHITE)).fill(Color32::from_rgb(40, 140, 60));
            if ui.add_enabled(idle && has_file && allowed, start).clicked()
                && let Some(mut lines) = self.file.as_ref().map(|f| f.program.lines.clone())
            {
                if self.pointer.take().is_some() {
                    lines.insert(0, "M5S0".to_string());
                }
                self.say("Program started");
                self.start(JobKind::Program, lines);
            }
        });

        let held = self.status.as_ref().is_some_and(|s| s.base() == "Hold");
        let halted = self.run.as_ref().is_some_and(|r| r.halted.is_some());
        ui.horizontal(|ui| {
            if held || halted {
                let label = if halted { "Continue" } else { "Resume" };
                if ui.add_enabled(connected, egui::Button::new(label)).clicked() {
                    if let Some(r) = self.run.as_mut() {
                        r.halted = None;
                    }
                    self.send(Command::Resume);
                }
            } else if ui.add_enabled(connected && self.run.is_some(), egui::Button::new("Pause")).on_hover_text("Feed hold: the head stops and the laser goes off").clicked() {
                self.send(Command::Hold);
            }
            let stop = egui::Button::new(RichText::new("STOP").strong().color(Color32::WHITE)).fill(Color32::from_rgb(200, 30, 30)).min_size(egui::vec2(90.0, 0.0));
            if ui.add_enabled(connected, stop).on_hover_text("Reset the controller: everything stops and the laser goes off (Esc)").clicked() {
                self.stop();
            }
        });

        if let Some(r) = &self.run {
            let frac = if r.total > 0 { r.acked as f32 / r.total as f32 } else { 0.0 };
            ui.add(egui::ProgressBar::new(frac).text(format!("{} {} / {}  ·  {}", what(r.kind), r.acked, r.total, clock(r.started.elapsed()))));
            if let Some(h) = &r.halted {
                ui.label(RichText::new(h).color(Color32::from_rgb(200, 30, 30)));
            }
        }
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

    fn machine_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Machine");
        let ready = self.conn.is_some() && self.run.is_none();
        ui.horizontal(|ui| {
            if ui.add_enabled(ready, egui::Button::new("Home")).on_hover_text("$H").clicked() {
                let mut lines = Vec::new();
                if self.pointer.take().is_some() {
                    lines.extend(gcode::pointer_off_lines());
                }
                lines.push("$H".to_string());
                self.start(JobKind::Manual, lines);
            }
            if ui.add_enabled(ready, egui::Button::new("Unlock")).on_hover_text("$X: clear an alarm without homing").clicked() {
                self.manual("$X");
            }
            if ui.add_enabled(ready, egui::Button::new("Laser off")).on_hover_text("M5").clicked() {
                self.pointer = None;
                self.manual("M5");
            }
        });
        ui.horizontal(|ui| {
            let on = self.pointer.is_some();
            let label = if on { RichText::new("Pointer ON").strong().color(Color32::from_rgb(200, 30, 30)) } else { RichText::new("Pointer") };
            let tip = "Light the laser at low power, standing still, to show where the head is. Jog to place it, then Frame. Off by itself after 10 minutes, and on Start, STOP, Home or Laser off. Wear your glasses: it is still a laser.";
            if ui.add_enabled(ready && self.alarm.is_none(), egui::Button::new(label).selected(on)).on_hover_text(tip).clicked() {
                self.set_pointer(!on);
            }
            ui.add(egui::DragValue::new(&mut self.settings.pointer_power).range(0.1..=3.0).suffix(" %").speed(0.05))
                .on_hover_text("The pointer's power. Enough to see the dot; at 1% a 10 W module puts out about 0.1 W, which can still mark paper left under it.");
            if on && ui.add_enabled(ready, egui::Button::new("Set")).on_hover_text("Use the new power now").clicked() {
                self.set_pointer(true);
            }
        });
        let can_jog = ready && self.alarm.is_none();
        ui.horizontal(|ui| {
            ui.label("Jog");
            egui::ComboBox::from_id_salt("step").width(70.0).selected_text(format!("{} mm", self.settings.jog_step)).show_ui(ui, |ui| {
                for s in [0.1, 1.0, 10.0, 50.0] {
                    ui.selectable_value(&mut self.settings.jog_step, s, format!("{s} mm"));
                }
            });
            ui.add(egui::DragValue::new(&mut self.settings.jog_feed).range(100.0..=12000.0).suffix(" mm/min").speed(50.0));
        });
        let step = self.settings.jog_step;
        let mut jog = None;
        egui::Grid::new("jog").spacing([4.0, 4.0]).show(ui, |ui| {
            ui.label("");
            if ui.add_enabled(can_jog, egui::Button::new("Y+").min_size(egui::vec2(40.0, 26.0))).clicked() {
                jog = Some((0.0, step));
            }
            ui.label("");
            ui.end_row();
            if ui.add_enabled(can_jog, egui::Button::new("X−").min_size(egui::vec2(40.0, 26.0))).clicked() {
                jog = Some((-step, 0.0));
            }
            ui.label("");
            if ui.add_enabled(can_jog, egui::Button::new("X+").min_size(egui::vec2(40.0, 26.0))).clicked() {
                jog = Some((step, 0.0));
            }
            ui.end_row();
            ui.label("");
            if ui.add_enabled(can_jog, egui::Button::new("Y−").min_size(egui::vec2(40.0, 26.0))).clicked() {
                jog = Some((0.0, -step));
            }
            ui.end_row();
        });
        if let Some((dx, dy)) = jog {
            let line = gcode::jog_line(dx, dy, self.settings.jog_feed);
            self.manual(&line);
        }
        if let Some(a) = self.alarm {
            ui.label(RichText::new(format!("Alarm {a}: {}", grbl::alarm_text(a))).color(Color32::from_rgb(200, 30, 30)));
        }
    }

    fn settings_panel(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Settings").default_open(false).show(ui, |ui| {
            let mut changed = false;
            ui.horizontal(|ui| {
                ui.label("Full power is S");
                changed |= ui.add(egui::DragValue::new(&mut self.settings.s_max).range(1.0..=100_000.0)).on_hover_text("GRBL's $30; 1000 on the D1 Pro").changed();
            });
            ui.horizontal(|ui| {
                ui.label("Work area");
                changed |= ui.add(egui::DragValue::new(&mut self.settings.area[0]).range(10.0..=2000.0).suffix(" mm")).changed();
                ui.label("x");
                changed |= ui.add(egui::DragValue::new(&mut self.settings.area[1]).range(10.0..=2000.0).suffix(" mm")).changed();
            });
            ui.add_enabled_ui(self.conn.is_none(), |ui| {
                ui.checkbox(&mut self.settings.fill_buffer, "Fill the controller's buffer (smoother; set before connecting)")
                    .on_hover_text("Character counting, as GRBL senders do. Off: one line at a time, waiting for each answer, which is always safe. Try it on the D1 Pro before relying on it.");
            });
            if changed {
                self.reload();
            }
        });
    }

    fn console(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let ready = self.conn.is_some() && self.run.is_none();
            let edit = ui.add_enabled(ready, egui::TextEdit::singleline(&mut self.console).hint_text("Send a line, e.g. $I or $$").desired_width(ui.available_width() - 70.0));
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.add_enabled(ready, egui::Button::new("Send")).clicked() || enter) && ready {
                let line = std::mem::take(&mut self.console);
                self.manual(&line);
                edit.request_focus();
            }
        });
        egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
            for l in &self.log {
                let colour = if l.starts_with('!') {
                    Color32::from_rgb(200, 30, 30)
                } else if l.starts_with('>') {
                    Color32::from_rgb(40, 90, 200)
                } else {
                    ui.visuals().text_color()
                };
                ui.label(RichText::new(l).monospace().color(colour));
            }
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.events();
        let ctx = ui.ctx().clone();
        if self.conn.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if self.conn.is_some() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.stop();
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

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::left("controls").resizable(true).default_size(330.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(6.0);
                self.job_panel(ui);
                ui.separator();
                self.run_panel(ui);
                ui.separator();
                self.machine_panel(ui);
                ui.separator();
                self.settings_panel(ui);
            });
        });
        egui::Panel::bottom("console").resizable(true).default_size(180.0).show(ui, |ui| {
            ui.add_space(4.0);
            self.console(ui);
        });
        egui::CentralPanel::default().show(ui, |ui| {
            let head = self.status.as_ref().and_then(|s| s.mpos).map(|m| [m[0], m[1]]);
            let done = self.run.as_ref().filter(|r| r.kind == JobKind::Program).map(|r| r.acked);
            let view = preview::View { program: self.file.as_ref().map(|f| &f.program), done_lines: done, area: self.settings.area, head };
            preview::show(ui, &view);
        });
    }

    fn on_exit(&mut self) {
        // Never leave a job streaming half-way with nobody watching.
        if self.run.is_some() {
            self.send(Command::Stop);
        }
        self.send(Command::Close);
    }
}

fn what(k: JobKind) -> &'static str {
    match k {
        JobKind::Program => "Program",
        JobKind::Frame => "Frame",
        JobKind::Manual => "Command",
    }
}

fn clock(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}
