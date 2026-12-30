//! Renders every window and state offscreen to PNG, checks the keyboard flows and contrast ratios, and
//! measures frame times. Opens no window.
//!
//! `cargo run --release -p fynder --example render_ui -- <output folder> [--time-only]`
slint::include_modules!();
#[path = "support/mod.rs"]
mod support;

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType, SoftwareRenderer};
use slint::platform::{Key, Platform, WindowAdapter, WindowEvent};
use slint::{Color, ComponentHandle, Global, LogicalSize, Model, PhysicalSize, Rgb8Pixel, SharedString};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;
use support::*;

thread_local! {
    static LAST: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
    static CLOCK: Cell<u64> = const { Cell::new(0) };
}

struct Offscreen;
impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let w = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        LAST.with(|l| *l.borrow_mut() = Some(w.clone()));
        Ok(w)
    }
    fn duration_since_start(&self) -> std::time::Duration {
        std::time::Duration::from_millis(CLOCK.get())
    }
}

/// A component with its offscreen window and frame buffer.
struct Stage<W: ComponentHandle> {
    ui: W,
    window: Rc<MinimalSoftwareWindow>,
    pixels: Vec<Rgb8Pixel>,
    size: PhysicalSize,
    scale: f32,
}

impl<W: ComponentHandle> Stage<W> {
    fn new(ui: Result<W, slint::PlatformError>, scale: f32) -> Self {
        SCALE.set(scale);
        let ui = ui.expect("create window");
        ui.show().expect("show offscreen window");
        let window = LAST.with(|l| l.borrow_mut().take()).expect("adapter was created");
        window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
        Self { ui, window, pixels: Vec::new(), size: PhysicalSize::new(0, 0), scale }
    }
    fn resize(&mut self, width: f32, height: f32) {
        self.window.set_size(LogicalSize::new(width, height));
        self.size = self.window.size();
        self.pixels = vec![Rgb8Pixel::default(); (self.size.width * self.size.height) as usize];
        self.window.request_redraw();
    }
    /// Every pixel, as after a resize.
    fn draw_all(&mut self) -> f64 {
        self.window.request_redraw();
        self.paint(RepaintBufferType::NewBuffer)
    }
    /// What changed, as during use.
    fn draw(&mut self) -> f64 {
        self.paint(RepaintBufferType::ReusedBuffer)
    }
    fn paint(&mut self, kind: RepaintBufferType) -> f64 {
        slint::platform::update_timers_and_animations();
        let stride = self.size.width as usize;
        let pixels = &mut self.pixels;
        let start = Instant::now();
        self.window.draw_if_needed(|r: &SoftwareRenderer| {
            r.set_repaint_buffer_type(kind);
            r.render(pixels, stride);
        });
        start.elapsed().as_secs_f64() * 1000.0
    }
    fn picture(&mut self) -> Vec<Rgb8Pixel> {
        self.draw_all();
        self.pixels.clone()
    }
    fn save(&mut self, dir: &Path, name: &str) {
        self.draw_all();
        let path = dir.join(format!("{name}.png"));
        std::fs::write(&path, png(self.size.width, self.size.height, &self.pixels)).expect("write PNG");
        println!("{} {}x{} @{}", path.display(), self.size.width, self.size.height, self.scale);
    }
    fn key(&self, text: impl Into<SharedString>) {
        let text = text.into();
        self.window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.window.dispatch_event(WindowEvent::KeyReleased { text });
        slint::platform::update_timers_and_animations();
    }
    /// The key hints appear at once: no time passes here.
    fn hold_ctrl(&self) {
        self.window.dispatch_event(WindowEvent::KeyPressed { text: Key::Control.into() });
    }
    fn hold_shift(&self) {
        self.ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Shift.into() });
    }
    fn release(&self, key: Key) {
        self.window.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    }
    fn chord(&self, modifier: Key, text: impl Into<SharedString>) {
        self.window.dispatch_event(WindowEvent::KeyPressed { text: modifier.into() });
        self.key(text);
        self.window.dispatch_event(WindowEvent::KeyReleased { text: modifier.into() });
    }
    fn hold(&self, modifier: Key, what: impl Fn(&Self)) {
        self.window.dispatch_event(WindowEvent::KeyPressed { text: modifier.into() });
        what(self);
        self.window.dispatch_event(WindowEvent::KeyReleased { text: modifier.into() });
    }
    fn drag(&self, from: (f32, f32), to: (f32, f32)) {
        self.drag_with(from, to, slint::platform::PointerEventButton::Left);
    }
    fn drag_with(&self, from: (f32, f32), to: (f32, f32), button: slint::platform::PointerEventButton) {
        let at = |(x, y): (f32, f32)| slint::LogicalPosition::new(x, y);
        self.window.dispatch_event(WindowEvent::PointerMoved { position: at(from) });
        self.window.dispatch_event(WindowEvent::PointerPressed { position: at(from), button });
        self.window.dispatch_event(WindowEvent::PointerMoved { position: at(to) });
        self.window.dispatch_event(WindowEvent::PointerReleased { position: at(to), button });
        self.window.dispatch_event(WindowEvent::PointerExited);
        CLOCK.set(CLOCK.get() + 1000);
    }
    fn click(&self, x: f32, y: f32) {
        self.press(x, y, slint::platform::PointerEventButton::Left);
    }
    fn right_click(&self, x: f32, y: f32) {
        self.press(x, y, slint::platform::PointerEventButton::Right);
    }
    fn press(&self, x: f32, y: f32, button: slint::platform::PointerEventButton) {
        let position = slint::LogicalPosition::new(x, y);
        self.window.dispatch_event(WindowEvent::PointerMoved { position });
        self.window.dispatch_event(WindowEvent::PointerPressed { position, button });
        self.window.dispatch_event(WindowEvent::PointerReleased { position, button });
        self.window.dispatch_event(WindowEvent::PointerExited);
        // Otherwise the next click counts as a double click.
        CLOCK.set(CLOCK.get() + 1000);
    }
}

/// Launcher height for its content, as laid out by the window itself.
fn fit(stage: &mut Stage<LauncherWindow>) {
    let scale = stage.ui.global::<Theme>().get_font_scale();
    stage.resize(640.0 * scale, stage.ui.get_wanted_height());
}
fn fit_bar(stage: &mut Stage<ExplorerBar>) {
    let scale = stage.ui.global::<Theme>().get_font_scale();
    stage.resize(440.0 * scale, stage.ui.get_wanted_height());
}

fn hit_color<'a, W: ComponentHandle>(ui: &'a W) -> Hit
where
    Theme<'a>: Global<'a, W>,
{
    let t = ui.global::<Theme>();
    (!t.get_high_contrast()).then(|| t.get_text_accent())
}

fn launcher(dark: bool, scale: f32, query: &str) -> Stage<LauncherWindow> {
    let s = Stage::new(LauncherWindow::new(), scale);
    theme(&s.ui, dark);
    s.ui.set_status(ready());
    s.ui.invoke_prepare();
    s.ui.invoke_set_query(query.into(), false);
    s
}
fn set_rows(s: &mut Stage<LauncherWindow>, rows: Vec<ResultRow>) {
    s.ui.set_rows(model(rows));
    s.ui.invoke_results_updated(0);
    fit(s);
}

fn places_states(dir: &Path) {
    for (dark, name) in [(false, "light"), (true, "dark")] {
        for scale in [1.0, 2.0] {
            let mut s = launcher(dark, scale, "");
            s.ui.set_scope("Places".into());
            s.ui.set_goes_there(true);
            let hit = hit_color(&s.ui);
            set_rows(&mut s, places("", hit));
            s.save(dir, &format!("places-{name}@{scale}"));

            let mut s = bar(dark, scale, "", |h| places("", h));
            s.ui.set_folder("Places".into());
            s.save(dir, &format!("places-bar-{name}@{scale}"));
        }
        let mut s = launcher(dark, 1.0, "d");
        s.ui.set_scope("Places".into());
        let hit = hit_color(&s.ui);
        set_rows(&mut s, places("d", hit));
        s.save(dir, &format!("places-letter-{name}"));

        let mut s = launcher(dark, 1.0, "");
        s.ui.set_scope("Places".into());
        set_rows(&mut s, places("", hit));
        s.ui.set_actions(model(favorite_actions()));
        s.chord(Key::Control, "o");
        fit(&mut s);
        s.save(dir, &format!("places-actions-{name}"));

        let mut s = bar(dark, 1.0, "d", |h| places("d", h));
        s.ui.set_folder("Places".into());
        s.ui.set_places_open(true);
        s.hold_ctrl();
        s.save(dir, &format!("places-bar-ctrl-{name}"));

        let mut s = launcher(dark, 1.0, "");
        s.ui.set_scope("Places".into());
        set_rows(&mut s, many_drives(hit));
        for _ in 0..12 {
            s.key(Key::DownArrow);
        }
        s.save(dir, &format!("places-many-{name}"));
        let mut s = bar(dark, 1.0, "", many_drives);
        s.ui.set_folder("Places".into());
        s.save(dir, &format!("places-many-bar-{name}"));

        // The largest text size of the settings.
        let mut s = launcher(dark, 1.0, "");
        s.ui.global::<Theme>().set_font_scale(2.0);
        s.ui.set_scope("Places".into());
        let mut rows = places("", hit);
        rows.iter_mut().for_each(|r| r.icon = icon(r.kind, &r.name, 64.0));
        set_rows(&mut s, rows);
        s.save(dir, &format!("places-text-200-{name}"));
        let mut s = bar(dark, 1.0, "", |h| places("", h));
        s.ui.global::<Theme>().set_font_scale(2.0);
        s.ui.set_folder("Places".into());
        let mut rows = places("", hit);
        rows.iter_mut().for_each(|r| r.icon = icon(r.kind, &r.name, 32.0));
        s.ui.set_rows(model(rows));
        s.ui.invoke_results_updated(0);
        fit_bar(&mut s);
        s.save(dir, &format!("places-bar-text-200-{name}"));

        // Favorites in ordinary results carry a star.
        let mut s = launcher(dark, 1.0, "report");
        let mut rows = files("report", hit, 6);
        rows[0].favorite = true;
        rows[3].favorite = true;
        rows[4].favorite = true;
        rows[4].badge = "Offline".into();
        set_rows(&mut s, rows);
        s.save(dir, &format!("favorite-star-{name}"));
        s.hold_ctrl();
        s.save(dir, &format!("favorite-star-ctrl-{name}"));
    }
    let mut s = launcher(true, 1.0, "");
    s.ui.global::<Theme>().set_high_contrast(true);
    s.ui.set_scope("Places".into());
    set_rows(&mut s, places("", None));
    s.save(dir, "places-high-contrast");
}

