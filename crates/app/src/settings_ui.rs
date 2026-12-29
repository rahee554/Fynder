//! The settings window. Owner: SF-13c.
mod facts;
mod model;

use index_engine::{VolumeState as Indexing, VolumeStatus};
use launcher_core::settings::Settings;
use slint::winit_030::WinitWindowAccessor;
use slint::{
    CloseRequestResponse, ComponentHandle, Model, ModelRc, PhysicalPosition, SharedString, VecModel,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use windows_platform::input::window;
use windows_platform::shell::actions::{execute, Action, Target};
use windows_platform::shell::{commands, pick};
use windows_platform::update::Installation;

use crate::app::{on_ui, App, Look, ACCENTS};
use crate::core::{Core, Mounted};
use crate::format;
use crate::overlay::hwnd_of;
use crate::{HotkeyRow, KeywordRow, MenuRow, SettingsData, SettingsWindow, VolumeRow, VolumeState};

const WEBSITE: &str = "https://github.com/rahee554/Fynder";
const LICENSES: &str = "https://github.com/rahee554/Fynder/blob/main/LICENSE";
const CHANGELOG: &str = "https://rahee554.github.io/Fynder/changelog.html";
const STUDIO: &str = "https://artflow.pk";
const ABOUT: i32 = 8;
const SETTINGS_FILE: pick::Kind = ("Fynder settings", "json");

pub struct SettingsUi {
    window: SettingsWindow,
    core: Arc<Core>,
    volumes: Rc<VecModel<VolumeRow>>,
    /// Volume key of each row.
    keys: RefCell<Vec<u64>>,
    extra_folders: Rc<VecModel<SharedString>>,
    /// Folders the user stayed in, with a remove button.
    visited: Rc<VecModel<SharedString>>,
    exclusions: Rc<VecModel<SharedString>>,
    programs: Rc<VecModel<SharedString>>,
    hotkeys: Rc<VecModel<HotkeyRow>>,
    keywords: Rc<VecModel<KeywordRow>>,
    menu: Rc<VecModel<MenuRow>>,
    filters: Rc<VecModel<KeywordRow>>,
    /// Why the last key press of a hotkey row was not taken.
    rejected: RefCell<[String; 4]>,
    placed: Cell<bool>,
    /// The facts of the About page are being measured.
    measuring: Cell<bool>,
}

/// Runs a callback of the window on a later turn of the event loop, where the app can be reached.
fn later(f: impl FnOnce(&Rc<App>, &SettingsUi) + Send + 'static) {
    on_ui(move |app| {
        if let Some(ui) = app.settings_ui() {
            f(app, &ui);
        }
    });
}

/// Changes rows in place where possible, so that the focused control stays.
fn fill<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    if model.row_count() != rows.len() {
        return model.set_vec(rows);
    }
    for (i, row) in rows.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&row) {
            model.set_row_data(i, row);
        }
    }
}

fn strings<'a>(list: impl IntoIterator<Item = &'a String>) -> Vec<SharedString> {
    list.into_iter().map(|s| s.as_str().into()).collect()
}

