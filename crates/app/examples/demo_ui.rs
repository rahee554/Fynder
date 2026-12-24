//! The real windows with mock data, to click through. Nothing is searched, opened or changed.
//!
//! `cargo run --release -p fynder --example demo_ui`
//!
//! Starts with the launcher; its first rows open the other windows. Esc in an empty launcher quits.
slint::include_modules!();
#[path = "support/mod.rs"]
mod support;

use slint::{CloseRequestResponse, ComponentHandle, LogicalSize, Model, PhysicalPosition, SharedString};
use std::cell::Cell;
use std::rc::Rc;
use support::*;

/// Launcher rows that drive the demo.
const TOUR: [(&str, &str); 5] = [
    ("Open the Explorer corner popup", "Demo. In the real app it appears when you type in a file list"),
    ("Open deep search", "Demo. Also Ctrl+F"),
    ("Open settings", "Demo. Also Ctrl+,"),
    ("Open the desktop search box", "Demo. Optional, off by default"),
    ("Switch between light and dark", "Demo"),
];

struct Demo {
    launcher: LauncherWindow,
    bar: ExplorerBar,
    deep: DeepSearchWindow,
    settings: SettingsWindow,
    widget: WidgetWindow,
    dark: Cell<bool>,
}

impl Demo {
    fn apply_theme(&self) {
        let dark = self.dark.get();
        theme(&self.launcher, dark);
        theme(&self.bar, dark);
        theme(&self.deep, dark);
        theme(&self.settings, dark);
        theme(&self.widget, dark);
        // Match colours are part of the rows, so the rows are built again.
        self.fill_launcher(&self.launcher.get_query());
        self.fill_bar(&self.bar.get_query());
        self.fill_deep(&self.deep.get_query());
    }

    fn matches(query: &str, hit: Hit) -> Vec<ResultRow> {
        FILES
            .iter()
            .filter(|f| query.split_whitespace().all(|w| f.1.to_lowercase().contains(&w.to_lowercase())))
            .map(|f| row(f.0, f.1, f.2, query, hit))
            .collect()
    }

    fn fill_launcher(&self, query: &str) {
        let hit = Some(self.launcher.global::<Theme>().get_text_accent());
        let rows = if query.trim().is_empty() {
            let mut rows: Vec<_> = TOUR.iter().map(|t| row(RowKind::Command, t.0, t.1, "", hit)).collect();
            rows.extend(files("", hit, 4));
            sectioned(rows, &[("Look around", TOUR.len()), ("Recent files", 4)])
        } else {
            Self::matches(query, hit)
        };
        self.launcher.set_rows(model(rows));
        self.launcher.invoke_results_updated(0);
    }

    fn fill_bar(&self, query: &str) {
        let hit = Some(self.bar.global::<Theme>().get_text_accent());
        let mut rows = if query.is_empty() { Vec::new() } else { Self::matches(query, hit) };
        let local = rows.len().min(3);
        for r in rows.iter_mut().take(local) {
            r.path_head = Default::default();
            r.path_tail = Default::default();
        }
        let rest = rows.len() - local;
        self.bar.set_rows(model(compact(sectioned(rows, &[("This folder", local), ("Other drives", rest)]))));
        self.bar.invoke_results_updated(0);
    }

    fn fill_deep(&self, query: &str) {
        let hit = Some(self.deep.global::<Theme>().get_text_accent());
        self.deep.set_rows(LazyRows::new(12_408, query, hit, &[]).into());
        self.deep.set_selection_summary(Default::default());
        self.deep.invoke_results_updated(0);
    }

    /// Bottom-anchored resize. The real app does this with one SetWindowPos call.
    fn place_bar(&self) {
        let w = self.bar.window();
        let bottom = w.position().y + w.size().height as i32;
        let height = (self.bar.get_wanted_height() * w.scale_factor()).round() as i32;
        w.set_size(LogicalSize::new(440.0, self.bar.get_wanted_height()));
        w.set_position(PhysicalPosition::new(w.position().x, bottom - height));
    }

