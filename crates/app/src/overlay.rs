//! The behaviour that the launcher and the Explorer bar share: showing results, keys that arrive
//! before the results do, actions, confirmations and renaming.
use launcher_core::commands::CommandId;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::WinitWindowAccessor;
use slint::{
    ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, VecModel,
};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;
use windows_platform::events::{RawHwnd, TypeTarget};
use windows_platform::input::window;
use windows_platform::shell::actions::{execute, Action};
use windows_platform::shell::context_menu::{self, MenuOutcome};
use windows_platform::shell::icons::{IconKey, IconPixels};

use crate::app::{on_ui, App};
use crate::exec::{self, Context, Open};
use crate::item::{self, Item, Kind};
use crate::places;
use crate::search::{Message, Reply, Request, Surface};
use crate::ticks::Many;
use crate::transfer;
use crate::{
    ActionItem, ExplorerBar, IconName, LauncherWindow, Modifiers, Notice, ResultRow, Status, StatusKind,
    Theme,
};

/// The generated types have the same members but no common trait.
pub trait Panel: ComponentHandle + 'static {
    const SURFACE: Surface;
    /// Size of the row icons in logical pixels.
    const ICON: f32;
    fn rows(&self, rows: ModelRc<ResultRow>);
    /// `keep`: the same list again, so it stays where it was scrolled to.
    fn updated(&self, select: usize, keep: bool);
    fn text(&self) -> SharedString;
    fn set_text(&self, text: &str, select_all: bool);
    fn selection(&self) -> usize;
    fn offer(&self, title: &str, items: Vec<ActionItem>);
    fn open_offer(&self);
    fn close_offer(&self);
    fn say(&self, notice: Notice, status: Status);
    fn accent(&self) -> slint::Color;
    fn font_scale(&self) -> f32;
    fn ready(&self);
    /// How many rows are ticked, and whether there are boxes at all.
    fn ticks(&self, count: usize, boxes: bool);
    /// The field holds a name or tags, not a search.
    fn prompting(&self, on: bool);
    /// `found`: hidden items match as well. `shown`: they are in the list.
    fn hidden(&self, found: bool, shown: bool);
    /// The first `rows` rows are about the folder the user is in. `hint`: what arrow up would show.
    fn here(&self, rows: usize, hint: &str);
    /// The background of the Liquid Glass theme.
    fn glass(&self, picture: Image);
    fn overlay(app: &App) -> &Overlay<Self>
    where
        Self: Sized;
}

macro_rules! panel {
    ($window:ty, $surface:expr, $field:ident, $icon:expr) => {
        impl Panel for $window {
            const SURFACE: Surface = $surface;
            const ICON: f32 = $icon;
            fn rows(&self, rows: ModelRc<ResultRow>) {
                self.set_rows(rows);
            }
            fn updated(&self, select: usize, keep: bool) {
                if keep {
                    self.invoke_results_renewed(select as i32);
                } else {
                    self.invoke_results_updated(select as i32);
                }
            }
            fn text(&self) -> SharedString {
                self.get_query()
            }
            fn set_text(&self, text: &str, select_all: bool) {
                self.invoke_set_query(text.into(), select_all);
            }
            fn selection(&self) -> usize {
                self.get_selected().max(0) as usize
            }
            fn offer(&self, title: &str, items: Vec<ActionItem>) {
                self.set_actions_title(title.into());
                self.set_actions(ModelRc::new(VecModel::from(items)));
            }
            fn open_offer(&self) {
                self.invoke_show_actions();
            }
            fn close_offer(&self) {
                self.set_actions_open(false);
            }
            fn say(&self, notice: Notice, status: Status) {
                self.set_notice(notice);
                self.set_status(status);
            }
            fn accent(&self) -> slint::Color {
                self.global::<Theme>().get_text_accent()
            }
            fn font_scale(&self) -> f32 {
                self.global::<Theme>().get_font_scale()
            }
            fn ready(&self) {
                self.invoke_prepare();
            }
            fn ticks(&self, count: usize, boxes: bool) {
                self.set_ticked(count as i32);
                self.set_boxes(boxes);
            }
            fn prompting(&self, on: bool) {
                self.set_prompting(on);
            }
            fn hidden(&self, found: bool, shown: bool) {
                self.set_hidden_found(found);
                self.set_hidden_shown(shown);
            }
            fn here(&self, rows: usize, hint: &str) {
                self.set_here(rows as i32);
                self.set_here_hint(hint.into());
            }
            fn glass(&self, picture: Image) {
                self.set_glass(picture);
            }
            fn overlay(app: &App) -> &Overlay<Self> {
                &app.$field
            }
        }
    };
}
panel!(LauncherWindow, Surface::Launcher, launcher, 32.0);
panel!(ExplorerBar, Surface::Bar, bar, 16.0);

/// What the text field means at the moment.
#[derive(Clone, Default)]
pub enum Mode {
    #[default]
    Search,
    /// The field holds a new name. `query` comes back afterwards.
    Rename { item: Box<Item>, query: String },
    /// The field holds tags. `before`: those that all items had.
    Tags { items: Vec<Item>, before: Vec<String>, query: String },
}