/// `off` is the text of a drive that is not indexed.
fn volume_row(m: &Mounted, status: Option<&VolumeStatus>, off: &str) -> VolumeRow {
    let info = &m.info;
    let name = if info.is_drive() {
        let label = match info.label.as_str() {
            "" if info.network => "Network drive",
            "" if info.removable => "Removable drive",
            "" => "Local disk",
            label => label,
        };
        format!("{label} ({})", info.root)
    } else {
        info.root.clone()
    };
    let mut progress = -1.0;
    let (state, detail) = match status {
        None => (VolumeState::Off, off.to_string()),
        Some(v) => {
            let items = format::plural(v.records, "item", "items");
            let ready = if info.file_system.is_empty() {
                items.clone()
            } else {
                format!("{}, {items}", info.file_system)
            };
            let (state, mut detail) = match &v.state {
                Indexing::Starting => (VolumeState::Scanning, "Starting".into()),
                Indexing::Scanning if v.checking => {
                    (VolumeState::Ready, format!("{ready}, checking for changes"))
                }
                Indexing::Scanning => {
                    if v.records > 0 {
                        progress = (v.scanned as f32 / v.records as f32).min(0.99);
                    }
                    let found = format::plural(v.scanned as usize, "item", "items");
                    (VolumeState::Scanning, format!("Indexing, {found}"))
                }
                Indexing::Ready => (VolumeState::Ready, ready),
                Indexing::Paused => (VolumeState::Paused, format!("Paused, {items}")),
                Indexing::Offline => (VolumeState::Offline, "Not connected".into()),
                // Shown like a ready drive, which keeps the Rebuild button to try again.
                Indexing::Failed(why) => (VolumeState::Ready, why.clone()),
            };
            if v.skipped > 0 && v.state == Indexing::Ready {
                let folders = format::plural(v.skipped as usize, "folder", "folders");
                detail = format!("{detail}, {folders} could not be read");
            }
            (state, detail)
        }
    };
    VolumeRow { name: name.into(), detail: detail.into(), state, progress }
}

impl SettingsUi {
    pub fn new(core: Arc<Core>) -> Result<Rc<SettingsUi>, slint::PlatformError> {
        let ui = SettingsUi {
            window: SettingsWindow::new()?,
            core,
            volumes: Rc::default(),
            keys: RefCell::default(),
            extra_folders: Rc::default(),
            visited: Rc::default(),
            exclusions: Rc::default(),
            programs: Rc::default(),
            hotkeys: Rc::default(),
            keywords: Rc::default(),
            menu: Rc::default(),
            filters: Rc::default(),
            rejected: RefCell::default(),
            placed: Cell::new(false),
            measuring: Cell::new(false),
        };
        let w = &ui.window;
        w.set_volumes(ModelRc::from(ui.volumes.clone()));
        w.set_extra_folders(ModelRc::from(ui.extra_folders.clone()));
        w.set_visited_folders(ModelRc::from(ui.visited.clone()));
        w.set_exclusions(ModelRc::from(ui.exclusions.clone()));
        w.set_excluded_programs(ModelRc::from(ui.programs.clone()));
        w.set_hotkeys(ModelRc::from(ui.hotkeys.clone()));
        w.set_keywords(ModelRc::from(ui.keywords.clone()));
        w.set_menu(ModelRc::from(ui.menu.clone()));
        w.set_filters(ModelRc::from(ui.filters.clone()));
        let accents: Vec<slint::Color> =
            ACCENTS.iter().map(|&(r, g, b)| slint::Color::from_rgb_u8(r, g, b)).collect();
        w.set_accents(ModelRc::new(VecModel::from(accents)));
        w.set_version(env!("CARGO_PKG_VERSION").into());
        w.set_data_folder(ui.core.data.display().to_string().into());
        ui.wire();
        Ok(Rc::new(ui))
    }

