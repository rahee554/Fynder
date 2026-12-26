//! Automatic updates (docs/UPDATE.md): everything that needs no Windows API. Versions, `latest.json`,
//! the addresses, the line between the two processes, when to look, and the files that are swapped.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Where `latest.json` is.
pub const PAGES: &str = "https://rahee554.github.io/Fynder/";
/// Where the releases are.
pub const RELEASES: &str = "https://github.com/rahee554/Fynder/releases/";
pub const MAX_LATEST_BYTES: u64 = 16 * 1024;
pub const MAX_DOWNLOAD_BYTES: u64 = 64 << 20;
/// The one line that the looking process writes.
pub const MAX_REPORT_BYTES: u64 = 8 * 1024;
/// In the update folder: the last version that was installed or tried.
pub const TRIED_FILE: &str = "tried.txt";
/// The portable program that was replaced, until the next start.
pub const OLD_EXE: &str = "fynder-old.exe";
const NEW_EXE: &str = "fynder-new.exe";

/// Three numbers. Anything else, such as a pre-release or a path, is not a version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let number = |part: &str| {
            let plain = !part.is_empty() && part.len() <= 9 && part.bytes().all(|b| b.is_ascii_digit());
            (plain && (part.len() == 1 || !part.starts_with('0'))).then(|| part.parse::<u32>().ok())?
        };
        let mut parts = text.split('.');
        let version = Version(number(parts.next()?)?, number(parts.next()?)?, number(parts.next()?)?);
        parts.next().is_none().then_some(version)
    }

    /// Whether this release is newer than a program of version `own`. A program that is a pre-release
    /// (`0.2.0-rc1`) is older than its release.
    pub fn is_newer_than(self, own: &str) -> bool {
        match own.split_once('-') {
            Some((core, _)) => Version::parse(core).is_some_and(|own| self >= own),
            None => Version::parse(own).is_some_and(|own| self > own),
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// What the looking process may download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Setup,
    Portable,
    /// Only say which version there is.
    None,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Setup => "setup",
            Kind::Portable => "portable",
            Kind::None => "none",
        }
    }

    pub fn from_name(name: &str) -> Option<Kind> {
        [Kind::Setup, Kind::Portable, Kind::None].into_iter().find(|k| k.name() == name)
    }

    /// The name of the release file.
    pub fn file_name(self) -> Option<&'static str> {
        match self {
            Kind::Setup => Some("Fynder-Setup.exe"),
            Kind::Portable => Some("Fynder-Portable.zip"),
            Kind::None => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub size: u64,
    /// 64 lower case hex digits.
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Latest {
    pub version: Version,
    pub setup: Asset,
    pub portable: Asset,
}

impl Latest {
    pub fn asset(&self, kind: Kind) -> Option<&Asset> {
        match kind {
            Kind::Setup => Some(&self.setup),
            Kind::Portable => Some(&self.portable),
            Kind::None => None,
        }
    }
}

fn hash(text: &str) -> Option<String> {
    (text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())).then(|| text.to_ascii_lowercase())
}

/// Reads `latest.json`. Unknown fields are ignored; the file has no addresses.
pub fn parse_latest(bytes: &[u8]) -> Result<Latest, &'static str> {
    #[derive(Deserialize)]
    struct RawAsset {
        size: u64,
        sha256: String,
    }
    #[derive(Deserialize)]
    struct Raw {
        version: String,
        setup: RawAsset,
        portable: RawAsset,
    }
    if bytes.len() as u64 > MAX_LATEST_BYTES {
        return Err("The list of versions is too large");
    }
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(bytes);
    let raw: Raw = serde_json::from_slice(body).map_err(|_| "The list of versions can not be read")?;
    let asset = |a: RawAsset| {
        let size = (1..=MAX_DOWNLOAD_BYTES).contains(&a.size).then_some(a.size);
        Some(Asset { size: size?, sha256: hash(&a.sha256)? })
    };
    let bad = "The list of versions names a file that can not be right";
    Ok(Latest {
        version: Version::parse(&raw.version).ok_or("The list of versions names no version")?,
        setup: asset(raw.setup).ok_or(bad)?,
        portable: asset(raw.portable).ok_or(bad)?,
    })
}

