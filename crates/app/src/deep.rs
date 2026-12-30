//! Deep search: the full result table. Owner: SF-13b.
mod actions;
mod export;
mod model;
mod names;
mod query;
mod remove;
mod selection;
mod stats;
mod tidy;

use index_engine::SortKey;
use search_core::cancel::CancelSource;
use search_core::{CancelToken, RecordRef, StableId};
use slint::winit_030::WinitWindowAccessor;
use slint::{
    CloseRequestResponse, ComponentHandle, LogicalSize, Model, ModelRc, PhysicalPosition, Timer, TimerMode,
    VecModel,
};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows_platform::input::window;
use windows_platform::shell::icons::IconKey;

use self::model::Rows;
use self::query::{Answer, Chip, Counts, Keep, Reply, Saved, Worker};
use crate::app::{on_ui, Look};
use crate::core::Core;
use crate::overlay::hwnd_of;
use crate::search::{Fix, Message};
use crate::{
    format, preview, ChartBar, Column, DeepSearchWindow, Filter, IconName, Modifiers, Notice, Preview,
    Status, StatusKind, Theme,
};

/// Logical size of a window that has not been resized yet.
const SIZE: (f32, f32) = (1000.0, 640.0);
/// The list follows changes of the index at most this often.
const REFRESH: Duration = Duration::from_millis(700);
/// Selected rows that are found again in a new list, unless all are selected.
const KEEP_MAX: usize = 10_000;
/// Above this the selection summary has no total size.
const SIZE_MAX: usize = 100_000;
/// Up to here the size is added up at once, above on a worker.
const SIZE_INLINE: usize = 500;

#[derive(Default)]
struct State {
    chips: Vec<(String, Chip, bool)>,
    active: usize,
    /// The choice of "Modified", 0 for any time.
    age: usize,
    saved: Vec<Saved>,
    /// The file of saved searches could not be read, so `saved` is not all of them.
    saved_unread: bool,
    scope: Option<String>,
    /// The tag chosen under "Tag".
    tag: Option<String>,
    /// Only what is in the basket is shown.
    basket: bool,
    /// Hidden items are shown until the window closes: Ctrl+H.
    hidden: bool,
    /// The folder that files are brought to.
    gather: Option<PathBuf>,
    /// Items to select in the next list, from the launcher.
    carry: Vec<StableId>,
    names: Option<actions::Names>,
    /// What the open list offers: tags, or folders after "Choose a folder…".
    menu: Vec<String>,
    /// The folders behind the entries of "Look in". `None`: everywhere.
    places: Vec<Option<String>>,
    sort: SortKey,
    descending: bool,
    /// The order of the rows on screen, which the headers show. See `query::order`.
    shown: (SortKey, bool),
    /// Number of the newest request.
    asked: u64,
    /// A request is under way.
    running: bool,
    /// The request under way is for a new question: the rows on screen belong to the old one.
    typing: bool,
    /// Enter pressed while `typing`.
    waiting: Option<Modifiers>,
    /// Counts selection changes, so that a refresh does not undo one made while it ran.
    selections: u64,
    selections_asked: u64,
    ran: Option<Instant>,
    /// What the last search cost.
    cost: Duration,
    stale: bool,
    indexing: bool,
    message: Message,
    /// What the list on screen is made of, if it shows duplicates. Not that of `tidy`, which can be ahead
    /// of the list or gone before it.
    listed: Option<Arc<tidy::Found>>,
    previews: u64,
    ask: Option<actions::Ask>,
    ask_number: u64,
    /// Duplicates, empty files or empty folders are looked for, or shown.
    tidy: Option<Tidy>,
    /// What the chart shows.
    chart: stats::Stats,
    menu_open: bool,
    /// Items are being deleted. True inside: stop.
    removing: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Logical size from the last time the window was open.
    size: Option<(f32, f32)>,
    /// Where it was then, in pixels of the desktop.
    at: Option<(i32, i32)>,
    maximized: bool,
}

struct Tidy {
    job: tidy::Job,
    /// `None` while they are looked for.
    found: Option<Arc<tidy::Found>>,
}

/// What a new window takes over from the one before.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    size: Option<(f32, f32)>,
    at: Option<(i32, i32)>,
    maximized: bool,
    preview: bool,
    /// Widths of folder, size, modified and type.
    columns: [f32; 4],
}

/// Remembers the window for the next start of Fynder.
const VIEW_FILE: &str = "deep-search-window.txt";

impl View {
    /// One line of numbers. Anything odd is like no file: the window opens in its usual size.
    fn parse(text: &str) -> Option<View> {
        let n: Vec<f32> = text.split_whitespace().map(|w| w.parse().ok()).collect::<Option<_>>()?;
        let &[width, height, x, y, maximized, preview, ref columns @ ..] = n.as_slice() else { return None };
        let columns: [f32; 4] = columns.try_into().ok()?;
        let sane = |v: f32| (30.0..=4_000.0).contains(&v);
        let fits = (640.0..=20_000.0).contains(&width) && (320.0..=20_000.0).contains(&height);
        let near = |v: f32| v.abs() <= 100_000.0;
        (fits && near(x) && near(y) && columns.iter().all(|c| sane(*c))).then_some(View {
            size: Some((width, height)),
            at: Some((x as i32, y as i32)),
            maximized: maximized != 0.0,
            preview: preview != 0.0,
            columns,
        })
    }

    fn line(&self) -> Option<String> {
        let ((width, height), (x, y)) = (self.size?, self.at?);
        let [a, b, c, d] = self.columns;
        let (maximized, preview) = (u8::from(self.maximized), u8::from(self.preview));
        Some(format!("{width} {height} {x} {y} {maximized} {preview} {a} {b} {c} {d}\n"))
    }