#[derive(Default)]
pub struct State {
    pub visible: bool,
    pub items: Vec<Item>,
    /// Number of the last request and of the one on screen.
    pub asked: u64,
    pub shown: u64,
    /// The rows on screen were found without the Explorer folder, which is not known yet.
    pub early: bool,
    /// Enter pressed before the results of the current text were there.
    pub waiting: Option<Modifiers>,
    /// The user moved the selection since the last change of the text.
    pub moved: bool,
    /// What the action panel is about, even if the rows change below it.
    pub subject: Option<Item>,
    pub mode: Mode,
    pub scope: Option<String>,
    pub host: Option<TypeTarget>,
    pub folder: Option<String>,
    /// The list of places is shown; holds the text of the search to come back to.
    pub places: Option<String>,
    /// The Explorer window or file dialog that was in front of the launcher.
    pub behind: Option<TypeTarget>,
    /// Folders go to the window `behind`: the user came through the list of places.
    pub go_there: bool,
    /// Row to select in the next answer: its key, or its place if it is gone.
    pub select: Option<(String, usize)>,
    /// The rows are still those of the other list, before or after Ctrl+B.
    pub other_list: bool,
    /// Waiting for "Cancel" or the dangerous button.
    pub confirm: Option<(Item, String)>,
    /// Keys of the ticked rows, see `ticks.rs`.
    pub ticked: HashSet<String>,
    /// Where a range starts: its row, and its key for when the rows change.
    pub anchor_row: usize,
    pub anchor_key: Option<String>,
    /// The action panel is about these.
    pub many: Option<Many>,
    pub message: Message,
    /// Hidden items are shown until the window closes: Ctrl+H.
    pub hidden: bool,
    /// That many of the first `items` are about the folder the user is in, see `here.rs`.
    pub here: usize,
    /// Arrow up was pressed before Explorer said which folder it shows.
    pub up: bool,
    /// `folder` is what Explorer said, also if that is none.
    pub folder_known: bool,
    /// A window of ours or the shell's is open on top: losing the focus does not close this one.
    pub hold: bool,
    /// Bottom-right corner of the Explorer bar in physical pixels.
    pub anchor: (i32, i32),
}

/// Which of its actions the menu of a row has.
enum Offer {
    All,
    /// The main ones, and "More…".
    Main,
    /// The main ones for the folder the user is in.
    Here,
}

/// What Enter, a click or Ctrl+1..9 on a row does.
#[derive(Debug, PartialEq)]
enum Press {
    Open,
    /// Once the rows for the current text are there.
    Wait,
    Nothing,
}

impl State {
    fn press(&self, index: usize, selection: usize) -> Press {
        // What is done with this folder does not depend on the results.
        let settled = self.shown == self.asked && !self.early;
        if !matches!(self.mode, Mode::Search) || settled || index < self.here {
            return Press::Open;
        }
        // The rows still belong to the text before the last key, or lack the folder on screen. Unless one of them was chosen on
        // purpose, the user means the first of the new ones.
        match (self.other_list, index == selection) {
            (true, false) => Press::Nothing,
            (false, false) => Press::Open,
            (false, true) if self.moved => Press::Open,
            _ => Press::Wait,
        }
    }

    /// To the list of places or back. `text`: what is in the field; gives what goes there next.
    fn switch_places(&mut self, text: String) -> String {
        let before = self.places.take();
        self.go_there = before.is_none();
        if before.is_none() {
            self.places = Some(text);
        }
        // Nothing may still be about a row of the other list.
        (self.waiting, self.confirm, self.subject, self.select) = (None, None, None, None);
        (self.moved, self.other_list) = (false, true);
        self.untick();
        before.unwrap_or_default()
    }

    /// The selection moved to this row, which also counts for an answer on its way.
    pub fn moved_to(&mut self, index: usize) {
        self.moved = true;
        if let (Some(select), Some(item)) = (&mut self.select, self.items.get(index)) {
            *select = (item.key(), index);
        }
    }
}

/// The row for `State::select` in a new list.
fn row_of((key, index): &(String, usize), items: &[Item]) -> usize {
    items.iter().position(|i| i.key() == *key).unwrap_or(*index)
}

pub struct Overlay<W> {
    pub window: W,
    pub state: RefCell<State>,
    model: Rc<VecModel<ResultRow>>,
    hwnd: Cell<RawHwnd>,
}

pub fn to_image(icon: &IconPixels) -> Image {
    let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&icon.rgba, icon.width, icon.height);
    Image::from_rgba8_premultiplied(buffer)
}

pub fn hwnd_of(w: &slint::Window) -> RawHwnd {
    w.with_winit_window(|w| match w.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    })
    .unwrap_or(0)
}

impl<W: Panel> Overlay<W> {
    pub fn new(window: W) -> Self {
        let model = Rc::new(VecModel::default());
        window.rows(model.clone().into());
        Overlay { window, state: RefCell::default(), model, hwnd: Cell::new(0) }
    }

    pub fn rows_model(&self) -> &VecModel<ResultRow> {
        &self.model
    }

    pub fn hwnd(&self) -> RawHwnd {
        self.hwnd.get()
    }