/// The address of `latest.json`. `test`: the place of everything in a test build.
pub fn latest_url(test: Option<&str>) -> String {
    format!("{}latest.json", test.map_or_else(|| PAGES.to_string(), slashed))
}

/// The address of a release file, made from the version alone.
pub fn file_url(test: Option<&str>, version: Version, kind: Kind) -> Option<String> {
    let name = kind.file_name()?;
    Some(match test {
        Some(base) => format!("{}{name}", slashed(base)),
        None => format!("{RELEASES}download/v{version}/{name}"),
    })
}

/// The page of a release, for a copy that does not update itself.
pub fn page_url(version: Version) -> String {
    format!("{RELEASES}tag/v{version}")
}

fn slashed(base: &str) -> String {
    format!("{}/", base.trim_end_matches('/'))
}

/// What the looking process says, as one line of JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Report {
    Current,
    Newer { version: String },
    Ready { version: String, file: String, sha256: String },
    Failed { why: String },
}

impl Report {
    pub fn line(&self) -> String {
        // Strings and a tag only, which can always be written.
        serde_json::to_string(self).unwrap_or_default() + "\n"
    }

    /// `None`: nothing that the program could have written.
    pub fn parse(bytes: &[u8]) -> Option<Report> {
        if bytes.len() as u64 > MAX_REPORT_BYTES {
            return None;
        }
        let report: Report = serde_json::from_slice(bytes).ok()?;
        let fits = match &report {
            Report::Current | Report::Failed { .. } => true,
            Report::Newer { version } => Version::parse(version).is_some(),
            Report::Ready { version, sha256, .. } => {
                Version::parse(version).is_some() && hash(sha256).is_some()
            }
        };
        fits.then_some(report)
    }
}

/// A version is installed by itself once: without this a faulty release would go round in circles.
pub fn may_install_by_itself(tried: Option<&str>, version: Version) -> bool {
    tried.is_none_or(|t| Version::parse(t.trim()) != Some(version))
}

const FIRST_LOOK: Duration = Duration::from_secs(60);
const TEST_FIRST_LOOK: Duration = Duration::from_secs(2);
const AGAIN: Duration = Duration::from_secs(4 * 60 * 60);
/// Mostly a computer that has no network yet.
const AFTER_FAILURE: Duration = Duration::from_secs(15 * 60);
/// When the user opens Fynder, a look that is older than this is made again.
const WHEN_USED: Duration = Duration::from_secs(60 * 60);

/// When the next look is due. Counts running time, so a clock that is set does not matter.
#[derive(Clone, Copy, Debug)]
pub struct Schedule {
    from: Instant,
    wait: Duration,
}

impl Schedule {
    pub fn new(start: Instant, test: bool) -> Schedule {
        Schedule { from: start, wait: if test { TEST_FIRST_LOOK } else { FIRST_LOOK } }
    }

    /// A look that is due at once.
    pub fn due(now: Instant) -> Schedule {
        Schedule { from: now, wait: Duration::ZERO }
    }

    pub fn is_due(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.from) >= self.wait
    }

    /// The user opened Fynder.
    pub fn used(&mut self) {
        self.wait = self.wait.min(WHEN_USED);
    }

    pub fn looked(&mut self, now: Instant, ok: bool) {
        *self = Schedule { from: now, wait: if ok { AGAIN } else { AFTER_FAILURE } };
    }
}

// Files ----------------------------------------------------------------------------------------------

/// Removes a file, a folder with all in it, or a link. A link is never followed: what it leads to stays.
pub fn remove(path: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if meta.file_type().is_symlink() {
        // A link to a folder is removed as a folder, one to a file as a file.
        fs::remove_dir(path).or_else(|_| fs::remove_file(path))
    } else if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// `path` as a folder of its own: a link or a file in its place is removed first.
pub fn real_folder(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => return Ok(()),
        Ok(_) => remove(path)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    fs::create_dir_all(path)
}

/// Removes everything in the folder `path` but `keep`.
pub fn remove_others(path: &Path, keep: &str) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if !entry.file_name().eq_ignore_ascii_case(keep) {
            remove(&entry.path())?;
        }
    }
    Ok(())
}