    pub fn read(data: &std::path::Path) -> Option<View> {
        View::parse(&std::fs::read_to_string(data.join(VIEW_FILE)).ok()?)
    }
}

pub struct Deep {
    window: DeepSearchWindow,
    core: Arc<Core>,
    rows: Rc<Rows>,
    worker: Worker,
    state: RefCell<State>,
    refresh: Timer,
    sizes: CancelSource,
    tidying: CancelSource,
    /// Takes what the footer says about the last deletion away again.
    said: Timer,
    charts: CancelSource,
}

fn column_key(column: Column) -> SortKey {
    match column {
        Column::None => SortKey::Relevance,
        Column::Name => SortKey::Name,
        Column::Folder => SortKey::Folder,
        Column::Size => SortKey::Size,
        Column::Modified => SortKey::Modified,
        Column::Type => SortKey::Type,
    }
}

/// A click on a header: sort by it (largest and newest first), then the other way round, then back to
/// the best matches.
fn next_sort(now: (SortKey, bool), clicked: SortKey) -> (SortKey, bool) {
    let first = matches!(clicked, SortKey::Size | SortKey::Modified);
    match now {
        (key, descending) if key == clicked && descending == first => (key, !first),
        (key, _) if key == clicked => (SortKey::Relevance, false),
        _ => (clicked, first),
    }
}

fn selection_text(count: usize, bytes: Option<u64>) -> String {
    match (count, bytes) {
        (0, _) => String::new(),
        (n, None) => format!("{} selected", format::count(n)),
        (n, Some(b)) => format!("{} selected, {}", format::count(n), format::size(b)),
    }
}

/// What the chip says when the list is there.
fn tidy_text(job: tidy::Job, found: &tidy::Found) -> String {
    let text = match job {
        tidy::Job::Duplicates => format::size(found.freed()),
        _ => format::count(found.empty.len()),
    };
    if found.cut {
        format!("over {text}")
    } else {
        text
    }
}

/// Total of the files among `records`. `None` when there is no file or a size is unknown.
fn total_size(core: &Core, records: &[RecordRef], cancel: &CancelToken) -> Option<u64> {
    let mut total = None;
    for &record in records {
        if cancel.is_cancelled() {
            return None;
        }
        let Some(hit) = core.engine.resolve(record) else { continue };
        if !hit.is_dir() {
            total = Some(total.unwrap_or(0u64).saturating_add(hit.size?));
        }
    }
    total
}

impl Deep {
    /// `view`: from the last window, if there was one.
    pub fn new(core: Arc<Core>, view: Option<View>) -> Result<Rc<Deep>, slint::PlatformError> {
        let window = DeepSearchWindow::new()?;
        if let Some(View { preview, columns: [folder, size, modified, kind], .. }) = view {
            window.set_preview_open(preview);
            window.set_folder_width(folder);
            window.set_size_width(size);
            window.set_modified_width(modified);
            window.set_type_width(kind);
        }
        let View { size, at, maximized, .. } = view.unwrap_or_default();
        let rows = Rc::new(Rows::new(core.clone()));
        let worker = Worker::new(core.clone(), |reply| {
            on_ui(move |app| {
                let Some(d) = app.deep_ui() else { return };
                match reply {
                    Reply::Answer(answer) => d.answered(*answer),
                    Reply::Counts(counts) => d.counted(&counts),
                }
            })
        })
        .map_err(|e| slint::PlatformError::from(e.to_string()))?;
        window.set_rows(ModelRc::from(rows.clone() as Rc<dyn Model<Data = _>>));
        let deep = Rc::new(Deep {
            window,
            core,
            rows,
            worker,
            state: RefCell::new(State { size, at, maximized, ..Default::default() }),
            refresh: Timer::default(),
            sizes: CancelSource::default(),
            tidying: CancelSource::default(),
            said: Timer::default(),
            charts: CancelSource::default(),
        });
        match query::read_saved(&deep.saved_path()) {
            Ok(saved) => deep.state.borrow_mut().saved = saved,
            Err(_) => deep.state.borrow_mut().saved_unread = true,
        }
        deep.show_chips();
        deep.wire();
        Ok(deep)
    }

    fn wire(self: &Rc<Self>) {
        let w = &self.window;
        macro_rules! on {
            ($callback:ident, |$deep:ident $(, $arg:ident)*| $body:expr) => {{
                let weak = Rc::downgrade(self);
                w.$callback(move |$($arg),*| {
                    if let Some($deep) = weak.upgrade() {
                        $body;
                    }
                });
            }};
        }
        let row = |i: i32| i.max(0) as usize;
        on!(on_query_changed, |d, _text| d.submit(false));
        on!(on_filter_chosen, |d, i| d.choose_filter(row(i)));
        on!(on_date_chosen, |d, i| d.choose_date(row(i)));
        on!(on_sort_by, |d, column| d.sort_by(column));
        on!(on_select, |d, i, ctrl, shift| d.select(|s| s.click(row(i), ctrl, shift)));
        on!(on_select_all, |d| d.select(selection::Selection::all));
        on!(on_select_none, |d| d.select(selection::Selection::clear));
        on!(on_menu_wanted, |d, id| d.menu_wanted(&id));
        on!(on_menu_chosen, |d, id, i| d.menu_chosen(&id, row(i)));
        on!(on_activate, |d, i, mods| d.activate(row(i), mods));
        on!(on_context_menu, |d, i, x, y| d.context_menu(row(i), x, y));
        on!(on_drag, |d, i, right| d.drag(row(i), right));
        on!(on_notice_clicked, |d| d.fix());
        on!(on_chart_toggled, |d| d.draw_chart());
        on!(on_chart_chosen, |d, place, i| d.chart_chosen(place, row(i)));
        on!(on_command, |d, id| d.command(&id));
        on!(on_preview_requested, |d, i| d.preview(row(i)));
        on!(on_scope_removed, |d| d.remove_scope());
        on!(on_save_search, |d| d.start_save());
        on!(on_open_settings, |_d| on_ui(|app| app.open_settings(0)));
        on!(on_prompt_accepted, |d, text| d.prompt_accepted(&text));
        on!(on_prompt_cancelled, |d| d.prompt_cancelled());
        on!(on_names_edited, |d, mode, first, second, case| d.names_edited(mode, &first, &second, case));
        on!(on_names_accepted, |d| d.names_accepted());
        on!(on_names_cancelled, |d| d.names_cancelled());
        on!(on_dismissed, |d| d.close());
        let weak = Rc::downgrade(self);
        w.window().on_close_requested(move || {
            if let Some(d) = weak.upgrade() {
                d.closed();
            }
            CloseRequestResponse::HideWindow
        });
    }

