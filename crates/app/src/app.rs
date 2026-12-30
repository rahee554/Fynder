//! Lives on the UI thread: owns the windows and turns platform events into actions.
use crossbeam_channel::Receiver;
use launcher_core::commands::CommandId;
use launcher_core::settings::{EnterOnFile, Settings, Theme as ThemeChoice};
use search_core::StableId;
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, Global, PhysicalPosition, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;
use windows_platform::events::{CapturedKey, PlatformEvent, RawHwnd, TrayCommand, TypeHost, TypeTarget};
use windows_platform::explorer::dialogs;
use windows_platform::input::{instance, window, HotkeySpec, InputConfig, TrayStatus};
use windows_platform::sys;

use crate::core::{Core, Notice, Summary};
use crate::deep::{Deep, View};
use crate::item::{Item, Kind};
use crate::overlay::{Mode, Overlay, Panel};
use crate::places;
use crate::preview;
use crate::search::{Reply, Searcher, Surface};
use crate::settings_ui::SettingsUi;
use crate::update::{self, Found};
use crate::update_ui;
use crate::widget::{self, Widget};
use crate::{ContrastColors, ExplorerBar, LauncherWindow, Theme};

/// Accents offered on the Appearance page, in the order of the settings window.
pub const ACCENTS: [(u8, u8, u8); 6] = [
    (0x34, 0x78, 0xD4),
    (0x0F, 0x7B, 0x8A),
    (0x2E, 0x85, 0x40),
    (0xB3, 0x54, 0x1E),
    (0xB8, 0x33, 0x6A),
    (0x6B, 0x5B, 0xD2),
];

const HOTKEY_LAUNCHER: u32 = 1;
const HOTKEY_DEEP: u32 = 2;
const HOTKEY_FOLDER: u32 = 3;
const HOTKEY_QUICK_SWITCH: u32 = 4;
/// Gap between the Explorer bar and the edges of its window, in logical pixels.
const BAR_MARGIN: i32 = 10;

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

/// Hidden for this long: free memory goes back to Windows, and later the big windows are closed.
const TRIM_AFTER: Duration = Duration::from_secs(45);
const RELEASE_AFTER: Duration = Duration::from_secs(60);

/// Runs on the UI thread, soon. Dropped when the app is shutting down.
pub fn on_ui(f: impl FnOnce(&Rc<App>) + Send + 'static) {
    // Fails only when the event loop has ended.
    let _ = slint::invoke_from_event_loop(move || {
        let app = APP.with(|a| a.borrow().clone());
        if let Some(app) = app {
            f(&app);
        }
    });
}

pub struct App {
    pub core: Arc<Core>,
    pub searcher: Searcher,
    pub launcher: Overlay<LauncherWindow>,
    pub bar: Overlay<ExplorerBar>,
    pub deep: RefCell<Option<Rc<Deep>>>,
    pub settings: RefCell<Option<Rc<SettingsUi>>>,
    widget: RefCell<Option<Widget>>,
    /// The message that a new version is ready.
    update_message: RefCell<Option<update_ui::Message>>,
    events: Receiver<PlatformEvent>,
    number: Cell<u64>,
    summary: RefCell<Summary>,
    trim: Timer,
    /// Closes the big windows for good once they were hidden for a while.
    release: Timer,
    /// Size, columns and preview of the last deep search window.
    deep_view: Cell<Option<View>>,
    drag: Timer,
    /// Where Fynder itself put the launcher.
    placed: Cell<(i32, i32)>,
    /// Watches an open or save dialog for as long as it is in front.
    dialog_timer: Timer,
    dialog: Cell<RawHwnd>,
    /// Dialogs that were already sent to the Explorer folder once.
    followed: RefCell<Vec<RawHwnd>>,
    /// Which hotkeys Windows refused, by id.
    refused: RefCell<Vec<u32>>,
}

/// Looks of all windows, from the settings and Windows.
pub struct Look {
    pub dark: bool,
    /// Liquid Glass. Never with a contrast theme.
    pub glass: bool,
    accent: slint::Color,
    scale: f32,
    contrast: Option<ContrastColors>,
}

fn rgb((r, g, b): (u8, u8, u8)) -> slint::Color {
    slint::Color::from_rgb_u8(r, g, b)
}

impl Look {
    pub fn current(s: &Settings) -> Look {
        let contrast = sys::contrast_theme().map(|c| ContrastColors {
            window: rgb(c.window),
            text: rgb(c.text),
            highlight: rgb(c.highlight),
            highlight_text: rgb(c.highlight_text),
            hotlight: rgb(c.hotlight),
        });
        let accent = match s.appearance.accent {
            Some(c) => (c.r, c.g, c.b),
            None => window::system_accent().unwrap_or(ACCENTS[0]),
        };
        Look {
            dark: match s.appearance.theme {
                ThemeChoice::Light => false,
                ThemeChoice::Dark => true,
                ThemeChoice::System | ThemeChoice::Glass => window::system_dark_mode(),
            },
            glass: s.appearance.theme == ThemeChoice::Glass && contrast.is_none(),
            accent: rgb(accent),
            scale: s.appearance.font_scale,
            contrast,
        }
    }

    pub fn apply<'a, W>(&self, w: &'a W)
    where
        W: ComponentHandle,
        Theme<'a>: Global<'a, W>,
    {
        let theme = w.global::<Theme>();
        theme.set_dark(self.dark);
        theme.set_glass(self.glass);
        theme.set_accent(self.accent);
        theme.set_font_scale(self.scale);
        theme.set_high_contrast(self.contrast.is_some());
        if let Some(c) = &self.contrast {
            theme.set_contrast(c.clone());
        }
    }
}