    fn wire(&self) {
        let w = &self.window;
        w.window().on_close_requested(|| {
            on_ui(|app| app.after_hide());
            CloseRequestResponse::HideWindow
        });
        w.on_dismissed(|| {
            later(|app, ui| {
                // Fails only when the window is already gone.
                let _ = ui.window.hide();
                app.after_hide();
            })
        });
        let weak = w.as_weak();
        w.on_changed(move || {
            let Some(w) = weak.upgrade() else { return };
            let data: SettingsData = w.get_settings();
            later(move |app, ui| {
                ui.say("");
                app.change_settings(|s| model::from_ui(&data, s));
            });
        });

        w.on_volume_pause(|i| later(move |_, ui| ui.pause(i)));
        w.on_volume_rebuild(|i| {
            later(move |_, ui| {
                if let Some(key) = ui.key(i) {
                    ui.core.rebuild(key);
                }
            })
        });
        w.on_volume_indexed(|i, on| {
            later(move |_, ui| {
                let Some(key) = ui.key(i) else { return };
                let core = ui.core.clone();
                ui.core.run("volume", move || core.change_volume(key, |v| v.enabled = on));
            })
        });
        w.on_turbo_scan(|| {
            later(|_, ui| {
                ui.say(
                    "Windows asks for administrator rights once; Fynder reads the drive's file table and \
                     leaves out everything you have no access to.",
                );
                ui.core.turbo_scan();
            })
        });

        w.on_folder_added(|text| later(move |app, ui| ui.edit(app, |s| model::add_folder(s, &text))));
        w.on_folder_browse(|| later(|_, ui| ui.browse()));
        // By name: the order changes with each visit.
        w.on_visited_removed(|path| {
            later(move |app, ui| ui.change(app, |s| s.index.visited.retain(|v| v.path != path.as_str())))
        });
        w.on_folder_removed(|i| {
            later(move |app, ui| {
                ui.change(app, |s| {
                    let list = &mut s.index.extra_folders;
                    if (i as usize) < list.len() {
                        list.remove(i as usize);
                    }
                })
            })
        });
        w.on_exclusion_added(|text| later(move |app, ui| ui.edit(app, |s| model::add_exclusion(s, &text))));
        w.on_exclusion_removed(|i| {
            later(move |app, ui| ui.change(app, |s| model::remove_exclusion(s, i as usize)))
        });
        w.on_program_added(|text| later(move |app, ui| ui.edit(app, |s| model::add_program(s, &text))));
        w.on_program_removed(|i| {
            later(move |app, ui| ui.change(app, |s| model::remove_program(s, i as usize)))
        });

        w.on_menu_toggled(|i| {
            later(move |app, ui| {
                ui.change(app, |s| {
                    model::change_menu(s, |rows| {
                        if let Some(row) = rows.get_mut(i as usize) {
                            row.1 = !row.1;
                        }
                    })
                })
            })
        });
        w.on_menu_moved(|i, by| {
            later(move |app, ui| {
                ui.change(app, |s| {
                    model::change_menu(s, |rows| {
                        let to = i + by;
                        if (0..rows.len() as i32).contains(&i) && (0..rows.len() as i32).contains(&to) {
                            rows.swap(i as usize, to as usize);
                        }
                    })
                })
            })
        });
        w.on_menu_reset(|| later(|app, ui| ui.change(app, |s| s.appearance.menu.clear())));

        w.on_hotkey_captured(|i, key, mods| later(move |app, ui| ui.captured(app, i as usize, &key, &mods)));
        w.on_hotkey_cleared(|i| later(move |app, ui| ui.assign(app, i as usize, "")));

        w.on_keyword_saved(|i, keyword, name, target, web| {
            later(move |app, ui| ui.edit(app, |s| model::save_keyword(s, i, &keyword, &name, &target, web)))
        });
        w.on_keyword_removed(|i| {
            later(move |app, ui| ui.change(app, |s| model::remove_keyword(s, i as usize)))
        });
        w.on_keyword_enabled(|i, on| {
            later(move |app, ui| ui.change(app, |s| model::enable_keyword(s, i as usize, on)))
        });

        // Checked at once, so that the editor can stay open and say why.
        let core = self.core.clone();
        w.on_filter_saved(move |i, keyword, exts| {
            let mut next = (*core.settings()).clone();
            if let Err(why) = model::save_filter(&mut next, i, &keyword, &exts) {
                return why.into();
            }
            later(move |app, ui| ui.edit(app, |s| model::save_filter(s, i, &keyword, &exts)));
            Default::default()
        });
        w.on_filter_removed(|i| {
            later(move |app, ui| ui.change(app, |s| model::remove_filter(s, i as usize)))
        });

        w.on_update_action(|| later(|app, _| app.update_action()));

        w.on_clear_history(|| {
            later(|_, ui| {
                let core = ui.core.clone();
                ui.say("");
                ui.core.run("history", move || {
                    let done = core.clear_history();
                    later(move |_, ui| {
                        ui.say(if done { "History cleared" } else { "The history was not cleared" })
                    });
                });
            })
        });
        w.on_export_settings(|| later(|_, ui| ui.export()));
        w.on_import_settings(|| later(|_, ui| ui.import()));
        w.on_open_data_folder(|| {
            later(|_, ui| {
                let data = ui.core.data.clone();
                ui.shell(move || execute(&Action::Open, &[Target::new(data, true)], 0).map(drop));
            })
        });
        w.on_open_website(|| later(|_, ui| ui.shell(|| commands::open_url(WEBSITE))));
        w.on_open_licenses(|| later(|_, ui| ui.shell(|| commands::open_url(LICENSES))));
        w.on_open_changelog(|| later(|_, ui| ui.shell(|| commands::open_url(CHANGELOG))));
        w.on_open_studio(|| later(|_, ui| ui.shell(|| commands::open_url(STUDIO))));
        w.on_about_opened(|| later(|_, ui| ui.measure()));
    }