    /// Shows the window, brings it to the front and searches. `scope`: `E:` or a folder. `ticked`: items
    /// that are selected in the list.
    pub fn open(
        &self,
        text: &str,
        scope: Option<String>,
        ticked: Vec<(StableId, PathBuf)>,
        gather: Option<PathBuf>,
    ) {
        let was_open = self.is_open();
        // Without a search the list is empty, so they wait in the basket.
        let to_basket = text.trim().is_empty() && !ticked.is_empty();
        if to_basket {
            let basket: HashSet<StableId> = self.core.basket_ids().into_iter().collect();
            let new: Vec<_> = ticked.iter().filter(|(id, _)| !basket.contains(id)).cloned().collect();
            if !new.is_empty() && !self.core.change_basket(&new) {
                self.core.tell("The basket is full", "What you ticked was not added.");
            }
        }
        // The hotkey for an open window only brings it back.
        if !was_open || !text.is_empty() || scope.is_some() || to_basket {
            self.stop_tidy();
            {
                let mut s = self.state.borrow_mut();
                s.scope = scope;
                (s.active, s.age, s.tag) = (0, 0, None);
                (s.basket, s.gather) = (false, gather);
                s.hidden &= s.gather.is_none();
                s.carry = if to_basket { Vec::new() } else { ticked.into_iter().map(|(id, _)| id).collect() };
                (s.sort, s.descending, s.shown) = (SortKey::Relevance, false, (SortKey::Relevance, false));
            }
            self.show_scope();
            self.show_gather();
            self.show_sort();
            self.window.set_active_filter(0);
            self.window.set_date_filter(0);
            self.show_tags();
            self.window.invoke_set_query(text.into(), false);
            self.window.set_list_active(false);
            self.show_basket(to_basket);
            if !to_basket {
                self.submit(false);
            }
        }
        if was_open {
            window::activate(self.hwnd());
            return self.window.invoke_prepare();
        }
        if self.hwnd() != 0 {
            return self.present();
        }
        // The event loop makes the native window. Its frame is changed before it is seen.
        let weak = self.window.as_weak();
        let made = slint::spawn_local(async move {
            let Some(w) = weak.upgrade() else { return };
            let _ = w.window().winit_window().await;
            on_ui(|app| {
                if let Some(d) = app.deep_ui() {
                    d.present();
                }
            });
        });
        if made.is_err() {
            self.present();
        }
    }

    fn present(&self) {
        crate::framed::dress(&self.window, &Look::current(&self.core.settings()));
        let size = self.state.borrow().size.unwrap_or(SIZE);
        self.place(size);
        if let Err(e) = self.window.show() {
            return self.core.tell("The search window could not be opened", &e.to_string());
        }
        self.restyle_rows();
        self.status_changed();
        let weak = self.window.as_weak();
        let shown = slint::spawn_local(async move {
            let Some(w) = weak.upgrade() else { return };
            // The native window is made by the event loop.
            if w.window().winit_window().await.is_err() {
                return;
            }
            on_ui(move |app| {
                let Some(d) = app.deep_ui() else { return };
                if d.is_open() {
                    // Now the scale of the monitor is certain.
                    d.place(size);
                    d.restyle_rows();
                    window::activate(d.hwnd());
                    d.window.invoke_prepare();
                }
            });
        });
        if let Err(e) = shown {
            self.core.tell("The search window could not be brought to the front", &e.to_string());
        }
    }

    fn place(&self, (width, height): (f32, f32)) {
        let w = self.window.window();
        w.set_size(LogicalSize::new(width, height));
        let (at, maximized) = {
            let s = self.state.borrow();
            (s.at, s.maximized)
        };
        // Where it was closed, if the middle of its title bar is on a screen that is still there.
        if let Some((x, y)) = at {
            if let Some(m) =
                window::monitor_rect_for_point(x + (width * w.scale_factor() / 2.0) as i32, y + 10)
            {
                let work = m.work;
                let y = y.clamp(work.top, (work.bottom - m.scale(100)).max(work.top));
                w.set_position(PhysicalPosition::new(x, y));
                w.set_maximized(maximized);
                return;
            }
        }
        let Some(monitor) = window::monitor_rect_for_cursor() else { return };
        let work = monitor.work;
        let x = work.left + (work.right - work.left - monitor.scale(width as i32)).max(0) / 2;
        let y = work.top + (work.bottom - work.top - monitor.scale(height as i32)).max(0) / 2;
        w.set_position(PhysicalPosition::new(x, y));
    }