pub fn input_config(s: &Settings) -> InputConfig {
    let mut excluded = s.hotkeys.excluded_apps.clone();
    excluded.extend(s.explorer.excluded_apps.iter().cloned());
    InputConfig {
        double_ctrl: s.hotkeys.double_ctrl,
        folder_menu: s.hotkeys.folder_menu,
        type_to_search: s.explorer.type_to_search,
        desktop: s.explorer.desktop,
        dialogs: s.explorer.dialogs,
        excluded_apps: excluded,
        tray_visible: s.general.show_tray,
        ..Default::default()
    }
}

fn wire<W: Panel>(app: &Rc<App>, o: &Overlay<W>) {
    let weak = Rc::downgrade(app);
    o.window.window().on_winit_window_event(move |_, event| {
        match (event, weak.upgrade()) {
            (WindowEvent::Focused(false), Some(app)) => app.blurred(W::overlay(&app)),
            // Dragging ends without an event, so look once the window has settled.
            (WindowEvent::Moved(_), Some(app)) if W::SURFACE == Surface::Launcher => {
                let settled = Duration::from_millis(500);
                app.drag.start(TimerMode::SingleShot, settled, || on_ui(|app| app.launcher_moved()));
            }
            _ => {}
        }
        EventResult::Propagate
    });
    // Alt+F4 only hides the window, in our own way: the native window stays for the next time.
    let weak = Rc::downgrade(app);
    o.window.window().on_close_requested(move || {
        if let Some(app) = weak.upgrade() {
            app.dismiss(W::overlay(&app), true);
        }
        slint::CloseRequestResponse::KeepWindowShown
    });
}

macro_rules! callbacks {
    ($app:expr, $field:ident) => {{
        let weak = Rc::downgrade($app);
        let with = move |f: &dyn Fn(&Rc<App>)| {
            if let Some(app) = weak.upgrade() {
                f(&app)
            }
        };
        let w = &$app.$field.window;
        let call = with.clone();
        w.on_query_changed(move |t| call(&|a| a.edited(&a.$field, &t)));
        let call = with.clone();
        w.on_activate(move |i, m| call(&|a| a.activate(&a.$field, i.max(0) as usize, m.clone())));
        let call = with.clone();
        w.on_selection_changed(move |i| call(&|a| a.$field.state.borrow_mut().moved_to(i.max(0) as usize)));
        let call = with.clone();
        w.on_actions_requested(move |i| call(&|a| a.fill_actions(&a.$field, i.max(0) as usize)));
        let call = with.clone();
        w.on_action_chosen(move |i, id| call(&|a| a.choose(&a.$field, i.max(0) as usize, &id)));
        let call = with.clone();
        w.on_complete(move |i| call(&|a| a.complete(&a.$field, i.max(0) as usize)));
        let call = with.clone();
        w.on_places(move || call(&|a| a.toggle_places(&a.$field)));
        let call = with.clone();
        w.on_toggle_hidden(move || call(&|a| a.toggle_hidden(&a.$field)));
        let call = with.clone();
        w.on_open_settings(move || {
            call(&|a| {
                a.dismiss(&a.$field, false);
                a.open_settings(0);
            })
        });
        let call = with.clone();
        w.on_open_deep_search(move || call(&|a| a.to_deep(&a.$field)));
        let call = with.clone();
        w.on_favorite(move |i| call(&|a| a.favorite(&a.$field, i.max(0) as usize)));
        let call = with.clone();
        w.on_move_row(move |i, by| call(&|a| a.move_row(&a.$field, i.max(0) as usize, by)));
        let call = with.clone();
        w.on_dismissed(move || call(&|a| a.dismiss(&a.$field, true)));
        let call = with.clone();
        w.on_scope_removed(move || call(&|a| a.leave_scope(&a.$field)));
        let call = with.clone();
        w.on_shortcut(move |i, id| call(&|a| a.shortcut(&a.$field, i.max(0) as usize, &id)));
        let call = with.clone();
        w.on_tick(move |i, how| call(&|a| a.tick(&a.$field, i.max(0) as usize, &how)));
        let call = with.clone();
        w.on_many(move |i, id| call(&|a| a.many_key(&a.$field, i.max(0) as usize, &id)));
        let call = with.clone();
        w.on_activate_ticked(move |m| call(&|a| a.activate_ticked(&a.$field, m.clone())));
        let call = with.clone();
        w.on_here_wanted(move || {
            let shown = Cell::new(false);
            call(&|a| shown.set(a.show_here(&a.$field)));
            shown.get()
        });
        let call = with.clone();
        w.on_here_left(move || call(&|a| a.leave_here(&a.$field)));
        let call = with.clone();
        w.on_prompt_left(move || call(&|a| a.leave_prompt(&a.$field)));
        let call = with.clone();
        w.on_drag(move |i, right| call(&|a| a.drag_row(&a.$field, i.max(0) as usize, right)));
        with
    }};
}

impl App {
    /// Creates the windows. They appear when something calls for them.
    pub fn start(
        core: Arc<Core>,
        events: Receiver<PlatformEvent>,
    ) -> Result<Rc<App>, Box<dyn std::error::Error>> {
        let searcher = Searcher::new(core.clone(), |reply: Reply| {
            on_ui(move |app| match reply.surface {
                Surface::Launcher => app.answered(&app.launcher, reply),
                Surface::Bar => app.answered(&app.bar, reply),
            })
        })?;
        let app = Rc::new(App {
            core,
            searcher,
            launcher: Overlay::new(LauncherWindow::new()?),
            bar: Overlay::new(ExplorerBar::new()?),
            deep: RefCell::default(),
            settings: RefCell::default(),
            widget: RefCell::default(),
            update_message: RefCell::default(),
            events,
            number: Cell::new(0),
            summary: RefCell::default(),
            trim: Timer::default(),
            release: Timer::default(),
            deep_view: Cell::default(),
            drag: Timer::default(),
            placed: Cell::default(),
            dialog_timer: Timer::default(),
            dialog: Cell::new(0),
            followed: RefCell::default(),
            refused: RefCell::default(),
        });
        APP.with(|a| *a.borrow_mut() = Some(app.clone()));

        let with = callbacks!(&app, launcher);
        let l = &app.launcher.window;
        let call = with.clone();
        l.on_update_chosen(move || call(&|a| a.install_update(true)));
        l.on_preview_requested(move |i| with(&|a| a.preview_row(i.max(0) as usize)));
        let with = callbacks!(&app, bar);
        // Later: resizing the window inside a handler of Slint leaves new rows undrawn.
        app.bar.window.on_wanted_height_changed(|_| on_ui(|a| a.place_bar()));
        drop(with);

        app.restyle();
        app.refresh_summary();
        let weak = Rc::downgrade(&app);
        slint::spawn_local(async move {
            if let Err(e) = attach(weak).await {
                eprintln!("the search windows could not be prepared: {e}");
            }
        })?;
        Ok(app)
    }