fn launcher_states(dir: &Path) {
    for (dark, name) in [(false, "light"), (true, "dark")] {
        let mut s = launcher(dark, 1.0, "");
        let hit = hit_color(&s.ui);
        set_rows(&mut s, suggestions(hit));
        s.save(dir, &format!("launcher-blank-{name}"));

        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut s = launcher(dark, scale, "report");
            set_rows(&mut s, files("report", hit, 12));
            s.save(dir, &format!("launcher-matches-{name}@{scale}"));
        }
        let mut s = launcher(dark, 1.0, "report");
        set_rows(&mut s, files("report", hit, 8));
        s.hold_ctrl();
        s.save(dir, &format!("launcher-ctrl-{name}"));

        let mut s = launcher(dark, 1.0, "report");
        set_rows(&mut s, files("report", hit, 3));
        s.ui.set_actions(model(actions()));
        s.chord(Key::Control, "o");
        assert!(s.ui.get_actions_open());
        fit(&mut s);
        s.save(dir, &format!("launcher-actions-{name}"));

        let mut s = launcher(dark, 1.0, "report");
        set_rows(&mut s, files("report", hit, 8));
        s.ui.set_preview(preview());
        s.ui.set_selected(1);
        s.chord(Key::Alt, "p");
        assert!(s.ui.get_preview_open());
        fit(&mut s);
        s.save(dir, &format!("launcher-preview-{name}"));
    }

    let mut s = launcher(false, 1.0, "zzyzx plans");
    s.ui.set_notice(Notice {
        icon: IconName::Search,
        title: "No matches".into(),
        detail: "Check the spelling, or search inside a folder with D:\\Projects plans".into(),
    });
    set_rows(&mut s, vec![]);
    s.save(dir, "launcher-no-results");

    let mut s = launcher(true, 1.0, "budget");
    s.ui.set_status(busy());
    s.ui.set_notice(Notice {
        icon: IconName::Drive,
        title: "Still reading your drives".into(),
        detail: "C: is ready and has no match. Results from D: appear here as they are found.".into(),
    });
    set_rows(&mut s, vec![]);
    s.save(dir, "launcher-indexing");

    let mut s = launcher(false, 1.0, "wire");
    s.ui.set_scope("Projects".into());
    s.ui.set_status(Status {
        kind: StatusKind::Warning,
        text: r"\\nas\shared is offline".into(),
        progress: -1.0,
    });
    let hit = hit_color(&s.ui);
    let mut rows = vec![
        row(RowKind::File, "wireframes.fig", r"D:\Projects\tracker\design", "wire", hit),
        row(RowKind::File, "Wiring diagram.pdf", r"\\nas\shared\Projects\hardware", "wiri", hit),
        row(RowKind::Folder, "firewire-driver", r"D:\Projects\legacy", "wire", hit),
    ];
    rows[1].badge = "Offline".into();
    set_rows(&mut s, rows);
    s.save(dir, "launcher-scoped-offline");

    let mut s = launcher(true, 1.0, "12% * 480");
    set_rows(
        &mut s,
        vec![
            row(RowKind::Calculator, "57.6", "12% * 480. Enter copies the result.", "", hit),
            row(RowKind::Web, "Search Google for \"12% * 480\"", "Web search", "", hit),
        ],
    );
    s.save(dir, "launcher-calculator");

    for (dark, name) in [(false, "light"), (true, "dark")] {
        let mut s = launcher(dark, 1.0, "2026");
        let hit = hit_color(&s.ui);
        let r = |name, folder| row(RowKind::File, name, folder, "2026", hit);
        let rows = vec![
            r("Minutes of the extraordinary general meeting of the Northwind steering committee, 14 October 2026, second draft with comments.docx", r"D:\Clients\Northwind Traders International Holdings\Correspondence\Meetings and minutes\2026\October"),
            r("2026年度事業計画書（最終版）.xlsx", r"D:\共有\経営企画部\予算"),
            r("تقرير الميزانية 2026.pdf", r"D:\المستندات\المالية"),
            r("דוח שנתי 2026.docx", r"D:\מסמכים\כספים"),
            r("*_2026_* __init__ [draft] <b>&amp; `x`.md", r"C:\Users\sam\Documents\edge\cases"),
            r("Отчёт 2026 – итоги 🎉.pptx", r"C:\Users\sam\Документы"),
        ];
        set_rows(&mut s, rows);
        s.save(dir, &format!("launcher-long-intl-{name}"));
    }

    let mut s = launcher(true, 1.0, "report");
    s.ui.global::<Theme>().set_high_contrast(true);
    let hit = hit_color(&s.ui);
    set_rows(&mut s, files("report", hit, 5));
    s.save(dir, "launcher-high-contrast");

    let mut s = launcher(false, 1.0, "report");
    s.ui.global::<Theme>().set_font_scale(1.3);
    s.ui.global::<Theme>().set_accent(Color::from_rgb_u8(184, 51, 106));
    s.ui.set_square_border(true);
    let hit = hit_color(&s.ui);
    set_rows(&mut s, files("report", hit, 5));
    s.save(dir, "launcher-text-130-magenta");
}

fn bar(dark: bool, scale: f32, query: &str, rows: impl Fn(Hit) -> Vec<ResultRow>) -> Stage<ExplorerBar> {
    let mut s = Stage::new(ExplorerBar::new(), scale);
    theme(&s.ui, dark);
    s.ui.set_folder("Northwind".into());
    s.ui.set_status(ready());
    s.ui.invoke_prepare();
    s.ui.invoke_set_query(query.into(), false);
    s.ui.set_rows(model(compact(rows(hit_color(&s.ui)))));
    s.ui.invoke_results_updated(0);
    fit_bar(&mut s);
    s
}
/// Eight rows under three headings, the most that `max-rows` allows.
fn bar_rows(hit: Hit) -> Vec<ResultRow> {
    let mut rows = files("rep", hit, 8);
    // D: first, it is "this drive".
    rows[4..].rotate_left(2);
    for r in rows.iter_mut().take(3) {
        r.path_head = Default::default();
        r.path_tail = Default::default();
    }
    sectioned(rows, &[("This folder", 3), ("This drive", 3), ("Other drives", 2)])
}

/// Rows about the folder on screen, as `here.rs` makes them.
fn here_row(name: &str, glyph: IconName, place: &str) -> ResultRow {
    let kind = if glyph == IconName::None { RowKind::Folder } else { RowKind::Command };
    let icon = if glyph == IconName::None { icon(kind, name, 32.0) } else { Default::default() };
    ResultRow {
        glyph,
        icon,
        badge: "This folder".into(),
        tickable: false,
        ..row(kind, name, place, "", None)
    }
}
fn here_actions(place: &str) -> Vec<ResultRow> {
    vec![
        here_row("Open in Sublime Text", IconName::Terminal, place),
        here_row("Copy path", IconName::Copy, place),
        here_row("Open in VS Code", IconName::App, place),
    ]
}
fn here_menu() -> Vec<ActionItem> {
    let a = |id: &str, label: &str, icon| ActionItem {
        id: id.into(),
        label: label.into(),
        icon,
        ..Default::default()
    };
    vec![
        a("new-window", "Open in new window", IconName::Plus),
        a("vs-code", "Open in VS Code", IconName::App),
        a("terminal", "Open terminal here", IconName::Terminal),
        a("gather", "Bring files here…", IconName::Basket),
        ActionItem { divider: true, ..a("copy-path", "Copy path", IconName::Copy) },
        a("custom:0", "Open in Sublime Text", IconName::Terminal),
        a("properties", "Properties", IconName::Info),
        ActionItem { divider: true, ..a("more", "More…", IconName::ChevronRight) },
    ]
}

/// Arrow up: the folder on screen, and what can be done with it.
fn here_states(dir: &Path) {
    let place = r"D:\Clients\Northwind";
    let above = |rows: &[ResultRow], hit| {
        let mut all = rows.to_vec();
        let files = vec![
            row(RowKind::Folder, "Contracts", place, "co", hit),
            row(RowKind::File, "Color guide.pdf", r"D:\Clients\Northwind\Reports", "co", hit),
            row(RowKind::File, "contacts.xlsx", r"C:\Users\sam\Documents", "co", hit),
        ];
        all.extend(sectioned(files, &[("This folder", 2), ("Other drives", 1)]));
        all
    };
    for (look, name) in [(0, "light"), (1, "dark"), (2, "contrast"), (3, "large")] {
        let dress = |t: Theme| {
            t.set_high_contrast(look == 2);
            t.set_font_scale(if look == 3 { 1.3 } else { 1.0 });
        };
        let mut s = bar(look == 1, 1.0, "co", |h| above(&[], h));
        dress(s.ui.global::<Theme>());
        s.ui.set_here_hint("VS Code here".into());
        s.ui.set_hidden_found(true);
        fit_bar(&mut s);
        s.save(dir, &format!("bar-here-hint-{name}"));
        s.ui.set_rows(model(compact_here(above(&here_actions(place), hit_color(&s.ui)))));
        s.ui.set_here(3);
        s.ui.invoke_results_updated(2);
        fit_bar(&mut s);
        s.save(dir, &format!("bar-here-actions-{name}"));

        // Ctrl held and Shift tapped twice.
        let mut s = bar(look == 1, 1.0, "", |_| vec![]);
        dress(s.ui.global::<Theme>());
        s.ui.set_rows(model(compact_here(vec![here_row("Northwind", IconName::None, r"D:\Clients")])));
        s.ui.set_here(1);
        s.ui.invoke_results_updated(0);
        s.ui.set_actions(model(here_menu()));
        s.chord(Key::Control, "o");
        assert!(s.ui.get_actions_open());
        fit_bar(&mut s);
        s.save(dir, &format!("bar-here-menu-{name}"));

        let mut s = launcher(look == 1, 1.0, "co");
        dress(s.ui.global::<Theme>());
        s.ui.set_here_hint("VS Code here".into());
        set_rows(&mut s, above(&[], None));
        s.save(dir, &format!("launcher-here-hint-{name}"));
        s.ui.set_here(3);
        let rows = above(&here_actions(place), hit_color(&s.ui));
        set_rows(&mut s, rows);
        s.ui.invoke_results_updated(2);
        fit(&mut s);
        s.save(dir, &format!("launcher-here-actions-{name}"));
    }
    // The root of a drive, and a hint that is too long for the bar.
    let mut s = bar(false, 1.0, "archive of the year 2024", |h| files("archive", h, 2));
    s.ui.set_folder("Local Disk (E:)".into());
    s.ui.set_here_hint("Archive with my own long named tool".into());
    s.save(dir, "bar-here-hint-long");
    s.ui.set_rows(model(compact_here(vec![here_row("Local Disk (E:)", IconName::None, "")])));
    s.ui.set_here(1);
    s.ui.invoke_results_updated(0);
    fit_bar(&mut s);
    s.save(dir, "bar-here-drive");
}
/// `compact` draws an icon for every row; those with a glyph have none.
fn compact_here(rows: Vec<ResultRow>) -> Vec<ResultRow> {
    let mut small = compact(rows);
    for r in small.iter_mut().filter(|r| r.glyph != IconName::None) {
        r.icon = Default::default();
    }
    small
}

/// What lies behind a window, as `windows_platform::input::glass` would make it.
fn behind(width: u32, height: u32, dark: bool) -> slint::Image {
    let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(width, height);
    for (i, p) in buffer.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i as u32 % width) as f32 / width as f32, (i as u32 / width) as f32 / height as f32);
        let base = if dark { [20.0, 26.0, 36.0] } else { [222.0, 228.0, 238.0] };
        let c = |v: f32, add: f32| (v + add).clamp(0.0, 255.0) as u8;
        let (a, b) = (18.0 * (x * 5.0).sin(), 18.0 * (y * 4.0 + x).cos());
        *p = slint::Rgba8Pixel::new(c(base[0], a), c(base[1], b), c(base[2], 14.0 * (1.0 - y)), 255);
    }
    slint::Image::from_rgba8(buffer)
}

fn glass_states(dir: &Path) {
    for (dark, name) in [(false, "light"), (true, "dark")] {
        let mut s = launcher(dark, 1.0, "report");
        s.ui.global::<Theme>().set_glass(true);
        s.ui.set_glass(behind(640, 700, dark));
        let hit = hit_color(&s.ui);
        set_rows(&mut s, files("report", hit, 8));
        s.save(dir, &format!("glass-launcher-{name}"));
        let mut s = bar(dark, 1.0, "rep", bar_rows);
        s.ui.global::<Theme>().set_glass(true);
        s.ui.set_glass(behind(440, 460, dark));
        tick(s.ui.get_rows(), &[1, 2]);
        s.ui.set_ticked(2);
        s.save(dir, &format!("glass-bar-{name}"));
        s.ui.set_ticked(0);
        s.ui.set_actions(model(actions()));
        s.chord(Key::Control, "o");
        s.save(dir, &format!("glass-bar-actions-{name}"));
        let (mut s, _) = deep(dark, 1.0, 100, &[1, 2, 3]);
        s.ui.global::<Theme>().set_glass(true);
        s.ui.set_selected_count(3);
        s.save(dir, &format!("glass-deep-{name}"));
        let (mut s, _) = deep(dark, 1.0, 12_408, &[1, 2, 3]);
        s.ui.set_selected_count(3);
        s.ui.set_selection_summary("3 selected, 8.4 MB".into());
        s.ui.set_gather("Annual reports".into());
        s.save(dir, &format!("deep-gather-{name}"));
    }
}

fn bar_states(dir: &Path) {
    glass_states(dir);
    for (dark, name) in [(false, "light"), (true, "dark")] {
        for scale in [1.0, 2.0] {
            bar(dark, scale, "rep", bar_rows).save(dir, &format!("bar-8-{name}@{scale}"));
        }
        bar(dark, 1.0, "quart", |h| {
            sectioned(
                vec![row(RowKind::File, "Quarterly report Q3.docx", "", "quart", h)],
                &[("This folder", 1)],
            )
        })
        .save(dir, &format!("bar-1-{name}"));
    }
    let mut s = bar(false, 1.0, "rep", bar_rows);
    s.ui.set_actions(model(actions()));
    s.chord(Key::Control, "o");
    fit_bar(&mut s);
    s.save(dir, "bar-actions");
    // A full list stays as high as it is; what does not fit is scrolled to.
    let mut s = bar(true, 1.0, "rep", |h| files("rep", h, 12));
    let full = s.ui.get_wanted_height();
    s.ui.set_actions(model(favorite_actions()));
    s.chord(Key::Control, "o");
    assert_eq!(s.ui.get_wanted_height(), full, "the menu does not make the bar larger");
    s.save(dir, "bar-actions-long");
    s.key(Key::UpArrow);
    s.save(dir, "bar-actions-end");
    for (dark, name) in [(false, "light"), (true, "dark")] {
        let mut s = bar(dark, 1.0, "rep", bar_rows);
        s.ui.set_hidden_found(true);
        s.save(dir, &format!("bar-hidden-{name}"));
        let clicked = Rc::new(Cell::new(0));
        let count = clicked.clone();
        s.ui.on_toggle_hidden(move || count.set(count.get() + 1));
        s.click(356.0, s.ui.get_wanted_height() - 22.0);
        assert_eq!(clicked.get(), 1, "a click on the eye shows them");
        s.ui.set_hidden_shown(true);
        s.save(dir, &format!("bar-hidden-shown-{name}"));
        s.ui.set_hidden_shown(false);
        s.ui.set_hidden_found(true);
        s.hold_ctrl();
        s.save(dir, &format!("bar-ctrl-{name}"));
    }
    let mut s = bar(true, 1.0, "", |_| vec![]);
    s.ui.set_folder("".into());
    s.save(dir, "bar-all-drives");
    let mut s = bar(false, 1.0, "rep", bar_rows);
    s.ui.set_status(busy());
    fit_bar(&mut s);
    s.save(dir, "bar-indexing");
    let mut s = bar(false, 1.0, "qqq", |_| vec![]);
    s.ui.set_notice(Notice { title: "No matches".into(), ..Default::default() });
    fit_bar(&mut s);
    s.save(dir, "bar-none");
}