    fn hwnd(&self) -> windows_platform::events::RawHwnd {
        hwnd_of(self.window.window())
    }

    pub fn is_open(&self) -> bool {
        self.window.window().is_visible()
    }

    fn close(&self) {
        self.remember_size();
        if let Err(e) = self.window.hide() {
            self.core.tell("The search window could not be closed", &e.to_string());
        }
        self.closed();
    }

    pub fn view(&self) -> View {
        let w = &self.window;
        View {
            size: self.state.borrow().size,
            at: self.state.borrow().at,
            maximized: self.state.borrow().maximized,
            preview: w.get_preview_open(),
            columns: [w.get_folder_width(), w.get_size_width(), w.get_modified_width(), w.get_type_width()],
        }
    }

    fn remember_size(&self) {
        let w = self.window.window();
        if w.is_minimized() {
            return;
        }
        let mut s = self.state.borrow_mut();
        s.maximized = w.is_maximized();
        // The size it goes back to is the one from before.
        if s.maximized {
            // On this screen, wherever it was before.
            if let Some(m) = window::monitor_rect_for_window(hwnd_of(w)) {
                let (b, (x, y)) = (m.bounds, s.at.unwrap_or((i32::MIN, 0)));
                if !(b.left..b.right).contains(&x) || !(b.top..b.bottom).contains(&y) {
                    s.at = Some((m.work.left + m.scale(40), m.work.top + m.scale(40)));
                }
            }
            s.size.get_or_insert(SIZE);
            return;
        }
        let size = w.size().to_logical(w.scale_factor());
        if size.width > 0.0 && size.height > 0.0 {
            let at = w.position();
            let height = size.height - crate::framed::gained(w);
            (s.size, s.at) = (Some((size.width, height)), Some((at.x, at.y)));
        }
    }

    /// The window is going away: stop the work and give the results back.
    fn closed(&self) {
        self.remember_size();
        self.worker.cancel();
        self.sizes.next();
        self.charts.next();
        self.stop_tidy();
        self.refresh.stop();
        {
            let mut s = self.state.borrow_mut();
            (s.running, s.typing, s.stale, s.menu_open) = (false, false, false, false);
            (s.waiting, s.ask, s.names) = (None, None, None);
            s.carry.clear();
            (s.hidden, s.gather) = (false, None);
            s.asked += 1;
            s.ask_number += 1;
            s.previews += 1;
        }
        self.window.invoke_close_prompt();
        self.window.invoke_close_names();
        self.window.set_names(Default::default());
        self.save_view();
        self.window.set_preview(Preview::default());
        self.window.set_selection_summary(Default::default());
        self.window.set_selected_count(0);
        self.window.set_summary(Default::default());
        self.window.set_hidden_found(false);
        self.window.set_hidden_shown(false);
        self.say_nothing();
        self.rows.set_results(Arc::default(), Vec::new(), Default::default());
        on_ui(|app| app.after_hide());
    }

    fn save_view(&self) {
        let Some(line) = self.view().line() else { return };
        let path = self.core.data.join(VIEW_FILE);
        let core = self.core.clone();
        self.core.run("save window", move || {
            if std::fs::read_to_string(&path).is_ok_and(|old| old == line) {
                return;
            }
            if let Err(e) = launcher_core::write_atomic(&path, line.as_bytes()) {
                core.tell("The place of the search window was not saved", &e.to_string());
            }
        });
    }

    pub fn restyle(&self, look: &Look) {
        look.apply(&self.window);
        crate::framed::dress(&self.window, look);
        self.window.set_always_boxes(self.core.settings().appearance.always_checkboxes);
        self.show_chips();
        self.restyle_rows();
        // The custom filters or the search switches may have changed.
        self.index_changed();
    }

    fn restyle_rows(&self) {
        let theme = self.window.global::<Theme>();
        let size = 16.0 * self.window.window().scale_factor() * theme.get_font_scale();
        self.rows.style(theme.get_text_accent(), size.round() as u32);
    }

    fn saved_path(&self) -> PathBuf {
        self.core.data.join("saved-searches.txt")
    }

    fn show_chips(&self) {
        let settings = self.core.settings();
        let mut s = self.state.borrow_mut();
        let chips = query::chips(&settings.search.custom_filters, &s.saved);
        // The same filter as before, which may have moved. Without it: all.
        let before = s.chips.get(s.active).map(|(_, chip, _)| chip);
        s.active = chips.iter().position(|(_, chip, _)| Some(chip) == before).unwrap_or(0);
        s.chips = chips;
        let filters: Vec<Filter> = s
            .chips
            .iter()
            .map(|(label, _, custom)| Filter { label: label.as_str().into(), custom: *custom })
            .collect();
        let active = s.active;
        drop(s);
        self.window.set_filters(ModelRc::new(VecModel::from(filters)));
        self.window.set_active_filter(active as i32);
    }

    fn show_scope(&self) {
        let scope = self.state.borrow().scope.clone().unwrap_or_default();
        self.window.set_scope(format::folder_name(&scope).into());
    }

    fn show_sort(&self) {
        let (sort, descending) = self.state.borrow().shown;
        self.window.set_sort_column(match sort {
            SortKey::Relevance => Column::None,
            SortKey::Name => Column::Name,
            SortKey::Folder => Column::Folder,
            SortKey::Size => Column::Size,
            SortKey::Modified => Column::Modified,
            SortKey::Type => Column::Type,
        });
        self.window.set_sort_descending(descending);
    }