    /// Ends the event loop.
    pub fn quit(&self) {
        // Fails only when it has already ended.
        let _ = slint::quit_event_loop();
    }

    /// Breaks the reference cycle and closes the windows.
    pub fn forget() {
        APP.with(|a| a.borrow_mut().take());
    }

    pub fn next_number(&self) -> u64 {
        self.number.set(self.number.get() + 1);
        self.number.get()
    }

    pub fn rows(&self, surface: Surface) -> usize {
        let s = self.core.settings();
        match surface {
            Surface::Launcher => s.general.max_rows as usize,
            Surface::Bar => s.explorer.max_rows as usize,
        }
    }

    pub fn summary(&self) -> Summary {
        self.summary.borrow().clone()
    }

    // ---- events -------------------------------------------------------------------------------

    pub fn drain(&self) {
        while let Ok(event) = self.events.try_recv() {
            self.handle(event);
        }
    }

    fn handle(&self, event: PlatformEvent) {
        let settings = self.core.settings();
        let busy = || settings.hotkeys.disable_in_fullscreen && window::is_fullscreen_foreground();
        match event {
            PlatformEvent::DoubleCtrl if !busy() => {
                if !self.launcher.is_visible() {
                    self.show_launcher("", None);
                } else if settings.hotkeys.double_ctrl_again_deep {
                    self.to_deep(&self.launcher);
                } else {
                    self.dismiss(&self.launcher, true);
                }
            }
            PlatformEvent::DoubleCtrl => {}
            PlatformEvent::FolderMenu if !busy() => self.folder_menu(),
            PlatformEvent::FolderMenu => {}
            PlatformEvent::Hotkey(HOTKEY_QUICK_SWITCH) => self.quick_switch(),
            PlatformEvent::Hotkey(_) if busy() => {}
            PlatformEvent::Hotkey(HOTKEY_LAUNCHER) => {
                if self.launcher.is_visible() {
                    self.dismiss(&self.launcher, true);
                } else {
                    self.show_launcher("", None);
                }
            }
            PlatformEvent::Hotkey(HOTKEY_DEEP) => self.open_deep("", None),
            PlatformEvent::Hotkey(HOTKEY_FOLDER) => {
                let core = self.core.clone();
                self.core.run("folder", move || {
                    let folder = core.explorer.last_active_folder().ok().flatten();
                    on_ui(move |app| app.show_launcher("", folder));
                });
            }
            PlatformEvent::Hotkey(_) => {}
            PlatformEvent::TypeStart { text, target } => self.open_bar(&text, target, None),
            PlatformEvent::TypeMore { text } => {
                let whole = format!("{}{text}", self.bar.window.text());
                self.bar.window.set_text(&whole, false);
                self.edited(&self.bar, &whole);
            }
            PlatformEvent::TypeKey(key) => self.type_key(key),
            PlatformEvent::Tray(command) => self.tray(command),
            PlatformEvent::SecondInstance(args) => self.arguments(&args),
            PlatformEvent::SystemChanged => {
                self.restyle();
                self.place_widget();
            }
            PlatformEvent::FileDialogOpened { top } => self.dialog_opened(top),
        }
    }

    pub fn notice(&self, notice: Notice) {
        match notice {
            Notice::Status | Notice::Volumes => {
                if matches!(notice, Notice::Volumes) {
                    self.drives_changed();
                }
                self.refresh_summary();
                if let Some(w) = self.settings_ui() {
                    w.volumes_changed();
                }
            }
            Notice::Update => self.update_changed(),
            Notice::Changed => {
                if let Some(w) = self.deep_ui() {
                    w.index_changed();
                }
            }
            Notice::Icon(key) => {
                self.launcher.icon_ready(self, &key);
                self.bar.icon_ready(self, &key);
                if let Some(w) = self.deep_ui() {
                    w.icon_ready(&key);
                }
            }
        }
    }

    /// Command line of this or a second start.
    pub fn arguments(&self, args: &[String]) {
        match args.first().map(String::as_str) {
            Some("--background" | "--updated") => {}
            // For scripts/test-update.ps1 only: does what a click on "Update now" does.
            Some("--install-update") if cfg!(feature = "live-input") => self.install_update(true),
            Some("--settings") => self.open_settings(0),
            Some("--deep") => self.open_deep(&args[1..].join(" "), None),
            // Another copy wants to take over.
            Some("--quit")
                if args.get(1).is_some_and(|a| a == instance::IF_IDLE)
                    && self.core.updates.busy(&self.core) =>
            {
                self.core.tell(update::BUSY_TITLE, update::BUSY_TEXT);
            }
            Some("--quit") => self.quit(),
            _ => self.show_launcher("", None),
        }
    }