    /// Shows the window on a page and brings it to the front.
    pub fn open(&self, page: i32) {
        let w = &self.window;
        w.set_page(page);
        self.say("");
        self.rejected.take();
        self.load();
        if !self.placed.replace(true) {
            self.centre();
        }
        if hwnd_of(w.window()) != 0 {
            return self.present(page);
        }
        // The event loop makes the native window. Its frame is changed before it is seen.
        let weak = w.as_weak();
        let made = slint::spawn_local(async move {
            let Some(w) = weak.upgrade() else { return };
            let _ = w.window().winit_window().await;
            later(move |_, ui| ui.present(page));
        });
        if made.is_err() {
            self.present(page);
        }
    }

    fn present(&self, page: i32) {
        let w = &self.window;
        crate::framed::dress(w, &Look::current(&self.core.settings()));
        if let Err(e) = w.show() {
            return self.core.tell("The settings could not be opened", &e.to_string());
        }
        // A window that was already on About does not report a change of page.
        if page == ABOUT {
            self.measure();
        }
        // The native window may only exist after a turn of the event loop. It starts out inactive.
        let weak = w.as_weak();
        let front = slint::spawn_local(async move {
            let Some(w) = weak.upgrade() else { return };
            if w.window().winit_window().await.is_ok() {
                window::activate(hwnd_of(w.window()));
            }
        });
        if let Err(e) = front {
            eprintln!("the settings window could not be brought to the front: {e}");
        }
        later(|app, ui| ui.fill_hotkeys(app));
    }

    pub fn is_open(&self) -> bool {
        self.window.window().is_visible()
    }

    /// Also called after every change of the settings, from here or elsewhere.
    pub fn restyle(&self, look: &Look) {
        look.apply(&self.window);
        crate::framed::dress(&self.window, look);
        if self.is_open() {
            self.load();
        }
    }

    /// `App::summary` changed.
    pub fn status_changed(&self) {
        self.volumes_changed();
    }

    /// State or list of the volumes changed.
    pub fn volumes_changed(&self) {
        if self.is_open() {
            self.fill_volumes();
        }
    }

    fn centre(&self) {
        let Some(monitor) = window::monitor_rect_for_cursor() else { return };
        let (work, width, height) = (monitor.work, monitor.scale(820), monitor.scale(600));
        let x = work.left + (work.right - work.left - width).max(0) / 2;
        let y = work.top + (work.bottom - work.top - height).max(0) / 2;
        self.window.window().set_position(PhysicalPosition::new(x, y));
    }

    /// Fills "On this PC" of the About page, once each time the page is opened. Nothing is kept and no
    /// timer runs.
    fn measure(&self) {
        if self.measuring.replace(true) {
            return;
        }
        let w = &self.window;
        w.set_fact_search("measuring".into());
        let core = self.core.clone();
        let started = self.core.try_run("about", move || {
            let facts = facts::measure(&core);
            later(move |_, ui| {
                ui.measuring.set(false);
                ui.window.set_fact_items(facts.items.into());
                ui.window.set_fact_index(facts.index.into());
                ui.window.set_fact_memory(facts.memory.into());
                ui.window.set_fact_search(facts.search.into());
            });
        });
        if !started {
            self.measuring.set(false);
            w.set_fact_search("not measured".into());
        }
    }