fn deep(dark: bool, scale: f32, count: usize, selected: &[usize]) -> (Stage<DeepSearchWindow>, Rc<LazyRows>) {
    let mut s = Stage::new(DeepSearchWindow::new(), scale);
    theme(&s.ui, dark);
    s.ui.set_filters(filters());
    s.ui.set_status(ready());
    s.ui.set_sort_column(Column::Modified);
    s.ui.set_sort_descending(true);
    s.ui.set_summary("12,408 results".into());
    s.ui.invoke_prepare();
    s.ui.invoke_set_query("report".into(), false);
    let rows = LazyRows::new(count, "report", hit_color(&s.ui), selected);
    s.ui.set_rows(rows.clone().into());
    s.resize(960.0, 620.0);
    s.ui.invoke_results_updated(selected.last().copied().unwrap_or(0) as i32);
    (s, rows)
}

fn deep_states(dir: &Path) {
    for (dark, name) in [(false, "light"), (true, "dark")] {
        for scale in [1.0, 2.0] {
            let (mut s, _) = deep(dark, scale, 12_408, &[]);
            s.save(dir, &format!("deep-{name}@{scale}"));
            let (mut s, _) = deep(dark, scale, 12_408, &[1]);
            s.ui.set_list_active(true);
            s.ui.set_selected_count(1);
            s.ui.set_selection_summary("1 selected, 1.8 MB".into());
            s.ui.set_preview(preview());
            s.ui.set_preview_open(true);
            s.save(dir, &format!("deep-preview-{name}@{scale}"));
        }
        let (mut s, _) = deep(dark, 1.0, 12_408, &[1, 2, 3, 6]);
        s.ui.set_list_active(true);
        s.ui.set_scope("D:".into());
        s.ui.set_active_filter(2);
        s.ui.set_status(busy());
        s.ui.set_selected_count(4);
        s.ui.set_selection_summary("4 selected, 8.2 MB".into());
        s.resize(700.0, 400.0);
        s.save(dir, &format!("deep-small-multi-{name}"));
        let (mut s, _) = deep(dark, 1.0, 12_408, &[]);
        s.ui.set_hidden_found(true);
        s.save(dir, &format!("deep-hidden-{name}"));
        s.ui.set_hidden_shown(true);
        s.resize(700.0, 400.0);
        s.save(dir, &format!("deep-hidden-small-{name}"));
        let mut s = launcher(dark, 1.0, "report");
        let hit = hit_color(&s.ui);
        set_rows(&mut s, files("report", hit, 5));
        s.ui.set_hidden_found(true);
        s.save(dir, &format!("launcher-hidden-{name}"));
    }
    let (mut s, _) = deep(false, 1.0, 12_408, &[1]);
    s.ui.set_prompt(rename_prompt());
    s.ui.invoke_open_prompt("Quarterly report Q3.docx".into(), 19);
    s.save(dir, "deep-prompt-rename");
    let (mut s, _) = deep(true, 1.0, 12_408, &[1, 2, 3]);
    s.ui.set_prompt(delete_prompt());
    s.ui.invoke_open_prompt("".into(), 0);
    s.save(dir, "deep-prompt-delete");

    let (mut s, _) = deep(false, 1.0, 0, &[]);
    s.ui.set_summary("No results".into());
    s.ui.set_hidden_found(true);
    s.ui.set_notice(Notice {
        icon: IconName::Search,
        title: "No matches".into(),
        detail: "Remove a filter or try fewer words.".into(),
    });
    s.save(dir, "deep-none");

    // "Modified": the list open, then a time chosen, also in the smallest window.
    for (dark, name) in [(false, "light"), (true, "dark"), (false, "contrast")] {
        let (mut s, _) = deep(dark, 1.0, 12_408, &[1]);
        s.ui.global::<Theme>().set_high_contrast(name == "contrast");
        s.ui.set_date_filter(2);
        s.chord(Key::Control, "m");
        s.key(Key::DownArrow);
        s.save(dir, &format!("deep-dates-{name}"));
        s.key(Key::Escape);
        s.resize(640.0, 320.0);
        s.save(dir, &format!("deep-dates-small-{name}"));
    }
    let (mut s, _) = deep(false, 2.0, 12_408, &[]);
    s.ui.global::<Theme>().set_font_scale(1.3);
    s.chord(Key::Control, "m");
    s.save(dir, "deep-dates-text-130@2");
}

/// Ticked rows, the lists of the footer and the tags.
fn selection_states(dir: &Path) {
    for (dark, name) in [(false, "light"), (true, "dark"), (false, "contrast")] {
        let (mut s, _) = deep(dark, 1.0, 12_408, &[1, 2, 4]);
        s.ui.global::<Theme>().set_high_contrast(name == "contrast");
        s.ui.set_list_active(true);
        s.ui.set_has_tags(true);
        s.ui.set_selected_count(3);
        s.ui.set_selection_summary("3 selected, 6.1 MB".into());
        s.save(dir, &format!("deep-selected-{name}"));
        s.ui.set_menu_items(model(folders()));
        s.ui.invoke_open_menu("copy-to".into(), -1);
        s.save(dir, &format!("deep-copy-to-{name}"));
        s.resize(640.0, 400.0);
        s.save(dir, &format!("deep-copy-to-small-{name}"));
        s.key(Key::Escape);
        s.resize(960.0, 620.0);
        s.ui.set_tag("client a".into());
        s.ui.set_menu_items(model(vec!["Any tag".into(), "client a  (12)".into(), "work  (3)".into()]));
        s.ui.invoke_open_menu("tags".into(), 1);
        s.save(dir, &format!("deep-tags-{name}"));
    }
    for (dark, name) in [(false, "light"), (true, "dark"), (false, "contrast")] {
        let (mut s, _) = deep(dark, 1.0, 12_408, &[1, 2]);
        s.ui.global::<Theme>().set_high_contrast(name == "contrast");
        s.ui.set_has_tags(true);
        s.ui.set_basket_count(7);
        s.ui.set_basket_on(name != "dark");
        s.ui.set_selected_count(2);
        s.ui.set_selection_summary("2 selected, 6.1 MB".into());
        s.save(dir, &format!("deep-basket-{name}"));
        s.ui.set_menu_items(model(vec![
            "Save as a CSV file…".into(),
            "Save the paths as text…".into(),
            "Copy as a table".into(),
        ]));
        s.ui.invoke_open_menu("export".into(), -1);
        s.save(dir, &format!("deep-export-{name}"));
        s.key(Key::Escape);
        s.resize(640.0, 320.0);
        s.save(dir, &format!("deep-basket-small-{name}"));
        s.ui.set_names_title("Rename 5 items".into());
        s.ui.set_names(model(new_names()));
        s.ui.set_names_ready(true);
        s.ui.set_names_summary("3 of 5 change".into());
        s.ui.invoke_open_names();
        s.save(dir, &format!("deep-names-small-{name}"));
        s.resize(960.0, 620.0);
        s.key("I");
        s.save(dir, &format!("deep-names-{name}"));
        s.key(Key::Backtab);
        s.key(Key::RightArrow);
        s.save(dir, &format!("deep-names-number-{name}"));
        s.key(Key::RightArrow);
        s.save(dir, &format!("deep-names-case-{name}"));
    }
    // For the website: what is typed fits the new names.
    for (dark, name) in [(false, "light"), (true, "dark")] {
        let (mut s, _) = deep(dark, 1.0, 12_408, &[1, 2, 3, 4, 5]);
        let row = |old: &str, new: &str| NameRow {
            old: old.into(),
            new: new.into(),
            different: old != new,
            problem: "".into(),
        };
        s.ui.set_names_title("Rename 5 items".into());
        s.ui.set_names(model(vec![
            row("IMG_2041.jpg", "Trip 2041.jpg"),
            row("IMG_2042.jpg", "Trip 2042.jpg"),
            row("IMG_2043.jpg", "Trip 2043.jpg"),
            row("IMG_2044.mp4", "Trip 2044.mp4"),
            row("packing list.docx", "packing list.docx"),
        ]));
        s.ui.set_names_ready(true);
        s.ui.set_names_summary("4 of 5 change".into());
        s.ui.invoke_open_names();
        for letter in "IMG_".chars() {
            s.key(letter);
        }
        s.key(Key::Tab);
        for letter in "Trip ".chars() {
            s.key(letter);
        }
        s.save(dir, &format!("deep-rename-{name}"));
    }
    let (mut s, _) = deep(false, 2.0, 12_408, &[0, 1]);
    s.ui.global::<Theme>().set_font_scale(1.3);
    s.ui.set_names_title("Rename 5 items".into());
    s.ui.set_names(model(new_names()));
    s.ui.set_names_problem(true);
    s.ui.set_names_summary("1 name can not be used".into());
    s.ui.invoke_open_names();
    s.save(dir, "deep-names-text-130@2");

    let (mut s, _) = deep(false, 2.0, 12_408, &[0, 1]);
    s.ui.global::<Theme>().set_font_scale(1.3);
    s.ui.set_selected_count(2);
    s.ui.set_has_tags(true);
    s.ui.set_selection_summary("2 selected, 3.4 MB".into());
    s.ui.set_menu_items(model(folders()));
    s.ui.invoke_open_menu("move-to".into(), -1);
    s.save(dir, "deep-move-to-text-130@2");
}

