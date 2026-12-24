//! The optional desktop search box. It shows no results: typing opens the launcher.
use launcher_core::settings::Point;
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, PhysicalPosition};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use windows_platform::input::window;

use crate::app::{on_ui, Look};
use crate::core::Core;
use crate::overlay::hwnd_of;
use crate::WidgetWindow;

pub struct Widget {
    window: WidgetWindow,
}

/// Top left corner for a position given as a fraction of the free room of the work area.
pub fn corner(work: window::Rect, size: (i32, i32), at: Point) -> (i32, i32) {
    let free = |from: i32, to: i32, size: i32| (to - from - size).max(0) as f32;
    (
        work.left + (free(work.left, work.right, size.0) * at.x) as i32,
        work.top + (free(work.top, work.bottom, size.1) * at.y) as i32,
    )
}

pub fn fraction(work: window::Rect, size: (i32, i32), at: (i32, i32)) -> Point {
    let part = |from: i32, to: i32, size: i32, at: i32| {
        ((at - from) as f32 / (to - from - size).max(1) as f32).clamp(0.0, 1.0)
    };
    Point { x: part(work.left, work.right, size.0, at.0), y: part(work.top, work.bottom, size.1, at.1) }
}

impl Widget {
    pub fn new(core: Arc<Core>) -> Result<Widget, slint::PlatformError> {
        let w = WidgetWindow::new()?;
        w.on_started(|text| {
            let text = String::from(text);
            on_ui(move |app| app.show_launcher(&text, None));
        });
        w.on_open_launcher(|| on_ui(|app| app.show_launcher("", None)));
        w.on_dismissed(|| {
            window::restore_foreground();
        });
        if let Some(monitor) = window::monitor_rect_for_cursor() {
            let size = (monitor.scale(240), monitor.scale(40));
            let at = core.settings().widget.position.unwrap_or(Point { x: 0.97, y: 0.04 });
            let (x, y) = corner(monitor.work, size, at);
            w.window().set_position(PhysicalPosition::new(x, y));
        }
        // Dragging ends without an event, so the place is saved once it has settled.
        let settle = Rc::new(slint::Timer::default());
        let weak = w.as_weak();
        w.window().on_winit_window_event(move |_, event| {
            if let WindowEvent::Moved(_) = event {
                let (core, weak) = (core.clone(), weak.clone());
                settle.start(slint::TimerMode::SingleShot, Duration::from_millis(700), move || {
                    let Some(w) = weak.upgrade() else { return };
                    let Some(monitor) = window::monitor_rect_for_window(hwnd_of(w.window())) else { return };
                    let (at, size) = (w.window().position(), w.window().size());
                    let place = fraction(monitor.work, (size.width as i32, size.height as i32), (at.x, at.y));
                    core.change_settings(|s| s.widget.position = Some(place));
                });
            }
            EventResult::Propagate
        });
        w.window().on_close_requested(|| slint::CloseRequestResponse::KeepWindowShown);
        w.show()?;
        Ok(Widget { window: w })
    }

    pub fn restyle(&self, look: &Look) {
        look.apply(&self.window);
    }
}

impl Drop for Widget {
    fn drop(&mut self) {
        // Nothing is left to do if the window is already gone.
        let _ = self.window.hide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_survives_a_round_trip() {
        let work = window::Rect { left: 100, top: 0, right: 2020, bottom: 1040 };
        let size = (240, 40);
        for at in [(100, 0), (900, 500), (1780, 1000)] {
            let back = corner(work, size, fraction(work, size, at));
            assert!((back.0 - at.0).abs() <= 1 && (back.1 - at.1).abs() <= 1, "{at:?} {back:?}");
        }
        assert_eq!(fraction(work, size, (-500, 9000)), Point { x: 0.0, y: 1.0 });
    }
}
