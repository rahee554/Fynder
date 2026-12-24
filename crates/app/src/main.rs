#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Fynder: finds files, folders and apps as you type.
slint::include_modules!();

mod app;
mod core;
mod deep;
mod exec;
mod format;
mod item;
mod overlay;
mod preview;
mod search;
mod settings_ui;
mod volumes;
mod widget;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use windows_platform::input::{self, instance};
use windows_platform::ntfs::elevated;

use crate::app::App;
use crate::core::Core;

/// Settings, history and index of this user. `FYNDER_DATA` moves them, for tests and demos.
fn data_folder() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("FYNDER_DATA").filter(|d| !d.is_empty()) {
        return Some(dir.into());
    }
    std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Fynder"))
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A second data folder is a second, independent instance.
    if let Some(dir) = std::env::var_os("FYNDER_DATA").filter(|d| !d.is_empty()) {
        instance::set_profile(&dir.to_string_lossy().to_lowercase());
    }
    let _guard = match instance::acquire(&args)? {
        instance::Instance::Primary(guard) => guard,
        instance::Instance::Forwarded => return Ok(()),
    };
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        // Overlays are created invisible in the background and must never take the focus by that.
        .with_winit_window_attributes_hook(|attributes| attributes.with_active(false))
        .select()?;
    let data = data_folder().ok_or("Windows did not name a folder for application data")?;
    let core = Core::start(data, Arc::new(|notice| app::on_ui(move |app| app.notice(notice))))?;
    let (sender, events) = crossbeam_channel::unbounded();
    let controller = input::start(app::input_config(&core.settings()), sender, app::wake)?;
    let _ = core.input.set(controller);
    let app = App::start(core.clone(), events)?;
    core.spawn_maintenance();
    let result = slint::run_event_loop_until_quit();
    drop(app);
    App::forget();
    core.shutdown();
    Ok(result?)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The elevated scan helper: a separate, short-lived process that shows nothing.
    if args.first().is_some_and(|a| a == elevated::HELPER_ARG) {
        let code = elevated::helper_main(&args[1..]);
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Fynder could not start: {e}");
            ExitCode::FAILURE
        }
    }
}