/// Numbers on the filters, a basket with a name, hidden rows, duplicates and the chart.
fn tidy_states(dir: &Path) {
    let texts = |list: &[&str]| -> slint::ModelRc<SharedString> {
        list.iter().map(|t| SharedString::from(*t)).collect::<Vec<_>>().as_slice().into()
    };
    for (dark, name) in [(false, "light"), (true, "dark")] {
        for width in [1000.0, 700.0] {
            let (mut s, rows) = deep(dark, 1.0, 412, &[]);
            let mut list: Vec<DeepRow> = (0..24).filter_map(|i| rows.row_data(i)).collect();
            s.ui.set_filter_counts(texts(&["412", "38", "374", "120", "1.2k", "0", "2", "14"]));
            s.ui.set_basket_name("For the printer".into());
            s.ui.set_has_baskets(true);
            s.ui.set_basket_count(12);
            s.ui.set_hidden_found(true);
            s.ui.set_hidden_shown(true);
            for i in [1, 4] {
                list[i].hidden = true;
            }
            s.ui.set_rows(list.as_slice().into());
            s.resize(width, 500.0);
            s.save(dir, &format!("deep-counts-{name}-{width}"));
            if width > 900.0 {
                s.ui.set_menu_items(texts(&[
                    "Without a name (0)",
                    "For the printer (12)",
                    "New basket…",
                    "Rename this basket…",
                    "Delete this basket…",
                ]));
                s.ui.invoke_open_menu("baskets".into(), 1);
                s.save(dir, &format!("deep-baskets-{name}"));
                s.ui.set_menu_items(texts(&[
                    "Duplicate files",
                    "Empty files and folders",
                    "Empty files, 0 bytes",
                    "Empty folders",
                    "Large files, over 100 MB",
                    "Not changed for two years",
                ]));
                s.ui.invoke_open_menu("tidy".into(), -1);
                s.save(dir, &format!("deep-tidy-menu-{name}"));
                s.ui.invoke_prepare();
            }
            s.ui.set_basket_count(0);
            s.ui.set_has_baskets(false);
            s.ui.set_hidden_found(false);
            s.ui.set_filter_counts(texts(&[]));
            for (i, row) in list.iter_mut().enumerate() {
                row.hidden = false;
                row.selected = !i.is_multiple_of(3);
                if i.is_multiple_of(3) {
                    (row.note, row.group) = ("3 copies".into(), i > 0);
                }
            }
            s.ui.set_rows(list.as_slice().into());
            s.ui.set_tidy("Duplicates".into());
            s.ui.set_tidy_text("1.4 GB".into());
            s.ui.set_tidy_ready(true);
            s.save(dir, &format!("deep-duplicates-{name}-{width}"));
            s.ui.set_selected_count(16);
            s.ui.set_selection_summary("16 selected, 940 MB".into());
            s.save(dir, &format!("deep-duplicates-ticked-{name}-{width}"));
            s.ui.set_tidy(Default::default());
            s.ui.set_tidy_ready(false);
            s.ui.set_selected_count(0);
            s.ui.set_selection_summary(Default::default());
            let bar = |label: &str, detail: &str, share, clickable| ChartBar {
                label: label.into(),
                detail: detail.into(),
                share,
                clickable,
            };
            for row in &mut list {
                (row.selected, row.note, row.group) = (false, Default::default(), false);
            }
            s.ui.set_rows(list.as_slice().into());
            s.ui.set_chart_title("5,120 files, 212 folders".into());
            s.ui.set_chart_size("18.4 GB".into());
            s.ui.set_chart_types(
                [
                    bar("CDR", "1,204 files, 9.1 GB", 1.0, true),
                    bar("PDF", "2,410 files, 4.6 GB", 0.5, true),
                    bar("No extension", "12 files, 1.1 GB", 0.12, false),
                    bar("31 more", "890 files, 3.6 GB", 0.4, false),
                ]
                .as_slice()
                .into(),
            );
            s.ui.set_chart_places(
                [
                    bar("Clients", "4,000 files, 15 GB", 1.0, true),
                    bar("Not in a folder", "9 files, 2 KB", 0.0, false),
                ]
                .as_slice()
                .into(),
            );
            s.ui.set_chart_open(true);
            s.save(dir, &format!("deep-chart-{name}-{width}"));
        }
        copies(dir, dark, name);
        let (mut s, _) = deep(dark, 1.0, 0, &[]);
        s.ui.invoke_set_query("".into(), false);
        s.ui.set_summary("".into());
        s.ui.set_start(true);
        s.ui.set_notice(Notice {
            icon: IconName::Search,
            title: "Search files and folders".into(),
            detail: "Type part of a name, or choose a filter above.".into(),
        });
        s.resize(960.0, 480.0);
        s.save(dir, &format!("deep-start-{name}"));
        let places = [
            "Everywhere",
            "Downloads",
            "Desktop",
            "Documents",
            "Clients",
            "Data (D:)",
            "Media (E:)",
            "Choose a folder…",
        ];
        s.ui.set_menu_items(texts(&places));
        s.ui.invoke_open_menu("where".into(), 0);
        s.save(dir, &format!("deep-where-{name}"));
        s.resize(700.0, 480.0);
        s.save(dir, &format!("deep-where-small-{name}"));
        s.resize(960.0, 480.0);
        s.ui.invoke_prepare();
        s.ui.set_tidy("Duplicates".into());
        s.ui.set_tidy_text("42%".into());
        s.save(dir, &format!("deep-looking-{name}"));
        let (mut s, _) = deep(dark, 1.0, 0, &[]);
        s.ui.invoke_set_query(r"D:\Work\node_modules".into(), false);
        s.ui.set_summary("No results".into());
        s.ui.set_notice(Notice {
            icon: IconName::Search,
            title: "“node_modules” is left out".into(),
            detail: r"D:\Work\node_modules is among the folders that are not indexed.".into(),
        });
        s.ui.set_notice_action("Choose drives and folders".into());
        s.save(dir, &format!("deep-why-{name}"));
        let mut s = launcher(dark, 1.0, "rep");
        let mut rows = vec![
            row(RowKind::File, "report.pdf", r"D:\Work", "rep", hit_color(&s.ui)),
            row(RowKind::File, "report old.pdf", r"D:\Work\.archive", "rep", hit_color(&s.ui)),
        ];
        rows[1].hidden = true;
        set_rows(&mut s, rows);
        s.save(dir, &format!("launcher-marked-{name}"));
    }
}

/// What is in Downloads and also somewhere else: only the files in Downloads are ticked.
fn folder_copies(dir: &Path, dark: bool, theme: &str) {
    let (mut s, rows) = deep(dark, 1.0, 12, &[]);
    let files = [
        (8, "Trade fair.mp4", r"E:\Media\Footage\2024", "2 copies", false),
        (8, "Trade fair (1).mp4", r"C:\Users\sam\Downloads", "", true),
        (11, "Price list.zip", r"D:\Clients\Northwind", "3 copies", false),
        (11, "Price list.zip", r"D:\Archive\2025", "", false),
        (11, "Price list.zip", r"C:\Users\sam\Downloads\Mail", "", true),
        (3, "Contract signed.pdf", r"D:\Clients\ACME\Contracts", "2 copies", false),
        (3, "scan0042.pdf", r"C:\Users\sam\Downloads", "", true),
    ];
    let list: Vec<DeepRow> = files
        .iter()
        .enumerate()
        .filter_map(|(i, (of, title, folder, note, ticked))| {
            let (head, tail) = split_path(folder);
            Some(DeepRow {
                title: highlight(title, &[], hit_color(&s.ui)),
                name: (*title).into(),
                folder_head: head.into(),
                folder_tail: tail.into(),
                note: (*note).into(),
                group: i > 0 && !note.is_empty(),
                selected: *ticked,
                ..rows.row_data(*of)?
            })
        })
        .collect();
    s.ui.set_rows(list.as_slice().into());
    s.ui.invoke_set_query("".into(), false);
    s.ui.set_scope("Downloads".into());
    s.ui.set_tidy("Duplicates".into());
    s.ui.set_tidy_text("412 MB".into());
    s.ui.set_tidy_ready(true);
    s.ui.set_summary("7 results".into());
    s.ui.set_selected_count(3);
    s.ui.set_selection_summary("3 selected, 412 MB".into());
    s.resize(960.0, 480.0);
    s.save(dir, &format!("deep-folder-copies-{theme}"));
}

/// Duplicates as they look in earnest: the same file in several places, all but one ticked.
fn copies(dir: &Path, dark: bool, theme: &str) {
    folder_copies(dir, dark, theme);
    let (mut s, rows) = deep(dark, 1.0, 12, &[]);
    let hit = hit_color(&s.ui);
    // The sample file it is a copy of, its name and its folder.
    let files = [
        (8, "Weather report intro.mp4", r"E:\Media\Footage\2024\Studio", "3 copies"),
        (8, "Weather report intro (1).mp4", r"C:\Users\sam\Downloads", ""),
        (8, "Weather report intro.mp4", r"D:\Archive\2024", ""),
        (11, "old reports.zip", r"D:\Archive", "2 copies"),
        (11, "old reports.zip", r"C:\Users\sam\Downloads", ""),
        (3, "Annual report 2025 (final).pdf", r"D:\Archive\2025\Finance\Published", "3 copies"),
        (3, "Annual report 2025 (final) (1).pdf", r"C:\Users\sam\Downloads", ""),
        (3, "Annual report 2025 (final) - Copy.pdf", r"C:\Users\sam\Desktop", ""),
        (10, "photo report cover.png", r"E:\Media\Design\Covers", "2 copies"),
        (10, "cover report new.png", r"D:\Clients\Northwind", ""),
    ];
    let list: Vec<DeepRow> = files
        .iter()
        .enumerate()
        .filter_map(|(i, (of, title, folder, note))| {
            let (head, tail) = split_path(folder);
            Some(DeepRow {
                title: highlight(title, &find(title, "report"), hit),
                name: (*title).into(),
                folder_head: head.into(),
                folder_tail: tail.into(),
                note: (*note).into(),
                group: i > 0 && !note.is_empty(),
                selected: note.is_empty(),
                ..rows.row_data(*of)?
            })
        })
        .collect();
    s.ui.set_rows(list.as_slice().into());
    s.ui.set_tidy("Duplicates".into());
    s.ui.set_tidy_text("740 MB".into());
    s.ui.set_tidy_ready(true);
    s.ui.set_summary("10 results".into());
    s.ui.set_selected_count(6);
    s.ui.set_selection_summary("6 selected, 740 MB".into());
    s.resize(960.0, 480.0);
    s.save(dir, &format!("deep-copies-{theme}"));
    s.hold_shift();
    s.save(dir, &format!("deep-forever-{theme}"));
    s.release(Key::Shift);
    s.ui.set_work("Deleting: 1,240 of 4,000".into());
    s.ui.set_work_progress(0.31);
    s.save(dir, &format!("deep-deleting-{theme}"));
    s.ui.set_work_progress(-1.0);
    s.ui.set_work("4,000 items deleted permanently".into());
    s.save(dir, &format!("deep-deleted-{theme}"));
    s.ui.set_work_problem(true);
    s.ui.set_work("3,990 items deleted permanently. 10 stayed: in use by another program".into());
    s.resize(700.0, 480.0);
    s.save(dir, &format!("deep-stayed-{theme}"));
    s.resize(960.0, 480.0);
    s.ui.set_work("".into());
    s.ui.set_prompt(delete_prompt());
    s.ui.set_prompt_shift("Delete permanently".into());
    s.ui.invoke_open_prompt("".into(), 0);
    s.save(dir, &format!("deep-ask-{theme}"));
    s.hold_shift();
    s.save(dir, &format!("deep-ask-shift-{theme}"));
}

fn tidy_checks() {
    let (mut s, _) = deep(false, 1.0, 100, &[]);
    let events: Log = Default::default();
    let take = || std::mem::take(&mut *events.borrow_mut()).join(" ");
    let e = events.clone();
    s.ui.on_command(move |id| e.borrow_mut().push(id.to_string()));
    let e = events.clone();
    s.ui.on_menu_wanted(move |id| e.borrow_mut().push(format!("menu:{id}")));
    let e = events.clone();
    s.ui.on_chart_toggled(move || e.borrow_mut().push("chart".into()));
    let e = events.clone();
    s.ui.on_chart_chosen(move |place, i| e.borrow_mut().push(format!("bar:{}:{i}", place as u8)));
    s.draw_all();
    s.key(Key::F5);
    s.chord(Key::Alt, "o");
    s.chord(Key::Alt, "f");
    s.hold(Key::Control, |s| s.chord(Key::Shift, "B"));
    assert_eq!(take(), "read-again menu:tidy menu:bring menu:baskets");
    s.chord(Key::Alt, "d");
    assert_eq!(take(), "tidy-copies");
    s.chord(Key::Alt, "l");
    assert_eq!(take(), "menu:where");
    let before = s.ui.get_query();
    s.chord(Key::Alt, "a");
    assert_eq!(take(), "", "only among duplicates");
    assert_eq!(s.ui.get_query(), before, "and it is no text");
    s.ui.set_tidy("Duplicates".into());
    s.ui.set_tidy_ready(true);
    s.chord(Key::Alt, "a");
    s.key(Key::Delete);
    assert_eq!(take(), "tidy-tick delete", "the ticked rows, not the text");
    s.hold(Key::Shift, |s| s.key(Key::Delete));
    assert_eq!(take(), "delete-forever");
    // The button says and does the same as the key.
    s.ui.set_selected_count(6);
    let (width, height) = (960.0, 480.0);
    s.resize(width, height);
    s.draw_all();
    let press = |s: &Stage<DeepSearchWindow>| {
        let mut x = width / 3.0;
        loop {
            s.click(x, height - 22.0);
            let done = std::mem::take(&mut *events.borrow_mut());
            if done.iter().any(|c| c.starts_with("delete")) || x > width {
                return done.join(" ");
            }
            x += 8.0;
        }
    };
    assert_eq!(press(&s), "delete");
    s.hold(Key::Shift, |s| assert_eq!(press(s), "delete-forever"));
    assert_eq!(press(&s), "delete", "Shift is up again");
    s.ui.set_work("Deleting: 1 of 9".into());
    s.ui.set_work_progress(0.1);
    s.key(Key::Escape);
    assert_eq!(take(), "work-stop");
    s.ui.set_work("9 items deleted permanently".into());
    s.ui.set_work_progress(-1.0);
    s.draw_all();
    s.click(width - 21.0, height - 22.0);
    assert_eq!(take(), "work-seen");
    s.ui.set_work("".into());
    s.ui.set_selected_count(0);
    s.draw_all();
    // In the question the button follows Shift too.
    let e = events.clone();
    let weak = s.ui.as_weak();
    s.ui.on_prompt_accepted(move |_| {
        let shifted = weak.upgrade().is_some_and(|w| w.get_prompt_shifted());
        e.borrow_mut().push(format!("accepted:{}", shifted as u8));
    });
    s.ui.set_prompt(delete_prompt());
    s.ui.set_prompt_shift("Delete permanently".into());
    s.ui.invoke_open_prompt("".into(), 0);
    s.key(Key::Backtab);
    s.hold(Key::Shift, |s| s.key(Key::Return));
    s.key(Key::Return);
    assert_eq!(take(), "accepted:1 accepted:0");
    s.ui.set_prompt_shift("".into());
    s.hold(Key::Shift, |s| s.key(Key::Return));
    assert_eq!(take(), "accepted:0", "only where it was offered");
    s.ui.invoke_close_prompt();
    s.ui.invoke_set_query("".into(), false);
    s.key(Key::Escape);
    assert_eq!(take(), "tidy-stop");
    s.ui.set_tidy("".into());
    s.chord(Key::Alt, "i");
    assert!(s.ui.get_chart_open());
    let bar = ChartBar { label: "PDF".into(), detail: "2".into(), share: 1.0, clickable: true };
    s.ui.set_chart_types([bar.clone()].as_slice().into());
    s.ui.set_chart_places([bar.clone(), bar].as_slice().into());
    s.draw_all();
    // Below the size of all: 16 px, 20 px of text and the heading of 34 px.
    s.click(800.0, 125.0 + 16.0 + 18.0 + 34.0 + 20.0);
    assert_eq!(take(), "chart bar:0:0");
    s.key(Key::Escape);
    assert!(!s.ui.get_chart_open());
    println!("tidy: all checks passed");
}

