//! Checks shared by settings, web keywords and commands. Pure; no I/O. Owner: SF-12.

use search_core::text::fold;
use std::collections::HashSet;

/// Upper bound for every list read from a settings file or an import.
pub(crate) const MAX_ITEMS: usize = 256;
pub(crate) const MAX_KEYWORD_CHARS: usize = 32;
pub(crate) const MAX_URL_BYTES: usize = 2048;

/// Trimmed text, or `None` when it is empty, too long or contains control characters.
pub(crate) fn clean_text(s: &str, max_chars: usize) -> Option<String> {
    let t = s.trim();
    if t.is_empty() || t.chars().count() > max_chars || t.chars().any(char::is_control) {
        return None;
    }
    Some(t.to_string())
}

/// Case-folded, trimmed form used for every comparison.
pub(crate) fn folded(s: &str) -> String {
    fold(s.trim())
}

/// A keyword is typed before a space: 1..=32 characters, no whitespace, control characters or `:`.
pub(crate) fn valid_keyword(s: &str) -> bool {
    let n = s.chars().count();
    (1..=MAX_KEYWORD_CHARS).contains(&n)
        && s.chars().all(|c| !c.is_whitespace() && !c.is_control() && c != ':')
}

/// `C:\...` or `\\server\share`. Device namespaces (`\\?\`, `\\.\`) are refused.
pub(crate) fn is_absolute_path(s: &str) -> bool {
    let b = s.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/');
    let unc = s.starts_with("\\\\")
        && s.len() > 2
        && !s[2..].starts_with('\\')
        && !s.starts_with("\\\\?")
        && !s.starts_with("\\\\.");
    drive || unc
}

/// `https://` or `http://` only, with a host, no whitespace and bounded length.
pub(crate) fn is_http_url(s: &str) -> bool {
    if s.len() > MAX_URL_BYTES || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let rest = if has_prefix_ci(s, "https://") {
        &s["https://".len()..]
    } else if has_prefix_ci(s, "http://") {
        &s["http://".len()..]
    } else {
        return false;
    };
    !rest.is_empty()
}

fn has_prefix_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// Keeps the first item for each key, in order.
pub(crate) fn dedupe_by<T>(items: &mut Vec<T>, key: impl Fn(&T) -> String) {
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(key(item)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyword_rules() {
        assert!(valid_keyword("g"));
        assert!(valid_keyword("c++"));
        assert!(!valid_keyword(""));
        assert!(!valid_keyword("a b"));
        assert!(!valid_keyword("a:b"));
        assert!(!valid_keyword("a\tb"));
        assert!(!valid_keyword(&"k".repeat(33)));
        assert!(valid_keyword(&"k".repeat(32)));
    }

    #[test]
    fn absolute_paths() {
        assert!(is_absolute_path(r"C:\Users"));
        assert!(is_absolute_path("e:/Projects"));
        assert!(is_absolute_path(r"\\nas\media"));
        assert!(!is_absolute_path("relative\\x"));
        assert!(!is_absolute_path("C:relative"));
        assert!(!is_absolute_path(r"\\?\C:\x"));
        assert!(!is_absolute_path(r"\\.\pipe\x"));
        assert!(!is_absolute_path(r"\\"));
    }

    #[test]
    fn http_only() {
        assert!(is_http_url("https://example.com/?q=1"));
        assert!(is_http_url("HTTP://example.com"));
        assert!(!is_http_url("https://"));
        assert!(!is_http_url("javascript:alert(1)"));
        assert!(!is_http_url("file:///C:/x"));
        assert!(!is_http_url("https://a b.com"));
        assert!(!is_http_url(&format!("https://{}", "a".repeat(MAX_URL_BYTES))));
    }

    #[test]
    fn clean_text_rules() {
        assert_eq!(clean_text("  hi  ", 5).as_deref(), Some("hi"));
        assert_eq!(clean_text("   ", 5), None);
        assert_eq!(clean_text("toolong", 3), None);
        assert_eq!(clean_text("a\u{0}b", 10), None);
    }

    #[test]
    fn dedupe_keeps_first() {
        let mut v = vec!["A", "a", "b", "A"];
        dedupe_by(&mut v, |s| folded(s));
        assert_eq!(v, vec!["A", "b"]);
    }
}