    pub fn is_visible(&self) -> bool {
        self.state.borrow().visible
    }

    /// The native window exists: keep it on screen but invisible, so that it appears at once later.
    pub fn attach(&self) -> Result<(), slint::PlatformError> {
        let hwnd = hwnd_of(self.window.window());
        self.hwnd.set(hwnd);
        window::style_overlay(hwnd);
        window::set_cloaked(hwnd, true);
        self.window.show()?;
        window::style_overlay(hwnd);
        Ok(())
    }

    pub fn context(&self) -> Context {
        let s = self.state.borrow();
        Context {
            // Results of the launcher open on their own, those of the bar and the list of places in the
            // window below.
            host: match W::SURFACE {
                Surface::Bar => s.host,
                Surface::Launcher => s.behind.filter(|_| s.go_there),
            },
            folder: s.scope.clone().or(s.folder.clone()),
            // What picks a place, or what to do with this folder, says nothing about searches.
            query: if s.places.is_some() || s.here > 0 { String::new() } else { self.window.text().into() },
        }
    }

    /// Physical pixels. The renderer does not smooth, so icons are made in exactly this size.
    fn icon_size(&self) -> u32 {
        (W::ICON * self.window.window().scale_factor() * self.window.font_scale()).round() as u32
    }

    fn item(&self, index: usize) -> Option<Item> {
        let s = self.state.borrow();
        s.items.get(index).filter(|_| !s.other_list).cloned()
    }

    /// Draws the current items again, for another theme or more icons.
    pub fn redraw(&self, app: &App) {
        let size = self.icon_size();
        let rows = {
            let state = self.state.borrow();
            item::rows(&state.items, self.window.accent(), |item| {
                let icon = item.icon_key(size).and_then(|key| app.core.icons.request(&key));
                icon.map(|i| to_image(&i)).unwrap_or_default()
            })
        };
        self.model.set_vec(rows);
        self.show_ticks();
    }

    pub fn icon_ready(&self, app: &App, key: &IconKey) {
        let size = self.icon_size();
        let state = self.state.borrow();
        let mut image = None;
        for (i, item) in state.items.iter().enumerate() {
            if item.icon_key(size).as_ref() != Some(key) {
                continue;
            }
            if image.is_none() {
                image = app.core.icons.request(key).map(|i| to_image(&i));
            }
            if let (Some(image), Some(mut row)) = (&image, self.model.row_data(i)) {
                row.icon = image.clone();
                self.model.set_row_data(i, row);
            }
        }
    }

    /// Footer and empty state from the last message and the index.
    pub fn refresh_status(&self, app: &App) {
        let summary = app.summary();
        let state = self.state.borrow();
        let m = &state.message;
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
        self.window.say(notice, Status { kind, text: text.into(), progress: summary.progress });
    }
}

impl App {
    /// The user changed the text.
    pub fn edited<W: Panel>(&self, o: &Overlay<W>, text: &str) {
        let mode = {
            let mut s = o.state.borrow_mut();
            s.waiting = None;
            s.confirm = None;
            s.moved = false;
            s.select = None;
            s.untick();
            s.mode.clone()
        };
        match mode {
            Mode::Search => {
                o.show_ticks();
                self.ask(o)
            }
            Mode::Tags { .. } => self.show_tag_prompt(o, text),
            Mode::Rename { .. } if text.is_empty() => self.leave_prompt(o),
            Mode::Rename { item, .. } => {
                let row =
                    Item::new(Kind::Prompt, format!("Rename to “{text}”"), format!("Now “{}”", item.name));
                self.show_items(o, vec![row], Message::default(), None);
            }
        }
    }

    /// Searches for what is in the text field.
    pub fn ask<W: Panel>(&self, o: &Overlay<W>) {
        let request = {
            let mut s = o.state.borrow_mut();
            s.asked = self.next_number();
            // The rows about this folder go with those of the old text.
            (s.here, s.up) = (0, false);
            Request {
                surface: W::SURFACE,
                seq: s.asked,
                text: o.window.text().into(),
                places: s.places.is_some(),
                scope: s.scope.clone(),
                host: s.host,
                folder: s.folder.clone(),
                rows: self.rows(W::SURFACE),
                hidden: s.hidden,
            }
        };
        self.searcher.submit(request);
        self.renew_hint(o);
    }