fn new_names() -> Vec<NameRow> {
    let row = |old: &str, new: &str, problem: &str| NameRow {
        old: old.into(),
        new: new.into(),
        different: old != new,
        problem: problem.into(),
    };
    vec![
        row("IMG_2041.jpg", "Trip 2041.jpg", ""),
        row("IMG_2042.jpg", "Trip 2042.jpg", ""),
        row(
            "notes for the week in the mountains, second version.docx",
            "notes for the week in the mountains, second version.docx",
            "",
        ),
        row("IMG_2043.jpg", "Trip 2042.jpg", "Another item would have the same name"),
        row("img_2044.jpg", "Trip 2044.jpg", ""),
    ]
}

fn tick(rows: slint::ModelRc<ResultRow>, which: &[usize]) {
    for &i in which {
        let mut row = rows.row_data(i).expect("row");
        row.ticked = true;
        rows.set_row_data(i, row);
    }
}

/// Ticked rows in the two small windows, and dragging with the mouse in all three.
fn tick_states(dir: &Path) {
    for (dark, name) in [(false, "light"), (true, "dark"), (false, "contrast")] {
        let mut s = launcher(dark, 1.0, "rep");
        s.ui.global::<Theme>().set_high_contrast(name == "contrast");
        let hit = hit_color(&s.ui);
        set_rows(&mut s, files("rep", hit, 6));
        fit(&mut s);
        s.save(dir, &format!("launcher-no-boxes-{name}"));
        s.ui.set_always_boxes(true);
        s.save(dir, &format!("launcher-boxes-{name}"));
        s.ui.set_always_boxes(false);
        tick(s.ui.get_rows(), &[0, 2, 3]);
        s.ui.set_ticked(3);
        s.key(Key::DownArrow);
        fit(&mut s);
        s.save(dir, &format!("launcher-ticked-{name}"));
        let mut s = bar(dark, 1.0, "rep", bar_rows);
        s.ui.global::<Theme>().set_high_contrast(name == "contrast");
        tick(s.ui.get_rows(), &[0, 1]);
        s.ui.set_ticked(2);
        fit_bar(&mut s);
        s.save(dir, &format!("bar-ticked-{name}"));
    }
}

fn tick_checks() {
    macro_rules! check {
        ($stage:expr, $fit:ident, $row:expr, $first:expr) => {{
            let mut s = $stage;
            let events: Log = Default::default();
            let log = || {
                let events = events.clone();
                move |s: String| events.borrow_mut().push(s)
            };
            let take = || std::mem::take(&mut *events.borrow_mut()).join(" ");
            s.ui.set_rows(model(files("", None, 5)));
            s.ui.invoke_results_updated(0);
            $fit(&mut s);
            let e = log();
            s.ui.on_tick(move |i, how| e(format!("{how}:{i}")));
            let e = log();
            s.ui.on_many(move |i, id| e(format!("{id}:{i}")));
            let e = log();
            s.ui.on_activate(move |i, _| e(format!("activate:{i}")));
            let e = log();
            s.ui.on_activate_ticked(move |m| e(format!("ticked:{}", m.shift as u8)));
            let e = log();
            s.ui.on_drag(move |i, right| e(format!("{}drag:{i}", if right { "right-" } else { "" })));
            let e = log();
            s.ui.on_dismissed(move || e("dismissed".into()));
            let e = log();
            s.ui.on_shortcut(move |i, id| e(format!("{id}:{i}")));
            let e = log();
            s.ui.on_toggle_hidden(move || e("hidden".into()));
            s.chord(Key::Shift, Key::DownArrow);
            s.chord(Key::Shift, Key::DownArrow);
            assert_eq!(take(), "anchor:0 extend:1 anchor:1 extend:2", "Rust keeps the first anchor");
            s.ui.set_ticked(3);
            s.chord(Key::Control, Key::DownArrow);
            s.chord(Key::Control, " ");
            assert_eq!(take(), "toggle:3", "Ctrl moves without a change");
            s.chord(Key::Alt, "c");
            s.chord(Key::Alt, "m");
            s.chord(Key::Alt, "t");
            s.key(Key::Return);
            s.chord(Key::Control, "a");
            assert_eq!(take(), "copy-to:3 move-to:3 tags:3 ticked:0 all:3");
            s.key(Key::DownArrow);
            s.key(Key::Escape);
            assert_eq!(take(), "none:4 none:4", "Esc takes the ticks away and closes nothing");
            s.ui.set_ticked(0);
            s.chord(Key::Control, "h");
            s.chord(Key::Control, "c");
            s.chord(Key::Control, "x");
            assert_eq!(take(), "hidden copy:4 cut:4");
            // The mouse: the box, the row, and with keys held.
            let y = |i: f32| $first + $row * (i + 0.5);
            s.draw_all();
            s.click(24.0, y(1.0));
            assert_eq!(take(), "activate:1", "no boxes before something is selected");
            s.ui.set_always_boxes(true);
            s.draw_all();
            s.click(24.0, y(1.0));
            assert_eq!(take(), "toggle:1");
            s.click(200.0, y(2.0));
            assert_eq!(take(), "activate:2");
            s.hold(Key::Control, |s| s.click(200.0, y(0.0)));
            s.hold(Key::Shift, |s| s.click(200.0, y(2.0)));
            assert_eq!(take(), "toggle:0 anchor:0 extend:2");
            s.drag((200.0, y(1.0)), (204.0, y(1.0)));
            assert_eq!(take(), "activate:1", "a shaky hand is a click");
            s.drag((200.0, y(1.0)), (260.0, y(3.0)));
            assert_eq!(take(), "drag:1", "and a drag is not");
            // A right click is about the row under the mouse; on a ticked row about all of them.
            let e = log();
            s.ui.on_actions_requested(move |i| e(format!("actions:{i}")));
            tick(s.ui.get_rows(), &[0, 1]);
            s.ui.set_ticked(2);
            s.draw_all();
            s.right_click(200.0, y(1.0));
            assert_eq!(take(), "actions:1");
            s.right_click(200.0, y(3.0));
            assert_eq!(take(), "none:3 actions:3");
            s.ui.set_rows(model(files("", None, 5)));
            s.ui.set_ticked(0);
            // Tags or a name are typed: Esc goes back and saves nothing.
            let e = log();
            s.ui.on_prompt_left(move || e("left".into()));
            s.ui.set_prompting(true);
            s.key(Key::Backspace);
            s.key(Key::Escape);
            let last = take();
            assert!(last.ends_with("left") && !last.contains("dismissed"), "{last}");
            s.ui.set_prompting(false);
            s.ui.set_boxes(false);
            s.draw_all();
            s.chord(Key::Shift, Key::UpArrow);
            s.click(24.0, y(1.0));
            assert_eq!(take(), "activate:1", "no boxes in a file dialog");
        }};
    }
    check!(launcher(false, 1.0, "rep"), fit, 44.0, 57.0 + 6.0);
    check!(bar(false, 1.0, "rep", |_| vec![]), fit_bar, 30.0, 6.0);

    let (mut s, _) = deep(false, 1.0, 100, &[1, 2, 3]);
    let events: Log = Default::default();
    let take = || std::mem::take(&mut *events.borrow_mut()).join(" ");
    let e = events.clone();
    s.ui.on_select(move |i, c, h| e.borrow_mut().push(format!("select:{i}:{}{}", c as u8, h as u8)));
    let e = events.clone();
    s.ui.on_drag(move |i, right| {
        e.borrow_mut().push(format!("{}drag:{i}", if right { "right-" } else { "" }));
    });
    let e = events.clone();
    s.ui.on_context_menu(move |i, _, _| e.borrow_mut().push(format!("menu:{i}")));
    s.ui.set_selected_count(3);
    s.draw_all();
    let y = |i: f32| 153.0 + 30.0 * (i + 0.5);
    s.drag((200.0, y(2.0)), (260.0, y(4.0)));
    assert_eq!(take(), "drag:2", "the selection stays for the drag");
    s.click(200.0, y(2.0));
    assert_eq!(take(), "select:2:00", "a click selects one of them when it is over");
    s.hold(Key::Control, |s| s.drag((200.0, y(2.0)), (260.0, y(4.0))));
    s.hold(Key::Shift, |s| s.drag((200.0, y(2.0)), (260.0, y(4.0))));
    assert_eq!(take(), "drag:2 drag:2", "Ctrl and Shift then mean copy and move");
    s.hold(Key::Control, |s| s.click(200.0, y(2.0)));
    assert_eq!(take(), "select:2:10");
    s.drag((200.0, y(5.0)), (260.0, y(6.0)));
    assert_eq!(take(), "select:5:00 drag:5");
    let right = slint::platform::PointerEventButton::Right;
    s.drag_with((200.0, y(2.0)), (260.0, y(4.0)), right);
    assert_eq!(take(), "right-drag:2", "no menu after a drag with the right button");
    s.right_click(200.0, y(2.0));
    assert_eq!(take(), "menu:2");
    println!("ticks and drags: all checks passed");
}

/// Arrow up on the first row, and the way back.
fn here_checks() {
    macro_rules! check {
        ($stage:expr, $fit:ident, $hint:expr) => {{
            let mut s = $stage;
            let events: Log = Default::default();
            let log = || {
                let events = events.clone();
                move |s: String| events.borrow_mut().push(s)
            };
            let take = || std::mem::take(&mut *events.borrow_mut()).join(" ");
            let folder = Rc::new(Cell::new(false));
            let (e, there) = (log(), folder.clone());
            s.ui.on_here_wanted(move || {
                e("up".into());
                there.get()
            });
            let e = log();
            s.ui.on_here_left(move || e("left".into()));
            let e = log();
            s.ui.on_selection_changed(move |i| e(format!("row:{i}")));
            let e = log();
            s.ui.on_query_changed(move |t| e(format!("query:{t}")));
            let e = log();
            s.ui.on_activate(move |i, _| e(format!("activate:{i}")));
            let e = log();
            s.ui.on_dismissed(move || e("dismissed".into()));
            s.ui.set_rows(model(files("", None, 4)));
            s.ui.invoke_results_updated(0);
            $fit(&mut s);
            s.draw_all();
            s.key(Key::UpArrow);
            assert_eq!(take(), "up row:3", "no folder: the last row, as ever");
            folder.set(true);
            s.key(Key::UpArrow);
            assert_eq!(take(), "row:2", "only from the first row");
            s.ui.invoke_results_updated(0);
            s.key(Key::UpArrow);
            assert_eq!(take(), "up", "Rust shows the rows");
            // Two actions above the four results, the best one selected.
            let mut rows = here_actions("D:");
            rows.truncate(2);
            rows.extend(files("", None, 4));
            s.ui.set_rows(model(rows));
            s.ui.set_here(2);
            s.ui.invoke_results_updated(1);
            $fit(&mut s);
            s.key(Key::UpArrow);
            s.key(Key::UpArrow);
            s.key(Key::Return);
            assert_eq!(take(), "row:0 row:0 activate:0", "it stays at the top one");
            s.key(Key::DownArrow);
            assert_eq!(take(), "row:1");
            s.key(Key::DownArrow);
            assert_eq!(take(), "left", "back to the results");
            s.key(Key::Escape);
            assert_eq!(take(), "left", "Esc too, and the text and the window stay");
            s.key("x");
            assert!(take().starts_with("query:"), "typing goes on in the field");
            // The menu closes first.
            s.ui.set_actions(model(here_menu()));
            s.key(Key::RightArrow);
            assert!(s.ui.get_actions_open());
            s.key(Key::Escape);
            assert!(!s.ui.get_actions_open());
            assert_eq!(take(), "");
            // As before: ticks, and the text of a prompt.
            s.ui.set_here(0);
            s.ui.set_rows(model(files("", None, 4)));
            s.ui.invoke_results_updated(0);
            s.chord(Key::Shift, Key::UpArrow);
            assert!(!take().contains("up"), "Shift selects");
            s.ui.invoke_results_updated(0);
            s.chord(Key::Control, Key::UpArrow);
            assert!(!take().contains("up"), "Ctrl moves without a change");
            s.ui.invoke_results_updated(0);
            s.ui.set_ticked(2);
            s.key(Key::UpArrow);
            assert!(!take().contains("up"), "not with selected rows");
            s.ui.set_ticked(0);
            // The hint is there on the first row only.
            s.ui.invoke_results_updated(0);
            $fit(&mut s);
            let without = s.picture();
            s.ui.set_here_hint("Terminal here".into());
            assert!(s.picture() != without);
            let (x, y): (f32, f32) = $hint(&s);
            s.click(x, y);
            assert_eq!(take(), "up", "a click does the same");
            s.key("y");
            assert!(take().starts_with("query:"), "and the field keeps the keys");
            s.ui.set_ticked(1);
            s.draw_all();
            s.click(x, y);
            s.ui.set_ticked(0);
            s.key(Key::DownArrow);
            s.draw_all();
            take();
            s.click(x, y);
            assert_eq!(take(), "", "no hint further down");
            // Nothing was found.
            s.ui.set_here_hint("".into());
            s.ui.set_rows(model(vec![]));
            s.ui.invoke_results_updated(0);
            $fit(&mut s);
            s.key(Key::UpArrow);
            assert_eq!(take(), "up", "also without results");
        }};
    }
    check!(launcher(false, 1.0, "rep"), fit, |_: &Stage<LauncherWindow>| (580.0, 28.0));
    check!(bar(false, 1.0, "rep", |_| vec![]), fit_bar, |s: &Stage<ExplorerBar>| {
        (330.0, s.ui.get_wanted_height() - 22.0)
    });

    // In the bar without a text there is nothing to go back to.
    let mut s = bar(false, 1.0, "", |_| vec![]);
    let events: Log = Default::default();
    let e = events.clone();
    s.ui.on_dismissed(move || e.borrow_mut().push("dismissed".into()));
    s.ui.set_rows(model(vec![here_row("Northwind", IconName::None, "D:")]));
    s.ui.set_here(1);
    s.ui.invoke_results_updated(0);
    fit_bar(&mut s);
    s.key(Key::Escape);
    assert_eq!(*events.borrow(), ["dismissed"]);
    println!("this folder: all checks passed");
}

