//! The Mac menu bar. Every command the window has is here too, with its key: the menu is the
//! one place a Mac user looks for what an app can do.

use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{AboutMetadata, CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Settings,
    Quit,
    Open,
    Reload,
    Close,
    Connect,
    Frame,
    Start,
    Pause,
    Stop,
    Pointer,
    LaserOff,
    Home,
    Unlock,
    Sidebar,
    Log,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

impl Action {
    /// Edit menu commands, which go to the text field being typed in.
    pub fn is_edit(self) -> bool {
        matches!(self, Action::Undo | Action::Redo | Action::Cut | Action::Copy | Action::Paste | Action::SelectAll)
    }
}

const ACTIONS: [(&str, Action); 22] = [
    ("settings", Action::Settings),
    ("quit", Action::Quit),
    ("open", Action::Open),
    ("reload", Action::Reload),
    ("close", Action::Close),
    ("connect", Action::Connect),
    ("frame", Action::Frame),
    ("start", Action::Start),
    ("pause", Action::Pause),
    ("stop", Action::Stop),
    ("pointer", Action::Pointer),
    ("laser-off", Action::LaserOff),
    ("home", Action::Home),
    ("unlock", Action::Unlock),
    ("sidebar", Action::Sidebar),
    ("log", Action::Log),
    ("undo", Action::Undo),
    ("redo", Action::Redo),
    ("cut", Action::Cut),
    ("copy", Action::Copy),
    ("paste", Action::Paste),
    ("select-all", Action::SelectAll),
];

/// What the menus show: which commands can run now, and the names that change.
#[derive(Clone, PartialEq, Default)]
pub struct State {
    pub can_reload: bool,
    pub can_open: bool,
    pub connected: bool,
    pub can_connect: bool,
    pub can_frame: bool,
    pub can_start: bool,
    pub can_pause: bool,
    pub paused: bool,
    pub can_stop: bool,
    pub can_pointer: bool,
    pub pointer: bool,
    pub ready: bool,
    pub sidebar: bool,
    pub log: bool,
}

pub struct Menus {
    _bar: Menu,
    rx: Receiver<String>,
    last: Option<State>,
    open: MenuItem,
    reload: MenuItem,
    connect: MenuItem,
    frame: MenuItem,
    start: MenuItem,
    pause: MenuItem,
    stop: MenuItem,
    pointer: CheckMenuItem,
    laser_off: MenuItem,
    home: MenuItem,
    unlock: MenuItem,
    sidebar: MenuItem,
    log: MenuItem,
}

fn key(mods: Modifiers, code: Code) -> Option<Accelerator> {
    Some(Accelerator::new(mods, code))
}

const CMD: Modifiers = Modifiers::META;

impl Menus {
    /// Builds the menu bar and puts it on the app. Choosing an item wakes the window.
    pub fn install(ctx: &egui::Context) -> Option<Menus> {
        let item = |id: &str, text: &str, accel: Option<Accelerator>| MenuItem::with_id(id, text, true, accel);
        let shift_cmd = CMD | Modifiers::SHIFT;

        let settings = item("settings", "Settings…", key(CMD, Code::Comma));
        let quit = item("quit", "Quit Carvepath Laser", key(CMD, Code::KeyQ));
        let about =
            AboutMetadata { name: Some("Carvepath Laser".into()), version: Some(env!("CARGO_PKG_VERSION").into()), ..AboutMetadata::default() };
        let app = Submenu::with_items(
            "Carvepath Laser",
            true,
            &[
                &PredefinedMenuItem::about(Some("About Carvepath Laser"), Some(about)),
                &PredefinedMenuItem::separator(),
                &settings,
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::services(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::hide(None),
                &PredefinedMenuItem::hide_others(None),
                &PredefinedMenuItem::show_all(None),
                &PredefinedMenuItem::separator(),
                &quit,
            ],
        )
        .ok()?;

        let open = item("open", "Open…", key(CMD, Code::KeyO));
        let reload = item("reload", "Reload from Disk", key(CMD, Code::KeyR));
        let close = item("close", "Close Window", key(CMD, Code::KeyW));
        let file = Submenu::with_items("File", true, &[&open, &reload, &PredefinedMenuItem::separator(), &close]).ok()?;

        // Our own items, not the system's: those send copy: and paste: to a view that ignores
        // them, and their keys would never reach the text field.
        let edit = Submenu::with_items(
            "Edit",
            true,
            &[
                &item("undo", "Undo", key(CMD, Code::KeyZ)),
                &item("redo", "Redo", key(shift_cmd, Code::KeyZ)),
                &PredefinedMenuItem::separator(),
                &item("cut", "Cut", key(CMD, Code::KeyX)),
                &item("copy", "Copy", key(CMD, Code::KeyC)),
                &item("paste", "Paste", key(CMD, Code::KeyV)),
                &item("select-all", "Select All", key(CMD, Code::KeyA)),
            ],
        )
        .ok()?;

        let connect = item("connect", "Connect", key(CMD, Code::KeyK));
        let frame = item("frame", "Frame Job", key(CMD, Code::KeyJ));
        let start = item("start", "Start Job", key(CMD, Code::Enter));
        let pause = item("pause", "Pause", key(shift_cmd, Code::KeyP));
        let stop = item("stop", "Stop", key(CMD, Code::Period));
        let pointer = CheckMenuItem::with_id("pointer", "Pointer", true, false, key(shift_cmd, Code::KeyL));
        let laser_off = item("laser-off", "Laser Off", None);
        let home = item("home", "Home", key(shift_cmd, Code::KeyH));
        let unlock = item("unlock", "Unlock", None);
        let laser = Submenu::with_items(
            "Laser",
            true,
            &[
                &connect,
                &PredefinedMenuItem::separator(),
                &frame,
                &start,
                &pause,
                &stop,
                &PredefinedMenuItem::separator(),
                &pointer,
                &laser_off,
                &PredefinedMenuItem::separator(),
                &home,
                &unlock,
            ],
        )
        .ok()?;

        let sidebar = item("sidebar", "Hide Sidebar", key(CMD | Modifiers::CONTROL, Code::KeyS));
        let log = item("log", "Show Log", key(shift_cmd, Code::KeyC));
        let view =
            Submenu::with_items("View", true, &[&sidebar, &log, &PredefinedMenuItem::separator(), &PredefinedMenuItem::fullscreen(None)]).ok()?;

        let window = Submenu::with_items(
            "Window",
            true,
            &[
                &PredefinedMenuItem::minimize(None),
                &PredefinedMenuItem::maximize(Some("Zoom")),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::bring_all_to_front(None),
            ],
        )
        .ok()?;

        let bar = Menu::with_items(&[&app, &file, &edit, &laser, &view, &window]).ok()?;
        bar.init_for_nsapp();
        window.set_as_windows_menu_for_nsapp();

        let (tx, rx) = channel();
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let _ = tx.send(e.id.0);
            ctx.request_repaint();
        }));
        Some(Menus { _bar: bar, rx, last: None, open, reload, connect, frame, start, pause, stop, pointer, laser_off, home, unlock, sidebar, log })
    }

    /// The commands chosen since last time.
    pub fn actions(&self) -> Vec<Action> {
        self.rx.try_iter().filter_map(|id| ACTIONS.iter().find(|(k, _)| *k == id).map(|(_, a)| *a)).collect()
    }

    /// Greys out what can't run now and renames what changes.
    pub fn sync(&mut self, s: &State) {
        if self.last.as_ref() == Some(s) {
            return;
        }
        self.open.set_enabled(s.can_open);
        self.reload.set_enabled(s.can_reload);
        self.connect.set_text(if s.connected { "Disconnect" } else { "Connect" });
        self.connect.set_enabled(s.connected || s.can_connect);
        self.frame.set_enabled(s.can_frame);
        self.start.set_enabled(s.can_start);
        self.pause.set_text(if s.paused { "Resume" } else { "Pause" });
        self.pause.set_enabled(s.can_pause);
        self.stop.set_enabled(s.can_stop);
        self.pointer.set_enabled(s.can_pointer);
        self.pointer.set_checked(s.pointer);
        self.laser_off.set_enabled(s.ready);
        self.home.set_enabled(s.ready);
        self.unlock.set_enabled(s.ready);
        self.sidebar.set_text(if s.sidebar { "Hide Sidebar" } else { "Show Sidebar" });
        self.log.set_text(if s.log { "Hide Log" } else { "Show Log" });
        self.last = Some(s.clone());
    }
}