    pub fn answered<W: Panel>(&self, o: &Overlay<W>, reply: Reply) {
        let (waiting, select, up) = {
            let selection = o.window.selection();
            let mut s = o.state.borrow_mut();
            if reply.seq != s.asked || !matches!(s.mode, Mode::Search) {
                return;
            }
            // More rows for the text that is already answered: what the user chose stays chosen.
            if s.shown == reply.seq && s.select.is_none() {
                let row = s.items.get(selection).map(|i| (i.key(), selection));
                s.select = row.filter(|_| s.moved);
            }
            s.shown = reply.seq;
            s.early = !reply.folder_known;
            s.other_list = false;
            if reply.folder_known {
                s.folder = reply.folder;
                s.folder_known = true;
                if W::SURFACE == Surface::Launcher && s.folder.is_none() {
                    // Not an Explorer window: no need to ask it again for every key.
                    s.host = None;
                }
            }
            // With the switch in the settings on, they are always there: nothing to say or to toggle.
            let has_hidden = reply.has_hidden && !self.core.settings().search.show_hidden;
            o.window.hidden(has_hidden, s.hidden);
            let select = s.select.take().map(|at| row_of(&at, &reply.items));
            // Enter waits for the final rows: the first one may still change.
            let waiting = if s.early { None } else { s.waiting.take() };
            let up = !s.early && std::mem::take(&mut s.up);
            (waiting, select, up)
        };
        self.show_items(o, reply.items, reply.message, select);
        if W::SURFACE == Surface::Bar {
            self.bar_folder_changed();
        }
        if up && !self.show_here(o) {
            // No folder after all: arrow up goes to the last row. Enter was not meant for that one.
            let last = o.state.borrow().items.len().saturating_sub(1);
            o.state.borrow_mut().moved = true;
            return o.window.updated(last, true);
        }
        if let Some(modifiers) = waiting {
            self.activate(o, o.window.selection(), modifiers);
        }
    }

    /// `select`: a row of the list that was there before, only renewed.
    pub fn show_items<W: Panel>(
        &self,
        o: &Overlay<W>,
        items: Vec<Item>,
        message: Message,
        select: Option<usize>,
    ) {
        let select = {
            let mut s = o.state.borrow_mut();
            s.message = message;
            s.renew_items(items, o.window.selection(), select)
        };
        o.window.prompting(!matches!(o.state.borrow().mode, Mode::Search));
        o.redraw(self);
        o.window.updated(select.unwrap_or(0), select.is_some());
        self.renew_hint(o);
        o.refresh_status(self);
        match W::SURFACE {
            Surface::Launcher => self.renew_preview(),
            // Here and not in a handler of Slint, which would leave the new rows undrawn.
            Surface::Bar => self.place_bar(),
        }
    }

    /// Ctrl+H: hidden items as well, or no longer.
    pub fn toggle_hidden<W: Panel>(&self, o: &Overlay<W>) {
        {
            let mut s = o.state.borrow_mut();
            if !matches!(s.mode, Mode::Search) || s.places.is_some() {
                return;
            }
            s.hidden = !s.hidden;
        }
        self.ask(o);
    }

    /// Enter, a click or Ctrl+1..9.
    pub fn activate<W: Panel>(&self, o: &Overlay<W>, index: usize, mods: Modifiers) {
        {
            let mut s = o.state.borrow_mut();
            match s.press(index, o.window.selection()) {
                Press::Open => {}
                Press::Wait => {
                    s.waiting = Some(mods);
                    return;
                }
                Press::Nothing => return,
            }
        }
        let Some(item) = o.item(index) else { return };
        if matches!(item.kind, Kind::Prompt) {
            if matches!(o.state.borrow().mode, Mode::Tags { .. }) {
                return self.finish_tags(o);
            }
            return self.finish_rename(o);
        }
        if let Kind::Act { folder, id, .. } = item.kind {
            {
                let mut s = o.state.borrow_mut();
                (s.subject, s.confirm, s.many) = (Some(*folder), None, None);
            }
            return self.choose(o, index, &id);
        }
        if let Some((title, label)) = exec::needs_confirmation(&item) {
            return self.confirm(o, title, label, IconName::Warning, item, "open");
        }
        if mods.ctrl && !mods.shift && item.is_dir() {
            return self.run_action(o, item, "new-window", false);
        }
        let how = match (mods.ctrl, mods.shift) {
            // Has no folder to be shown in.
            _ if item.is_drive() => Open::Default,
            (true, true) => Open::Admin,
            // Always the location, whatever Enter is set to.
            (false, true) => Open::Reveal,
            // Always opens, whatever Enter is set to.
            (true, false) => Open::Default,
            _ if W::SURFACE == Surface::Bar && self.enter_selects(&item) => Open::Reveal,
            _ => Open::Default,
        };
        self.open_item(o, item, how);
    }

    fn open_item<W: Panel>(&self, o: &Overlay<W>, item: Item, how: Open) {
        if matches!(item.kind, Kind::Add(_)) {
            return self.toggle_favorite(o, &item);
        }
        if let Kind::Builtin { id, .. } = &item.kind {
            if exec::is_own(*id) {
                // The settings window takes the keyboard itself.
                self.dismiss(o, *id != CommandId::Options);
                return self.own_command(*id);
            }
        }
        let context = o.context();
        self.hide(o);
        let core = self.core.clone();
        // Whatever is started gets its chance to come to the front. After that the hidden window must
        // not keep the keyboard, also when a dead network drive keeps the job busy.
        Timer::single_shot(Duration::from_millis(1200), || on_ui(|app| app.give_back(W::overlay(app))));
        self.core.run("open", move || {
            match exec::open(&core, &item, &context, how) {
                Ok(()) => core.record_open(&item, &context.query),
                Err(why) => core.tell(&format!("“{}” could not be opened", item.name), &why),
            }
            std::thread::sleep(Duration::from_millis(400));
            on_ui(|app| app.give_back(W::overlay(app)));
        });
    }