fn folders() -> Vec<SharedString> {
    ["D:\\Projects\\Northwind", "E:\\Backup\\2026", "Choose a folder…"].map(Into::into).to_vec()
}

fn update_message(dark: bool, scale: f32) -> Stage<UpdateMessage> {
    let mut s = Stage::new(UpdateMessage::new(), scale);
    theme(&s.ui, dark);
    s.ui.set_heading("Fynder 0.4.0 is ready".into());
    s.ui.set_detail("Update now, or go on: it installs by itself when you are away from the PC.".into());
    s.resize(372.0, 200.0);
    s.draw();
    let height = s.ui.get_content_height();
    s.resize(372.0, height);
    s
}

fn update_message_states(dir: &Path) {
    for (dark, name) in [(false, "light"), (true, "dark"), (false, "contrast")] {
        let mut s = update_message(dark, 2.0);
        s.ui.global::<Theme>().set_high_contrast(name == "contrast");
        s.save(dir, &format!("update-message-{name}@2"));
    }
    let events: Log = Default::default();
    let mut s = update_message(false, 1.0);
    let e = events.clone();
    s.ui.on_update(move || e.borrow_mut().push("update".into()));
    let e = events.clone();
    s.ui.on_later(move || e.borrow_mut().push("later".into()));
    s.draw_all();
    let y = s.ui.get_content_height() - 30.0;
    s.click(60.0, y);
    s.click(330.0, y);
    assert_eq!(events.borrow().join(" "), "update later");
    println!("update message: all checks passed");
}

const PAGES: [&str; 9] =
    ["general", "search", "hotkeys", "explorer", "indexing", "commands", "appearance", "privacy", "about"];

fn settings_states(dir: &Path) {
    for (dark, name) in [(false, "light"), (true, "dark")] {
        let mut s = Stage::new(SettingsWindow::new(), 1.0);
        theme(&s.ui, dark);
        fill_settings(&s.ui);
        for (i, page) in PAGES.iter().enumerate() {
            s.ui.set_page(i as i32);
            slint::platform::update_timers_and_animations();
            s.resize(820.0, if i == 4 { 820.0 } else { 600.0 });
            s.save(dir, &format!("settings-{page}-{name}"));
        }
    }
    filter_states(dir);
    update_states(dir);
    about_states(dir);
    let mut w = Stage::new(WidgetWindow::new(), 2.0);
    w.resize(240.0, 40.0);
    w.save(dir, "widget-light@2");
}

/// The whole About page, its smallest window and the largest text.
fn about_states(dir: &Path) {
    for (dark, name) in [(false, "light"), (true, "dark"), (false, "contrast")] {
        let page = |scale, text: f32, width, height| {
            let mut s = Stage::new(SettingsWindow::new(), scale);
            theme(&s.ui, dark);
            s.ui.global::<Theme>().set_high_contrast(name == "contrast");
            s.ui.global::<Theme>().set_font_scale(text);
            fill_settings(&s.ui);
            s.ui.set_page(8);
            s.ui.set_fact_items("1,284,032".into());
            s.ui.set_fact_index("96.4 MB".into());
            s.ui.set_fact_memory("38.2 MB".into());
            s.ui.set_fact_search("2 ms".into());
            slint::platform::update_timers_and_animations();
            s.resize(width, height);
            s.draw_all();
            s
        };
        page(1.0, 1.0, 820.0, 900.0).save(dir, &format!("about-full-{name}"));
        page(2.0, 1.0, 820.0, 900.0).save(dir, &format!("about-full-{name}@2"));
        page(1.0, 1.0, 700.0, 420.0).save(dir, &format!("about-small-{name}"));
        page(1.0, 1.3, 700.0, 1080.0).save(dir, &format!("about-text-130-{name}"));
    }
}

/// The custom filters at the end of the Search page: the list, then the editor refusing an entry.
fn filter_states(dir: &Path) {
    for (dark, name) in [(false, "light"), (true, "dark")] {
        for scale in [1.0, 2.0] {
            let mut s = Stage::new(SettingsWindow::new(), scale);
            theme(&s.ui, dark);
            fill_settings(&s.ui);
            s.ui.on_filter_saved(|_, _, _| "This keyword is a built-in filter".into());
            s.ui.set_page(1);
            slint::platform::update_timers_and_animations();
            s.resize(820.0, 820.0);
            s.save(dir, &format!("settings-filters-{name}@{scale}"));
            s.resize(820.0, 600.0);
            s.draw_all();
            // "Add filter", under the two filters.
            s.click(281.0, 537.0);
            s.key("doc");
            s.key(Key::Return);
            s.save(dir, &format!("settings-filter-editor-{name}@{scale}"));
        }
        // "Edit" of the first filter.
        let mut s = Stage::new(SettingsWindow::new(), 1.0);
        theme(&s.ui, dark);
        fill_settings(&s.ui);
        s.ui.set_page(1);
        slint::platform::update_timers_and_animations();
        s.resize(820.0, 600.0);
        s.draw_all();
        s.click(747.0, 446.0);
        s.save(dir, &format!("settings-filter-edit-{name}"));
        // No filters yet, then a new one saved without extensions.
        let mut s = Stage::new(SettingsWindow::new(), 1.0);
        theme(&s.ui, dark);
        fill_settings(&s.ui);
        s.ui.set_filters(model(vec![]));
        s.ui.on_filter_saved(|_, _, _| "Enter at least one extension, such as rs;toml".into());
        s.ui.set_page(1);
        slint::platform::update_timers_and_animations();
        s.resize(820.0, 600.0);
        s.save(dir, &format!("settings-filters-empty-{name}"));
        s.click(281.0, 469.0);
        s.key("src");
        s.key(Key::Return);
        s.save(dir, &format!("settings-filters-empty-editor-{name}"));
    }
}

/// The updates on the About page, and the line of the launcher while a version is ready.
fn update_states(dir: &Path) {
    let states = [
        ("ready", "Fynder 0.2.0 is ready", "Windows asks for permission.", "Update now", true, true),
        ("checking", "Checking for a new version", "", "Check now", false, true),
        (
            "other",
            "Fynder 0.2.0 is available",
            "This copy was not installed by Setup. Get the new version from its page.",
            "Check now",
            true,
            false,
        ),
        ("failed", "The update check failed", "no connection to the server.", "Check now", true, true),
    ];
    for (dark, name) in [(false, "light"), (true, "dark")] {
        for (state, status, detail, button, enabled, itself) in states {
            let mut s = Stage::new(SettingsWindow::new(), 1.0);
            theme(&s.ui, dark);
            fill_settings(&s.ui);
            s.ui.set_version("0.1.0".into());
            s.ui.set_update_status(status.into());
            s.ui.set_update_detail(detail.into());
            s.ui.set_update_button(button.into());
            s.ui.set_update_enabled(enabled);
            s.ui.set_updates_itself(itself);
            s.ui.set_page(8);
            slint::platform::update_timers_and_animations();
            s.resize(820.0, 600.0);
            s.save(dir, &format!("about-{state}-{name}"));
        }
        for scale in [1.0, 2.0] {
            let mut s = launcher(dark, scale, "report");
            s.ui.set_update("Update now to 0.2.0".into());
            set_rows(&mut s, files("report", None, 4));
            s.save(dir, &format!("launcher-update-{name}@{scale}"));
        }
        // Nothing typed, and while Ctrl shows what it can do.
        let mut s = launcher(dark, 1.0, "");
        s.ui.set_update("Update now to 0.2.0".into());
        set_rows(&mut s, files("", None, 8));
        s.save(dir, &format!("launcher-update-empty-{name}"));
        s.hold_ctrl();
        fit(&mut s);
        s.save(dir, &format!("launcher-update-ctrl-{name}"));
    }
}

type Log = Rc<RefCell<Vec<String>>>;