    fn tour(&self, index: usize) {
        let shown = match index {
            0 => {
                let shown = self.bar.show();
                self.bar.invoke_prepare();
                self.bar.invoke_set_query("rep".into(), false);
                self.fill_bar("rep");
                shown
            }
            1 => {
                let shown = self.deep.show();
                self.deep.invoke_prepare();
                shown
            }
            2 => self.settings.show(),
            3 => self.widget.show(),
            _ => {
                self.dark.set(!self.dark.get());
                self.apply_theme();
                Ok(())
            }
        };
        if let Err(e) = shown {
            say(&e.to_string());
        }
    }
}

fn say(what: &str) {
    println!("demo: {what}");
}

fn quit() {
    if let Err(e) = slint::quit_event_loop() {
        say(&e.to_string());
    }
}

fn hide(w: &impl ComponentHandle) {
    if let Err(e) = w.hide() {
        say(&e.to_string());
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let demo = Rc::new(Demo {
        launcher: LauncherWindow::new()?,
        bar: ExplorerBar::new()?,
        deep: DeepSearchWindow::new()?,
        settings: SettingsWindow::new()?,
        widget: WidgetWindow::new()?,
        dark: Cell::new(false),
    });
    let weak = || Rc::downgrade(&demo);
    let on = |f: fn(&Demo)| {
        let d = weak();
        move || {
            if let Some(d) = d.upgrade() {
                f(&d)
            }
        }
    };
    let on_text = |f: fn(&Demo, &str)| {
        let d = weak();
        move |t: SharedString| {
            if let Some(d) = d.upgrade() {
                f(&d, &t)
            }
        }
    };

    let l = &demo.launcher;
    l.set_status(ready());
    l.set_max_rows(10);
    l.set_actions(model(actions()));
    l.set_preview(preview());
    l.set_notice(Notice {
        icon: IconName::Search,
        title: "No matches".into(),
        detail: "The demo knows a dozen files. Try report.".into(),
    });
    l.on_query_changed(on_text(Demo::fill_launcher));
    let d = weak();
    l.on_activate(move |i, _| {
        let Some(d) = d.upgrade() else { return };
        if d.launcher.get_query().trim().is_empty() && (i as usize) < TOUR.len() {
            d.tour(i as usize);
        } else if let Some(r) = d.launcher.get_rows().row_data(i as usize) {
            say(&format!("would open {}{}\\{}", r.path_head, r.path_tail, r.name));
        }
    });
    l.on_action_chosen(|_, id| say(&format!("would run the action {id}")));
    let d = weak();
    l.on_complete(move |i| {
        let Some(d) = d.upgrade() else { return };
        if let Some(r) = d.launcher.get_rows().row_data(i as usize) {
            d.launcher.invoke_set_query(r.name.clone(), false);
            d.fill_launcher(&r.name);
        }
    });
    l.on_open_deep_search(on(|d| d.tour(1)));
    l.on_open_settings(on(|d| d.tour(2)));
    l.on_dismissed(quit);
    l.window().on_close_requested(|| {
        quit();
        CloseRequestResponse::HideWindow
    });

    let b = &demo.bar;
    b.set_folder("Northwind".into());
    b.set_status(ready());
    b.set_actions(model(actions()));
    b.set_notice(Notice { title: "No matches".into(), ..Default::default() });
    b.on_query_changed(on_text(Demo::fill_bar));
    let resized = on(Demo::place_bar);
    b.on_wanted_height_changed(move |_| resized());
    b.on_activate(|i, _| say(&format!("would open row {}", i + 1)));
    b.on_action_chosen(|_, id| say(&format!("would run the action {id}")));
    b.on_dismissed(on(|d| hide(&d.bar)));

    let w = &demo.deep;
    w.set_filters(filters());
    w.set_status(ready());
    w.set_summary("12,408 made-up results".into());
    w.set_sort_column(Column::Modified);
    w.set_sort_descending(true);
    w.set_preview(preview());
    w.on_query_changed(on_text(Demo::fill_deep));
    let d = weak();
    w.on_filter_chosen(move |i| {
        if let Some(d) = d.upgrade() {
            d.deep.set_active_filter(i)
        }
    });
    let d = weak();
    w.on_sort_by(move |c| {
        if let Some(d) = d.upgrade() {
            d.deep.set_sort_descending(d.deep.get_sort_column() == c && !d.deep.get_sort_descending());
            d.deep.set_sort_column(c);
        }
    });
    let d = weak();
    let anchor = Cell::new(0usize);
    w.on_select(move |i, ctrl, shift| {
        let (Some(d), i) = (d.upgrade(), i as usize) else { return };
        let rows = d.deep.get_rows();
        let Some(rows) = rows.as_any().downcast_ref::<LazyRows>() else { return };
        let count = {
            let mut set = rows.selected.borrow_mut();
            if shift {
                set.clear();
                set.extend(anchor.get().min(i)..=anchor.get().max(i));
            } else {
                anchor.set(i);
                if !ctrl {
                    set.clear();
                    set.insert(i);
                } else if !set.remove(&i) {
                    set.insert(i);
                }
            }
            set.len()
        };
        rows.notify.reset();
        let text = if count > 0 { format!("{count} selected") } else { String::new() };
        d.deep.set_selection_summary(text.into());
    });
    let d = weak();
    w.on_select_all(move || {
        let Some(d) = d.upgrade() else { return };
        let rows = d.deep.get_rows();
        let Some(rows) = rows.as_any().downcast_ref::<LazyRows>() else { return };
        rows.selected.borrow_mut().extend(0..rows.count);
        rows.notify.reset();
        d.deep.set_selection_summary(format!("{} selected", rows.count).into());
    });
    w.on_activate(|i, _| say(&format!("would open row {}", i + 1)));
    w.on_context_menu(|i, _, _| say(&format!("would show the Windows menu for row {}", i + 1)));
    let d = weak();
    w.on_command(move |c| {
        let Some(d) = d.upgrade() else { return };
        match c.as_str() {
            "rename" => {
                let name = d.deep.get_rows().row_data(d.deep.get_current() as usize).unwrap_or_default().name;
                d.deep.set_prompt(rename_prompt());
                d.deep.invoke_open_prompt(name.clone(), name.rfind('.').unwrap_or(name.len()) as i32);
            }
            "delete" => {
                d.deep.set_prompt(delete_prompt());
                d.deep.invoke_open_prompt("".into(), 0);
            }
            c => say(&format!("would run {c}")),
        }
    });
    let d = weak();
    w.on_prompt_accepted(move |t| {
        say(&format!("accepted {t}"));
        if let Some(d) = d.upgrade() {
            d.deep.invoke_close_prompt()
        }
    });
    w.on_open_settings(on(|d| d.tour(2)));
    w.on_dismissed(on(|d| hide(&d.deep)));

    let s = &demo.settings;
    fill_settings(s);
    s.on_changed(on(|d| {
        let v = d.settings.get_settings();
        if v.theme != 0 && (v.theme == 2) != d.dark.get() {
            d.dark.set(v.theme == 2);
            d.apply_theme();
        }
    }));
    s.on_turbo_scan(|| say("would ask Windows for permission"));
    let d = weak();
    s.on_hotkey_captured(move |i, key, m| {
        let Some(d) = d.upgrade() else { return };
        let rows = d.settings.get_hotkeys();
        if let Some(mut r) = rows.row_data(i as usize) {
            let mut keys = String::new();
            for (on, name) in [(m.ctrl, "Ctrl+"), (m.alt, "Alt+"), (m.shift, "Shift+"), (m.win, "Win+")] {
                if on {
                    keys.push_str(name);
                }
            }
            keys.push_str(&if key == " " { "Space".into() } else { key.to_uppercase() });
            r.keys = keys.into();
            r.problem = Default::default();
            rows.set_row_data(i as usize, r);
        }
    });
    s.on_dismissed(on(|d| hide(&d.settings)));

    demo.widget.on_started(on_text(|d, t| {
        d.launcher.invoke_set_query(t.into(), false);
        d.fill_launcher(t);
    }));
    demo.widget.on_dismissed(on(|d| hide(&d.widget)));

    demo.apply_theme();
    demo.launcher.invoke_prepare();
    demo.launcher.show()?;
    // Again with icons in the size of this monitor.
    SCALE.set(demo.launcher.window().scale_factor());
    demo.apply_theme();
    slint::run_event_loop_until_quit()
}