    fn confirm<W: Panel>(
        &self,
        o: &Overlay<W>,
        title: &str,
        label: &str,
        icon: IconName,
        item: Item,
        id: &str,
    ) {
        {
            let mut s = o.state.borrow_mut();
            (s.confirm, s.many) = (Some((item, id.to_string())), None);
        }
        o.window.offer(title, exec::confirmation(label, icon));
        o.window.open_offer();
    }

    /// The action panel opens for this row.
    pub fn fill_actions<W: Panel>(&self, o: &Overlay<W>, index: usize) {
        if self.offer_many(o) {
            return;
        }
        let item = o.item(index).map(Item::meant);
        let here = {
            let mut s = o.state.borrow_mut();
            (s.confirm, s.subject, s.many) = (None, item.clone(), None);
            index < s.here
        };
        let Some(item) = item else { return o.window.offer("", Vec::new()) };
        let which = match (self.core.settings().appearance.full_actions, here) {
            (true, _) => Offer::All,
            (_, true) => Offer::Here,
            _ => Offer::Main,
        };
        self.offer_actions(o, &item, which);
    }

    fn offer_actions<W: Panel>(&self, o: &Overlay<W>, item: &Item, which: Offer) {
        let mut choices = exec::choices(&self.core, item, &o.context());
        {
            // The first favorite can not go up, the last one not down.
            let s = o.state.borrow();
            let can_move = |by| o.window.text().is_empty() && item::neighbor(&s.items, item, by).is_some();
            choices.retain(|c| match c.id.as_str() {
                "move-up" => can_move(-1),
                "move-down" => can_move(1),
                _ => true,
            });
        }
        let shown = match which {
            Offer::All => choices,
            Offer::Main => {
                let settings = self.core.settings();
                // Apps and commands have few actions: nothing to choose.
                let chosen = if item.path().is_some() { settings.appearance.menu.as_slice() } else { &[] };
                exec::main_ones(choices, item.is_dir(), chosen)
            }
            Offer::Here => exec::here_ones(choices),
        };
        // Not the name of the row, which may say what it does with this folder.
        o.window.offer(&item.name, shown);
    }

    /// A key that stands beside an entry of the action panel, pressed without opening it.
    pub fn shortcut<W: Panel>(&self, o: &Overlay<W>, index: usize, id: &str) {
        let Some(item) = self.settled(o, index) else { return };
        let choices = exec::choices(&self.core, &item, &o.context());
        // Copying a result of the calculator or an address is what these have instead.
        let id = match (id, &item.kind) {
            ("copy", Kind::Calc { .. }) => "open",
            ("copy", Kind::Web { .. }) => "copy-path",
            _ => id,
        };
        if choices.iter().any(|c| c.id == id) {
            {
                let mut s = o.state.borrow_mut();
                (s.subject, s.many) = (Some(item), None);
            }
            self.choose(o, index, id);
        }
    }

    /// An entry of the action panel.
    pub fn choose<W: Panel>(&self, o: &Overlay<W>, index: usize, id: &str) {
        if id != "cancel" && self.choose_many(o, id) {
            return;
        }
        o.state.borrow_mut().many = None;
        let (confirmed, subject) = {
            let mut s = o.state.borrow_mut();
            (s.confirm.take(), s.subject.take())
        };
        let (item, id, sure) = match (confirmed, id) {
            (_, "cancel") => return,
            (Some((item, id)), "confirm") => (item, id, true),
            _ => match subject.or_else(|| o.item(index)) {
                Some(item) => (item, id.to_string(), false),
                None => return,
            },
        };
        match id.as_str() {
            "open" if sure => self.open_item(o, item, Open::Default),
            "open" => match exec::needs_confirmation(&item) {
                Some((title, label)) => self.confirm(o, title, label, IconName::Warning, item, "open"),
                None => self.open_item(o, item, Open::Default),
            },
            "reveal" => self.open_item(o, item, Open::Reveal),
            "admin" => self.open_item(o, item, Open::Admin),
            "scope" => self.enter_folder(o, &item),
            "more" => {
                self.offer_actions(o, &item, Offer::All);
                o.state.borrow_mut().subject = Some(item);
                o.window.open_offer();
            }
            "gather" => {
                let Some(path) = item.path().cloned() else { return };
                self.dismiss(o, false);
                self.open_gather(&item.name, path);
            }
            "inside" => {
                let Some(path) = item.path().cloned() else { return };
                self.dismiss(o, false);
                self.open_chart(&path);
            }
            "copies" => {
                let Some(path) = item.path().cloned() else { return };
                self.dismiss(o, false);
                self.open_duplicates(&path);
            }
            "rename" => self.start_rename(o, item),
            "favorite" => self.toggle_favorite(o, &item),
            "move-up" => self.move_favorite(o, &item, -1),
            "move-down" => self.move_favorite(o, &item, 1),
            "recycle" if !sure => {
                let title = format!("Move “{}” to the Recycle Bin?", item.name);
                self.confirm(o, &title, "Move to Recycle Bin", IconName::Trash, item, "recycle");
            }
            "menu" => self.windows_menu(o, item),
            "copy-path" if matches!(item.kind, Kind::Web { .. }) => {
                if let Kind::Web { url } = &item.kind {
                    if let Err(e) = windows_platform::shell::actions::copy_text(url, 0) {
                        self.core.tell("The address could not be copied", &e.to_string());
                    }
                }
                self.dismiss(o, true);
            }
            other => self.run_action(o, item, other, sure),
        }
    }