    fn choose_filter(&self, index: usize) {
        let saved = {
            let mut s = self.state.borrow_mut();
            let Some((_, chip, _)) = s.chips.get(index) else { return };
            match *chip {
                // A saved search fills the field, so that it can be changed.
                Chip::Saved(i) => {
                    let Some(saved) = s.saved.get(i).cloned() else { return };
                    s.scope = Some(saved.scope.clone()).filter(|x| !x.is_empty());
                    s.active = 0;
                    Some(saved)
                }
                _ => {
                    s.active = index;
                    None
                }
            }
        };
        if let Some(saved) = saved {
            self.show_scope();
            self.window.invoke_set_query(saved.query.into(), false);
        }
        self.window.set_active_filter(self.state.borrow().active as i32);
        self.submit(false);
    }

    fn choose_date(&self, index: usize) {
        self.state.borrow_mut().age = index;
        self.window.set_date_filter(index as i32);
        self.submit(false);
    }

    /// Whether there are tags to choose from, and which one is chosen.
    fn show_tags(&self) {
        let tags = self.core.with_history(|h| h.usage.tags());
        let mut s = self.state.borrow_mut();
        // The last item may have lost the chosen tag.
        s.tag = s.tag.take().filter(|t| tags.iter().any(|(name, _)| name == t));
        self.window.set_has_tags(!tags.is_empty());
        self.window.set_tag(s.tag.clone().unwrap_or_default().into());
    }

    /// Which folder files are brought to, if any.
    fn show_gather(&self) {
        let folder = self.state.borrow().gather.as_ref().map(|p| p.to_string_lossy().into_owned());
        let name = folder.as_deref().map(format::folder_name).unwrap_or_default();
        self.window.set_gather(name.into());
    }

    /// From now on what is found is brought to this folder, and what is in it already is left out.
    fn start_gather(&self, folder: PathBuf) {
        self.stop_tidy();
        {
            let mut s = self.state.borrow_mut();
            // Hidden files are never brought to a folder.
            (s.gather, s.hidden) = (Some(folder), false);
        }
        self.show_gather();
        self.submit(false);
    }

    fn remove_scope(&self) {
        self.stop_tidy();
        self.state.borrow_mut().scope = None;
        self.show_scope();
        self.submit(false);
    }

    fn sort_by(&self, column: Column) {
        // Duplicates stay in their groups.
        if self.state.borrow().tidy.as_ref().is_some_and(|t| t.found.is_some()) {
            return;
        }
        {
            let mut s = self.state.borrow_mut();
            s.shown = next_sort(s.shown, column_key(column));
            (s.sort, s.descending) = s.shown;
        }
        self.show_sort();
        self.submit(true);
    }

    /// The selection and the current row, to be found again in the next list.
    fn keep(&self) -> Keep {
        let selection = self.rows.selection.borrow();
        let mark = |row: usize| {
            let record = self.rows.record(row)?;
            Some((record, self.core.engine.resolve(record)?.id))
        };
        let mut keep = Keep { all: selection.is_all(), ..Keep::default() };
        if !keep.all && selection.count() <= KEEP_MAX {
            keep.marks = selection.iter().filter_map(mark).collect();
        }
        keep.selected = keep.marks.len();
        let mut add = |row| {
            let at = keep.marks.len();
            mark(row).map(|m| {
                keep.marks.push(m);
                at
            })
        };
        let anchor = add(selection.anchor());
        let current = add(self.window.get_current().max(0) as usize);
        (keep.anchor, keep.current) = (anchor, current);
        keep
    }

    /// Searches for what the field, the scope and the chip say. `keep`: the same question again.
    fn submit(&self, keep: bool) {
        let carry = std::mem::take(&mut self.state.borrow_mut().carry);
        let carried = !keep && !carry.is_empty();
        if !keep {
            self.say_nothing();
        }
        let mut keep = keep.then(|| self.keep());
        if carried {
            let marks: Vec<_> = carry
                .into_iter()
                .filter_map(|id| Some((self.core.engine.lookup_id(id)?.record, id)))
                .collect();
            keep = Some(Keep { selected: marks.len(), marks, ..Keep::default() });
        }
        {
            let mut s = self.state.borrow_mut();
            s.asked += 1;
            s.running = true;
            if keep.is_none() || carried {
                s.typing = true;
                s.waiting = None;
            }
            s.selections_asked = s.selections;
            s.ran = Some(Instant::now());
        }
        self.worker.submit(query::Request { keep, ..self.request() });
    }

    /// What the field, the scope and the chips say now.
    fn request(&self) -> query::Request {
        let s = self.state.borrow();
        let keyword = |chip: &Chip| match chip {
            Chip::All => Some(String::new()),
            Chip::Token(token) => Some(token.clone()),
            Chip::Saved(_) => None,
        };
        query::Request {
            seq: s.asked,
            text: self.window.get_query().into(),
            scope: s.scope.clone(),
            chip: s.chips.get(s.active).and_then(|(_, chip, _)| keyword(chip)).filter(|c| !c.is_empty()),
            chips: s.chips.iter().map(|(_, chip, _)| keyword(chip)).collect(),
            tag: s.tag.clone(),
            basket: s.basket,
            hidden: s.hidden,
            gather: s.gather.as_ref().map(|p| p.to_string_lossy().into_owned()),
            found: s.tidy.as_ref().and_then(|t| t.found.clone()),
            age: s.age,
            sort: s.sort,
            descending: s.descending,
            keep: None,
        }
    }

    // ---- tidying up ---------------------------------------------------------------------------