    fn tray(&self, command: TrayCommand) {
        match command {
            TrayCommand::Open => self.show_launcher("", None),
            TrayCommand::DeepSearch => self.open_deep("", None),
            TrayCommand::PauseIndexing => self.pause(true),
            TrayCommand::ResumeIndexing => self.pause(false),
            TrayCommand::ToggleWidget => {
                self.change_settings(|s| s.widget.enabled = !s.widget.enabled);
            }
            TrayCommand::Settings => self.open_settings(0),
            TrayCommand::Update => self.install_update(true),
            TrayCommand::Exit => self.quit(),
        }
    }

    // ---- updates ------------------------------------------------------------------------------

    fn any_window_open(&self) -> bool {
        self.launcher.is_visible()
            || self.bar.is_visible()
            || self.deep_ui().is_some_and(|w| w.is_open())
            || self.settings_ui().is_some_and(|w| w.is_open())
    }

    /// Something about a new version changed, or the computer became quiet.
    fn update_changed(&self) {
        let updates = &self.core.updates;
        if let Some(asked) = updates.restart_wanted() {
            if asked && updates.busy(&self.core) {
                // It waits now like a restart that nobody asked for.
                updates.restart_later();
                self.core.tell(update::BUSY_TITLE, update::BUSY_TEXT);
            } else if asked || (!self.any_window_open() && updates.quiet(&self.core)) {
                updates.restart_now();
                self.quit();
            }
            return;
        }
        let by_itself = updates.wants_to_install(self.core.settings().updates.automatic);
        if by_itself && !self.any_window_open() && updates.quiet(&self.core) {
            return self.install_update(false);
        }
        let view = updates.view();
        let offer = view.offer();
        self.launcher.window.set_update(offer.as_str().into());
        if let Some(input) = self.core.input.get() {
            let ready = matches!(view.found, Found::Ready { .. });
            input.set_tray_update(ready.then(|| format!("&{offer}")));
            if let Some(version) = updates.to_tell().filter(|_| !window::is_fullscreen_foreground()) {
                updates.told(version);
                // The settings show it already, and without the switch only they do.
                let shown = self.settings_ui().is_some_and(|w| w.is_open());
                if self.core.settings().updates.automatic && !shown {
                    let look = Look::current(&self.core.settings());
                    let page = update::page_url(version);
                    let made =
                        update_ui::Message::show(&version.to_string(), page, view.kind, by_itself, &look);
                    match made {
                        Ok(message) => *self.update_message.borrow_mut() = Some(message),
                        Err(_) => {
                            let text = "Click here to update now.";
                            input.notify_update(&format!("Fynder {version} is ready"), text);
                        }
                    }
                }
            }
        }
        if !matches!(view.found, Found::Ready { .. }) {
            self.close_update_message();
        }
        if let Some(w) = self.settings_ui() {
            w.update_changed();
        }
    }

    /// "Later": the day counts from now.
    pub fn put_off_update(&self) {
        if let Found::Ready { version, .. } = self.core.updates.view().found {
            self.core.updates.told(version);
        }
        self.close_update_message();
    }

    pub fn close_update_message(&self) {
        // Taken out first: closing the window may lead back here.
        let message = self.update_message.borrow_mut().take();
        drop(message);
    }

    pub fn install_update(&self, asked: bool) {
        self.core.updates.install(&self.core, asked);
    }

    /// The button on the About page.
    pub fn update_action(&self) {
        match self.core.updates.view().found {
            Found::Ready { .. } => self.install_update(true),
            _ => self.core.updates.look(&self.core, true),
        }
    }

    fn pause(&self, on: bool) {
        let core = self.core.clone();
        self.core.run("pause", move || core.pause_all(on));
    }

    /// Commands that concern this program, see `exec::is_own`.
    pub fn own_command(&self, id: CommandId) {
        match id {
            CommandId::Options => self.open_settings(0),
            CommandId::RebuildIndex => {
                let core = self.core.clone();
                self.core.run("rebuild", move || core.rebuild_all());
            }
            CommandId::PauseResumeIndexing => self.pause(!self.summary.borrow().paused),
            CommandId::Exit => self.quit(),
            _ => {}
        }
    }

    fn refresh_summary(&self) {
        let next = self.core.summary();
        if *self.summary.borrow() == next {
            return;
        }
        if let Some(input) = self.core.input.get() {
            let status = match (next.busy, next.paused) {
                (true, _) => TrayStatus::Busy,
                (_, true) => TrayStatus::Paused,
                _ => TrayStatus::Idle,
            };
            input.set_tray_status(&format!("Fynder: {}", next.text), status);
        }
        let busy = next.busy;
        if self.summary.replace(next).busy && !busy {
            // Reading drives takes memory that is not needed any more.
            self.after_hide();
        }
        self.launcher.refresh_status(self);
        self.bar.refresh_status(self);
        if let Some(w) = self.deep_ui() {
            w.status_changed();
        }
        if let Some(w) = self.settings_ui() {
            w.status_changed();
        }
    }

    // ---- settings -----------------------------------------------------------------------------

    /// Changes and saves settings and applies them everywhere.
    pub fn change_settings(&self, change: impl FnOnce(&mut Settings)) {
        let (old, s) = self.core.change_settings(change);
        if *old == *s {
            return;
        }
        if let Some(input) = self.core.input.get() {
            if input_config(&old) != input_config(&s) {
                input.set_config(input_config(&s));
                input.set_tray_visible(s.general.show_tray);
            }
        }
        if old.hotkeys != s.hotkeys {
            self.register_hotkeys();
        }
        if old.general.start_with_windows != s.general.start_with_windows {
            if let Err(e) = window::set_autostart(s.general.start_with_windows) {
                self.core.tell("Start with Windows could not be changed", &e.message());
            }
        }
        self.restyle();
        self.place_widget();
    }

