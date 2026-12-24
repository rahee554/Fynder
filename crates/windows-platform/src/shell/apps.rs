//! Installed applications: `shell:AppsFolder` (Start menu shortcuts and packaged apps) plus the App
//! Paths registry keys for programs without a shortcut. Read only apart from launching.
//!
//! Entries dropped as noise:
//! * the target or id is a web link, or a document (`.url .chm .hlp .htm .html .pdf .txt .rtf`);
//! * the id is a local path that no longer exists (stale shortcut);
//! * the program is an uninstaller (`unins000.exe`, `uninst*.exe`, `uninstall*.exe`);
//! * for classic apps only (packaged ids contain `!`, so "Get Help" stays): the name starts with
//!   "uninstall" or ends with "uninstall", "uninstaller", " help", " documentation", " manual",
//!   " website", " web site", " on the web", " readme" or " release notes".
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use windows::core::{Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_SUCCESS, FILETIME};
use windows::Win32::Storage::EnhancedStorage::PKEY_Link_TargetParsingPath;
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, HKEY, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2, SHGetKnownFolderItem,
    KF_FLAG_DEFAULT, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};

use super::actions::{self, ActionError};
use super::{from_wide, take_pwstr, wide, ComGuard};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    pub name: String,
    /// AppsFolder parsing name (often an AUMID), or the full exe path for App Paths entries.
    pub id: String,
    pub target: Option<String>,
    /// Start menu shortcut with the same name.
    pub path: Option<String>,
    /// Lower case exe stem and initials.
    pub keywords: Vec<String>,
}

/// Every installed application, sorted by name.
pub fn list() -> windows::core::Result<Vec<AppEntry>> {
    let _com = ComGuard::new();
    let mut shortcuts = HashMap::new();
    for dir in start_menu_dirs() {
        collect_shortcuts(&dir, 0, &mut shortcuts);
    }

    let mut apps = Vec::new();
    let mut seen = HashSet::new();
    // SAFETY: plain COM calls; every interface is released on drop and every string through
    // take_pwstr.
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut next = [None];
            let mut got = 0;
            if items.Next(&mut next, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            let Some(item) = next[0].take() else { break };
            let Ok(name) = item.GetDisplayName(SIGDN_NORMALDISPLAY).map(take_pwstr) else { continue };
            let Ok(id) = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).map(take_pwstr) else {
                continue;
            };
            let target = item
                .cast::<IShellItem2>()
                .and_then(|i| i.GetString(&PKEY_Link_TargetParsingPath))
                .map(take_pwstr)
                .ok()
                .filter(|t| !t.is_empty());
            if name.is_empty() || id.is_empty() || is_noise(&name, &id, target.as_deref()) || is_gone(&id) {
                continue;
            }
            if seen.insert((name.to_lowercase(), target.clone().unwrap_or_else(|| id.clone()).to_lowercase()))
            {
                let path = shortcuts.get(&name.to_lowercase()).cloned();
                let keywords = keywords(&name, target.as_deref());
                apps.push(AppEntry { name, id, target, path, keywords });
            }
        }
    }

    add_app_paths(&mut apps);
    apps.sort_by_cached_key(|a| a.name.to_lowercase());
    Ok(apps)
}

/// A shortcut to a program that was removed. Network paths are not checked.
fn is_gone(id: &str) -> bool {
    let p = Path::new(id);
    p.is_absolute() && !super::is_remote(p) && !p.exists()
}

fn is_noise(name: &str, id: &str, target: Option<&str>) -> bool {
    for s in [Some(id), target].into_iter().flatten() {
        let s = s.to_lowercase();
        if ["http:", "https:", "ftp:", "mailto:"].iter().any(|p| s.starts_with(p))
            || [".url", ".chm", ".hlp", ".htm", ".html", ".pdf", ".txt", ".rtf"]
                .iter()
                .any(|e| s.ends_with(e))
        {
            return true;
        }
    }
    if let Some(stem) = target.and_then(|t| Path::new(t).file_stem()) {
        let stem = stem.to_string_lossy().to_lowercase();
        if stem.starts_with("uninst") || stem.starts_with("unins0") {
            return true;
        }
    }
    if id.contains('!') {
        return false;
    }
    let n = name.to_lowercase();
    n.starts_with("uninstall")
        || [
            "uninstall",
            "uninstaller",
            " help",
            " documentation",
            " manual",
            " website",
            " web site",
            " on the web",
            " readme",
            " release notes",
        ]
        .iter()
        .any(|s| n.ends_with(s))
}