/// Empties the update folder of what is not newer than the program: downloads, the note of what was
/// tried, and what an installation left behind. What can not be removed now stays for the next time.
pub fn clean_folder(folder: &Path, own: &str) {
    let Ok(meta) = fs::symlink_metadata(folder) else { return };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        let _ = remove(folder);
        return;
    }
    let Ok(entries) = fs::read_dir(folder) else { return };
    let newer = |text: &str| Version::parse(text.trim()).is_some_and(|v| v.is_newer_than(own));
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let keep = if name == TRIED_FILE {
            fs::read_to_string(entry.path()).is_ok_and(|t| newer(&t))
        } else {
            newer(&name)
        };
        if !keep {
            let _ = remove(&entry.path());
        }
    }
}

/// Puts the files of `unpacked` in the place of the portable program at `exe`, keeping the old program as
/// `fynder-old.exe` next to it and the other old files in `backup`. If anything fails, all is as before.
pub fn swap(unpacked: &Path, exe: &Path, backup: &Path) -> io::Result<()> {
    let dir = exe.parent().ok_or_else(|| io::Error::other("the program has no folder"))?;
    let program = unpacked.join("fynder.exe");
    let fits = fs::symlink_metadata(&program).is_ok_and(|m| m.is_file() && m.len() > 0);
    if !fits {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the download has no program in it"));
    }
    // Only the files at the top: the folder `fynder-data` belongs to the user.
    let mut others = Vec::new();
    for entry in fs::read_dir(unpacked)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && !entry.file_name().eq_ignore_ascii_case("fynder.exe") {
            others.push(entry.file_name());
        }
    }
    real_folder(backup)?;
    let (old, new) = (dir.join(OLD_EXE), dir.join(NEW_EXE));
    remove(&old)?;
    // Copied next to the old one first, so that there is only a moment without a program.
    remove(&new)?;
    // On the disk before it takes the name, or a power cut could leave an empty program.
    let copied =
        fs::copy(&program, &new).and_then(|_| fs::OpenOptions::new().write(true).open(&new)?.sync_all());
    if let Err(e) = copied {
        let _ = remove(&new);
        return Err(e);
    }
    if let Err(e) = fs::rename(exe, &old) {
        let _ = remove(&new);
        return Err(e);
    }
    if let Err(e) = fs::rename(&new, exe) {
        let _ = fs::rename(&old, exe);
        let _ = remove(&new);
        return Err(e);
    }
    let mut done: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    for name in others {
        let target = dir.join(&name);
        let kept = backup.join(&name);
        let step = (|| {
            let had = fs::symlink_metadata(&target).is_ok();
            if had {
                fs::rename(&target, &kept)?;
            }
            done.push((target.clone(), had.then_some(kept)));
            fs::copy(unpacked.join(&name), &target).map(drop)
        })();
        if let Err(e) = step {
            for (target, kept) in done.iter().rev() {
                let _ = remove(target);
                if let Some(kept) = kept {
                    let _ = fs::rename(kept, target);
                }
            }
            let _ = remove(exe);
            let _ = fs::rename(&old, exe);
            return Err(e);
        }
    }
    Ok(())
}

/// Undoes a swap whose new program can not be started. The other files stay: the program needs none.
pub fn bring_back(exe: &Path) -> io::Result<()> {
    let dir = exe.parent().ok_or_else(|| io::Error::other("the program has no folder"))?;
    let (old, new) = (dir.join(OLD_EXE), dir.join(NEW_EXE));
    fs::symlink_metadata(&old)?;
    remove(&new)?;
    // The next start deletes it. It may be gone already, taken by the antivirus program.
    match fs::rename(exe, &new) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    fs::rename(&old, exe)
}