    fn run_action<W: Panel>(&self, o: &Overlay<W>, item: Item, id: &str, sure: bool) {
        let custom = id.strip_prefix("custom:").and_then(|n| n.parse::<usize>().ok());
        if let Some(action) = custom.and_then(|n| self.core.settings().actions.get(n).cloned()) {
            if action.admin && !sure {
                let title = format!("Run “{}” as administrator?", action.title);
                // The button says exactly what will run.
                return match exec::command_line(&action, &item, &o.context()) {
                    Ok(line) => self.confirm(o, &title, &line, IconName::Shield, item, id),
                    Err(why) => self.core.tell(&format!("“{}” can not be run", action.title), &why),
                };
            }
            let context = o.context();
            self.dismiss(o, true);
            let core = self.core.clone();
            return self.core.run_user_job("action", move || {
                if let Err(why) = exec::run_custom(&action, &item, &context) {
                    core.tell(&format!("“{}” could not be run", action.title), &why);
                }
            });
        }
        let (Some(action), Some(target)) = (exec::shell_action(id), item.target()) else { return };
        let query = o.context().query;
        // The list stays open for the next step only where the item itself changed.
        let stay = action == Action::Recycle;
        if !stay {
            use Action::*;
            let takes_over =
                matches!(action, OpenWith | Properties | OpenTerminal | OpenNewWindow | OpenIn { .. });
            self.dismiss(o, !takes_over);
        }
        let opens = matches!(action, Action::OpenTerminal | Action::OpenNewWindow | Action::OpenIn { .. });
        let core = self.core.clone();
        self.core.run_user_job("action", move || {
            match execute(&action, &[target], 0) {
                // Working in a folder counts like opening it.
                Ok(_) if opens => core.record_open(&item, &query),
                Ok(_) => {}
                Err(e) => core.tell(&format!("“{}”: that did not work", item.name), &e.to_string()),
            }
            if stay {
                // The journal reports the change within a fraction of a second.
                std::thread::sleep(Duration::from_millis(250));
                on_ui(|app| app.ask(W::overlay(app)));
            }
        });
    }

    fn windows_menu<W: Panel>(&self, o: &Overlay<W>, item: Item) {
        let (Some(path), Some(point)) = (item.path().cloned(), window::cursor()) else { return };
        o.state.borrow_mut().hold = true;
        let owner = o.hwnd();
        let core = self.core.clone();
        self.core.run_user_job("menu", move || {
            let outcome = context_menu::show(&[path], point, owner, false);
            let elsewhere =
                window::cursor().is_some_and(|at| at != point) && !window::is_own(window::foreground());
            if let Err(e) = &outcome {
                core.tell("The Windows menu could not be shown", &e.to_string());
            }
            on_ui(move |app| {
                let o = W::overlay(app);
                o.state.borrow_mut().hold = false;
                if !o.is_visible() {
                    return;
                }
                match outcome {
                    Ok(MenuOutcome::Rename) if !item.is_drive() => app.start_rename(o, item),
                    Ok(MenuOutcome::Invoked) => app.dismiss(o, false),
                    // A click into another program closed the menu: it keeps the keyboard.
                    _ if elsewhere => app.dismiss(o, false),
                    _ => {
                        window::activate(o.hwnd());
                    }
                }
            });
        });
    }

    // ---- renaming -----------------------------------------------------------------------------

    fn start_rename<W: Panel>(&self, o: &Overlay<W>, item: Item) {
        window::activate(o.hwnd());
        let name = item.name.clone();
        let query = o.window.text().into();
        {
            let mut s = o.state.borrow_mut();
            s.untick();
            s.mode = Mode::Rename { item: Box::new(item), query };
        }
        o.window.set_text(&name, true);
        self.edited(o, &name);
    }

    /// Back to the list, with nothing changed.
    pub fn leave_prompt<W: Panel>(&self, o: &Overlay<W>) {
        let mode = std::mem::take(&mut o.state.borrow_mut().mode);
        if let Mode::Rename { query, .. } | Mode::Tags { query, .. } = mode {
            o.window.set_text(&query, false);
            self.ask(o);
        }
    }

    fn finish_rename<W: Panel>(&self, o: &Overlay<W>) {
        let Mode::Rename { item, .. } = o.state.borrow().mode.clone() else { return };
        let new_name = String::from(o.window.text());
        let Some(target) = item.target().filter(|_| new_name != item.name) else {
            return self.leave_prompt(o);
        };
        let core = self.core.clone();
        self.core.run_user_job("rename", move || {
            let result = transfer::rename(&core, target, new_name);
            std::thread::sleep(Duration::from_millis(250));
            on_ui(move |app| {
                let o = W::overlay(app);
                match result {
                    Ok(_) => app.leave_prompt(o),
                    // Stay, so that the name can be corrected.
                    Err(e) => {
                        o.state.borrow_mut().message =
                            Message { title: e.to_string(), warning: true, ..Default::default() };
                        o.refresh_status(app);
                    }
                }
            });
        });
    }

