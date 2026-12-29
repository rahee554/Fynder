//! The big windows without the title bar of Windows: their own buttons, and live glass behind them.

use slint::{ComponentHandle, Global};
use windows_platform::input::frame::{self, Button};

use crate::app::Look;
use crate::overlay::hwnd_of;
use crate::{Caption, Theme};

/// Does nothing before the native window exists. Doing it again only changes the look.
pub fn dress<W>(w: &W, look: &Look)
where
    W: ComponentHandle + 'static,
    for<'a> Theme<'a>: Global<'a, W>,
    for<'a> Caption<'a>: Global<'a, W>,
{
    let hwnd = hwnd_of(w.window());
    if hwnd == 0 {
        return;
    }
    let weak = w.as_weak();
    frame::install(hwnd, move |now| {
        // Windows waits for an answer meanwhile, so nothing of Slint is touched here.
        let _ = weak.upgrade_in_event_loop(move |w| {
            let caption = w.global::<Caption>();
            caption.set_over(match now.over {
                None => -1,
                Some(Button::Minimize) => 0,
                Some(Button::Maximize) => 1,
                Some(Button::Close) => 2,
            });
            caption.set_down(now.down);
            caption.set_active(now.active);
            caption.set_maximized(now.maximized);
        });
    });
    w.global::<Caption>().on_press(move |index| {
        let button = match index {
            0 => Button::Minimize,
            1 => Button::Maximize,
            _ => Button::Close,
        };
        frame::press(hwnd, button);
    });
    w.global::<Theme>().set_clear(frame::dress(hwnd, look.dark, look.glass));
}

/// How much of the height of the content is there because the title bar is not, in logical pixels.
pub fn gained(w: &slint::Window) -> f32 {
    match hwnd_of(w) {
        0 => 0.0,
        hwnd => frame::gained(hwnd) as f32 / w.scale_factor(),
    }
}
