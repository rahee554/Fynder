//! Text for display: sizes, dates, counts, paths.
use windows_platform::sys::{self, LocalTime};

pub fn count(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Up to 999 as it is, then `1.2k`, `12k`, `3.4m`.
pub fn short(n: usize) -> String {
    let part = |unit: usize, sign: &str| match n / unit {
        whole @ 0..10 if n % unit * 10 / unit > 0 => format!("{whole}.{}{sign}", n % unit * 10 / unit),
        whole => format!("{whole}{sign}"),
    };
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => part(1_000, "k"),
        _ => part(1_000_000, "m"),
    }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", count(n), if n == 1 { one } else { many })
}

pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let digits = usize::from(value < 9.95);
    format!("{value:.digits$} {}", UNITS[unit])
}

/// `Today 09:12`, `Yesterday 17:20`, or the date in the user's format.
/// `2026-12-28`, as the date filters read it.
pub fn day(unix: i64) -> String {
    sys::local_time(unix).map(|t| format!("{:04}-{:02}-{:02}", t.year, t.month, t.day)).unwrap_or_default()
}

pub fn time(unix: i64, now: i64) -> String {
    let Some(t) = sys::local_time(unix) else { return String::new() };
    let same_day = |other: Option<LocalTime>| {
        other.is_some_and(|o| (o.year, o.month, o.day) == (t.year, t.month, t.day))
    };
    if same_day(sys::local_time(now)) {
        format!("Today {:02}:{:02}", t.hour, t.minute)
    } else if same_day(sys::local_time(now - 86_400)) {
        format!("Yesterday {:02}:{:02}", t.hour, t.minute)
    } else {
        sys::short_date(t)
    }
}

/// `C:\Users\me\Documents` gives (`C:\Users\me`, `\Documents`): the head may be elided, the tail not.
pub fn split_path(folder: &str) -> (&str, &str) {
    match folder.trim_end_matches('\\').rfind('\\') {
        Some(i) if i > 2 => folder.split_at(i),
        _ => ("", folder),
    }
}

/// Last component of a folder path, or the drive.
pub fn folder_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches('\\');
    trimmed.rsplit('\\').next().filter(|s| !s.is_empty()).unwrap_or(trimmed)
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(count(0), "0");
        assert_eq!(count(999), "999");
        assert_eq!(count(1_234_567), "1,234,567");
        assert_eq!(plural(1, "item", "items"), "1 item");
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1024), "1.0 KB");
        assert_eq!(size(10 * 1024 * 1024), "10 MB");
        assert_eq!(size(1_023_999), "1.0 MB");
        assert!(size(u64::MAX).ends_with("PB"));
    }

    #[test]
    fn paths() {
        assert_eq!(split_path(r"C:\Users\me\Documents"), (r"C:\Users\me", r"\Documents"));
        assert_eq!(split_path(r"C:\Users"), ("", r"C:\Users"));
        assert_eq!(split_path(r"C:\"), ("", r"C:\"));
        assert_eq!(folder_name(r"C:\Users\me"), "me");
        assert_eq!(folder_name(r"C:\"), "C:");
        assert_eq!(folder_name(r"\\nas\share"), "share");
    }

    #[test]
    fn dates() {
        let now = now();
        assert!(time(now, now).starts_with("Today "));
        assert!(time(now - 86_400, now).starts_with("Yesterday "));
        assert!(!time(now - 40 * 86_400, now).contains("day "));
        assert_eq!(time(i64::MAX, now), "");
    }
}