fn keywords(name: &str, target: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(stem) = target.and_then(|t| Path::new(t).file_stem()) {
        out.push(stem.to_string_lossy().to_lowercase());
    }
    let initials: String = name
        .split(|c: char| !c.is_alphanumeric())
        .filter_map(|w| w.chars().next())
        .flat_map(char::to_lowercase)
        .collect();
    if initials.chars().count() >= 2 && !out.contains(&initials) {
        out.push(initials);
    }
    out
}

fn start_menu_dirs() -> Vec<PathBuf> {
    ["APPDATA", "ProgramData"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|base| PathBuf::from(base).join(r"Microsoft\Windows\Start Menu\Programs"))
        .collect()
}

fn collect_shortcuts(dir: &Path, depth: u32, out: &mut HashMap<String, String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            if depth < 6 {
                collect_shortcuts(&path, depth + 1, out);
            }
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
            if let Some(stem) = path.file_stem() {
                out.entry(stem.to_string_lossy().to_lowercase())
                    .or_insert_with(|| path.to_string_lossy().into_owned());
            }
        }
    }
}

struct Key(HKEY);

impl Key {
    fn open(root: HKEY, path: &str) -> Option<Key> {
        let w = wide(path);
        let mut key = HKEY::default();
        // SAFETY: w is NUL terminated; the key is closed by Drop.
        let rc = unsafe { RegOpenKeyExW(root, PCWSTR(w.as_ptr()), None, KEY_READ, &mut key) };
        (rc == ERROR_SUCCESS).then_some(Key(key))
    }

    fn subkeys(&self) -> Vec<String> {
        let mut out = Vec::new();
        for index in 0.. {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            // SAFETY: name and len describe the same buffer.
            let rc = unsafe {
                RegEnumKeyExW(self.0, index, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None)
            };
            if rc != ERROR_SUCCESS {
                break;
            }
            out.push(from_wide(&name).to_string_lossy().into_owned());
        }
        out
    }