    /// Quick Switch is only taken from other programs while a file dialog is in front.
    pub fn register_hotkeys(&self) {
        let Some(input) = self.core.input.get() else { return };
        let s = self.core.settings();
        let in_dialog = self.dialog.get() != 0;
        let wanted = [
            (HOTKEY_LAUNCHER, &s.hotkeys.launcher, true),
            (HOTKEY_DEEP, &s.hotkeys.deep_search, true),
            (HOTKEY_FOLDER, &s.hotkeys.search_folder, true),
            (HOTKEY_QUICK_SWITCH, &s.hotkeys.quick_switch, in_dialog),
        ];
        let specs: Vec<HotkeySpec> = wanted
            .iter()
            .filter(|(_, keys, on)| *on && !keys.is_empty())
            .filter_map(|(id, keys, _)| Some(HotkeySpec { id: *id, hotkey: keys.parse().ok()? }))
            .collect();
        let results = input.set_hotkeys(&specs);
        let refused = specs.iter().zip(results).filter(|(_, r)| r.is_err()).map(|(s, _)| s.id).collect();
        *self.refused.borrow_mut() = refused;
    }

    /// Says once that another program holds the hotkey of the launcher or of deep search, and again only
    /// if it is about other keys.
    fn tell_refused(&self) {
        let s = self.core.settings();
        let named = [
            (0, &s.hotkeys.launcher, "the launcher"),
            (1, &s.hotkeys.deep_search, "deep search"),
            (2, &s.hotkeys.search_folder, "the search in a folder"),
        ];
        let lost: Vec<(&str, &str)> = named
            .iter()
            .filter(|(row, ..)| self.hotkey_refused(*row))
            .map(|(_, keys, what)| (keys.as_str(), *what))
            .collect();
        let path = self.core.data.join("hotkeys-taken.txt");
        let now: String = lost.iter().map(|(keys, _)| format!("{keys}\n")).collect();
        let before = std::fs::read_to_string(&path).unwrap_or_default();
        if now == before {
            return;
        }
        if let Err(e) = launcher_core::write_atomic(&path, now.as_bytes()) {
            // Better silent than the same message at every start.
            eprintln!("{}: {e}", path.display());
            return;
        }
        if let Some((keys, what)) = lost.first() {
            let title = format!("Another program uses {keys}");
            self.core
                .tell(&title, &format!("It does not open {what} now. Choose another in Settings > Hotkeys."));
        }
    }

    /// Whether another program holds the hotkey in this row of the settings page (0: launcher,
    /// 1: deep search, 2: this folder, 3: Quick Switch).
    pub fn hotkey_refused(&self, row: usize) -> bool {
        self.refused.borrow().contains(&(row as u32 + 1))
    }

    /// Theme, accent and text size for every window.
    pub fn restyle(&self) {
        let s = self.core.settings();
        let look = Look::current(&s);
        look.apply(&self.launcher.window);
        look.apply(&self.bar.window);
        self.launcher.window.set_always_boxes(s.appearance.always_checkboxes);
        self.bar.window.set_always_boxes(s.appearance.always_checkboxes);
        self.launcher.window.set_max_rows(s.general.max_rows as i32);
        self.bar.window.set_max_rows(s.explorer.max_rows as i32);
        self.bar.window.set_enter_selects(s.explorer.enter_on_file == EnterOnFile::Select);
        for hwnd in [self.launcher.hwnd(), self.bar.hwnd()] {
            if hwnd != 0 {
                window::style_overlay(hwnd);
            }
        }
        // Match colours are part of the rows.
        self.launcher.redraw(self);
        self.bar.redraw(self);
        if let Some(w) = self.deep_ui() {
            w.restyle(&look);
        }
        if let Some(w) = self.settings_ui() {
            w.restyle(&look);
        }
        if let Some(w) = self.widget.borrow().as_ref() {
            w.restyle(&look);
        }
        if let Some(w) = self.update_message.borrow().as_ref() {
            w.restyle(&look);
        }
    }

    pub fn enter_selects(&self, item: &Item) -> bool {
        matches!(item.kind, Kind::Path { is_dir: false, .. })
            && self.core.settings().explorer.enter_on_file == EnterOnFile::Select
    }

    // ---- launcher -----------------------------------------------------------------------------

    pub fn show_launcher(&self, text: &str, scope: Option<String>) {
        let o = &self.launcher;
        if o.hwnd() == 0 {
            return;
        }
        self.core.updates.used();
        self.dismiss(&self.bar, false);
        let front = window::foreground();
        let behind = match window::explorer_in_front() {
            Some((top, _)) => Some(TypeTarget { host: TypeHost::Explorer, top, list: 0 }),
            None if dialogs::can_navigate(front) => {
                Some(TypeTarget { host: TypeHost::FileDialog, top: front, list: 0 })
            }
            None => None,
        };
        if !o.is_visible() {
            window::remember_foreground();
            self.place_launcher();
            self.glass_launcher(self.placed.get());
        }
        {
            let mut s = o.state.borrow_mut();
            s.visible = true;
            s.mode = Mode::Search;
            s.scope = scope;
            (s.folder, s.folder_known) = (None, false);
            (s.places, s.behind, s.go_there, s.select) = (None, behind, false, None);
            // Only used to learn which folder Explorer shows; other windows give none.
            s.host = Some(TypeTarget { host: TypeHost::Explorer, top: front, list: 0 });
        }
        self.scope_changed(Surface::Launcher);
        // In this order: `ready` selects the text, and the next key must not replace it.
        o.window.ready();
        o.window.set_text(text, false);
        window::set_cloaked(o.hwnd(), false);
        window::activate(o.hwnd());
        self.trim.stop();
        self.ask(o);
    }

