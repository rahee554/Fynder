//! Keyboard state machines. No Windows calls: the hook feeds them and acts on the answer.

use crate::events::{CapturedKey, TypeTarget};

/// A tap held this long or longer is not a tap.
pub const MAX_TAP_MS: u32 = 300;
/// Capture gives the keyboard back after this long, whatever the UI does.
pub const CAPTURE_TIMEOUT_MS: u32 = 1500;
/// Scan code of the Ctrl press that Windows invents for AltGr.
const ALTGR_FAKE_CTRL_SCAN: u16 = 0x21D;

const VK_BACK: u16 = 0x08;
const VK_RETURN: u16 = 0x0D;
const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_ESCAPE: u16 = 0x1B;
const VK_SPACE: u16 = 0x20;
const VK_LSHIFT: u16 = 0xA0;
const VK_RSHIFT: u16 = 0xA1;
const VK_LCONTROL: u16 = 0xA2;
const VK_RCONTROL: u16 = 0xA3;

/// Modifiers held when the key event arrived.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// Right Alt together with Ctrl, which types characters on many layouts.
    pub altgr: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct KeyEvent {
    pub vk: u16,
    pub scan: u16,
    pub down: bool,
    pub injected: bool,
    pub time_ms: u32,
    pub mods: Modifiers,
}

#[derive(Clone, Copy, Debug, Default)]
enum Tap {
    #[default]
    Idle,
    FirstDown {
        vk: u16,
        at: u32,
    },
    FirstUp {
        vk: u16,
        at: u32,
    },
    SecondDown {
        vk: u16,
        at: u32,
    },
}

/// Two clean taps of the same Ctrl key. Only observes; Ctrl is never suppressed.
#[derive(Debug)]
pub struct DoubleCtrl {
    pub gap_ms: u32,
    held: [bool; 2],
    tap: Tap,
}

impl DoubleCtrl {
    pub fn new(gap_ms: u32) -> Self {
        Self { gap_ms, held: [false; 2], tap: Tap::Idle }
    }

    /// True on the key-up that completes the second tap.
    pub fn key(&mut self, e: &KeyEvent) -> bool {
        let is_ctrl = matches!(e.vk, VK_CONTROL | VK_LCONTROL | VK_RCONTROL);
        if !is_ctrl || e.injected || e.scan == ALTGR_FAKE_CTRL_SCAN {
            self.cancel();
            return false;
        }
        let side = usize::from(e.vk == VK_RCONTROL);
        let was_held = std::mem::replace(&mut self.held[side], e.down);
        if e.down && was_held {
            return false; // auto-repeat; the tap still starts at the first press
        }
        if e.mods.alt || e.mods.shift || e.mods.win || self.held[1 - side] {
            self.cancel();
            return false;
        }
        let now = e.time_ms;
        let short = |at: u32| now.wrapping_sub(at) < MAX_TAP_MS;
        let mut fired = false;
        self.tap = match (self.tap, e.down) {
            (Tap::FirstUp { vk, at }, true) if vk == e.vk && now.wrapping_sub(at) <= self.gap_ms => {
                Tap::SecondDown { vk, at: now }
            }
            (_, true) => Tap::FirstDown { vk: e.vk, at: now },
            (Tap::FirstDown { vk, at }, false) if vk == e.vk && short(at) => Tap::FirstUp { vk, at: now },
            (Tap::SecondDown { vk, at }, false) if vk == e.vk && short(at) => {
                fired = true;
                Tap::Idle
            }
            (_, false) => Tap::Idle,
        };
        fired
    }

    /// Something else happened (mouse button, wheel): the sequence starts over.
    pub fn cancel(&mut self) {
        self.tap = Tap::Idle;
    }

    /// Forget everything, including which keys are down (session unlock).
    pub fn reset(&mut self) {
        self.held = [false; 2];
        self.cancel();
    }

    /// A sequence is under way.
    pub fn pending(&self) -> bool {
        !matches!(self.tap, Tap::Idle)
    }
}

