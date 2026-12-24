//! Hotkey text such as `Ctrl+Alt+Space`. Punctuation names follow the US layout's virtual keys.

use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub vk: u16,
}

/// A hotkey to register; `id` comes back in `PlatformEvent::Hotkey`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotkeySpec {
    pub id: u32,
    pub hotkey: Hotkey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    Empty,
    UnknownKey,
    /// Two non-modifier keys, or none.
    KeyCount,
    /// Only F keys may be used alone (or with Shift); anything else would take over typing.
    NeedsModifier,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "empty shortcut",
            Self::UnknownKey => "unknown key name",
            Self::KeyCount => "a shortcut needs exactly one key besides Ctrl, Alt, Shift and Win",
            Self::NeedsModifier => "add Ctrl, Alt or Win",
        })
    }
}

impl std::error::Error for ParseError {}

const NAMED: &[(&str, u16)] = &[
    ("Space", 0x20),
    ("Enter", 0x0D),
    ("Tab", 0x09),
    ("Esc", 0x1B),
    ("Backspace", 0x08),
    ("Delete", 0x2E),
    ("Insert", 0x2D),
    ("Home", 0x24),
    ("End", 0x23),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    (";", 0xBA),
    ("=", 0xBB),
    (",", 0xBC),
    ("-", 0xBD),
    (".", 0xBE),
    ("/", 0xBF),
    ("`", 0xC0),
    ("[", 0xDB),
    ("\\", 0xDC),
    ("]", 0xDD),
    ("'", 0xDE),
];

fn key_code(name: &str) -> Option<u16> {
    if let Some(&(_, vk)) = NAMED.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
        return Some(vk);
    }
    if name.eq_ignore_ascii_case("Escape") {
        return Some(0x1B);
    }
    if name.eq_ignore_ascii_case("Plus") {
        return Some(0xBB);
    }
    match name.as_bytes() {
        [c] if c.is_ascii_alphanumeric() => Some(u16::from(c.to_ascii_uppercase())),
        [b'f' | b'F', digits @ ..] if digits.first().is_some_and(u8::is_ascii_digit) => {
            let n: u16 = name[1..].parse().ok()?;
            (1..=24).contains(&n).then(|| 0x70 + n - 1)
        }
        _ => None,
    }
}

impl FromStr for Hotkey {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        if text.trim().is_empty() {
            return Err(ParseError::Empty);
        }
        let mut key = Hotkey::default();
        for part in text.split('+').map(str::trim) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => key.ctrl = true,
                "alt" => key.alt = true,
                "shift" => key.shift = true,
                "win" => key.win = true,
                _ => {
                    if key.vk != 0 {
                        return Err(ParseError::KeyCount);
                    }
                    key.vk = key_code(part).ok_or(ParseError::UnknownKey)?;
                }
            }
        }
        if key.vk == 0 {
            return Err(ParseError::KeyCount);
        }
        let function_key = (0x70..=0x87).contains(&key.vk);
        if !(key.ctrl || key.alt || key.win || function_key) {
            return Err(ParseError::NeedsModifier);
        }
        Ok(key)
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in
            [(self.ctrl, "Ctrl+"), (self.alt, "Alt+"), (self.shift, "Shift+"), (self.win, "Win+")]
        {
            if on {
                f.write_str(name)?;
            }
        }
        if let Some((name, _)) = NAMED.iter().find(|(_, vk)| *vk == self.vk) {
            f.write_str(name)
        } else if (0x70..=0x87).contains(&self.vk) {
            write!(f, "F{}", self.vk - 0x6F)
        } else {
            match u8::try_from(self.vk) {
                Ok(c) if c.is_ascii_alphanumeric() => write!(f, "{}", char::from(c)),
                _ => write!(f, "VK{:#04x}", self.vk),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format_round_trip() {
        for text in [
            "Ctrl+Alt+Space",
            "Win+S",
            "Ctrl+G",
            "Ctrl+Shift+F12",
            "F3",
            "Shift+F24",
            "Alt+\\",
            "Ctrl+`",
            "Win+;",
            "Ctrl+Alt+9",
        ] {
            assert_eq!(text.parse::<Hotkey>().unwrap().to_string(), text);
        }
        let k: Hotkey = " control + shift + g ".parse().unwrap();
        assert_eq!(k.to_string(), "Ctrl+Shift+G");
        assert_eq!("Ctrl+Plus".parse::<Hotkey>().unwrap().vk, 0xBB);
    }

    #[test]
    fn rejects_bad_text() {
        let err = |t: &str| t.parse::<Hotkey>().unwrap_err();
        assert_eq!(err(""), ParseError::Empty);
        assert_eq!(err("Ctrl"), ParseError::KeyCount);
        assert_eq!(err("Ctrl+A+B"), ParseError::KeyCount);
        assert_eq!(err("Ctrl+F25"), ParseError::UnknownKey);
        assert_eq!(err("Ctrl++"), ParseError::UnknownKey);
        assert_eq!(err("Ctrl+Fé"), ParseError::UnknownKey);
        assert_eq!(err("G"), ParseError::NeedsModifier);
        assert_eq!(err("Shift+Space"), ParseError::NeedsModifier);
    }
}