    // ---- places and favorites -----------------------------------------------------------------

    /// Ctrl+B: from the search to the list of places and back.
    pub fn toggle_places<W: Panel>(&self, o: &Overlay<W>) {
        let (text, open) = {
            let mut s = o.state.borrow_mut();
            if !matches!(s.mode, Mode::Search) {
                return;
            }
            let text = s.switch_places(o.window.text().into());
            (text, s.places.is_some())
        };
        o.window.close_offer();
        if W::SURFACE == Surface::Launcher {
            self.launcher.window.set_preview_open(false);
        }
        if open {
            places::measure(&self.core);
            self.core.look_for_drives();
        }
        o.window.set_text(&text, false);
        self.scope_changed(W::SURFACE);
        self.ask(o);
    }

    /// Drives came or went.
    pub fn drives_changed(&self) {
        let shown = |s: &RefCell<State>| s.borrow().places.is_some();
        if shown(&self.launcher.state) || shown(&self.bar.state) {
            places::measure(&self.core);
            self.places_changed();
        }
    }

    /// The list of places has something new, for example how much is free on a slow drive.
    pub fn places_changed(&self) {
        self.renew_places(&self.launcher);
        self.renew_places(&self.bar);
    }

    fn renew_places<W: Panel>(&self, o: &Overlay<W>) {
        let current = {
            let s = o.state.borrow();
            if s.places.is_none() || !matches!(s.mode, Mode::Search) {
                return;
            }
            if s.shown != s.asked {
                // The answer on its way may not know it yet. What it was to select stays.
                drop(s);
                return self.ask(o);
            }
            s.items.get(o.window.selection()).map(Item::key)
        };
        self.ask_and_select(o, current.unwrap_or_default());
    }

    /// Asks again and keeps the selection on this item, or on its place if it is gone.
    fn ask_and_select<W: Panel>(&self, o: &Overlay<W>, key: String) {
        o.state.borrow_mut().select = Some((key, o.window.selection()));
        self.ask(o);
    }

    /// Ctrl+D.
    pub fn favorite<W: Panel>(&self, o: &Overlay<W>, index: usize) {
        if let Some(item) = self.settled(o, index) {
            self.toggle_favorite(o, &item);
        }
    }

    /// Alt+Up and Alt+Down. Not in the middle of a search: the favorites in between are not shown.
    pub fn move_row<W: Panel>(&self, o: &Overlay<W>, index: usize, delta: i32) {
        if !o.window.text().is_empty() {
            return;
        }
        if let Some(item) = self.settled(o, index) {
            self.move_favorite(o, &item, delta);
        }
    }

    /// The row, unless it belongs to the text before the last key.
    pub fn settled<W: Panel>(&self, o: &Overlay<W>, index: usize) -> Option<Item> {
        let s = o.state.borrow();
        s.items
            .get(index)
            .filter(|_| s.shown == s.asked && matches!(s.mode, Mode::Search))
            .cloned()
            .map(Item::meant)
    }

    fn toggle_favorite<W: Panel>(&self, o: &Overlay<W>, item: &Item) {
        let item = if let Kind::Add(folder) = &item.kind { folder } else { item };
        if item.is_drive() {
            return;
        }
        self.core.set_favorite(item, !self.core.is_favorite(item));
        self.ask_and_select(o, item.key());
    }

    fn move_favorite<W: Panel>(&self, o: &Overlay<W>, item: &Item, delta: i32) {
        let other = item::neighbor(&o.state.borrow().items, item, delta).and_then(Item::id);
        if let (Some(id), Some(to)) = (item.id(), other) {
            self.core.move_favorite(id, to);
            self.ask_and_select(o, item.key());
        }
    }

    // ---- scope --------------------------------------------------------------------------------

    /// Tab: goes into a folder, or completes the text.
    pub fn complete<W: Panel>(&self, o: &Overlay<W>, index: usize) {
        // `E:` and Tab at once: the rows may still be those of `E`.
        let text = o.window.text();
        if index == 0 && o.state.borrow().places.is_none() && places::is_drive_path(text.trim()) {
            let letter = text.trim().chars().next().unwrap_or_default();
            if let Some(drive) = places::drive_row(&self.core, letter) {
                return self.enter_folder(o, &drive);
            }
        }
        let Some(item) = o.item(index) else { return };
        if item.is_dir() {
            return self.enter_folder(o, &item);
        }
        let text = match &item.kind {
            Kind::Builtin { id, .. } => {
                let keyword = launcher_core::commands::BUILTINS.iter().find(|b| b.id == *id);
                keyword.map(|b| format!("{} ", b.keywords[0]))
            }
            Kind::User { command, .. } => Some(format!("{} ", command.keyword)),
            Kind::Calc { copy } => Some(copy.clone()),
            Kind::Path { .. } | Kind::App(_) => Some(item.name.clone()),
            Kind::Web { .. } | Kind::Add(_) | Kind::Act { .. } | Kind::Prompt => None,
        };
        if let Some(text) = text {
            o.window.set_text(&text, false);
            self.ask(o);
        }
    }