fn keyboard_checks() {
    let events: Log = Default::default();
    let log = || {
        let events = events.clone();
        move |s: String| events.borrow_mut().push(s)
    };
    let take = || std::mem::take(&mut *events.borrow_mut()).join(" ");

    // Ctrl shows its keys in the next frame and takes them away in the one after it is let go. AltGr, which
    // arrives as Ctrl and Alt, shows nothing.
    let mut s = launcher(false, 1.0, "report");
    set_rows(&mut s, files("report", None, 6));
    let before = s.picture();
    s.hold_ctrl();
    assert!(s.picture() != before, "the keys are there at once");
    s.release(Key::Control);
    assert!(s.picture() == before, "and gone at once");
    s.hold_ctrl();
    s.window.dispatch_event(WindowEvent::KeyPressed { text: Key::AltGr.into() });
    assert!(s.picture() == before, "AltGr shows nothing");
    s.release(Key::AltGr);
    s.release(Key::Control);

    // Ctrl+U takes the line about a ready update, and nothing without one.
    let mut s = launcher(false, 1.0, "");
    set_rows(&mut s, files("", None, 3));
    let e = log();
    s.ui.on_update_chosen(move || e("update".into()));
    s.chord(Key::Control, "u");
    assert_eq!(take(), "");
    s.ui.set_update("Update now to 0.2.0".into());
    s.chord(Key::Control, "u");
    assert_eq!(take(), "update");

    let mut s = launcher(false, 1.0, "");
    set_rows(&mut s, files("", None, 12));
    let e = log();
    s.ui.on_query_changed(move |t| e(format!("query:{t}")));
    let e = log();
    s.ui.on_activate(move |i, m| e(format!("activate:{i}:{}{}", m.ctrl as u8, m.shift as u8)));
    let e = log();
    s.ui.on_dismissed(move || e("dismissed".into()));
    let e = log();
    s.ui.on_action_chosen(move |i, id| e(format!("action:{i}:{id}")));
    let e = log();
    s.ui.on_complete(move |i| e(format!("complete:{i}")));
    let e = log();
    s.ui.on_scope_removed(move || e("scope-removed".into()));
    let e = log();
    s.ui.on_shortcut(move |i, id| e(format!("shortcut:{i}:{id}")));
    s.ui.set_actions(model(actions()));

    s.key("r");
    s.key("e");
    assert_eq!(take(), "query:r query:re");
    s.key(Key::DownArrow);
    s.key(Key::DownArrow);
    assert_eq!(s.ui.get_selected(), 2);
    s.chord(Key::Control, "p");
    assert_eq!(s.ui.get_selected(), 1);
    s.key(Key::PageDown);
    assert_eq!(s.ui.get_selected(), 9);
    s.key(Key::PageDown);
    assert_eq!(s.ui.get_selected(), 11);
    s.key(Key::DownArrow);
    assert_eq!(s.ui.get_selected(), 0, "a single step wraps");
    s.key(Key::Return);
    s.chord(Key::Control, Key::Return);
    s.chord(Key::Shift, Key::Return);
    s.chord(Key::Control, "3");
    s.key(Key::Tab);
    assert_eq!(take(), "activate:0:00 activate:0:10 activate:0:01 activate:2:00 complete:0");
    s.draw();
    s.key(Key::RightArrow);
    assert!(s.ui.get_actions_open(), "right arrow at the end of the text opens the actions");
    s.key(Key::DownArrow);
    s.key(Key::Return);
    assert_eq!(take(), "action:0:reveal");
    s.chord(Key::Control, "o");
    s.key("p");
    assert!(!s.ui.get_actions_open(), "typing leaves the actions");
    assert_eq!(take(), "query:rep");
    s.key(Key::Home);
    s.draw();
    s.key(Key::RightArrow);
    assert!(!s.ui.get_actions_open(), "right arrow inside the text moves the cursor");
    s.chord(Key::Control, "o");
    for _ in 0..3 {
        s.key(Key::Escape);
    }
    assert_eq!(take(), "query: dismissed", "Esc: menu, query, close");
    s.ui.set_actions_title("Clear?".into());
    s.ui.invoke_show_actions();
    s.key(Key::Return);
    assert_eq!(take(), "action:0:open", "show-actions starts at the first item");
    s.ui.set_scope("E:".into());
    s.key(Key::Backspace);
    assert_eq!(take(), "scope-removed");
    s.key(Key::Escape);
    assert_eq!(take(), "scope-removed", "Esc leaves the drive before it closes the window");
    s.ui.set_places_open(true);
    s.key(Key::Escape);
    assert_eq!(take(), "dismissed", "Places close at once");
    s.ui.set_places_open(false);
    s.ui.set_scope("".into());
    s.key(Key::F2);
    s.chord(Key::Control, "t");
    assert_eq!(take(), "shortcut:0:rename shortcut:0:terminal");
    fit(&mut s);
    s.draw();
    s.click(300.0, 57.0 + 6.0 + 44.0 + 20.0);
    assert_eq!(take(), "activate:1:00");
    s.click(150.0, 57.0 + 6.0 + 44.0 + 12.0);
    assert_eq!(take(), "activate:1:00", "the highlighted name does not swallow the click");
    s.key("x");
    assert_eq!(take(), "query:x", "a click does not take the focus from the text field");
    s.ui.set_rows(model(vec![]));
    s.ui.invoke_results_updated(0);
    s.key(Key::Return);
    assert_eq!(take(), "activate:0:00", "Enter is reported before there are results");

    let (mut s, rows) = deep(false, 1.0, 12_408, &[]);
    let e = log();
    s.ui.on_select(move |i, c, sh| e(format!("select:{i}:{}{}", c as u8, sh as u8)));
    let e = log();
    s.ui.on_select_all(move || e("all".into()));
    let e = log();
    s.ui.on_command(move |c| e(c.into()));
    s.chord(Key::Control, "a");
    assert_eq!(take(), "", "Ctrl+A selects text while typing");
    s.key(Key::DownArrow);
    s.chord(Key::Shift, Key::DownArrow);
    s.chord(Key::Control, "a");
    s.chord(Key::Control, "c");
    s.key(Key::Delete);
    s.key(Key::End);
    assert_eq!(take(), "select:0:00 select:1:01 all copy delete select:12407:00");
    s.draw();
    rows.reads.set(0);
    s.key(Key::Home);
    s.draw();
    assert!(rows.reads.get() < 400, "only visible rows are read, got {}", rows.reads.get());
    let reads = rows.reads.get();
    assert_eq!(take(), "select:0:00");
    s.draw();
    s.click(100.0, 199.0);
    assert_eq!(take(), "select:1:00", "a click on the highlighted name selects the row");
    s.ui.set_always_boxes(true);
    s.draw_all();
    s.click(20.0, 199.0);
    assert_eq!(take(), "select:1:10", "a click on the box ticks the row beside the others");
    // As in Explorer: Ctrl walks without selecting, Ctrl+Space ticks, Shift extends.
    s.chord(Key::Control, Key::DownArrow);
    s.chord(Key::Control, Key::DownArrow);
    assert_eq!((take(), s.ui.get_current()), (String::new(), 3));
    s.chord(Key::Control, " ");
    s.chord(Key::Shift, Key::DownArrow);
    s.chord(Key::Shift, Key::DownArrow);
    s.chord(Key::Control, "n");
    assert_eq!(take(), "select:3:10 select:4:01 select:5:01 select:6:00");
    let e = log();
    s.ui.on_select_none(move || e("none".into()));
    s.draw_all();
    s.click(20.0, 139.0);
    s.ui.set_selected_count(12_408);
    s.draw_all();
    s.click(20.0, 139.0);
    assert_eq!(take(), "all none", "the box above the names");
    let e = log();
    s.ui.on_menu_wanted(move |id| e(format!("menu:{id}")));
    let e = log();
    s.ui.on_menu_chosen(move |id, i| e(format!("chosen:{id}:{i}")));
    s.chord(Key::Alt, "c");
    s.chord(Key::Alt, "m");
    s.chord(Key::Alt, "g");
    s.chord(Key::Alt, "t");
    assert_eq!(take(), "menu:copy-to menu:move-to tag", "no list of tags without tags");
    s.ui.set_menu_items(model(folders()));
    s.ui.invoke_open_menu("move-to".into(), -1);
    s.key(Key::DownArrow);
    s.key(Key::Return);
    assert_eq!((take().as_str(), s.ui.get_menu().as_str()), ("chosen:move-to:1", ""));
    s.ui.invoke_open_menu("copy-to".into(), -1);
    s.key(Key::Escape);
    assert_eq!((take().as_str(), s.ui.get_menu().as_str()), ("", ""), "Esc closes only the list");
    s.ui.invoke_set_query("report".into(), false);
    s.ui.set_list_active(false);
    s.ui.set_selected_count(0);
    s.chord(Key::Control, " ");
    assert_eq!(take(), "select:6:10", "also while typing");
    assert!(s.ui.get_list_active());
    println!("keyboard: all checks passed; Home from row 12,407 made {} row reads", reads);
}

/// Ctrl+B, Ctrl+D and Alt+Up/Down in both search windows.
fn places_checks() {
    macro_rules! check {
        ($stage:expr) => {{
            let mut s = $stage;
            s.resize(640.0, 480.0);
            let events: Log = Default::default();
            let log = || {
                let events = events.clone();
                move |s: String| events.borrow_mut().push(s)
            };
            let take = || std::mem::take(&mut *events.borrow_mut()).join(" ");
            s.ui.set_rows(model(places("", None)));
            s.ui.invoke_results_updated(0);
            s.ui.set_actions(model(favorite_actions()));
            let e = log();
            s.ui.on_places(move || e("places".into()));
            let e = log();
            s.ui.on_favorite(move |i| e(format!("favorite:{i}")));
            let e = log();
            s.ui.on_move_row(move |i, by| e(format!("move:{i}:{by}")));
            let e = log();
            s.ui.on_query_changed(move |t| e(format!("query:{t}")));
            s.chord(Key::Control, "b");
            s.key(Key::DownArrow);
            s.chord(Key::Control, "d");
            assert_eq!(take(), "places favorite:1");
            s.chord(Key::Alt, Key::UpArrow);
            s.chord(Key::Alt, Key::DownArrow);
            assert_eq!(take(), "move:1:-1 move:1:1");
            assert_eq!(s.ui.get_selected(), 1, "Rust moves the selection with the row");
            s.chord(Key::Control, "o");
            assert!(s.ui.get_actions_open());
            s.chord(Key::Control, "d");
            assert_eq!(take(), "", "the action panel has the keyboard");
            s.key(Key::Escape);
            s.ui.set_actions(model(Vec::new()));
            s.chord(Key::Control, "o");
            assert!(!s.ui.get_actions_open(), "an empty panel stays closed");
            s.ui.set_rows(model(Vec::new()));
            s.ui.invoke_results_updated(0);
            s.chord(Key::Control, "d");
            s.chord(Key::Alt, Key::UpArrow);
            assert_eq!(take(), "", "nothing to work on");
            s.chord(Key::Control, "b");
            assert_eq!(take(), "places");

            // A renewed list stays where it is, another one starts at the top.
            s.resize(640.0, 300.0);
            s.ui.set_max_rows(4);
            s.ui.set_rows(model(many_drives(None)));
            s.ui.invoke_results_updated(0);
            let top = s.picture();
            for _ in 0..12 {
                s.key(Key::DownArrow);
            }
            for _ in 0..2 {
                s.key(Key::UpArrow);
            }
            let scrolled = s.picture();
            assert!(scrolled != top);
            s.ui.set_rows(model(many_drives(None)));
            s.ui.invoke_results_renewed(10);
            assert!(s.picture() == scrolled, "the list jumped");
            s.ui.invoke_results_updated(0);
            assert!(s.picture() == top);
            s.draw();
        }};
    }
    check!(launcher(false, 1.0, ""));
    check!(bar(false, 1.0, "", |_| vec![]));
    println!("places checks passed");
}

/// "Modified" in deep search: Ctrl+M, the arrows and Enter; the focus never leaves the field.
fn date_checks() {
    let events: Log = Default::default();
    let take = || std::mem::take(&mut *events.borrow_mut()).join(" ");
    let (mut s, _) = deep(false, 1.0, 100, &[1]);
    let e = events.clone();
    s.ui.on_date_chosen(move |i| e.borrow_mut().push(format!("date:{i}")));
    let e = events.clone();
    s.ui.on_query_changed(move |t| e.borrow_mut().push(format!("query:{t}")));
    let e = events.clone();
    s.ui.on_select(move |i, _, _| e.borrow_mut().push(format!("select:{i}")));
    let e = events.clone();
    s.ui.on_dismissed(move || e.borrow_mut().push("dismissed".into()));

    s.chord(Key::Control, "m");
    assert!(s.ui.get_date_open());
    s.key(Key::DownArrow);
    s.key(Key::DownArrow);
    s.key(Key::Return);
    assert_eq!(take(), "date:2", "the table below does not move");
    assert!(!s.ui.get_date_open());
    s.chord(Key::Control, "m");
    for _ in 0..9 {
        s.key(Key::DownArrow);
    }
    s.key(Key::Return);
    assert_eq!(take(), "date:4", "the list stops at its end");
    s.chord(Key::Control, "m");
    s.key(Key::Escape);
    assert!(!s.ui.get_date_open());
    s.chord(Key::Control, "m");
    s.chord(Key::Control, "m");
    assert!(!s.ui.get_date_open());
    assert_eq!(take(), "", "Esc and Ctrl+M only close");
    s.chord(Key::Control, "m");
    s.key("x");
    assert!(!s.ui.get_date_open());
    assert_eq!(take(), "query:reportx", "typing closes the list and goes on");
    // A press beside the open list only closes it.
    s.chord(Key::Control, "m");
    s.draw_all();
    s.click(200.0, 300.0);
    assert!(!s.ui.get_date_open());
    assert_eq!(take(), "");
    println!("date filter: all checks passed");
}

/// The link and the buttons of the About page are reached with Tab.
fn about_checks(dir: &Path) {
    let events: Log = Default::default();
    let take = || std::mem::take(&mut *events.borrow_mut()).join(" ");
    let mut s = Stage::new(SettingsWindow::new(), 1.0);
    fill_settings(&s.ui);
    s.ui.set_page(8);
    slint::platform::update_timers_and_animations();
    s.resize(820.0, 900.0);
    s.draw_all();
    let e = events.clone();
    s.ui.on_open_website(move || e.borrow_mut().push("website".into()));
    let e = events.clone();
    s.ui.on_open_changelog(move || e.borrow_mut().push("changelog".into()));
    let e = events.clone();
    s.ui.on_open_studio(move || e.borrow_mut().push("studio".into()));
    for _ in 0..6 {
        s.key(Key::Tab);
        if take().is_empty() {
            s.draw_all();
        }
    }
    s.save(dir, "about-link-focus-light");
    s.key(Key::Return);
    assert_eq!(take(), "studio");
    for _ in 0..4 {
        s.key(Key::Backtab);
    }
    s.key(Key::Return);
    assert_eq!(take(), "changelog");
    println!("about: all checks passed");
}