    /// Default value of a subkey, environment variables expanded.
    fn default_value(&self, subkey: &str) -> Option<String> {
        let sub = wide(subkey);
        let mut buf = [0u16; 1024];
        let mut size = std::mem::size_of_val(&buf) as u32;
        // SAFETY: buf is `size` bytes long and stays valid for the call.
        let rc = unsafe {
            RegGetValueW(
                self.0,
                PCWSTR(sub.as_ptr()),
                PCWSTR::null(),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        (rc == ERROR_SUCCESS).then(|| from_wide(&buf).to_string_lossy().into_owned())
    }

    fn last_write(&self) -> u64 {
        let mut time = FILETIME::default();
        // SAFETY: only the last write time is requested, into a local.
        let rc = unsafe {
            RegQueryInfoKeyW(
                self.0,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                Some(&mut time),
            )
        };
        if rc != ERROR_SUCCESS {
            return 0;
        }
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened by us, closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn add_app_paths(apps: &mut Vec<AppEntry>) {
    const APP_PATHS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths";
    let mut targets: HashSet<String> =
        apps.iter().filter_map(|a| a.target.as_ref()).map(|t| t.to_lowercase()).collect();
    let mut names: HashSet<String> = apps.iter().map(|a| a.name.to_lowercase()).collect();
    for a in apps.iter() {
        names.extend(a.keywords.iter().cloned());
    }
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let Some(key) = Key::open(root, APP_PATHS) else { continue };
        for sub in key.subkeys() {
            let Some(value) = key.default_value(&sub) else { continue };
            let exe = value.trim().trim_matches('"').to_string();
            let path = Path::new(&exe);
            let is_exe = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
            if !is_exe || !path.is_absolute() || super::is_remote(path) || !path.is_file() {
                continue;
            }
            let Some(stem) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else { continue };
            if is_noise(&stem, &exe, Some(&exe))
                || names.contains(&stem.to_lowercase())
                || !targets.insert(exe.to_lowercase())
            {
                continue;
            }
            names.insert(stem.to_lowercase());
            apps.push(AppEntry {
                keywords: keywords(&stem, Some(&exe)),
                name: stem,
                id: exe.clone(),
                target: Some(exe),
                path: None,
            });
        }
    }
}

/// The shell name under which an entry is opened.
pub(crate) fn shell_name(app: &AppEntry) -> String {
    if Path::new(&app.id).is_absolute() {
        app.id.clone()
    } else {
        format!(r"shell:AppsFolder\{}", app.id)
    }
}

pub fn launch(app: &AppEntry) -> Result<(), ActionError> {
    actions::open_shell_name(&shell_name(app), None)
}

/// Packaged apps generally can not be elevated; Windows' error is returned.
pub fn launch_as_admin(app: &AppEntry) -> Result<(), ActionError> {
    // The shortcut keeps its arguments, the bare target would not.
    let shortcut = app.path.clone().filter(|p| Path::new(p).is_file());
    let exe = app.target.clone().filter(|t| {
        Path::new(t).extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) && Path::new(t).is_file()
    });
    let name = shortcut.or(exe).unwrap_or_else(|| shell_name(app));
    actions::open_shell_name(&name, Some("runas"))
}

/// Changes when a Start menu folder or the set of packaged apps changes. Cheap: folder times only.
pub fn watch_token() -> u64 {
    let mut hasher = DefaultHasher::new();
    for dir in start_menu_dirs() {
        hash_dirs(&dir, 0, &mut hasher);
    }
    const PACKAGES: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";
    Key::open(HKEY_CURRENT_USER, PACKAGES).map_or(0, |k| k.last_write()).hash(&mut hasher);
    hasher.finish()
}

fn hash_dirs(dir: &Path, depth: u32, hasher: &mut DefaultHasher) {
    if let Ok(t) = std::fs::metadata(dir).and_then(|m| m.modified()) {
        dir.hash(hasher);
        t.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos().hash(hasher);
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if depth < 6 && entry.file_type().is_ok_and(|t| t.is_dir()) {
            hash_dirs(&entry.path(), depth + 1, hasher);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_rule() {
        assert!(is_noise("Uninstall Foo", "foo", None));
        assert!(is_noise("Foo", "foo", Some(r"C:\p\unins000.exe")));
        assert!(is_noise("Foo Website", "x", None));
        assert!(is_noise("Foo", "https://example.com/", None));
        assert!(is_noise("Manual", "x", Some(r"C:\p\manual.PDF")));
        assert!(!is_noise("Get Help", "Microsoft.GetHelp_8wekyb3d8bbwe!App", None));
        assert!(!is_noise("Notepad", "notepad", Some(r"C:\Windows\notepad.exe")));
        assert_eq!(keywords("Visual Studio Code", Some(r"C:\x\Code.exe")), ["code", "vsc"]);
    }

    #[test]
    fn lists_this_machine() {
        let start = std::time::Instant::now();
        let apps = list().expect("list apps");
        let elapsed = start.elapsed();
        let packaged = apps.iter().filter(|a| a.id.contains('!')).count();
        let with_target = apps.iter().filter(|a| a.target.is_some()).count();
        let with_lnk = apps.iter().filter(|a| a.path.is_some()).count();
        let app_paths = apps.iter().filter(|a| Path::new(&a.id).is_absolute()).count();
        let t = std::time::Instant::now();
        let token = watch_token();
        println!(
            "apps={} packaged={packaged} with_target={with_target} with_lnk={with_lnk} \
             app_paths_or_absolute={app_paths} list={elapsed:?} watch_token={:?}",
            apps.len(),
            t.elapsed()
        );
        assert!(apps.len() > 10);
        assert_eq!(token, watch_token());
        let ids: HashSet<_> = apps.iter().map(|a| &a.id).collect();
        println!("distinct ids={}", ids.len());
        // Launching goes through this name, so every entry must parse (nothing is started).
        let _com = ComGuard::new();
        let bad: Vec<_> = apps
            .iter()
            .filter(|a| super::super::Pidl::parse(shell_name(a)).is_err())
            .map(|a| &a.name)
            .collect();
        println!("unparsable={bad:?}");
        assert!(bad.is_empty());
    }

    /// Starts Notepad normally and, after a UAC prompt, elevated. Check that both windows appear.
    #[test]
    #[ignore = "starts programs"]
    fn launch_notepad() {
        let apps = list().expect("list apps");
        let app = apps.iter().find(|a| a.name == "Notepad").expect("Notepad");
        launch(app).expect("launch");
        launch_as_admin(app).expect("launch elevated");
    }
}