/// Ctrl held alone while the same Shift key is tapped twice. Only observes, as `DoubleCtrl` does.
///
/// Any other key or a click ends it until Ctrl is pressed anew, so neither `Ctrl+Shift+T` nor selecting
/// with `Ctrl+Shift+Arrow` can become one.
#[derive(Debug)]
pub struct CtrlDoubleShift {
    pub gap_ms: u32,
    /// The Ctrl key that is down with nothing else pressed since. 0: none.
    ctrl: u16,
    tap: Tap,
}

impl CtrlDoubleShift {
    pub fn new(gap_ms: u32) -> Self {
        Self { gap_ms, ctrl: 0, tap: Tap::Idle }
    }

    /// True on the release of Shift that completes the second tap.
    pub fn key(&mut self, e: &KeyEvent) -> bool {
        let foreign = e.injected || e.scan == ALTGR_FAKE_CTRL_SCAN || e.mods.alt || e.mods.win;
        match e.vk {
            _ if foreign => self.cancel(),
            VK_CONTROL | VK_LCONTROL | VK_RCONTROL => {
                // The modifiers are those from before this event, so a repeat has Ctrl set.
                let repeat = e.down && e.vk == self.ctrl && e.mods.ctrl;
                if !repeat {
                    self.cancel();
                    if e.down && !e.mods.ctrl && !e.mods.shift {
                        self.ctrl = e.vk;
                    }
                }
            }
            VK_SHIFT | VK_LSHIFT | VK_RSHIFT if self.ctrl != 0 && e.mods.ctrl => return self.shift(e),
            _ => self.cancel(),
        }
        false
    }

    fn shift(&mut self, e: &KeyEvent) -> bool {
        let now = e.time_ms;
        let short = |at: u32| now.wrapping_sub(at) < MAX_TAP_MS;
        self.tap = match (self.tap, e.down) {
            (tap @ (Tap::FirstDown { vk, .. } | Tap::SecondDown { vk, .. }), true) => {
                // Auto-repeat, or both Shift keys.
                if vk != e.vk {
                    self.cancel();
                    return false;
                }
                tap
            }
            (Tap::FirstUp { vk, at }, true) if vk == e.vk && now.wrapping_sub(at) <= self.gap_ms => {
                Tap::SecondDown { vk, at: now }
            }
            (_, true) => Tap::FirstDown { vk: e.vk, at: now },
            (Tap::FirstDown { vk, at }, false) if vk == e.vk && short(at) => Tap::FirstUp { vk, at: now },
            (Tap::SecondDown { vk, at }, false) if vk == e.vk && short(at) => {
                // Once for each time Ctrl is held.
                self.cancel();
                return true;
            }
            (_, false) => Tap::Idle,
        };
        false
    }

    /// Another key or a click: nothing until Ctrl is pressed anew.
    pub fn cancel(&mut self) {
        self.ctrl = 0;
        self.tap = Tap::Idle;
    }

    /// The taps so far are too old. Ctrl may still be held for new ones.
    pub fn expire(&mut self) {
        self.tap = Tap::Idle;
    }

    /// Shift was tapped or is down.
    pub fn pending(&self) -> bool {
        !matches!(self.tap, Tap::Idle)
    }
}

/// What to do with a key. Everything except `Pass` swallows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    /// Swallow with nothing to report (release of a swallowed key).
    Swallow,
    Start {
        text: String,
        target: TypeTarget,
    },
    More(String),
    Key(CapturedKey),
}

/// Keys that can produce a character on some layout.
pub fn is_text_key(vk: u16) -> bool {
    matches!(vk, 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F | 0xBA..=0xC2 | 0xDB..=0xDF | 0xE2)
}

/// Type-to-search: idle until a character is typed into a file list, then holds typing for the
/// search bar until it has focus.
#[derive(Debug, Default)]
pub struct TypeCapture {
    capture: Option<(TypeTarget, u32)>,
    /// One bit per virtual key whose press was swallowed, so the release is too.
    swallowed: [u64; 4],
    /// The last capture timed out: the UI did not answer, so do not capture again until it does or
    /// the foreground changes.
    wedged: bool,
}