    /// The launcher at its largest, in physical pixels, so that it never grows off the screen.
    fn launcher_size(&self, monitor: &window::Monitor) -> (i32, i32) {
        let s = self.core.settings();
        let theme = self.launcher.window.global::<Theme>();
        let logical = |v: f32| monitor.scale(v.round() as i32);
        let width = logical(640.0 * theme.get_font_scale());
        let full = logical(
            theme.get_query_height()
                + theme.get_footer_height()
                + theme.get_row() * s.general.max_rows as f32
                + 16.0,
        );
        (width, full)
    }

    fn place_launcher(&self) {
        let Some(monitor) = window::monitor_rect_for_cursor() else { return };
        let size = self.launcher_size(&monitor);
        let (x, y) = match self.core.settings().general.launcher_position {
            Some(p) => widget::corner(monitor.work, size, p),
            None => window::place_center_top(monitor.work, size.0, size.1),
        };
        self.placed.set((x, y));
        self.launcher.window.window().set_position(PhysicalPosition::new(x, y));
    }

    /// The user dragged the launcher and let go: it opens there from now on. Close to the usual place
    /// it goes back to it.
    fn launcher_moved(&self) {
        let o = &self.launcher;
        let Some(monitor) = window::monitor_rect_for_window(o.hwnd()).filter(|_| o.is_visible()) else {
            return;
        };
        let size = self.launcher_size(&monitor);
        let at = o.window.window().position();
        if (at.x, at.y) == self.placed.get() {
            return;
        }
        let usual = window::place_center_top(monitor.work, size.0, size.1);
        if o.window.global::<Theme>().get_glass() {
            window::set_captured(o.hwnd(), false);
            self.glass_launcher((at.x, at.y));
            window::set_captured(o.hwnd(), true);
        }
        let near = monitor.scale(24);
        let place = ((at.x - usual.0).abs() > near || (at.y - usual.1).abs() > near)
            .then(|| widget::fraction(monitor.work, size, (at.x, at.y)));
        self.core.change_settings(|s| s.general.launcher_position = place);
    }

    /// What is behind the launcher becomes its background, in the Liquid Glass theme.
    fn glass_launcher(&self, (x, y): (i32, i32)) {
        let w = &self.launcher.window;
        let Some(monitor) = window::monitor_rect_for_cursor().filter(|_| w.global::<Theme>().get_glass())
        else {
            return w.set_glass(Default::default());
        };
        let (width, full) = self.launcher_size(&monitor);
        let headings = monitor.scale((w.global::<Theme>().get_section() * 5.0) as i32);
        w.set_glass(self.glass(window::Rect {
            left: x,
            top: y,
            right: x + width,
            bottom: y + full + headings,
        }));
    }