    /// Duplicates of what is in this folder.
    pub fn open_duplicates(&self) {
        self.start_tidy(tidy::Job::Duplicates);
    }

    /// Everything from now on is about this folder or drive. `None`: about everything.
    fn look_in(&self, folder: Option<String>) {
        let Some(folder) = folder else { return self.remove_scope() };
        let folder = folder.trim_end_matches('\\').to_string();
        self.stop_tidy();
        self.state.borrow_mut().scope = Some(folder.clone());
        self.show_scope();
        self.submit(false);
        // One that the index does not know is read in the background, as when the user stays in it.
        let core = self.core.clone();
        self.core.run("visit", move || core.note_visited(&folder));
    }

    /// Looks for duplicates, empty files or empty folders among what the search on screen asks for.
    fn start_tidy(&self, job: tidy::Job) {
        self.stop_tidy();
        let cancel = self.tidying.next();
        self.state.borrow_mut().tidy = Some(Tidy { job, found: None });
        self.show_tidy("…");
        let request = self.request();
        let core = self.core.clone();
        self.core.run("tidy", move || {
            let settings = core.settings();
            let question = query::question(&request, request.chip.as_deref(), &settings);
            let found = match question {
                Ok(q) if q.possible => {
                    let opts = query::choices(&core, &request, &settings, &q.query, usize::MAX);
                    let (mut told, mut shown) = (Instant::now(), 0);
                    tidy::find(&core, job, q.query, opts, &cancel, |p| {
                        let percent = p.read * 100 / p.total.max(1);
                        if percent != shown && told.elapsed() > Duration::from_millis(200) {
                            (told, shown) = (Instant::now(), percent);
                            let cancel = cancel.clone();
                            on_ui(move |app| {
                                if let Some(d) = app.deep_ui().filter(|_| !cancel.is_cancelled()) {
                                    d.show_tidy(&format!("{percent}%"));
                                }
                            });
                        }
                    })
                }
                _ => tidy::Found::default(),
            };
            on_ui(move |app| {
                let Some(d) = app.deep_ui().filter(|_| !cancel.is_cancelled()) else { return };
                let text = tidy_text(job, &found);
                if let Some(t) = &mut d.state.borrow_mut().tidy {
                    t.found = Some(Arc::new(found));
                }
                d.show_tidy(&text);
                d.submit(false);
            });
        });
    }

    fn stop_tidy(&self) {
        self.tidying.next();
        self.state.borrow_mut().tidy = None;
        self.window.set_tidy(Default::default());
        self.window.set_tidy_ready(false);
    }

    fn show_tidy(&self, text: &str) {
        let s = self.state.borrow();
        let Some(tidy) = &s.tidy else { return };
        let (title, ready) = match tidy.job {
            tidy::Job::Duplicates => ("Duplicates", tidy.found.is_some()),
            tidy::Job::EmptyFiles => ("Empty files", tidy.found.is_some()),
            tidy::Job::EmptyFolders => ("Empty folders", tidy.found.is_some()),
            tidy::Job::Empty => ("Empty files and folders", tidy.found.is_some()),
        };
        drop(s);
        self.window.set_tidy(title.into());
        self.window.set_tidy_text(text.into());
        self.window.set_tidy_ready(ready);
    }

    // ---- the chart ----------------------------------------------------------------------------

    /// Adds up what is in the list, if the chart is open.
    fn draw_chart(&self) {
        let cancel = self.charts.next();
        if !self.window.get_chart_open() {
            return;
        }
        let base = self.state.borrow().scope.clone().unwrap_or_default();
        let hits = self.rows.hits();
        let core = self.core.clone();
        self.core.run("chart", move || {
            let Some(stats) = stats::of(&core, &hits, &base, &cancel) else { return };
            on_ui(move |app| {
                if let Some(d) = app.deep_ui().filter(|_| !cancel.is_cancelled()) {
                    d.show_chart(stats);
                }
            });
        });
    }

    pub fn open_chart(&self) {
        self.window.set_preview_open(false);
        self.window.set_chart_open(true);
        self.draw_chart();
    }

    fn show_chart(&self, stats: stats::Stats) {
        let bars = |bars: &[stats::Bar]| -> ModelRc<ChartBar> {
            let most = bars.iter().map(|b| b.size).max().unwrap_or(0).max(1);
            let bar = |b: &stats::Bar| ChartBar {
                label: b.label.as_str().into(),
                detail: format!("{}, {}", format::plural(b.count, "file", "files"), format::size(b.size))
                    .into(),
                share: (b.size as f64 / most as f64) as f32,
                clickable: !b.narrow.is_empty(),
            };
            ModelRc::new(VecModel::from(bars.iter().map(bar).collect::<Vec<_>>()))
        };
        let files = format::plural(stats.files, "file", "files");
        let title = match stats.folders {
            0 => files,
            n => format!("{files}, {}", format::plural(n, "folder", "folders")),
        };
        let w = &self.window;
        w.set_chart_title(title.into());
        w.set_chart_size(format::size(stats.size).into());
        w.set_chart_types(bars(&stats.types));
        w.set_chart_places(bars(&stats.places));
        self.state.borrow_mut().chart = stats;
    }

    /// A bar was clicked: the search is narrowed to it.
    fn chart_chosen(&self, place: bool, index: usize) {
        let narrow = {
            let s = self.state.borrow();
            let bars = if place { &s.chart.places } else { &s.chart.types };
            bars.get(index).map(|b| b.narrow.clone()).unwrap_or_default()
        };
        if narrow.is_empty() {
            return;
        }
        if place {
            self.state.borrow_mut().scope = Some(narrow);
            self.show_scope();
            return self.submit(false);
        }
        self.add_words(&narrow);
    }

