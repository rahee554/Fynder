//! The message in the corner of the screen that a new version is ready.
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, PhysicalPosition};
use windows_platform::input::window;
use windows_platform::shell::commands;
use windows_platform::update::Installation;

use crate::app::{on_ui, Look};
use crate::overlay::hwnd_of;
use crate::UpdateMessage;

/// From the edges of the screen, in logical pixels.
const MARGIN: i32 = 16;

pub struct Message {
    window: UpdateMessage,
}

/// What a click on "Update now" does. `by_itself`: it is installed without one, once nobody is there.
fn detail(kind: Installation, by_itself: bool) -> &'static str {
    match kind {
        Installation::AllUsers => "It takes a few seconds. Windows asks for permission first.",
        _ if by_itself => "Update now, or go on: it installs by itself when you are away from the PC.",
        _ => "Fynder closes and starts again, which takes a few seconds.",
    }
}

impl Message {
    pub fn show(
        version: &str,
        page: String,
        kind: Installation,
        by_itself: bool,
        look: &Look,
    ) -> Result<Message, slint::PlatformError> {
        let w = UpdateMessage::new()?;
        look.apply(&w);
        w.set_heading(format!("Fynder {version} is ready").into());
        w.set_detail(detail(kind, by_itself).into());
        w.on_update(|| {
            on_ui(|app| {
                app.close_update_message();
                app.install_update(true);
            })
        });
        w.on_news(move || {
            let page = page.clone();
            on_ui(move |app| {
                let core = app.core.clone();
                app.core.run("open", move || {
                    if let Err(e) = commands::open_url(&page) {
                        core.tell("The page could not be opened", &e.to_string());
                    }
                });
            });
        });
        w.on_later(|| on_ui(|app| app.put_off_update()));
        w.window().on_close_requested(|| {
            on_ui(|app| app.put_off_update());
            slint::CloseRequestResponse::HideWindow
        });
        let weak = w.as_weak();
        slint::spawn_local(async move {
            let Some(w) = weak.upgrade() else { return };
            // The native window is made by the event loop.
            if w.window().winit_window().await.is_err() {
                return;
            }
            // Invisible until it is in its place, and never in front of the keyboard.
            let hwnd = hwnd_of(w.window());
            window::style_overlay(hwnd);
            window::set_no_activate(hwnd);
            window::set_cloaked(hwnd, true);
            let front = window::foreground();
            if w.show().is_err() {
                return;
            }
            window::style_overlay(hwnd);
            window::set_no_activate(hwnd);
            if window::foreground() == hwnd && front != hwnd {
                window::activate(front);
            }
            // Without a mouse position, for example while the PC is locked: the screen it is on.
            let monitor = window::monitor_rect_for_cursor().or_else(|| window::monitor_rect_for_window(hwnd));
            if let Some(monitor) = monitor {
                let size = w.window().size();
                let (x, y) = window::bottom_right_in(
                    monitor.work,
                    monitor.work,
                    size.width as i32,
                    size.height as i32,
                    monitor.scale(MARGIN),
                );
                w.window().set_position(PhysicalPosition::new(x, y));
            }
            window::set_cloaked(hwnd, false);
        })
        .map_err(|e| slint::PlatformError::from(e.to_string()))?;
        Ok(Message { window: w })
    }

    pub fn restyle(&self, look: &Look) {
        look.apply(&self.window);
    }
}

impl Drop for Message {
    fn drop(&mut self) {
        // Nothing is left to do if the window is already gone.
        let _ = self.window.hide();
    }
}