    fn glass(&self, area: window::Rect) -> slint::Image {
        let dark = Look::current(&self.core.settings()).dark;
        let Some(p) = windows_platform::input::glass::behind(area, dark) else { return Default::default() };
        slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(&p.rgba, p.width, p.height))
    }

    /// The search goes on in the big window.
    fn to_deep<W: Panel>(&self, o: &Overlay<W>) {
        let (text, scope, ticked) = {
            let s = o.state.borrow();
            let ticked: Vec<_> =
                s.ticked_items().iter().filter_map(|i| Some((i.id()?, i.path()?.clone()))).collect();
            let text = match (&s.mode, &s.places) {
                (Mode::Search, None) => o.window.text(),
                (Mode::Search, Some(before)) => before.into(),
                (Mode::Rename { .. } | Mode::Tags { .. }, _) => Default::default(),
            };
            (text, s.scope.clone(), ticked)
        };
        self.dismiss(o, false);
        self.open_deep_with(&text, scope, ticked, None);
    }

    pub fn scope_changed(&self, surface: Surface) {
        match surface {
            Surface::Launcher => {
                let s = self.launcher.state.borrow();
                let scope = s.scope.as_deref().filter(|_| s.places.is_none());
                let w = &self.launcher.window;
                let title = scope.map(|path| places::title_of(&self.core, path));
                let title = title.or(s.places.as_ref().map(|_| places::TITLE.into()));
                w.set_scope(title.unwrap_or_default().into());
                w.set_scope_is_drive(scope.is_some_and(places::is_drive_path));
                w.set_places_open(s.places.is_some());
                w.set_goes_there(s.go_there && s.behind.is_some());
            }
            Surface::Bar => self.bar_folder_changed(),
        }
    }

    /// The rows changed: an open preview shows the first of them.
    pub fn renew_preview(&self) {
        let w = &self.launcher.window;
        if !w.get_preview_open() {
            return;
        }
        if self.launcher.state.borrow().items.is_empty() {
            w.set_preview_open(false);
        } else {
            self.preview_row(w.get_selected().max(0) as usize);
        }
    }

    fn preview_row(&self, index: usize) {
        let item = self.launcher.state.borrow().items.get(index).cloned();
        let Some(item) = item else { return };
        self.launcher.window.set_preview(preview::placeholder(&item.name, &item.detail));
        let Some(path) = item.path().cloned() else { return };
        let number = self.launcher.state.borrow().shown;
        preview::load(&self.core, path, move |app, preview| {
            let o = &app.launcher;
            // Only if the same row is still selected.
            if o.state.borrow().shown == number && o.window.selection() == index {
                o.window.set_preview(preview);
            }
        });
    }

    // ---- Explorer bar -------------------------------------------------------------------------

    /// `folder`: the one that `target` shows. Its action menu is open then, and there is no text.
    pub fn open_bar(&self, text: &str, target: TypeTarget, folder: Option<String>) {
        let o = &self.bar;
        self.dismiss(&self.launcher, false);
        window::remember_foreground();
        {
            let mut s = o.state.borrow_mut();
            s.visible = true;
            s.mode = Mode::Search;
            s.host = Some(target);
            s.folder_known = folder.is_some();
            s.folder = folder.clone();
            s.scope = None;
            (s.places, s.select, s.here) = (None, None, 0);
            s.items.clear();
        }
        o.redraw(self);
        o.window.set_folder(Default::default());
        o.window.set_scoped(false);
        o.window.ready();
        o.window.set_text(text, false);
        let Some(monitor) = window::monitor_rect_for_window(target.top) else { return };
        let (w, h) = self.bar_size(monitor.dpi);
        if let Some((x, y)) = window::place_bottom_right_of(target.top, w, h, monitor.scale(BAR_MARGIN)) {
            o.state.borrow_mut().anchor = (x + w, y + h);
        }
        let (right, bottom) = o.state.borrow().anchor;
        o.window.set_glass(if o.window.global::<Theme>().get_glass() {
            let full = (o.window.get_full_height() * monitor.dpi as f32 / 96.0).round() as i32;
            self.glass(window::Rect { left: right - w, top: bottom - full, right, bottom })
        } else {
            Default::default()
        });
        if folder.is_some() {
            // Nothing to search for yet.
            {
                let mut s = o.state.borrow_mut();
                s.shown = s.asked;
            }
            self.bar_folder_changed();
            self.show_here_menu(o);
        }
        self.place_bar();
        window::set_cloaked(o.hwnd(), false);
        if !window::activate(o.hwnd()) {
            // Without the keyboard it would never close by itself.
            self.blurred(o);
        }
        self.trim.stop();
        if folder.is_none() {
            self.ask(o);
        }
        // Keys that were typed meanwhile are in the queue. They come before the keys that the
        // window gets on its own from now on.
        if let Some(input) = self.core.input.get() {
            input.end_capture();
        }
    }

    fn type_key(&self, key: CapturedKey) {
        let o = &self.bar;
        match key {
            CapturedKey::Backspace => {
                let mut text = String::from(o.window.text());
                text.pop();
                if text.is_empty() {
                    return self.dismiss(o, true);
                }
                o.window.set_text(&text, false);
                self.edited(o, &text);
            }
            CapturedKey::Escape => self.dismiss(o, true),
            CapturedKey::Enter => self.activate(o, 0, Default::default()),
        }
    }

    fn bar_size(&self, dpi: u32) -> (i32, i32) {
        let w = &self.bar.window;
        let scale = dpi as f32 / 96.0;
        let width = 440.0 * w.global::<Theme>().get_font_scale();
        ((width * scale).round() as i32, (w.get_wanted_height() * scale).round() as i32)
    }

    /// Follows the wanted height; the bottom-right corner stays where it is.
    pub fn place_bar(&self) {
        if self.bar.is_visible() {
            self.resize_bar();
        }
    }

    /// Also while the bar is hidden.
    pub fn resize_bar(&self) {
        let (right, bottom) = self.bar.state.borrow().anchor;
        if (right, bottom) == (0, 0) {
            return;
        }
        let top = self.bar.state.borrow().host.map_or(0, |h| h.top);
        let dpi = window::monitor_rect_for_window(top).map_or(96, |m| m.dpi);
        let (w, h) = self.bar_size(dpi);
        sys::place_window(self.bar.hwnd(), right - w, bottom - h, w, h);
    }

    /// The bar says which folder it searches first. Empty: all drives.
    pub fn bar_folder_changed(&self) {
        let s = self.bar.state.borrow();
        let desktop = s.host.is_some_and(|h| h.host == TypeHost::Desktop);
        let folder = match s.places {
            Some(_) => Some(places::TITLE),
            None => s.scope.as_deref().or(s.folder.as_deref().filter(|_| !desktop)),
        };
        let title = match (&s.places, folder) {
            (None, Some(path)) => places::title_of(&self.core, path),
            (_, folder) => folder.unwrap_or_default().to_string(),
        };
        self.bar.window.set_folder(title.into());
        self.bar.window.set_scoped(s.scope.is_some() && s.places.is_none());
        self.bar.window.set_scope_is_drive(s.scope.as_deref().is_some_and(places::is_drive_path));
        self.bar.window.set_places_open(s.places.is_some());
    }

    // ---- hiding -------------------------------------------------------------------------------

    fn blurred<W: Panel>(&self, o: &Overlay<W>) {
        let keep = {
            let s = o.state.borrow();
            !s.visible || s.hold
        };
        if keep || (W::SURFACE == Surface::Launcher && !self.core.settings().general.close_on_blur) {
            return;
        }
        // While the window is being shown Windows may report a loss that is over at once.
        Timer::single_shot(Duration::from_millis(60), || {
            on_ui(|app| {
                let o = W::overlay(app);
                let hold = o.state.borrow().hold;
                if o.is_visible() && !hold && window::foreground() != o.hwnd() {
                    app.dismiss(o, false);
                }
            })
        });
    }

    /// Gives memory back once nothing has been on screen for a while.
    pub fn after_hide(&self) {
        self.trim.start(TimerMode::SingleShot, TRIM_AFTER, || on_ui(|app| app.trim()));
        self.release.start(TimerMode::SingleShot, RELEASE_AFTER, || on_ui(|app| app.release()));
    }

    fn trim(&self) {
        let open = self.launcher.is_visible()
            || self.bar.is_visible()
            || self.deep_ui().is_some_and(|w| w.is_open())
            || self.settings_ui().is_some_and(|w| w.is_open());
        if !open {
            window::release_memory();
        }
    }

    /// The launcher and the bar stay, because they must appear at once. These two are made again.
    fn release(&self) {
        if let Some(w) = self.deep_ui().filter(|w| !w.is_open()) {
            self.deep_view.set(Some(w.view()));
            self.deep.borrow_mut().take();
        }
        if self.settings_ui().is_some_and(|w| !w.is_open()) {
            self.settings.borrow_mut().take();
        }
        self.trim();
    }

    // ---- other windows ------------------------------------------------------------------------

    pub fn deep_ui(&self) -> Option<Rc<Deep>> {
        self.deep.borrow().clone()
    }

    pub fn settings_ui(&self) -> Option<Rc<SettingsUi>> {
        self.settings.borrow().clone()
    }

    pub fn open_deep(&self, text: &str, scope: Option<String>) {
        self.open_deep_with(text, scope, Vec::new(), None);
    }

    /// Everything elsewhere that has the name of this folder, to be moved into it.
    pub fn open_gather(&self, name: &str, folder: PathBuf) {
        self.open_deep_with(&format!("\"{}\"", name.replace('"', "")), None, Vec::new(), Some(folder));
    }

    /// What this folder or drive is made of.
    pub fn open_chart(&self, folder: &Path) {
        let scope = folder.to_string_lossy().trim_end_matches('\\').to_string();
        self.open_deep_with("", Some(scope), Vec::new(), None);
        if let Some(w) = self.deep_ui() {
            w.open_chart();
        }
    }

    /// Files of this folder or drive that are there more than once, or elsewhere too.
    pub fn open_duplicates(&self, folder: &Path) {
        let scope = folder.to_string_lossy().trim_end_matches('\\').to_string();
        self.open_deep_with("", Some(scope), Vec::new(), None);
        if let Some(w) = self.deep_ui() {
            w.open_duplicates();
        }
    }

    /// `ticked`: items that are selected there. `gather`: the folder that files are brought to.
    fn open_deep_with(
        &self,
        text: &str,
        scope: Option<String>,
        ticked: Vec<(StableId, PathBuf)>,
        gather: Option<PathBuf>,
    ) {
        if self.deep.borrow().is_none() {
            let view = self.deep_view.get().or_else(|| View::read(&self.core.data));
            match Deep::new(self.core.clone(), view) {
                Ok(w) => *self.deep.borrow_mut() = Some(w),
                Err(e) => return self.core.tell("The search window could not be opened", &e.to_string()),
            }
        }
        if let Some(w) = self.deep_ui() {
            w.restyle(&Look::current(&self.core.settings()));
            w.open(text, scope, ticked, gather);
        }
    }

    pub fn open_settings(&self, page: i32) {
        if self.settings.borrow().is_none() {
            match SettingsUi::new(self.core.clone()) {
                Ok(w) => *self.settings.borrow_mut() = Some(w),
                Err(e) => return self.core.tell("The settings could not be opened", &e.to_string()),
            }
        }
        if let Some(w) = self.settings_ui() {
            w.restyle(&Look::current(&self.core.settings()));
            w.open(page);
        }
    }

    /// Shows, moves or removes the desktop search box to match the settings.
    fn place_widget(&self) {
        let wanted = self.core.settings().widget.enabled;
        if !wanted {
            self.widget.borrow_mut().take();
            return;
        }
        if self.widget.borrow().is_none() {
            match Widget::new(self.core.clone()) {
                Ok(w) => *self.widget.borrow_mut() = Some(w),
                Err(e) => self.core.tell("The desktop search box could not be shown", &e.to_string()),
            }
        }
        if let Some(w) = self.widget.borrow().as_ref() {
            w.restyle(&Look::current(&self.core.settings()));
        }
    }

    // ---- open and save dialogs ----------------------------------------------------------------

    fn dialog_opened(&self, top: RawHwnd) {
        self.dialog.set(top);
        self.register_hotkeys();
        // No event says that a dialog lost the foreground, so look while one is there.
        self.dialog_timer.start(TimerMode::Repeated, Duration::from_millis(300), || {
            on_ui(|app| {
                if window::foreground() != app.dialog.get() {
                    app.dialog_timer.stop();
                    app.dialog.set(0);
                    app.register_hotkeys();
                }
            })
        });
        let mut followed = self.followed.borrow_mut();
        followed.retain(|h| sys::window_exists(*h));
        if self.core.settings().explorer.auto_quick_switch && !followed.contains(&top) {
            followed.push(top);
            drop(followed);
            self.follow_explorer(top);
        }
    }

    fn quick_switch(&self) {
        let top = window::foreground();
        if dialogs::is_file_dialog(top) {
            self.follow_explorer(top);
        }
    }

    fn follow_explorer(&self, dialog: RawHwnd) {
        let core = self.core.clone();
        self.core.run("dialog", move || {
            let result = match core.explorer.last_active_folder() {
                Ok(Some(folder)) => core.explorer.navigate_dialog(dialog, &folder),
                Ok(None) => return,
                Err(e) => Err(e),
            };
            if let Err(e) = result {
                core.tell("The dialog could not be moved to the Explorer folder", &e.to_string());
            }
        });
    }
}

/// Waits for the native windows and prepares them.
async fn attach(app: Weak<App>) -> Result<(), slint::PlatformError> {
    let Some(app) = app.upgrade() else { return Ok(()) };
    app.launcher.window.window().winit_window().await?;
    app.launcher.attach()?;
    wire(&app, &app.launcher);
    app.bar.window.window().winit_window().await?;
    app.bar.attach()?;
    wire(&app, &app.bar);
    app.register_hotkeys();
    app.tell_refused();
    app.place_widget();
    app.drain();
    READY.store(true, Relaxed);
    let args: Vec<String> = std::env::args().skip(1).collect();
    app.arguments(&args);
    if args.first().is_some_and(|a| a == "--updated") {
        let title = format!("Fynder {} is installed", env!("CARGO_PKG_VERSION"));
        app.core.tell(&title, "It waits here, as before, and checks your index in the background.");
    }
    Ok(())
}

static READY: AtomicBool = AtomicBool::new(false);

/// Called by the input thread, sometimes inside the keyboard hook: only signals.
pub fn wake() {
    if READY.load(Relaxed) {
        on_ui(|app| app.drain());
    }
}