impl TypeCapture {
    pub fn capturing(&self) -> Option<TypeTarget> {
        self.capture.map(|c| c.0)
    }

    /// `foreground` is the current foreground window (0 if unknown). `classify` and `translate` are
    /// only called when their answer can matter.
    pub fn key(
        &mut self,
        e: &KeyEvent,
        foreground: isize,
        classify: impl FnOnce() -> Option<TypeTarget>,
        translate: impl FnOnce() -> Option<String>,
    ) -> Verdict {
        if e.injected {
            return Verdict::Pass;
        }
        let (word, bit) = (usize::from(e.vk >> 6) & 3, 1u64 << (e.vk & 63));
        if !e.down {
            let was = self.swallowed[word] & bit != 0;
            self.swallowed[word] &= !bit;
            return if was { Verdict::Swallow } else { Verdict::Pass };
        }
        let verdict = self.press(e, foreground, classify, translate);
        if verdict == Verdict::Pass {
            self.swallowed[word] &= !bit;
        } else {
            self.swallowed[word] |= bit;
        }
        verdict
    }

    fn press(
        &mut self,
        e: &KeyEvent,
        foreground: isize,
        classify: impl FnOnce() -> Option<TypeTarget>,
        translate: impl FnOnce() -> Option<String>,
    ) -> Verdict {
        if let Some((target, since)) = self.capture {
            if foreground != 0 && foreground != target.top {
                self.capture = None;
            } else if e.time_ms.wrapping_sub(since) >= CAPTURE_TIMEOUT_MS {
                self.capture = None;
                self.wedged = true;
            }
        }
        let m = e.mods;
        let plain = !m.ctrl && !m.alt && !m.win;
        let printable = |s: &String| !s.is_empty() && !s.chars().any(char::is_control);

        if self.capture.is_some() {
            let key = match e.vk {
                VK_BACK => Some(CapturedKey::Backspace),
                VK_RETURN => Some(CapturedKey::Enter),
                VK_ESCAPE => Some(CapturedKey::Escape),
                _ => None,
            };
            if let Some(key) = key {
                return if plain { Verdict::Key(key) } else { Verdict::Pass };
            }
            if (plain || (m.altgr && !m.win)) && (is_text_key(e.vk) || e.vk == VK_SPACE) {
                if let Some(text) = translate().filter(printable) {
                    return Verdict::More(text);
                }
            }
            return Verdict::Pass;
        }

        if self.wedged || !plain || !is_text_key(e.vk) {
            return Verdict::Pass;
        }
        let Some(target) = classify() else {
            return Verdict::Pass;
        };
        let Some(text) = translate().filter(|s| printable(s) && !s.trim().is_empty()) else {
            return Verdict::Pass;
        };
        self.capture = Some((target, e.time_ms));
        Verdict::Start { text, target }
    }

    /// The UI has taken over.
    pub fn end(&mut self) {
        self.capture = None;
        self.wedged = false;
    }

    /// The event for `vk` could not be delivered: let the key through after all.
    pub fn abort(&mut self, vk: u16) {
        self.capture = None;
        self.swallowed[usize::from(vk >> 6) & 3] &= !(1u64 << (vk & 63));
    }

