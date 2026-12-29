//! Pure path helpers.

/// Backslashes only, no trailing backslash except on a drive root.
pub fn normalize(path: &str) -> String {
    let mut out = path.trim().replace('/', "\\");
    while out.ends_with('\\') && out.len() > 2 {
        out.pop();
    }
    if out.len() == 2 && out.ends_with(':') {
        out.push('\\');
    }
    out
}

/// Case-insensitive comparison of normalised paths.
pub fn same(a: &str, b: &str) -> bool {
    normalize(a).to_lowercase() == normalize(b).to_lowercase()
}

/// A drive or UNC path. Rejects URLs, `shell:` names and relative paths before they reach the shell.
pub fn is_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    let unc = b.len() > 2 && path.starts_with("\\\\") && !path.starts_with("\\\\.\\");
    drive || unc
}

/// Parent folder and leaf name of an absolute path; `None` for roots.
pub fn split(path: &str) -> Option<(String, String)> {
    let path = normalize(path);
    let (parent, leaf) = path.rsplit_once('\\')?;
    let share_root = path.starts_with("\\\\") && path[2..].matches('\\').count() < 2;
    if leaf.is_empty() || share_root {
        return None;
    }
    Some((normalize(parent), leaf.to_owned()))
}

/// The filesystem path in an address band caption such as `Address: C:\Users`. The label is
/// localised, so only the path is looked for. Captions showing a display name give `None`.
pub fn in_caption(caption: &str) -> Option<String> {
    let b = caption.as_bytes();
    (0..b.len())
        .filter(|&i| i == 0 || b[i - 1] == b' ')
        .filter(|&i| caption.is_char_boundary(i))
        .map(|i| &caption[i..])
        .find(|rest| is_absolute(rest))
        .map(normalize)
}

/// Whether an address band caption without a path names `name`: `Address: Downloads`.
pub fn names(caption: &str, name: &str) -> bool {
    caption.strip_suffix(name).is_some_and(|label| label.is_empty() || label.ends_with(": "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_caption_with_only_a_name() {
        assert!(names("Address: Downloads", "Downloads") && names("Downloads", "Downloads"));
        assert!(!names("Address: Old Downloads", "Downloads") && !names("Address: Music", "Downloads"));
    }

    #[test]
    fn normalisation() {
        assert_eq!(normalize("C:/Users/x/"), r"C:\Users\x");
        assert_eq!(normalize(r"C:\"), r"C:\");
        assert_eq!(normalize("C:"), r"C:\");
        assert!(same(r"c:\TEMP\", r"C:\temp"));
        assert!(!same(r"C:\temp", r"C:\temp2"));
    }

    #[test]
    fn absolute() {
        for ok in [r"C:\", r"d:\a b", r"\\server\share"] {
            assert!(is_absolute(ok), "{ok}");
        }
        for bad in ["", "C:", "a\\b", "shell:startup", "http://x", "::{20D04FE0}", r"\\.\C:"] {
            assert!(!is_absolute(bad), "{bad}");
        }
    }

    #[test]
    fn splitting() {
        assert_eq!(split(r"C:\a\b.txt"), Some((r"C:\a".into(), "b.txt".into())));
        assert_eq!(split(r"C:\a"), Some((r"C:\".into(), "a".into())));
        assert_eq!(split(r"C:\"), None);
        assert_eq!(split(r"\\s\share"), None);
        assert_eq!(split(r"\\s\share\f"), Some((r"\\s\share".into(), "f".into())));
    }

    #[test]
    fn captions() {
        assert_eq!(in_caption(r"Address: C:\a b"), Some(r"C:\a b".into()));
        assert_eq!(in_caption(r"Adresse : \\s\x"), Some(r"\\s\x".into()));
        assert_eq!(in_caption(r"Адрес: D:\"), Some(r"D:\".into()));
        assert_eq!(in_caption("Address: Documents"), None);
        assert_eq!(in_caption("Address: This PC"), None);
    }
}