/// Deletes what the last swap left next to the program. False: the old program is still held.
pub fn remove_old_program(exe: &Path) -> bool {
    let Some(dir) = exe.parent() else { return true };
    let own = exe.file_name().unwrap_or_default();
    [OLD_EXE, NEW_EXE]
        .into_iter()
        .filter(|name| !own.eq_ignore_ascii_case(name))
        .all(|name| remove(&dir.join(name)).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::testutil::TempDir;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn a_version_is_three_plain_numbers() {
        assert_eq!(v("0.2.0"), Version(0, 2, 0));
        assert_eq!(v("10.0.305").to_string(), "10.0.305");
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.3-rc1",
            "1.2.3+4",
            " 1.2.3",
            "1.2.3 ",
            "01.2.3",
            "1..3",
            "1.2.-3",
            "1.2.+3",
            "../x",
            "1.2.3/..",
            r"..\..\x",
            "1.2.3000000000",
            "１.2.3",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn only_a_higher_version_is_newer() {
        assert!(v("0.2.0").is_newer_than("0.1.9"));
        assert!(v("0.10.0").is_newer_than("0.9.0"));
        assert!(v("1.0.0").is_newer_than("0.99.99"));
        assert!(!v("0.1.0").is_newer_than("0.1.0"));
        assert!(!v("0.1.0").is_newer_than("0.2.0"));
        assert!(v("0.2.0").is_newer_than("0.2.0-rc1"));
        assert!(!v("0.1.0").is_newer_than("0.2.0-rc1"));
        assert!(!v("9.9.9").is_newer_than("nonsense"));
    }

    fn latest(version: &str, size: u64, sha: &str) -> String {
        format!(
            r#"{{"version":"{version}","new":1,"setup":{{"size":{size},"sha256":"{sha}","url":"x"}},
                "portable":{{"size":2,"sha256":"{}"}}}}"#,
            "b".repeat(64)
        )
    }

    #[test]
    fn latest_is_read_and_checked() {
        let sha = "A".repeat(64);
        let read = parse_latest(latest("0.2.0", 7, &sha).as_bytes()).unwrap();
        assert_eq!(read.version, Version(0, 2, 0));
        assert_eq!(read.setup, Asset { size: 7, sha256: "a".repeat(64) });
        assert_eq!(read.asset(Kind::Portable).map(|a| a.size), Some(2));
        assert_eq!(read.asset(Kind::None), None);
        for bad in [
            latest("../x", 7, &sha),
            latest("0.2.0-rc1", 7, &sha),
            latest("0.2.0", 0, &sha),
            latest("0.2.0", MAX_DOWNLOAD_BYTES + 1, &sha),
            latest("0.2.0", 7, "abc"),
            latest("0.2.0", 7, &"g".repeat(64)),
            "{}".into(),
            "not json".into(),
        ] {
            assert!(parse_latest(bad.as_bytes()).is_err(), "{bad}");
        }
        let long = latest("0.2.0", 7, &sha) + &" ".repeat(MAX_LATEST_BYTES as usize);
        assert!(parse_latest(long.as_bytes()).is_err());
    }

    #[test]
    fn the_addresses_come_from_the_version() {
        assert_eq!(latest_url(None), "https://rahee554.github.io/Fynder/latest.json");
        assert_eq!(
            file_url(None, v("0.2.0"), Kind::Setup).unwrap(),
            "https://github.com/rahee554/Fynder/releases/download/v0.2.0/Fynder-Setup.exe"
        );
        assert!(file_url(None, v("0.2.0"), Kind::Portable).unwrap().ends_with("/Fynder-Portable.zip"));
        assert_eq!(file_url(None, v("0.2.0"), Kind::None), None);
        let test = Some("http://127.0.0.1:8123");
        assert_eq!(latest_url(test), "http://127.0.0.1:8123/latest.json");
        let file = file_url(test, v("0.2.0"), Kind::Setup).unwrap();
        assert_eq!(file, "http://127.0.0.1:8123/Fynder-Setup.exe");
    }

    #[test]
    fn a_report_is_one_line_that_reads_back() {
        let ready = Report::Ready { version: "0.2.0".into(), file: r"C:\a\b".into(), sha256: "0".repeat(64) };
        for report in [
            Report::Current,
            Report::Newer { version: "0.2.0".into() },
            ready,
            Report::Failed { why: "line\nbreak".into() },
        ] {
            let line = report.line();
            assert_eq!(line.matches('\n').count(), 1, "{line}");
            assert_eq!(Report::parse(line.as_bytes()), Some(report));
        }
        assert_eq!(Report::Current.line(), "{\"state\":\"current\"}\n");
        assert_eq!(Report::parse(br#"{"state":"newer","version":"../x"}"#), None);
        assert_eq!(Report::parse(b""), None);
        assert_eq!(Report::parse(&vec![b' '; MAX_REPORT_BYTES as usize + 1]), None);
    }

    #[test]
    fn a_version_is_installed_by_itself_once() {
        assert!(may_install_by_itself(None, v("0.2.0")));
        assert!(!may_install_by_itself(Some("0.2.0\r\n"), v("0.2.0")));
        assert!(may_install_by_itself(Some("0.2.0"), v("0.3.0")));
        assert!(may_install_by_itself(Some("garbage"), v("0.2.0")));
    }

    #[test]
    fn looks_are_due_after_a_minute_then_daily_and_sooner_after_a_failure() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut schedule = Schedule::new(start, false);
        assert!(!schedule.is_due(at(59)) && schedule.is_due(at(60)));
        schedule.looked(at(100), true);
        assert!(!schedule.is_due(at(100 + 14_399)) && schedule.is_due(at(100 + 14_400)));
        schedule.looked(at(200), false);
        assert!(!schedule.is_due(at(200 + 899)) && schedule.is_due(at(200 + 900)));
        schedule.looked(at(300), true);
        schedule.used();
        assert!(!schedule.is_due(at(300 + 3_599)) && schedule.is_due(at(300 + 3_600)));
        // A time before the last look is not due.
        assert!(!schedule.is_due(start));
        assert!(Schedule::new(start, true).is_due(at(2)));
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn the_folder_keeps_only_what_is_newer() {
        let dir = TempDir::new("update-clean");
        let folder = dir.file("update");
        for name in ["0.1.0", "0.2.0", "0.3.0", "unpacked"] {
            write(&folder.join(name).join("Fynder-Setup.exe"), "x");
        }
        write(&folder.join(TRIED_FILE), "0.3.0");
        write(&folder.join("stray.dll"), "x");
        clean_folder(&folder, "0.2.0");
        let left = |name: &str| folder.join(name).exists();
        assert!(left("0.3.0") && left(TRIED_FILE));
        assert!(!left("0.1.0") && !left("0.2.0") && !left("unpacked") && !left("stray.dll"));
        clean_folder(&folder, "0.3.0");
        assert!(!left("0.3.0") && !left(TRIED_FILE) && folder.exists());
    }

    /// A junction needs no administrator rights.
    #[cfg(windows)]
    #[test]
    fn a_link_is_removed_and_not_followed() {
        let dir = TempDir::new("update-link");
        let keep = dir.file("documents");
        write(&keep.join("letter.txt"), "important");
        let folder = dir.file("update");
        fs::create_dir_all(folder.join("0.1.0")).unwrap();
        let link = |at: &Path| {
            let ok = std::process::Command::new("cmd")
                .args(["/d", "/c", "mklink", "/J"])
                .args([at, keep.as_path()])
                .output()
                .unwrap();
            assert!(ok.status.success(), "{ok:?}");
        };
        link(&folder.join("0.0.1"));
        link(&folder.join("0.1.0").join("inner"));
        link(&folder.join("9.9.9"));
        clean_folder(&folder, "0.5.0");
        assert!(!folder.join("0.0.1").exists() && !folder.join("0.1.0").exists());
        // A link in the place of the download of a newer version is replaced by a folder.
        real_folder(&folder.join("9.9.9")).unwrap();
        assert!(!folder.join("9.9.9").join("letter.txt").exists());
        assert_eq!(fs::read_to_string(keep.join("letter.txt")).unwrap(), "important");
        // The update folder itself.
        remove(&folder).unwrap();
        link(&folder);
        clean_folder(&folder, "0.5.0");
        assert!(!folder.exists() && keep.join("letter.txt").exists());
    }

    /// A portable folder with an old program, and an unpacked new one.
    fn portable(tag: &str) -> (TempDir, PathBuf, PathBuf, PathBuf) {
        let dir = TempDir::new(tag);
        let exe = dir.file("app/fynder.exe");
        write(&exe, "old program");
        write(&dir.file("app/LICENSE"), "old licence");
        write(&dir.file("app/fynder-data/settings.json"), "mine");
        let unpacked = dir.file("new");
        write(&unpacked.join("fynder.exe"), "new program");
        write(&unpacked.join("LICENSE"), "new licence");
        write(&unpacked.join("README.md"), "read me");
        write(&unpacked.join("fynder-data/README.txt"), "not this");
        let backup = dir.file("backup");
        (dir, unpacked, exe, backup)
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_default()
    }

    #[test]
    fn the_portable_swap_keeps_the_old_program_and_the_data() {
        let (dir, unpacked, exe, backup) = portable("update-swap");
        swap(&unpacked, &exe, &backup).unwrap();
        assert_eq!(read(&exe), "new program");
        assert_eq!(read(&dir.file("app/fynder-old.exe")), "old program");
        assert_eq!(read(&dir.file("app/LICENSE")), "new licence");
        assert_eq!(read(&dir.file("app/README.md")), "read me");
        assert_eq!(read(&dir.file("app/fynder-data/settings.json")), "mine");
        assert!(!dir.file("app/fynder-data/README.txt").exists() && !dir.file("app/fynder-new.exe").exists());
        assert!(remove_old_program(&exe));
        assert!(!dir.file("app/fynder-old.exe").exists() && exe.exists());
    }

    #[test]
    fn a_program_that_does_not_start_gives_way_to_the_old_one() {
        let (dir, unpacked, exe, backup) = portable("update-back");
        swap(&unpacked, &exe, &backup).unwrap();
        bring_back(&exe).unwrap();
        assert_eq!(read(&exe), "old program");
        assert!(!dir.file("app/fynder-old.exe").exists());
        assert!(remove_old_program(&exe) && !dir.file("app/fynder-new.exe").exists());
        assert!(bring_back(&exe).is_err() && exe.exists(), "nothing to bring back");
        // Also when the new program was taken away.
        swap(&unpacked, &exe, &backup).unwrap();
        fs::remove_file(&exe).unwrap();
        bring_back(&exe).unwrap();
        assert_eq!(read(&exe), "old program");
    }

    #[test]
    fn a_swap_that_fails_leaves_everything_as_it_was() {
        let (dir, unpacked, exe, backup) = portable("update-rollback");
        // A folder where a file has to go can not be copied over.
        fs::remove_file(dir.file("app/LICENSE")).unwrap();
        write(&dir.file("app/LICENSE/inside"), "x");
        fs::remove_file(unpacked.join("README.md")).unwrap();
        // The backup can not take the folder either: it is in the way there.
        write(&backup.join("LICENSE/inside"), "y");
        let result = swap(&unpacked, &exe, &backup);
        // `real_folder` keeps a backup folder, so moving the old LICENSE onto a full folder fails.
        assert!(result.is_err());
        assert_eq!(read(&exe), "old program");
        assert!(dir.file("app/LICENSE/inside").exists());
        assert!(!dir.file("app/fynder-old.exe").exists() && !dir.file("app/fynder-new.exe").exists());
    }

    #[test]
    fn a_download_without_a_program_changes_nothing() {
        let (dir, unpacked, exe, backup) = portable("update-empty");
        fs::remove_file(unpacked.join("fynder.exe")).unwrap();
        assert!(swap(&unpacked, &exe, &backup).is_err());
        assert_eq!(read(&exe), "old program");
        assert_eq!(read(&dir.file("app/LICENSE")), "old licence");
    }
}