    pub fn foreground_changed(&mut self, hwnd: isize) {
        if self.capture.is_some_and(|c| c.0.top == hwnd) {
            return;
        }
        self.end();
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::TypeHost;

    const L: u16 = VK_LCONTROL;
    const R: u16 = VK_RCONTROL;
    const A: u16 = 0x41;

    fn ev(vk: u16, down: bool, time_ms: u32) -> KeyEvent {
        KeyEvent { vk, scan: 1, down, injected: false, time_ms, mods: Modifiers::default() }
    }

    fn run(events: &[KeyEvent]) -> usize {
        let mut d = DoubleCtrl::new(350);
        events.iter().filter(|e| d.key(e)).count()
    }

    fn taps(vk: u16, t: u32) -> [KeyEvent; 2] {
        [ev(vk, true, t), ev(vk, false, t.wrapping_add(50))]
    }

    fn two(a: u16, ta: u32, b: u16, tb: u32) -> Vec<KeyEvent> {
        [taps(a, ta), taps(b, tb)].concat()
    }

    #[test]
    fn double_tap_fires_on_second_release_only() {
        let mut d = DoubleCtrl::new(350);
        let fired: Vec<bool> = two(L, 0, L, 200).iter().map(|e| d.key(e)).collect();
        assert_eq!(fired, [false, false, false, true]);
        assert_eq!(run(&two(R, 0, R, 200)), 1);
    }

    #[test]
    fn four_taps_fire_twice_three_once() {
        let mut e = two(L, 0, L, 100);
        e.extend(taps(L, 200));
        assert_eq!(run(&e), 1);
        e.extend(taps(L, 300));
        assert_eq!(run(&e), 2);
    }

    #[test]
    fn gap_and_tap_length_limits() {
        assert_eq!(run(&two(L, 0, L, 400)), 1); // gap exactly 350
        assert_eq!(run(&two(L, 0, L, 401)), 0);
        let long = [ev(L, true, 0), ev(L, false, 300)];
        assert_eq!(run(&[long, taps(L, 350)].concat()), 0);
        assert_eq!(run(&[taps(L, 0), [ev(L, true, 100), ev(L, false, 400)]].concat()), 0);
    }

    #[test]
    fn works_across_tick_wrap() {
        assert_eq!(run(&two(L, u32::MAX - 20, L, 80)), 1);
    }

    #[test]
    fn auto_repeat_does_not_shorten_a_held_key() {
        let mut e = vec![ev(L, true, 0), ev(L, true, 500), ev(L, false, 520)];
        e.extend(taps(L, 600));
        assert_eq!(run(&e), 0);
    }

    #[test]
    fn other_key_between_or_during_cancels() {
        let mut e = taps(L, 0).to_vec();
        e.extend([ev(A, true, 80), ev(A, false, 90)]);
        e.extend(taps(L, 120));
        assert_eq!(run(&e), 0);
        // Ctrl+C then Ctrl+V, with Ctrl auto-repeat after the letter.
        let e = [
            ev(L, true, 0),
            ev(A, true, 20),
            ev(L, true, 30),
            ev(A, false, 40),
            ev(L, false, 60),
            ev(L, true, 100),
            ev(A, true, 110),
            ev(A, false, 120),
            ev(L, false, 130),
        ];
        assert_eq!(run(&e), 0);
    }

    #[test]
    fn left_right_mixed_does_not_fire_but_restarts() {
        let mut e = two(L, 0, R, 100);
        assert_eq!(run(&e), 0);
        e.extend(taps(R, 200));
        assert_eq!(run(&e), 1);
        // Both held together.
        let both = [ev(L, true, 0), ev(R, true, 10), ev(R, false, 20), ev(L, false, 30)];
        assert_eq!(run(&[&both[..], &taps(L, 40)].concat()), 0);
    }

    #[test]
    fn altgr_injected_modifiers_and_mouse_are_ignored() {
        let mut altgr = two(L, 0, L, 100);
        altgr.iter_mut().for_each(|e| e.scan = ALTGR_FAKE_CTRL_SCAN);
        assert_eq!(run(&altgr), 0);

        let mut injected = two(L, 0, L, 100);
        injected.iter_mut().for_each(|e| e.injected = true);
        assert_eq!(run(&injected), 0);

        let mut shifted = two(L, 0, L, 100);
        shifted.iter_mut().for_each(|e| e.mods.shift = true);
        assert_eq!(run(&shifted), 0);

        let mut d = DoubleCtrl::new(350);
        taps(L, 0).iter().for_each(|e| {
            d.key(e);
        });
        assert!(d.pending());
        d.cancel();
        assert!(!taps(L, 100).iter().any(|e| d.key(e)));
    }

    const S: u16 = VK_LSHIFT;

    /// Feeds keys to both machines with the modifiers as Windows would report them: those from before
    /// each event. Gives how often each one fired.
    #[derive(Default)]
    struct Keys {
        down: Vec<u16>,
        now: u32,
        events: Vec<KeyEvent>,
    }

    impl Keys {
        fn at(mut self, now: u32) -> Self {
            self.now = now;
            self
        }
        fn key(mut self, vk: u16, down: bool) -> Self {
            let held = |keys: &[u16]| self.down.iter().any(|k| keys.contains(k));
            let mods = Modifiers {
                ctrl: held(&[L, R]),
                shift: held(&[S, VK_RSHIFT]),
                alt: held(&[0xA4, 0xA5]),
                win: held(&[0x5B]),
                altgr: false,
            };
            self.events.push(KeyEvent { mods, ..ev(vk, down, self.now) });
            self.down.retain(|k| *k != vk);
            if down {
                self.down.push(vk);
            }
            self.now = self.now.wrapping_add(40);
            self
        }
        fn press(self, vk: u16) -> Self {
            self.key(vk, true)
        }
        fn release(self, vk: u16) -> Self {
            self.key(vk, false)
        }
        fn tap(self, vk: u16) -> Self {
            self.press(vk).release(vk)
        }
        /// (folder menu, double Ctrl)
        fn fired(&self) -> (usize, usize) {
            let (mut shift, mut ctrl) = (CtrlDoubleShift::new(350), DoubleCtrl::new(350));
            let mut fired = (0, 0);
            for e in &self.events {
                fired.0 += usize::from(shift.key(e));
                fired.1 += usize::from(ctrl.key(e));
            }
            fired
        }
    }

    fn keys() -> Keys {
        Keys::default()
    }

    #[test]
    fn ctrl_held_and_shift_tapped_twice() {
        assert_eq!(keys().press(L).tap(S).tap(S).release(L).fired(), (1, 0));
        assert_eq!(keys().press(R).tap(VK_RSHIFT).tap(VK_RSHIFT).release(R).fired(), (1, 0));
        // On the release of the second tap, with Ctrl still down.
        let held = keys().press(L).tap(S).press(S);
        assert_eq!(held.fired(), (0, 0));
        assert_eq!(held.release(S).fired(), (1, 0));
        // Once, however often it goes on.
        assert_eq!(keys().press(L).tap(S).tap(S).tap(S).tap(S).release(L).fired(), (1, 0));
        assert_eq!(keys().press(L).tap(S).tap(S).release(L).press(L).tap(S).tap(S).fired(), (2, 0));
        // Ctrl held for long before, with its repeats.
        let mut held = keys().press(L);
        for _ in 0..20 {
            held = held.press(L);
        }
        assert_eq!(held.tap(S).press(L).tap(S).fired(), (1, 0));
        assert_eq!(keys().at(u32::MAX - 60).press(L).tap(S).tap(S).fired(), (1, 0));
    }

    #[test]
    fn shift_taps_have_the_same_limits_as_ctrl_taps() {
        let gap = |ms| {
            let first = keys().press(L).tap(S);
            let up = first.now - 40;
            first.at(up + ms).tap(S).fired().0
        };
        assert_eq!((gap(350), gap(351)), (1, 0));
        let long = |ms| {
            let first = keys().press(L).press(S);
            let down = first.now - 40;
            first.at(down + ms).release(S).tap(S).fired().0
        };
        assert_eq!((long(299), long(300)), (1, 0));
        // Repeats of Shift do not shorten it.
        assert_eq!(keys().press(L).press(S).press(S).at(500).press(S).release(S).tap(S).fired().0, 0);
        // Left and right are not one double tap, and both at once are none.
        assert_eq!(keys().press(L).tap(S).tap(VK_RSHIFT).fired().0, 0);
        assert_eq!(
            keys().press(L).press(S).press(VK_RSHIFT).release(S).release(VK_RSHIFT).tap(S).fired().0,
            0
        );
    }

    #[test]
    fn shortcuts_and_selecting_are_no_folder_menu() {
        const LEFT: u16 = 0x25;
        let none = |k: Keys, what: &str| assert_eq!(k.fired(), (0, 0), "{what}");
        none(keys().press(L).press(S).tap(A).release(S).release(L), "Ctrl+Shift+A");
        none(keys().press(L).press(S).tap(A).release(S).tap(S).tap(S), "and Shift goes on");
        none(keys().press(L).press(S).tap(LEFT).release(S).press(S).tap(LEFT).release(S), "selecting words");
        none(keys().press(L).tap(A).tap(S).tap(S), "after Ctrl+A");
        none(keys().press(L).tap(S).tap(A).tap(S), "a letter in between");
        none(keys().tap(S).tap(S), "Shift alone");
        none(keys().press(S).press(L).release(S).tap(S), "Shift first");
        none(keys().press(L).tap(S).release(L).tap(S), "Ctrl let go in between");
        none(keys().press(L).tap(S).release(L).press(L).tap(S), "and pressed again");
        none(keys().press(L).press(R).tap(S).tap(S), "both Ctrl keys");
        none(keys().press(0xA4).press(L).tap(S).tap(S), "with Alt");
        none(keys().press(L).tap(0xA4).tap(S).tap(S), "Alt before");
        none(keys().press(0x5B).press(L).tap(S).tap(S), "with the Windows key");
        none(keys().press(A).press(L).release(A).tap(S).tap(S), "a letter was still down");
        // The keyboard hook missed that Ctrl was released, for example in a window of an administrator.
        let mut missed = keys().press(L);
        missed.down.clear();
        none(missed.tap(S).tap(S), "Ctrl is not down any more");

        let change = |f: fn(&mut KeyEvent)| {
            let mut k = keys().press(L).tap(S).tap(S);
            k.events.iter_mut().for_each(f);
            k
        };
        none(change(|e| e.injected = true), "keys from a program");
        none(change(|e| e.scan = if e.vk == L { ALTGR_FAKE_CTRL_SCAN } else { e.scan }), "AltGr");
    }

    #[test]
    fn a_click_ends_the_shift_taps_and_time_only_the_ones_so_far() {
        let first = keys().press(L).tap(S);
        let all = keys().press(L).tap(S).tap(S).tap(S);
        let run = |stop: fn(&mut CtrlDoubleShift)| {
            let mut d = CtrlDoubleShift::new(350);
            assert!(!first.events.iter().any(|e| d.key(e)) && d.pending());
            stop(&mut d);
            assert!(!d.pending());
            all.events[first.events.len()..].iter().filter(|e| d.key(e)).count()
        };
        assert_eq!((run(CtrlDoubleShift::cancel), run(CtrlDoubleShift::expire)), (0, 1));
    }

    #[test]
    fn a_double_ctrl_is_no_folder_menu() {
        let shift_between = keys().tap(L).press(L).tap(S).tap(S).release(L);
        assert_eq!(shift_between.fired(), (1, 0), "the two Ctrl presses are no double tap");
        assert_eq!(keys().tap(L).tap(L).fired(), (0, 1));
        assert_eq!(keys().press(L).tap(S).tap(S).release(L).tap(L).fired(), (1, 0));
    }

    const TARGET: TypeTarget = TypeTarget { host: TypeHost::Explorer, top: 10, list: 11 };

    fn send(c: &mut TypeCapture, e: KeyEvent, text: &str) -> Verdict {
        c.key(&e, 10, || Some(TARGET), || Some(text.into()))
    }

    fn started() -> TypeCapture {
        let mut c = TypeCapture::default();
        let v = send(&mut c, ev(A, true, 0), "a");
        assert_eq!(v, Verdict::Start { text: "a".into(), target: TARGET });
        c
    }

    #[test]
    fn capture_swallows_text_and_edit_keys_with_their_releases() {
        let mut c = started();
        assert_eq!(send(&mut c, ev(A, false, 5), ""), Verdict::Swallow);
        assert_eq!(send(&mut c, ev(VK_SPACE, true, 10), " "), Verdict::More(" ".into()));
        for (vk, key) in [
            (VK_BACK, CapturedKey::Backspace),
            (VK_RETURN, CapturedKey::Enter),
            (VK_ESCAPE, CapturedKey::Escape),
        ] {
            assert_eq!(send(&mut c, ev(vk, true, 20), ""), Verdict::Key(key));
            assert_eq!(send(&mut c, ev(vk, false, 30), ""), Verdict::Swallow);
        }
        // Ends, but the release of the space press is still ours.
        c.end();
        assert_eq!(send(&mut c, ev(VK_SPACE, false, 40), ""), Verdict::Swallow);
        assert_eq!(send(&mut c, ev(VK_SPACE, false, 50), ""), Verdict::Pass);
    }

    #[test]
    fn combinations_and_other_keys_pass_while_capturing() {
        let mut c = started();
        let mut ctrl = ev(A, true, 10);
        ctrl.mods.ctrl = true;
        assert_eq!(send(&mut c, ctrl, "a"), Verdict::Pass);
        assert_eq!(send(&mut c, ev(0x28, true, 11), ""), Verdict::Pass); // arrow down
        assert_eq!(send(&mut c, ev(0x09, true, 12), "\t"), Verdict::Pass);
        let mut altgr = ev(0x51, true, 13);
        altgr.mods = Modifiers { ctrl: true, alt: true, altgr: true, ..Default::default() };
        assert_eq!(send(&mut c, altgr, "@"), Verdict::More("@".into()));
        let mut injected = ev(A, true, 14);
        injected.injected = true;
        assert_eq!(send(&mut c, injected, "a"), Verdict::Pass);
    }

    #[test]
    fn does_not_start_for_space_modifiers_dead_keys_or_other_windows() {
        let mut c = TypeCapture::default();
        assert_eq!(send(&mut c, ev(VK_SPACE, true, 0), " "), Verdict::Pass);
        assert_eq!(send(&mut c, ev(VK_RETURN, true, 0), "\r"), Verdict::Pass);
        for f in [
            |m: &mut Modifiers| m.ctrl = true,
            |m: &mut Modifiers| m.alt = true,
            |m: &mut Modifiers| m.win = true,
        ] {
            let mut e = ev(A, true, 0);
            f(&mut e.mods);
            assert_eq!(send(&mut c, e, "a"), Verdict::Pass);
        }
        let dead = c.key(&ev(0xBA, true, 0), 10, || Some(TARGET), || None);
        assert_eq!(dead, Verdict::Pass);
        let other = c.key(&ev(A, true, 0), 10, || None, || unreachable!());
        assert_eq!(other, Verdict::Pass);
        assert_eq!(c.capturing(), None);
    }

    #[test]
    fn foreground_change_ends_capture() {
        let mut c = started();
        let v = c.key(&ev(A, true, 10), 99, || None, || Some("a".into()));
        assert_eq!(v, Verdict::Pass);
        assert_eq!(c.capturing(), None);

        let mut c = started();
        c.foreground_changed(10);
        assert!(c.capturing().is_some());
        c.foreground_changed(99);
        assert!(c.capturing().is_none());
    }

    #[test]
    fn timeout_releases_the_keyboard_and_stays_released() {
        let mut c = started();
        assert_eq!(send(&mut c, ev(A, true, 1499), "b"), Verdict::More("b".into()));
        assert_eq!(send(&mut c, ev(A, true, 1500), "c"), Verdict::Pass);
        assert_eq!(send(&mut c, ev(A, true, 9000), "d"), Verdict::Pass);
        c.foreground_changed(99);
        assert!(matches!(send(&mut c, ev(A, true, 9100), "e"), Verdict::Start { .. }));
    }

    #[test]
    fn undeliverable_event_lets_the_key_through() {
        let mut c = started();
        c.abort(A);
        assert_eq!(send(&mut c, ev(A, false, 1), ""), Verdict::Pass);
        assert_eq!(c.capturing(), None);
    }
}
