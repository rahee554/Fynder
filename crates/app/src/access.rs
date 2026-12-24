//! Which folders this user may list. Only needed for volumes whose index came from the file table:
//! that scan runs with administrator rights and sees every name (docs/SECURITY.md).
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};
use windows_platform::sys;

const LIFETIME: Duration = Duration::from_secs(300);
const MAX_ENTRIES: usize = 8192;

#[derive(Default)]
pub struct Access {
    seen: Mutex<HashMap<String, (bool, Instant)>>,
}

impl Access {
    /// The answer if it is known and fresh. Never blocks on the disk.
    pub fn known(&self, folder: &str) -> Option<bool> {
        let seen = self.seen.lock();
        seen.get(folder).filter(|(_, at)| at.elapsed() < LIFETIME).map(|(ok, _)| *ok)
    }

    /// Asks Windows if needed. The folder and all its parents must be listable: a file table scan
    /// would otherwise show what lies below a folder that Explorer refuses to open. Worker threads only.
    pub fn check(&self, folder: &str) -> bool {
        if let Some(ok) = self.known(folder) {
            return ok;
        }
        let path = Path::new(folder);
        let ok = path.parent().is_none_or(|p| self.check(&p.to_string_lossy())) && sys::can_list(path);
        let mut seen = self.seen.lock();
        if seen.len() >= MAX_ENTRIES {
            seen.clear();
        }
        seen.insert(folder.to_string(), (ok, Instant::now()));
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_and_includes_parents() {
        let a = Access::default();
        let temp = std::env::temp_dir().to_string_lossy().trim_end_matches('\\').to_string();
        assert_eq!(a.known(&temp), None);
        assert!(a.check(&temp));
        assert_eq!(a.known(&temp), Some(true));
        assert!(!a.check(r"C:\System Volume Information\anything"));
        assert_eq!(a.known(r"C:\System Volume Information"), Some(false));
    }
}