    fn enter_folder<W: Panel>(&self, o: &Overlay<W>, item: &Item) {
        let Some(path) = item.path().and_then(|p| p.to_str()) else { return };
        o.state.borrow_mut().places = None;
        self.set_scope(o, Some(path.to_string()));
        o.window.set_text("", false);
        self.ask(o);
    }

    /// Esc or Backspace in an empty field: back to searching everywhere.
    pub fn leave_scope<W: Panel>(&self, o: &Overlay<W>) {
        if o.state.borrow().places.is_some() {
            return self.toggle_places(o);
        }
        o.state.borrow_mut().go_there = false;
        self.set_scope(o, None);
        self.ask(o);
    }

    pub fn set_scope<W: Panel>(&self, o: &Overlay<W>, scope: Option<String>) {
        {
            let mut s = o.state.borrow_mut();
            s.scope = scope;
            s.untick();
        }
        self.scope_changed(W::SURFACE);
    }

    // ---- visibility ---------------------------------------------------------------------------

    /// Makes the window invisible. The keyboard stays where it is.
    pub fn hide<W: Panel>(&self, o: &Overlay<W>) {
        {
            let mut s = o.state.borrow_mut();
            if !s.visible {
                return;
            }
            // A new number: a late answer must not fill the hidden window.
            *s = State { anchor: s.anchor, asked: self.next_number(), ..Default::default() };
        }
        window::set_cloaked(o.hwnd(), true);
        o.window.close_offer();
        o.window.prompting(false);
        o.window.hidden(false, false);
        o.window.here(0, "");
        // Nothing of the screen is kept.
        o.window.glass(Image::default());
        // The next text starts without the rows, icons and selection of this one.
        o.model.clear();
        o.window.updated(0, false);
        // Windows shows the last picture first when the window comes back: that must not be a tall, empty
        // bar with the old text.
        o.window.set_text("", false);
        if W::SURFACE == Surface::Bar {
            self.resize_bar();
        }
        self.after_hide();
    }

    /// Hides the window. `restore`: the window that was in front before gets the keyboard back.
    pub fn dismiss<W: Panel>(&self, o: &Overlay<W>, restore: bool) {
        self.hide(o);
        if restore && !window::restore_foreground() {
            self.give_back(o);
        }
    }

    /// A hidden window must not keep the keyboard.
    fn give_back<W: Panel>(&self, o: &Overlay<W>) {
        if !o.is_visible() && window::foreground() == o.hwnd() && !window::restore_foreground() {
            window::focus_desktop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> Item {
        let path = format!("C:\\{name}").into();
        Item::new(Kind::Path { path, id: None, is_dir: true }, name, "C:")
    }

    #[test]
    fn keys_before_the_answer() {
        let mut s = State { asked: 2, shown: 2, ..State::default() };
        assert_eq!(s.press(3, 0), Press::Open);
        s.asked = 3;
        assert_eq!((s.press(0, 0), s.press(3, 0)), (Press::Wait, Press::Open));
        s.moved_to(1);
        assert_eq!(s.press(1, 1), Press::Open, "chosen on purpose");
        // Rows for this text, but without the folder on screen yet.
        let early = State { asked: 3, shown: 3, early: true, ..State::default() };
        assert_eq!((early.press(0, 0), early.press(2, 0)), (Press::Wait, Press::Open));
        // What is done with this folder waits for nothing.
        let here = State { asked: 4, shown: 3, here: 2, ..State::default() };
        assert_eq!((here.press(1, 1), here.press(2, 2)), (Press::Open, Press::Wait));
        // After Ctrl+B none of the old rows can be opened.
        s.other_list = true;
        assert_eq!((s.press(1, 1), s.press(3, 1)), (Press::Wait, Press::Nothing));
    }

    #[test]
    fn ctrl_b_forgets_the_old_rows() {
        let mut s = State {
            items: vec![folder("a")],
            subject: Some(folder("a")),
            confirm: Some((folder("a"), "recycle".into())),
            select: Some(("x".into(), 1)),
            moved: true,
            ..State::default()
        };
        assert_eq!(s.switch_places("report".into()), "");
        assert!(s.subject.is_none() && s.confirm.is_none() && s.select.is_none() && !s.moved);
        assert!(s.other_list && s.go_there && s.places.is_some());
        s.subject = Some(folder("a"));
        assert_eq!(s.switch_places("d".into()), "report", "the search comes back");
        assert!(s.subject.is_none() && !s.go_there && s.places.is_none());
    }

    #[test]
    fn the_selection_follows_its_item_or_the_user() {
        let items = [folder("a"), folder("b"), folder("c")];
        let mut s = State { items: items.to_vec(), ..State::default() };
        s.moved_to(1);
        assert_eq!(s.select, None, "a new search starts at the top");
        s.select = Some((items[0].key(), 0));
        s.moved_to(2);
        let select = s.select.clone().expect("kept");
        assert_eq!(select, (items[2].key(), 2));
        let turned = [items[2].clone(), items[0].clone()];
        assert_eq!(row_of(&select, &turned), 0);
        assert_eq!(row_of(&(items[1].key(), 1), &turned), 1, "gone: the row in its place");
    }
}
