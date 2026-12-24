//! Tests that open windows and send input. They run on the desktop of whoever starts them:
//! `cargo test -p windows-platform explorer::live_tests -- --ignored --nocapture --test-threads=1`
//! Do not touch the keyboard or mouse while they run.
use super::service::Start;
use super::{dialogs, focus, window, ExplorerService};
use crate::events::{RawHwnd, TypeHost};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

struct TempTree(PathBuf);

impl TempTree {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("fynder-{name}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("sub folder #1")).expect("temp folder");
        std::fs::write(root.join("sub folder #1").join("target.txt"), "x").expect("temp file");
        Self(root)
    }
    fn path(&self) -> String {
        // %TEMP% may be a short (8.3) path; Explorer reports the long one.
        let long = std::fs::canonicalize(&self.0).expect("temp path");
        long.to_string_lossy().trim_start_matches(r"\\?\").to_owned()
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Closes only a window that did not exist before the test.
struct Close(RawHwnd);

impl Drop for Close {
    fn drop(&mut self) {
        // SAFETY: posting WM_CLOSE to a window this test opened.
        let _ = unsafe { PostMessageW(Some(window::hwnd(self.0)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

fn eventually<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Look for: one new Explorer window that moves into the sub folder, selects `target.txt`, closes.
#[test]
#[ignore = "opens an Explorer window and takes the foreground"]
fn explorer_window() {
    let tree = TempTree::new("explorer");
    let root = tree.path();
    let service = ExplorerService::start().expect("service");
    let before: Vec<RawHwnd> = service.list().expect("list").iter().map(|w| w.hwnd).collect();

    std::process::Command::new("explorer.exe").arg(&root).status().expect("explorer.exe");
    let hwnd = eventually("the new window", || {
        service
            .list()
            .ok()?
            .into_iter()
            .find(|w| {
                !before.contains(&w.hwnd) && w.folder.as_deref().is_some_and(|f| super::paths::same(f, &root))
            })
            .map(|w| w.hwnd)
    });
    let _close = Close(hwnd);

    let sub = format!(r"{root}\sub folder #1");
    let method = service.navigate(hwnd, &sub).expect("navigate");
    println!("navigate used {method:?}");
    assert!(service.active_folder(hwnd).expect("folder").is_some_and(|f| super::paths::same(&f, &sub)));
    let target = eventually("list focus", focus::classify_foreground);
    assert_eq!((target.host, target.top), (TypeHost::Explorer, hwnd));

    service.navigate(hwnd, &root).expect("back");
    let file = format!(r"{sub}\target.txt");
    service.select(hwnd, &file).expect("select");
    let selected = service.selected_items(hwnd).expect("selection");
    assert!(selected.iter().any(|p| super::paths::same(p, &file)), "{selected:?}");

    service.reveal(&file).expect("reveal in the open window");
    assert_eq!(
        service.last_active_folder().expect("last").map(|f| f.to_lowercase()),
        Some(sub.to_lowercase())
    );
}

/// Shows a real open or save dialog on its own thread until it is cancelled.
fn show_dialog(save: bool, title: &'static str) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        // SAFETY: COM is initialised for this thread and the objects are dropped before it ends.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().expect("COM");
            {
                let dialog: IFileDialog = if save {
                    CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).expect("save dialog")
                } else {
                    CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).expect("open dialog")
                };
                dialog.SetTitle(&HSTRING::from(title)).expect("title");
                let _ = dialog.Show(None);
            }
            CoUninitialize();
        }
    })
}

/// Look for: the dialog moves to the temp folder, keeps the typed name and stays open.
fn drive_dialog(save: bool, title: &'static str) {
    let tree = TempTree::new(title);
    let sub = format!(r"{}\sub folder #1", tree.path());
    let thread = show_dialog(save, title);
    let hwnd = eventually("the dialog", || {
        // SAFETY: the strings are NUL-terminated for the duration of the call.
        let found = unsafe { FindWindowW(&HSTRING::from("#32770"), &HSTRING::from(title)) };
        found.ok().map(window::raw).filter(|&w| dialogs::is_file_dialog(w))
    });
    for node in window::tree(window::hwnd(hwnd)) {
        println!("{:?} {} id=0x{:X} parent={:?}", node.hwnd, node.class, node.id, node.parent);
    }
    let _close = Close(hwnd);
    std::thread::sleep(Duration::from_millis(500));

    let start = Start::default();
    dialogs::navigate_dialog(hwnd, &sub, &start).expect("navigate");
    let folder = eventually("the folder", || dialogs::current_folder(hwnd));
    assert!(super::paths::same(&folder, &sub), "{folder}");
    dialogs::pick_file(hwnd, &format!(r"{sub}\target.txt"), &start).expect("pick");
    dialogs::navigate_dialog(hwnd, &tree.path(), &start).expect("navigate keeps the name");
    // SAFETY: plain query.
    assert!(unsafe { IsWindow(Some(window::hwnd(hwnd))) }.as_bool(), "dialog was confirmed");

    drop(_close);
    thread.join().expect("dialog thread");
}

#[test]
#[ignore = "shows an open dialog and sends Ctrl+L"]
fn open_dialog() {
    drive_dialog(false, "fynder-open-test");
}

#[test]
#[ignore = "shows a save dialog and sends Ctrl+L"]
fn save_dialog() {
    drive_dialog(true, "fynder-save-test");
}