    fn load(&self) {
        let s = self.core.settings();
        let w = &self.window;
        w.set_settings(model::to_ui(&s));
        if let Some((r, g, b)) = window::system_accent() {
            w.set_windows_accent(slint::Color::from_rgb_u8(r, g, b));
        }
        fill(&self.extra_folders, strings(&s.index.extra_folders));
        fill(&self.visited, strings(s.index.visited.iter().map(|v| &v.path)));
        fill(&self.exclusions, strings(model::exclusions(&s)));
        fill(&self.programs, strings(&model::programs(&s)));
        self.fill_keywords(&s);
        fill(&self.menu, model::menu_rows(&s));
        fill(&self.filters, model::filter_rows(&s));
        self.fill_volumes();
        self.fill_update();
    }

    /// State of the looking for and installing of a new version.
    pub fn update_changed(&self) {
        if self.is_open() {
            self.fill_update();
        }
    }

    fn fill_update(&self) {
        let view = self.core.updates.view();
        let (status, detail, button, enabled) = view.about();
        let w = &self.window;
        w.set_update_status(status.into());
        w.set_update_detail(detail.into());
        w.set_update_button(button.into());
        w.set_update_enabled(enabled);
        w.set_updates_itself(view.kind != Installation::Other);
    }

    fn fill_keywords(&self, s: &Settings) {
        let rows = model::keyword_rows(s);
        let model = &self.keywords;
        // A row that now stands for another keyword needs fresh controls.
        let moved = rows.iter().enumerate().any(|(i, row)| {
            model.row_data(i).is_some_and(|old| old.keyword != row.keyword || old.web != row.web)
        });
        if moved {
            model.set_vec(rows);
        } else {
            fill(model, rows);
        }
    }

    fn fill_volumes(&self) {
        let status = self.core.engine.status();
        let settings = self.core.settings();
        // The Downloads folder has its own switch on this page, so it gets no row here.
        let elsewhere = Core::hidden_rows(&settings);
        let mounted: Vec<Mounted> =
            self.core.volumes().into_iter().filter(|m| !elsewhere(&m.info.root)).collect();
        let keys: Vec<u64> = mounted.iter().map(|m| m.info.key).collect();
        let rows: Vec<VolumeRow> = mounted
            .iter()
            .map(|m| {
                let status = m.slot.and_then(|slot| status.iter().find(|v| v.slot == slot));
                // The drive of Windows is off by default: its row says what is still found on it.
                let off = if Core::is_system_drive(&m.info) && settings.index.personal_folders.any() {
                    "Only personal folders"
                } else {
                    "Not indexed"
                };
                volume_row(m, status, off)
            })
            .collect();
        if *self.keys.borrow() == keys {
            fill(&self.volumes, rows);
        } else {
            *self.keys.borrow_mut() = keys;
            self.volumes.set_vec(rows);
        }
        self.window.set_turbo_available(self.core.can_turbo());
    }

    fn fill_hotkeys(&self, app: &App) {
        let s = self.core.settings();
        let rejected = self.rejected.borrow();
        let rows = model::HOTKEYS
            .iter()
            .enumerate()
            .map(|(i, (label, detail))| {
                let problem = if rejected[i].is_empty() {
                    model::hotkey_problem(&s, i, app.hotkey_refused(i))
                } else {
                    rejected[i].clone()
                };
                HotkeyRow {
                    label: (*label).into(),
                    detail: (*detail).into(),
                    keys: model::hotkey(&s, i).into(),
                    problem: problem.into(),
                }
            })
            .collect();
        fill(&self.hotkeys, rows);
    }

    fn say(&self, message: &str) {
        self.window.set_message(message.into());
    }

    /// A change that can not be refused.
    fn change(&self, app: &App, change: impl FnOnce(&mut Settings)) {
        self.say("");
        app.change_settings(change);
    }

    /// A change that is checked first; the reason for refusing it is shown.
    fn edit(&self, app: &App, change: impl Fn(&mut Settings) -> Result<(), &'static str>) {
        let mut next = (*self.core.settings()).clone();
        match change(&mut next) {
            Ok(()) => self.change(app, |s| {
                // Checked just above on the same settings.
                let _ = change(s);
            }),
            Err(why) => self.say(why),
        }
    }