fn prompt_checks() {
    let events: Log = Default::default();
    let take = || std::mem::take(&mut *events.borrow_mut()).join(" ");
    let (s, _) = deep(false, 1.0, 100, &[1]);
    let e = events.clone();
    s.ui.on_prompt_accepted(move |t| e.borrow_mut().push(format!("accepted:{t}")));
    let e = events.clone();
    s.ui.on_prompt_cancelled(move || e.borrow_mut().push("cancelled".into()));
    let e = events.clone();
    s.ui.on_query_changed(move |t| e.borrow_mut().push(format!("query:{t}")));
    let e = events.clone();
    s.ui.on_select(move |i, _, _| e.borrow_mut().push(format!("select:{i}")));

    s.ui.set_prompt(rename_prompt());
    s.ui.invoke_open_prompt("Quarterly report Q3.docx".into(), 19);
    s.key("n");
    s.key(Key::DownArrow);
    s.key(Key::Return);
    assert_eq!(take(), "accepted:n.docx", "typing replaces the name and keeps the extension");
    s.click(100.0, 200.0);
    assert_eq!(take(), "", "the table below does not react");
    s.key(Key::Tab);
    s.key(Key::Tab);
    s.key(Key::Return);
    assert_eq!(take(), "cancelled", "Tab goes through the buttons");
    s.key("x");
    assert_eq!(take(), "query:reportx", "the focus is back in the query");

    s.ui.set_prompt(delete_prompt());
    s.ui.invoke_open_prompt("".into(), 0);
    s.key(Key::Return);
    assert_eq!(take(), "cancelled", "Enter must not delete");
    s.ui.invoke_open_prompt("".into(), 0);
    s.key(Key::Backtab);
    s.key(Key::Return);
    assert_eq!(take(), "accepted:");
    s.key(Key::Escape);
    assert_eq!(take(), "cancelled");
    println!("prompt: all checks passed");

    // The window that renames several.
    let (s, _) = deep(false, 1.0, 100, &[1, 2]);
    let e = events.clone();
    s.ui.on_command(move |c| e.borrow_mut().push(c.into()));
    let e = events.clone();
    s.ui.on_menu_wanted(move |id| e.borrow_mut().push(format!("menu:{id}")));
    s.chord(Key::Control, "z");
    assert_eq!(take(), "", "while typing, Ctrl+Z is for the text");
    s.ui.set_list_active(true);
    s.chord(Key::Control, "z");
    s.chord(Key::Control, "b");
    s.chord(Key::Alt, "b");
    s.chord(Key::Alt, "e");
    s.key(Key::F2);
    assert_eq!(take(), "undo basket-show basket menu:export rename");
    s.ui.invoke_set_query("".into(), false);
    s.ui.set_basket_on(true);
    s.key(Key::Escape);
    assert_eq!(take(), "basket-show", "Esc leaves the basket before it closes the window");

    let e = events.clone();
    s.ui.on_names_edited(move |m, a, b, c| e.borrow_mut().push(format!("names:{m}:{a}:{b}:{c}")));
    let e = events.clone();
    s.ui.on_names_accepted(move || e.borrow_mut().push("renamed".into()));
    let e = events.clone();
    s.ui.on_names_cancelled(move || e.borrow_mut().push("left".into()));
    let e = events.clone();
    s.ui.on_query_changed(move |t| e.borrow_mut().push(format!("query:{t}")));
    s.ui.invoke_open_names();
    assert_eq!(take(), "names:0:::0");
    s.key("a");
    s.key(Key::Tab);
    s.key("b");
    assert_eq!(take(), "names:0:a::0 names:0:a:b:0");
    s.key(Key::Return);
    s.key(Key::Tab);
    s.key(Key::Return);
    assert_eq!(take(), "left", "without new names Tab goes to Cancel, and Enter does nothing before");
    assert!(!s.ui.get_names_open());
    s.ui.invoke_open_names();
    s.ui.set_names_ready(true);
    s.key(Key::Return);
    s.key(Key::Backtab);
    s.key(Key::RightArrow);
    s.key(Key::Tab);
    s.key("x");
    s.key(Key::Tab);
    s.key("2");
    assert_eq!(take(), "names:0:::0 renamed names:1::1:0 names:1:x:1:0 names:1:x:2:0");
    s.key(Key::Tab);
    s.key(Key::Return);
    s.key(Key::Tab);
    s.key(Key::Tab);
    s.key(Key::RightArrow);
    s.key(Key::Tab);
    s.key(Key::RightArrow);
    s.key(Key::Return);
    assert_eq!(take(), "renamed names:2:x:2:0 names:2:x:2:1 renamed");
    s.key(Key::Tab);
    s.key(Key::Tab);
    s.key(Key::Return);
    assert_eq!(take(), "left", "the buttons follow the letter case");
    s.key("q");
    assert_eq!(take(), "query:q", "the focus is back in the query");
    println!("renaming several: all checks passed");
}

fn luminance(c: Color) -> f64 {
    let f = |v: u8| {
        let v = v as f64 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * f(c.red()) + 0.7152 * f(c.green()) + 0.0722 * f(c.blue())
}
fn ratio(a: Color, b: Color) -> f64 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    if a > b {
        a / b
    } else {
        b / a
    }
}
fn hex(c: Color) -> String {
    format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue())
}

/// Name, colour, the backgrounds it appears on and the least allowed ratio.
type ContrastRow<'a> = (&'a str, Color, &'a [(&'a str, Color)], f64);

/// Every text colour on every surface it is used on: at least 4.5:1 (3:1 for control outlines and
/// fills) for a range of accents, unreasonable ones included.
fn contrast_checks() {
    let ui = LauncherWindow::new().expect("window");
    let t = ui.global::<Theme>();
    let accents = [
        0x3b6ef5u32,
        0x0f7b8a,
        0x2e8540,
        0xb3541e,
        0xb8336a,
        0x6b5bd2,
        0xffd400,
        0x00ff66,
        0x111111,
        0xffffff,
    ];
    let mut failed = 0;
    for mode in ["light", "dark", "contrast"] {
        t.set_dark(mode == "dark");
        t.set_high_contrast(mode == "contrast");
        let mut worst: Vec<(String, f64, f64, String)> = Vec::new();
        for a in accents {
            t.set_accent(Color::from_argb_encoded(0xff00_0000 | a));
            let plain = [
                ("base", t.get_base()),
                ("surface", t.get_surface()),
                ("raised", t.get_raised()),
                ("hover", t.get_hover()),
            ];
            let sel = [("selection", t.get_selection())];
            let fill = [("fill", t.get_fill())];
            let control = [("control", t.get_control()), ("control-hover", t.get_control_hover())];
            let table: [ContrastRow; 15] = [
                ("text", t.get_text(), &plain, 4.5),
                ("text-dim", t.get_text_dim(), &plain, 4.5),
                ("text-accent", t.get_text_accent(), &plain, 4.5),
                ("warning", t.get_warning(), &plain, 4.5),
                ("danger", t.get_danger(), &plain, 4.5),
                ("text", t.get_text(), &control, 4.5),
                ("text-dim", t.get_text_dim(), &control, 4.5),
                ("danger", t.get_danger(), &control, 4.5),
                ("selection-text", t.get_selection_text(), &sel, 4.5),
                ("selection-text-dim", t.get_selection_text_dim(), &sel, 4.5),
                ("text-accent (match)", t.get_text_accent(), &sel, 4.5),
                ("on-fill", t.get_on_fill(), &fill, 4.5),
                ("fill (bar, progress)", t.get_fill(), &plain[..3], 3.0),
                ("outline", t.get_outline(), &plain, 3.0),
                ("success (dot)", t.get_success(), &plain[..1], 3.0),
            ];
            for (name, fg, backs, min) in table {
                // Matches have no colour of their own in contrast themes.
                if mode == "contrast" && name == "text-accent (match)" {
                    continue;
                }
                for (back_name, back) in backs {
                    let r = ratio(fg, *back);
                    let label = format!("{name} on {back_name}");
                    let colors = format!("{} on {}", hex(fg), hex(*back));
                    match worst.iter_mut().find(|w| w.0 == label) {
                        Some(w) if w.1 <= r => {}
                        Some(w) => *w = (label, r, min, colors),
                        None => worst.push((label, r, min, colors)),
                    }
                }
            }
        }
        println!("contrast, {mode}, worst of {} accents", accents.len());
        for (label, r, min, colors) in worst {
            failed += (r < min) as u32;
            println!("  {label:<34} {r:5.2}  {colors}{}", if r < min { "  TOO LOW" } else { "" });
        }
    }
    assert_eq!(failed, 0, "contrast pairs below the minimum");
}

fn median(count: usize, mut f: impl FnMut(usize) -> f64) -> f64 {
    let mut v: Vec<f64> = (0..count).map(&mut f).collect();
    v.sort_by(f64::total_cmp);
    v[count / 2]
}

fn timings() {
    for scale in [1.0, 2.0] {
        let mut s = launcher(false, scale, "report");
        let hit = hit_color(&s.ui);
        set_rows(&mut s, files("report", hit, 12));
        s.draw();
        let full = median(60, |_| s.draw_all());
        let step = median(60, |_| {
            let start = Instant::now();
            s.key(Key::DownArrow);
            s.draw();
            start.elapsed().as_secs_f64() * 1000.0
        });
        let sets: Vec<_> = ["rep", "repo", "report"].iter().map(|q| files(q, hit, 12)).collect();
        let update = median(60, |i| {
            let rows = model(sets[i % 3].clone());
            let start = Instant::now();
            s.ui.set_rows(rows);
            s.ui.invoke_results_updated(0);
            s.draw();
            start.elapsed().as_secs_f64() * 1000.0
        });
        let ctrl = median(60, |_| {
            let start = Instant::now();
            s.hold_ctrl();
            s.draw();
            let taken = start.elapsed().as_secs_f64() * 1000.0;
            s.release(Key::Control);
            s.draw();
            taken
        });
        println!("launcher x{scale}: Ctrl pressed to keys drawn {ctrl:.2} ms (median of 60)");
        println!("launcher x{scale}: full frame {full:.2} ms, selection step {step:.2} ms, new 12-row results {update:.2} ms (median of 60)");

        let (mut s, rows) = deep(false, scale, 1_000_000, &[0]);
        s.draw();
        let full = median(60, |_| s.draw_all());
        let page = median(60, |_| {
            let start = Instant::now();
            s.key(Key::PageDown);
            s.draw();
            start.elapsed().as_secs_f64() * 1000.0
        });
        println!(
            "deep search x{scale}, {} rows: full frame {full:.2} ms, page down {page:.2} ms (median of 60)",
            rows.row_count()
        );
    }
    let start = Instant::now();
    for _ in 0..10_000 {
        std::hint::black_box(highlight(
            "Quarterly report Q3.docx",
            &[(10, 16)],
            Some(Color::from_rgb_u8(1, 2, 3)),
        ));
    }
    println!("highlight(): {:.2} us per name", start.elapsed().as_secs_f64() * 100.0);
}

/// PNG with stored (uncompressed) deflate blocks: no dependency needed.
fn png(width: u32, height: u32, pixels: &[Rgb8Pixel]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(pixels.len() * 3 + height as usize);
    for line in pixels.chunks(width as usize) {
        raw.push(0);
        raw.extend(line.iter().flat_map(|p| [p.r, p.g, p.b]));
    }
    let mut z = vec![0x78, 0x01];
    let mut blocks = raw.chunks(65535).peekable();
    while let Some(b) = blocks.next() {
        z.push(blocks.peek().is_none() as u8);
        z.extend((b.len() as u16).to_le_bytes());
        z.extend((!(b.len() as u16)).to_le_bytes());
        z.extend(b);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for v in &raw {
        a = (a + *v as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend(((b << 16) | a).to_be_bytes());

    let table: Vec<u32> = (0..256u32)
        .map(|n| (0..8).fold(n, |c, _| if c & 1 == 1 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 }))
        .collect();
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        out.extend((data.len() as u32).to_be_bytes());
        let body = out.len();
        out.extend(kind);
        out.extend(data);
        let crc = out[body..].iter().fold(!0u32, |c, v| table[((c ^ *v as u32) & 255) as usize] ^ (c >> 8));
        out.extend((!crc).to_be_bytes());
    };
    let mut head = Vec::new();
    head.extend(width.to_be_bytes());
    head.extend(height.to_be_bytes());
    head.extend([8, 2, 0, 0, 0]);
    chunk(b"IHDR", &head);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(dir) = args.iter().find(|a| !a.starts_with("--")).map(PathBuf::from) else {
        eprintln!("usage: render_ui <output folder> [--time-only]");
        std::process::exit(2);
    };
    std::fs::create_dir_all(&dir).expect("create output folder");
    slint::platform::set_platform(Box::new(Offscreen)).expect("first platform");
    if !args.iter().any(|a| a == "--time-only") {
        launcher_states(&dir);
        places_states(&dir);
        bar_states(&dir);
        deep_states(&dir);
        selection_states(&dir);
        tick_states(&dir);
        tick_checks();
        tidy_states(&dir);
        tidy_checks();
        here_states(&dir);
        here_checks();
        update_message_states(&dir);
        settings_states(&dir);
        contrast_checks();
        keyboard_checks();
        places_checks();
        prompt_checks();
        date_checks();
        about_checks(&dir);
    }
    timings();
}