    /// Adds a filter to the text, unless it is there.
    fn add_words(&self, words: &str) {
        let text = self.window.get_query();
        if !text.split_whitespace().any(|w| w == words) {
            self.window.invoke_set_query(format!("{} {words}", text.trim()).trim().into(), false);
        }
        self.submit(false);
    }

    /// The numbers on the filter chips.
    fn counted(&self, counts: &Counts) {
        {
            let mut s = self.state.borrow_mut();
            if counts.seq != s.asked {
                return;
            }
            // So that refreshing takes them into account.
            s.cost += counts.elapsed;
        }
        let text = |n: &Option<usize>| n.map(format::short).unwrap_or_default().into();
        let texts: Vec<slint::SharedString> = counts.counts.iter().map(text).collect();
        self.window.set_filter_counts(ModelRc::new(VecModel::from(texts)));
    }

    /// The button below "No matches".
    fn fix(&self) {
        let fix = self.state.borrow().message.fix.clone();
        match fix {
            Fix::None | Fix::Start => {}
            Fix::Indexing => on_ui(|app| app.open_settings(4)),
            Fix::Read(folder) => self.read_again(&folder),
            Fix::Empty => self.empty_basket(),
        }
    }

    fn answered(&self, answer: Answer) {
        let (waiting, fresh) = {
            let mut s = self.state.borrow_mut();
            if answer.seq != s.asked {
                return;
            }
            s.running = false;
            s.cost = answer.elapsed;
            // Rows chosen while a refresh ran would be lost: run it again instead.
            if answer.kept.is_some() && !s.typing && s.selections != s.selections_asked {
                drop(s);
                return self.index_changed();
            }
            let fresh = std::mem::take(&mut s.typing);
            s.message = answer.message;
            s.listed = answer.found;
            s.shown = answer.order;
            (s.waiting.take(), fresh)
        };
        self.show_sort();
        let count = answer.hits.len();
        let current = self.window.get_current().max(0) as usize;
        self.rows.set_results(answer.hits, answer.terms, answer.firsts);
        self.draw_chart();
        let always = self.core.settings().search.show_hidden;
        self.window.set_hidden_found(answer.has_hidden && !always);
        self.window.set_hidden_shown(self.state.borrow().hidden);
        self.window.set_summary(if answer.asked {
            let ms = answer.elapsed.as_millis().max(1);
            format!("{} in {ms} ms", format::plural(count, "result", "results")).into()
        } else {
            Default::default()
        });
        match answer.kept {
            // Ticked in the launcher.
            Some(kept) if fresh => {
                let first = kept.selected.iter().min().copied();
                {
                    let mut selection = self.rows.selection.borrow_mut();
                    for &row in &kept.selected {
                        selection.set(row, true);
                    }
                    selection.set_anchor(first.unwrap_or(0));
                }
                self.rows.redraw();
                self.window.set_list_active(first.is_some());
                self.window.invoke_results_updated(first.map_or(0, |i| i32::try_from(i).unwrap_or(i32::MAX)));
            }
            Some(kept) => {
                let now = {
                    let mut selection = self.rows.selection.borrow_mut();
                    if kept.all {
                        selection.all();
                    } else {
                        for row in kept.selected {
                            selection.set(row, true);
                        }
                    }
                    let now = kept.current.unwrap_or(current).min(count.saturating_sub(1));
                    selection.set_anchor(kept.anchor.unwrap_or(now));
                    now
                };
                self.rows.redraw();
                // Not `results-updated`: that would scroll back to the start. The current row stays where
                // it is on the screen, also when rows above it came or went.
                let above = current.saturating_sub(self.window.get_top().max(0) as usize);
                self.window.set_top(i32::try_from(now.saturating_sub(above)).unwrap_or(i32::MAX));
                self.window.set_current(i32::try_from(now).unwrap_or(i32::MAX));
            }
            None => self.window.invoke_results_updated(0),
        }
        self.show_selection();
        self.refresh_status();
        if self.window.get_preview_open() {
            self.preview(self.window.get_current().max(0) as usize);
        }
        if let Some(mods) = waiting {
            self.activate(0, mods);
        }
    }

    fn select(&self, change: impl FnOnce(&mut selection::Selection)) {
        self.say_nothing();
        change(&mut self.rows.selection.borrow_mut());
        self.state.borrow_mut().selections += 1;
        self.rows.redraw();
        self.show_selection();
    }

    fn show_selection(&self) {
        let cancel = self.sizes.next();
        let count = self.rows.selection.borrow().count();
        self.window.set_selected_count(i32::try_from(count).unwrap_or(i32::MAX));
        self.window.set_selection_summary(selection_text(count, None).into());
        if count == 0 || count > SIZE_MAX {
            return;
        }
        let hits = self.rows.hits();
        let records: Vec<RecordRef> = {
            let selection = self.rows.selection.borrow();
            selection.iter().filter_map(|i| hits.get(i).map(|h| h.record)).collect()
        };
        if count <= SIZE_INLINE {
            let mut text = selection_text(count, total_size(&self.core, &records, &cancel));
            if let [record] = records[..] {
                let tags = self.core.engine.resolve(record).map(|hit| {
                    self.core.know_again(std::iter::once((hit.id, hit.path.to_string())));
                    self.core.with_history(|h| h.usage.tags_of(hit.id).join(", "))
                });
                if let Some(tags) = tags.filter(|t| !t.is_empty()) {
                    text = format!("{text}, tags: {tags}");
                }
            }
            self.window.set_selection_summary(text.into());
            return;
        }
        let core = self.core.clone();
        self.core.run("sizes", move || {
            let bytes = total_size(&core, &records, &cancel);
            on_ui(move |app| {
                if let Some(d) = app.deep_ui().filter(|_| !cancel.is_cancelled()) {
                    d.window.set_selection_summary(selection_text(count, bytes).into());
                }
            });
        });
    }

