#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Fynder: finds files, folders and apps as you type.
slint::include_modules!();

mod app;
mod core;
mod deep;
mod exec;
mod format;
mod framed;
mod here;
mod item;
mod overlay;
mod places;
mod preview;
mod search;
mod settings_ui;
mod ticks;
mod transfer;
mod update;
mod update_ui;
mod volumes;
mod widget;

use slint::winit_030::winit::event_loop::{ActiveEventLoop, DeviceEvents};
use slint::winit_030::winit::platform::windows::WindowAttributesExtWindows;
use slint::winit_030::{CustomApplicationHandler, EventResult};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use windows_platform::input::{self, instance, window};
use windows_platform::ntfs::elevated;

use crate::app::App;
use crate::core::Core;

/// A place for settings, history and index other than the user's own folder: the `FYNDER_DATA`
/// variable, for tests and demos, or a folder `fynder-data` next to the program, which makes it portable.
fn own_data_folder() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("FYNDER_DATA").filter(|d| !d.is_empty()) {
        return Some(dir.into());
    }
    let beside = std::env::current_exe().ok()?.with_file_name("fynder-data");
    beside.is_dir().then_some(beside)
}

/// Built here and started from the source folder: a debug build, or `cargo run`, which sets the variable.
fn in_development() -> bool {
    cfg!(debug_assertions) || std::env::var_os("CARGO_MANIFEST_DIR").is_some()
}

/// winit asks for the raw events of the keyboard. While a window of a process with such a request is in
/// front, Windows does not call the keyboard hook of that process, so a double tap on Ctrl would do
/// nothing in our own windows. Nothing here needs the raw events.
struct NoRawInput;

impl CustomApplicationHandler for NoRawInput {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) -> EventResult {
        event_loop.listen_device_events(DeviceEvents::Never);
        EventResult::Propagate
    }
}

/// `Some`: the program to start once this one is all but gone, after a portable update.
fn run() -> Result<Option<PathBuf>, Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A second data folder is a second, independent instance.
    let own_data = own_data_folder();
    if let Some(dir) = &own_data {
        instance::set_profile(&dir.to_string_lossy().to_lowercase());
    }
    // The installed Fynder makes room, and this one goes on with its index, settings and history. A copy
    // with its own data folder runs beside it.
    if own_data.is_none() && in_development() && args.first().is_none_or(|a| a != "--quit") {
        instance::take_over()?;
    }
    let _guard = match instance::acquire(&args)? {
        // Nothing to quit. Setup and the uninstaller ask as administrator: nothing of the user, such as
        // the data folder, may be touched with those rights.
        instance::Instance::Primary(_) if args.first().is_some_and(|a| a == "--quit") => return Ok(None),
        instance::Instance::Primary(guard) => guard,
        instance::Instance::Forwarded => return Ok(None),
    };
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        // Overlays are created invisible in the background and must never take the focus by that.
        // Nothing can be dropped on them, and the cursor says so when a drag begins here.
        .with_winit_window_attributes_hook(|a| a.with_active(false).with_drag_and_drop(false))
        .with_winit_custom_application_handler(NoRawInput)
        .select()?;
    let data = own_data
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Fynder")))
        .ok_or("Windows did not name a folder for application data")?;
    let core = Core::start(data, Arc::new(|notice| app::on_ui(move |app| app.notice(notice))))?;
    let (sender, events) = crossbeam_channel::unbounded();
    let controller = input::start(app::input_config(&core.settings()), sender, app::wake)?;
    let _ = core.input.set(controller);
    let app = App::start(core.clone(), events)?;
    let at_end = core.clone();
    input::on_end_session(move || at_end.save_pending());
    core.spawn_maintenance();
    let result = slint::run_event_loop_until_quit();
    drop(app);
    App::forget();
    core.shutdown();
    result?;
    Ok(core.updates.restart_into())
}

/// Not for the starts that nobody is watching.
fn shows_errors(args: &[String]) -> bool {
    !args.first().is_some_and(|a| {
        matches!(a.as_str(), "--background" | "--quit" | "--start-with-windows" | "--updated")
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The elevated scan helper: a separate, short-lived process that shows nothing.
    if args.first().is_some_and(|a| a == elevated::HELPER_ARG) {
        let code = elevated::helper_main(&args[1..]);
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    // Looking for a new version: also short-lived and invisible, and no second instance.
    if args.first().is_some_and(|a| a == update::LOOK_ARG) {
        return update::look_main(&args[1..]);
    }
    // The installer runs this as the user who installs, so that the entry is written in one place.
    if args.first().is_some_and(|a| a == "--start-with-windows") {
        return match window::set_autostart(true) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    match run() {
        Ok(restart) => {
            // The last act: the instance guard is gone, so the new program is the instance.
            if let Some(exe) = restart {
                let folder = exe.parent().map(PathBuf::from).unwrap_or_default();
                let start =
                    |arg: &str| std::process::Command::new(&exe).arg(arg).current_dir(&folder).spawn();
                if let Err(e) = start("--updated") {
                    // Something keeps the new program from running: the old one goes on.
                    if launcher_core::update::bring_back(&exe).and_then(|()| start("--background")).is_ok() {
                        return ExitCode::FAILURE;
                    }
                    window::error_box("Fynder", &format!("The new version could not be started: {e}"));
                    return ExitCode::FAILURE;
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            let message = format!("Fynder could not start: {e}");
            eprintln!("{message}");
            if shows_errors(&args) {
                window::error_box("Fynder", &message);
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unattended_starts_show_no_error_box() {
        let shows = |a: &str| shows_errors(&[a.to_string()]);
        assert!(shows_errors(&[]) && shows("--settings"));
        assert!(!shows("--background") && !shows("--quit") && !shows("--start-with-windows"));
        assert!(!shows("--updated"));
    }
}