    fn key(&self, row: i32) -> Option<u64> {
        self.keys.borrow().get(usize::try_from(row).ok()?).copied()
    }

    fn pause(&self, row: i32) {
        let Some(key) = self.key(row) else { return };
        let paused =
            self.core.engine.status().iter().any(|v| v.info.key == key && v.state == Indexing::Paused);
        let core = self.core.clone();
        self.core.run("pause", move || core.set_paused(key, !paused));
    }

    fn captured(&self, app: &App, row: usize, key: &str, mods: &crate::HotkeyModifiers) {
        let bare = !(mods.ctrl || mods.shift || mods.alt || mods.win);
        let clears = [slint::platform::Key::Delete, slint::platform::Key::Backspace];
        if bare && clears.into_iter().any(|k| key == SharedString::from(k).as_str()) {
            return self.assign(app, row, "");
        }
        let problem = match model::chord(key, mods) {
            Ok(keys) => match model::hotkey_taken(&self.core.settings(), row, &keys) {
                Some(other) => format!("{keys} is used by {}", model::HOTKEYS[other].0),
                None => return self.assign(app, row, &keys),
            },
            Err(why) => why.into(),
        };
        if let Some(slot) = self.rejected.borrow_mut().get_mut(row) {
            *slot = problem;
        }
        self.fill_hotkeys(app);
    }

    fn assign(&self, app: &App, row: usize, keys: &str) {
        if let Some(slot) = self.rejected.borrow_mut().get_mut(row) {
            slot.clear();
        }
        self.change(app, |s| model::set_hotkey(s, row, keys));
        // Registration happened in there, so this shows what Windows refused.
        self.fill_hotkeys(app);
    }

    /// Opens a picker or a program on a thread of its own and reports a failure.
    fn shell<E: std::fmt::Display>(&self, job: impl FnOnce() -> Result<(), E> + Send + 'static) {
        self.say("");
        self.core.run("open", move || {
            if let Err(e) = job() {
                let text = e.to_string();
                later(move |_, ui| ui.say(&text));
            }
        });
    }

    fn browse(&self) {
        let owner = hwnd_of(self.window.window());
        self.shell(move || {
            let Some(path) = pick::folder(owner)? else { return Ok(()) };
            let path = path.display().to_string();
            later(move |app, ui| ui.edit(app, |s| model::add_folder(s, &path)));
            Ok::<_, windows_platform::shell::actions::ActionError>(())
        });
    }

    fn export(&self) {
        let owner = hwnd_of(self.window.window());
        let core = self.core.clone();
        self.shell(move || {
            let picked = pick::save_file(owner, "fynder-settings.json", SETTINGS_FILE);
            let Some(path) = picked.map_err(|e| e.message())? else { return Ok::<_, String>(()) };
            let bytes = core.settings().export_bytes().map_err(|e| e.to_string())?;
            std::fs::write(&path, bytes).map_err(|e| format!("The export failed: {e}"))?;
            let done = format!("Exported to {}", path.display());
            later(move |_, ui| ui.say(&done));
            Ok(())
        });
    }

    fn import(&self) {
        let owner = hwnd_of(self.window.window());
        self.shell(move || {
            let picked = pick::open_file(owner, SETTINGS_FILE);
            let Some(path) = picked.map_err(|e| e.message())? else { return Ok::<_, String>(()) };
            let imported = Settings::import_file(&path).map_err(|e| {
                use launcher_core::settings::ImportError;
                match e {
                    ImportError::TooLarge { .. } => "This file is too large for a settings file".to_string(),
                    ImportError::Invalid(why) => format!("The import failed: {why}"),
                }
            })?;
            later(move |app, ui| {
                let (new, notes) = model::adopt(&ui.core.settings(), imported);
                app.change_settings(|s| *s = new);
                ui.rejected.take();
                ui.fill_hotkeys(app);
                ui.say(&notes);
            });
            Ok(())
        });
    }
}