    fn preview(&self, row: usize) {
        let number = {
            let mut s = self.state.borrow_mut();
            s.previews += 1;
            s.previews
        };
        let Some(hit) = self.rows.hit(row) else {
            return self.window.set_preview(Preview::default());
        };
        let item = crate::item::Item::from_hit(&hit, &[]);
        self.window.set_preview(preview::placeholder(&item.name, &item.detail));
        let Some(path) = item.path().cloned() else { return };
        preview::load(&self.core, path, move |app, preview| {
            if let Some(d) = app.deep_ui() {
                if d.state.borrow().previews == number {
                    d.window.set_preview(preview);
                }
            }
        });
    }

    /// A remark in the footer until the next result list.
    fn warn(&self, title: &str, detail: &str) {
        self.state.borrow_mut().message =
            Message { title: title.into(), detail: detail.into(), warning: true, ..Default::default() };
        self.refresh_status();
        // With something selected the footer has no room for the status.
        if self.window.get_selected_count() > 0 {
            self.say_problem(title, detail);
        }
    }

    fn refresh_status(&self) {
        let summary = self.core.summary();
        let s = self.state.borrow();
        let m = &s.message;
        let (kind, text) = match (m.warning, summary.busy) {
            (true, _) => (StatusKind::Warning, m.title.clone()),
            (_, true) => (StatusKind::Busy, summary.text),
            _ if summary.warning => (StatusKind::Warning, summary.text),
            _ => (StatusKind::Ready, summary.text),
        };
        let notice = Notice {
            icon: if m.warning { IconName::Warning } else { IconName::Search },
            title: m.title.as_str().into(),
            detail: m.detail.as_str().into(),
        };
        let action = match m.fix {
            Fix::None | Fix::Start => "",
            Fix::Indexing => "Choose drives and folders",
            Fix::Read(_) => "Read it again",
            Fix::Empty => "Empty the basket",
        };
        let start = m.fix == Fix::Start;
        drop(s);
        self.window.set_start(start);
        self.window.set_notice(notice);
        self.window.set_notice_action(action.into());
        self.window.set_status(Status { kind, text: text.into(), progress: summary.progress });
    }

    /// `App::summary` changed.
    pub fn status_changed(&self) {
        if !self.is_open() {
            return;
        }
        self.refresh_status();
        let busy = self.core.summary().busy;
        let changed = std::mem::replace(&mut self.state.borrow_mut().indexing, busy) != busy;
        if changed {
            self.index_changed();
        }
    }

    /// Files were created, renamed or removed. May come many times a second.
    pub fn index_changed(&self) {
        if !self.is_open() {
            return;
        }
        let wait = {
            let mut s = self.state.borrow_mut();
            s.stale = true;
            // Refreshing may take a tenth of the time at most.
            let pause = REFRESH.max(s.cost * 10);
            s.ran.map_or(Duration::ZERO, |at| pause.saturating_sub(at.elapsed()))
        };
        if !self.refresh.running() {
            self.later(wait.max(Duration::from_millis(1)));
        }
    }

    fn later(&self, wait: Duration) {
        self.refresh.start(TimerMode::SingleShot, wait, || {
            on_ui(|app| {
                let Some(d) = app.deep_ui() else { return };
                let (stale, running) = {
                    let s = d.state.borrow();
                    // The list holds still while its rows are deleted, and is made again after that.
                    (s.stale, s.running || s.removing.is_some())
                };
                if !stale || !d.is_open() {
                    return;
                }
                // A slow query must be able to finish, and nobody looks at a minimized window.
                if running || d.window.window().is_minimized() {
                    return d.later(REFRESH * 2);
                }
                d.state.borrow_mut().stale = false;
                d.submit(true);
            })
        });
    }

    pub fn icon_ready(&self, key: &IconKey) {
        self.rows.icon_ready(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_clicks_cycle_back_to_best_matches() {
        let start = (SortKey::Relevance, false);
        for (key, first) in [(SortKey::Name, false), (SortKey::Size, true)] {
            let one = next_sort(start, key);
            let two = next_sort(one, key);
            assert_eq!((one, two), ((key, first), (key, !first)));
            assert_eq!(next_sort(two, key), start);
        }
        assert_eq!(next_sort((SortKey::Name, true), SortKey::Modified), (SortKey::Modified, true));
    }

    #[test]
    fn the_window_is_remembered() {
        let view = View {
            size: Some((1000.5, 640.0)),
            at: Some((-1200, 30)),
            maximized: true,
            preview: false,
            columns: [260.0, 84.0, 128.0, 116.0],
        };
        assert_eq!(View::parse(&view.line().expect("line")), Some(view));
        assert!(View::default().line().is_none(), "never shown");
        for bad in ["", "1000 640", "x", "1000 640 0 0 0 0 1 2 3 NaN", "9 9 0 0 0 0 100 100 100 100"] {
            assert_eq!(View::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn selection_summary() {
        assert_eq!(selection_text(0, Some(5)), "");
        assert_eq!(selection_text(1_200, None), "1,200 selected");
        assert_eq!(selection_text(3, Some(4_404_019)), "3 selected, 4.2 MB");
    }
}
