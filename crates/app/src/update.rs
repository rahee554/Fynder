//! Automatic updates (docs/UPDATE.md). The running program only decides when to look and installs what
//! was found; all network work happens in a second, short-lived process started as
//! `fynder.exe --look-for-update <setup|portable|none> <folder>`, so that this one never loads it.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use launcher_core::update::{self as logic, Asset, Kind, Report, Schedule, Version};
use parking_lot::Mutex;
use windows_platform::input::window;
use windows_platform::shell::commands;
use windows_platform::update::{self as windows, Installation};

use crate::core::{Core, Notice};

pub use logic::page_url;

pub const LOOK_ARG: &str = "--look-for-update";
/// The looking process is ended after this.
const LOOK_LIMIT: Duration = Duration::from_secs(15 * 60);
/// No key and no mouse for this long counts as idle.
const IDLE: Duration = Duration::from_secs(60);
/// "Later" is good for this long.
const REMIND: Duration = Duration::from_secs(24 * 60 * 60);
/// How long Fynder waits, after Setup has ended, to be asked to quit.
const SETUP_GRACE: Duration = Duration::from_secs(10);
/// Said when the user wants an update while a copy, move or delete still runs in this program.
pub const BUSY_TITLE: &str = "Fynder can not close yet";
pub const BUSY_TEXT: &str = "A file operation is still running, or one of its windows is open.";
const OWN_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Another place for `latest.json` and the files, for `scripts/test-update.ps1` only: a build with the
/// feature `live-input` is never shipped.
fn test_server() -> Option<String> {
    if cfg!(feature = "live-input") {
        std::env::var("FYNDER_UPDATE_URL").ok().filter(|url| !url.is_empty())
    } else {
        None
    }
}

// The looking process ---------------------------------------------------------------------------------

/// Entry point of the looking process; `args` is everything after [`LOOK_ARG`]. It shows nothing and
/// writes one line.
pub fn look_main(args: &[String]) -> ExitCode {
    // Before the network code is loaded: it must not come from the folder of the program.
    if windows::system_dlls_only().is_err() {
        return ExitCode::FAILURE;
    }
    let [kind, folder] = args else { return ExitCode::FAILURE };
    let Some(kind) = Kind::from_name(kind) else { return ExitCode::FAILURE };
    // Also if the program that started this one is gone.
    std::thread::spawn(|| {
        std::thread::sleep(LOOK_LIMIT);
        std::process::exit(1);
    });
    let report = look(kind, Path::new(folder), test_server().as_deref(), OWN_VERSION)
        .unwrap_or_else(|why| Report::Failed { why });
    let mut out = io::stdout();
    match out.write_all(report.line().as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn look(kind: Kind, folder: &Path, test: Option<&str>, own: &str) -> Result<Report, String> {
    let deadline = Instant::now() + LOOK_LIMIT;
    let mut bytes = Vec::new();
    windows::download(&logic::latest_url(test), logic::MAX_LATEST_BYTES, deadline, &mut bytes)
        .map_err(|e| e.to_string())?;
    let latest = logic::parse_latest(&bytes)?;
    let version = latest.version;
    if !version.is_newer_than(own) {
        return Ok(Report::Current);
    }
    let (Some(asset), Some(name), Some(url)) =
        (latest.asset(kind), kind.file_name(), logic::file_url(test, version, kind))
    else {
        return Ok(Report::Newer { version: version.to_string() });
    };
    let file = fetch(folder, version, name, asset, &url, deadline).map_err(|e| e.to_string())?;
    Ok(Report::Ready {
        version: version.to_string(),
        file: file.to_string_lossy().into_owned(),
        sha256: asset.sha256.clone(),
    })
}

/// Downloads into `<folder>\<version>\`, unless the right file is already there. Nothing else stays in
/// that folder: a program that is started from it would load libraries from it.
fn fetch(
    folder: &Path,
    version: Version,
    name: &str,
    asset: &Asset,
    url: &str,
    deadline: Instant,
) -> io::Result<PathBuf> {
    logic::real_folder(folder)?;
    let dir = folder.join(version.to_string());
    logic::real_folder(&dir)?;
    logic::remove_others(&dir, name)?;
    let file = dir.join(name);
    if windows::hold_checked(&file, Some(asset.size), &asset.sha256).is_ok() {
        return Ok(file);
    }
    logic::remove(&file)?;
    let part = dir.join(format!("{name}.part"));
    let fetched = (|| {
        let mut out = OpenOptions::new().write(true).create_new(true).open(&part)?;
        let size = windows::download(url, asset.size, deadline, &mut out)?;
        out.sync_all()?;
        drop(out);
        if size != asset.size {
            return Err(io::Error::other("the download is shorter than the released file"));
        }
        windows::hold_checked(&part, Some(asset.size), &asset.sha256)?;
        fs::rename(&part, &file)
    })();
    if fetched.is_err() {
        let _ = logic::remove(&part);
        // Nothing stays of a download that was refused. Only an empty folder can be removed this way.
        let _ = fs::remove_dir(&dir);
    }
    fetched.map(|()| file)
}

// In the running program ------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    /// Not looked yet.
    Nothing,
    Current,
    /// A newer version for a copy that does not update itself.
    Newer(Version),
    /// Downloaded and checked.
    Ready {
        version: Version,
        sha256: String,
        /// Not tried before, so it may be installed without being asked for.
        untried: bool,
        /// Why the last attempt did not work.
        problem: Option<String>,
    },
    Installing(Version),
    Failed(String),
}

/// A new portable program is in place and Fynder has to start again.
#[derive(Clone, Copy, PartialEq)]
enum Restart {
    No,
    /// `asked`: the user clicked "Update now", so it does not wait for the windows to be closed.
    Wanted {
        asked: bool,
    },
    Now,
}

struct State {
    found: Found,
    looking: bool,
    /// Counts looks. The report of a look that was given up has an old number and changes nothing.
    look: u64,
    /// The look that is running was asked for.
    asked: bool,
    schedule: Schedule,
    child: Option<Child>,
    /// The version that the message on the screen was about, and when it was shown.
    told: Option<(Version, Instant)>,
    restart: Restart,
    stopping: bool,
    cleaned: bool,
    /// Looks left for the program that the last swap replaced.
    old_program: u8,
    /// Keeps the download as it was checked until Fynder ends.
    held: Option<File>,
}

/// What the windows and the tray show.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub found: Found,
    pub looking: bool,
    pub kind: Installation,
}

impl View {
    /// The entry of the tray menu and the line of the launcher. Empty: nothing to offer.
    pub fn offer(&self) -> String {
        match &self.found {
            Found::Ready { version, .. } => format!("Update now to {version}"),
            Found::Installing(version) => format!("Installing {version}"),
            _ => String::new(),
        }
    }

    /// The line about updates on the About page: what there is, more about it, and the button.
    pub fn about(&self) -> (String, String, &'static str, bool) {
        const CHECK: &str = "Check now";
        const UPDATE: &str = "Update now";
        if self.looking && !matches!(self.found, Found::Ready { .. } | Found::Installing(_)) {
            return ("Checking for a new version".into(), String::new(), CHECK, false);
        }
        match &self.found {
            Found::Nothing => ("Not checked yet".into(), String::new(), CHECK, true),
            Found::Current => ("Fynder is up to date".into(), String::new(), CHECK, true),
            Found::Newer(v) => (
                format!("Fynder {v} is available"),
                "This copy was not installed by Setup. Get the new version from its page.".into(),
                CHECK,
                true,
            ),
            Found::Ready { version, problem, .. } => {
                let detail = match (problem, self.kind) {
                    (Some(why), _) => format!("The last attempt failed: {why}."),
                    (None, Installation::AllUsers) => "Windows asks for permission.".into(),
                    (None, _) => "Fynder closes and starts again.".into(),
                };
                (format!("Fynder {version} is ready"), detail, UPDATE, true)
            }
            Found::Installing(v) => (format!("Installing Fynder {v}"), String::new(), UPDATE, false),
            Found::Failed(why) => ("The update check failed".into(), format!("{why}."), CHECK, true),
        }
    }
}

/// Only these copies are replaced without a question.
fn installs_itself(kind: Installation, automatic: bool) -> bool {
    automatic && matches!(kind, Installation::User | Installation::Portable)
}

/// A build of one's own never looks by itself, and a test build only with a test server.
fn looks_by_itself(kind: Installation, automatic: bool, test_build: bool, test_server: bool) -> bool {
    automatic && kind != Installation::Other && (!test_build || test_server)
}

fn download_kind(kind: Installation) -> Kind {
    match kind {
        Installation::User | Installation::AllUsers => Kind::Setup,
        Installation::Portable => Kind::Portable,
        Installation::Other => Kind::None,
    }
}

pub struct Updates {
    folder: PathBuf,
    exe: PathBuf,
    test: Option<String>,
    elevated: bool,
    kind: OnceLock<Installation>,
    state: Mutex<State>,
    /// Held while the portable program is replaced, so that Fynder does not end in the middle of it.
    swapping: Mutex<()>,
}

impl Updates {
    /// `folder`: `update` in the data folder. Nothing is read until it is needed.
    pub fn new(folder: PathBuf) -> Updates {
        let test = test_server();
        Updates {
            folder,
            // Asked now: after a swap Windows still names the path that the program started from.
            exe: std::env::current_exe().unwrap_or_default(),
            elevated: windows_platform::ntfs::is_elevated(),
            kind: OnceLock::new(),
            state: Mutex::new(State {
                found: Found::Nothing,
                looking: false,
                look: 0,
                asked: false,
                schedule: Schedule::new(Instant::now(), test.is_some()),
                child: None,
                told: None,
                restart: Restart::No,
                stopping: false,
                cleaned: false,
                old_program: 30,
                held: None,
            }),
            swapping: Mutex::new(()),
            test,
        }
    }

    pub fn kind(&self) -> Installation {
        *self.kind.get_or_init(|| windows::installation(&self.exe))
    }

    pub fn view(&self) -> View {
        let kind = self.kind();
        let s = self.state.lock();
        View { found: s.found.clone(), looking: s.looking, kind }
    }

    /// From the maintenance thread, every few seconds. Cheap when there is nothing to do.
    pub fn tick(&self, core: &Arc<Core>) {
        self.tidy();
        let automatic = core.settings().updates.automatic;
        let test_build = cfg!(feature = "live-input");
        let due = self.state.lock().schedule.is_due(Instant::now());
        let restarting = self.restart_wanted().is_some();
        if due && !restarting && looks_by_itself(self.kind(), automatic, test_build, self.test.is_some()) {
            return self.look(core, false);
        }
        if automatic && !restarting && self.to_tell().is_some() && !window::is_fullscreen_foreground() {
            core.announce(Notice::Update);
        }
        let waiting = restarting || self.wants_to_install(automatic);
        if waiting && self.quiet(core) {
            core.announce(Notice::Update);
        }
    }

    /// Removes what is left of an earlier update.
    fn tidy(&self) {
        let (clean, old) = {
            let mut s = self.state.lock();
            if s.looking || matches!(s.found, Found::Installing(_)) || s.restart != Restart::No {
                return;
            }
            let clean = !std::mem::replace(&mut s.cleaned, true);
            (clean, s.old_program > 0)
        };
        if clean {
            logic::clean_folder(&self.folder, OWN_VERSION);
        }
        // The old program may still be ending: tried again a few times.
        if old {
            let gone = self.kind() != Installation::Portable || logic::remove_old_program(&self.exe);
            let mut s = self.state.lock();
            s.old_program = if gone { 0 } else { s.old_program - 1 };
        }
    }

    /// Nothing that a restart would disturb, apart from open windows, which the UI thread knows.
    pub fn quiet(&self, core: &Core) -> bool {
        !self.busy(core)
            && (self.test.is_some()
                || (window::input_idle() >= IDLE
                    && !window::is_fullscreen_foreground()
                    && !core.summary().busy))
    }

    /// A copy, move or delete that the user started here still runs or asks something. It would stop
    /// halfway if Fynder ended.
    pub fn busy(&self, core: &Core) -> bool {
        core.user_job_running() || window::own_dialog_shown()
    }

    /// Whether the ready version is to be installed as soon as nothing is in the way.
    pub fn wants_to_install(&self, automatic: bool) -> bool {
        installs_itself(self.kind(), automatic)
            && matches!(self.state.lock().found, Found::Ready { untried: true, .. })
            // Nothing runs as administrator by itself. The runner of the tests always does.
            && (self.test.is_some() || !self.elevated)
    }

    /// Looks on a thread of its own. `asked`: by the user.
    pub fn look(&self, core: &Arc<Core>, asked: bool) {
        let look = {
            let mut s = self.state.lock();
            s.asked |= asked;
            if s.looking || s.stopping || s.restart != Restart::No || matches!(s.found, Found::Installing(_))
            {
                return;
            }
            s.looking = true;
            s.look += 1;
            s.look
        };
        core.announce(Notice::Update);
        let core_for = core.clone();
        let started = core.try_run("update look", move || {
            let report = core_for.updates.ask_the_server(look).unwrap_or_else(|why| Report::Failed { why });
            core_for.updates.looked(&core_for, look, report);
        });
        if !started {
            let mut s = self.state.lock();
            s.looking = false;
            s.schedule.looked(Instant::now(), false);
        }
    }

    /// Runs the looking process and reads its line.
    fn ask_the_server(&self, look: u64) -> Result<Report, String> {
        let lost = |e: io::Error| format!("the check could not be started: {e}");
        let mut child = Command::new(&self.exe)
            .arg(LOOK_ARG)
            .arg(download_kind(self.kind()).name())
            .arg(&self.folder)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(lost)?;
        let out = child.stdout.take();
        {
            let mut s = self.state.lock();
            if s.stopping || s.look != look {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the check was given up".into());
            }
            s.child = Some(child);
        }
        let (send, line) = crossbeam_channel::bounded(1);
        let reader = std::thread::Builder::new().name("update line".into()).spawn(move || {
            let mut bytes = Vec::new();
            if let Some(out) = out {
                let _ = out.take(logic::MAX_REPORT_BYTES + 1).read_to_end(&mut bytes);
            }
            let _ = send.send(bytes);
        });
        let line = reader.map_err(lost).map(|_| line.recv_timeout(LOOK_LIMIT).unwrap_or_default());
        // A look that was given up has no child any more: the one there belongs to the next look.
        if self.state.lock().look == look {
            self.end_child();
        }
        Report::parse(&line?).ok_or_else(|| "the check did not finish".into())
    }

    fn end_child(&self) {
        let child = self.state.lock().child.take();
        if let Some(mut child) = child {
            // Has ended already, unless it took too long.
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn looked(&self, core: &Core, look: u64, report: Report) {
        let Some((asked, found)) = self.take_report(look, report) else { return };
        if let (true, Found::Newer(version)) = (asked, found) {
            if let Err(e) = commands::open_url(&logic::page_url(version)) {
                core.tell("The page of the new version could not be opened", &e.to_string());
            }
        }
        core.announce(Notice::Update);
    }

    /// What was found, and whether the user had asked. `None`: the look was given up.
    fn take_report(&self, look: u64, report: Report) -> Option<(bool, Found)> {
        let untried = |version| {
            let tried = fs::read_to_string(self.folder.join(logic::TRIED_FILE)).ok();
            logic::may_install_by_itself(tried.as_deref(), version)
        };
        let found = match report {
            Report::Current => Found::Current,
            Report::Newer { version } => Version::parse(&version).map_or(Found::Current, Found::Newer),
            Report::Ready { version, sha256, .. } => match Version::parse(&version) {
                // Where the file is follows from the version, whatever the line says.
                Some(version) if version.is_newer_than(OWN_VERSION) => {
                    Found::Ready { version, sha256, untried: untried(version), problem: None }
                }
                _ => Found::Current,
            },
            Report::Failed { why } => Found::Failed(why),
        };
        let asked = {
            let mut s = self.state.lock();
            if s.look != look {
                return None;
            }
            s.looking = false;
            s.schedule.looked(Instant::now(), !matches!(found, Found::Failed(_)));
            // What is ready stays ready when a later look fails.
            let keep = matches!(found, Found::Failed(_)) && matches!(s.found, Found::Ready { .. });
            if !keep {
                s.found = found.clone();
            }
            std::mem::take(&mut s.asked)
        };
        Some((asked, found))
    }

    /// Takes what is ready. A look that still runs is given up, so that a click is not lost and its
    /// report does not get in the way.
    fn begin_install(&self) -> Option<(Version, String)> {
        let (version, sha256) = {
            let mut s = self.state.lock();
            let Found::Ready { version, sha256, .. } = s.found.clone() else { return None };
            if s.stopping || s.restart != Restart::No {
                return None;
            }
            s.look += 1;
            s.looking = false;
            s.asked = false;
            s.found = Found::Installing(version);
            (version, sha256)
        };
        self.end_child();
        Some((version, sha256))
    }

    /// Installs what is ready. `asked`: by a click of the user. Returns at once.
    pub fn install(&self, core: &Arc<Core>, asked: bool) {
        let kind = self.kind();
        if self.busy(core) {
            if asked {
                core.tell(BUSY_TITLE, BUSY_TEXT);
            }
            return;
        }
        let Some((version, sha256)) = self.begin_install() else { return };
        // Written first: whatever happens now, this version is not installed by itself again.
        let noted = logic::real_folder(&self.folder)
            .and_then(|()| fs::write(self.folder.join(logic::TRIED_FILE), version.to_string()));
        if let (Err(e), false) = (noted, asked) {
            return self.not_installed(core, version, sha256, e, asked);
        }
        let core_for = core.clone();
        let again = sha256.clone();
        let started = core.try_run("update install", move || {
            let updates = &core_for.updates;
            let done = match kind {
                Installation::Portable => updates.swap(version, &again, asked),
                Installation::User | Installation::AllUsers => {
                    updates.run_setup(version, &again, kind == Installation::AllUsers)
                }
                Installation::Other => Err(io::Error::other("this copy does not update itself")),
            };
            if let Err(e) = done {
                updates.not_installed(&core_for, version, again, e, asked);
            } else {
                core_for.announce(Notice::Update);
            }
        });
        if !started {
            self.not_installed(core, version, sha256, io::Error::other("Windows is out of resources"), asked);
        } else {
            core.announce(Notice::Update);
        }
    }

    fn not_installed(&self, core: &Core, version: Version, sha256: String, e: io::Error, asked: bool) {
        let why = e.to_string();
        {
            let mut s = self.state.lock();
            s.held = None;
            s.told = Some((version, Instant::now()));
            if e.kind() == io::ErrorKind::InvalidData {
                // The download is gone or damaged: it has to come again.
                s.found = Found::Nothing;
                s.schedule = Schedule::due(Instant::now());
            } else {
                s.found = Found::Ready { version, sha256, untried: false, problem: Some(why.clone()) };
            }
        }
        if asked {
            core.tell("The update was not installed", &why);
        }
        core.announce(Notice::Update);
    }

    fn download_of(&self, version: Version, kind: Kind) -> (PathBuf, &'static str) {
        let name = kind.file_name().unwrap_or_default();
        (self.folder.join(version.to_string()), name)
    }

    /// Keeps the download as it was released and says where it really is. That path has no links, so
    /// nobody can lead it elsewhere while the file is held.
    fn hold(&self, path: &Path, sha256: &str) -> io::Result<PathBuf> {
        let lost = |e: io::Error| io::Error::new(io::ErrorKind::InvalidData, e.to_string());
        let file = windows::hold_checked(path, None, sha256).map_err(lost)?;
        let real = windows::held_path(&file)?;
        self.state.lock().held = Some(file);
        Ok(real)
    }

    /// Setup quits this program when it installs. If it ends and Fynder is still here, it did not.
    fn run_setup(&self, version: Version, sha256: &str, all_users: bool) -> io::Result<()> {
        let (dir, name) = self.download_of(version, Kind::Setup);
        let setup = self.hold(&dir.join(name), sha256)?;
        // Nothing else may be where Setup is started from: it would load libraries from there.
        logic::remove_others(setup.parent().unwrap_or(&dir), name)?;
        windows::start_setup(&setup, all_users)?.wait()?;
        std::thread::sleep(SETUP_GRACE);
        Err(io::Error::other("Setup ended without installing it"))
    }

    fn swap(&self, version: Version, sha256: &str, asked: bool) -> io::Result<()> {
        let (dir, name) = self.download_of(version, Kind::Portable);
        let zip = self.hold(&dir.join(name), sha256)?;
        let unpacked = self.folder.join("unpacked");
        logic::remove(&unpacked)?;
        fs::create_dir(&unpacked)?;
        windows::unpack(&zip, &unpacked)?;
        let _not_now = self.swapping.lock();
        if self.state.lock().stopping {
            return Err(io::Error::other("Fynder is closing"));
        }
        logic::swap(&unpacked, &self.exe, &self.folder.join("old"))
            .map_err(|e| io::Error::new(e.kind(), format!("Fynder's folder can not be changed ({e})")))?;
        self.state.lock().restart = Restart::Wanted { asked };
        Ok(())
    }

    /// The version to show a message about: a new one, or one that was put off a day ago.
    pub fn to_tell(&self) -> Option<Version> {
        let s = self.state.lock();
        let Found::Ready { version, .. } = s.found else { return None };
        let told = s.told.is_some_and(|(v, at)| v == version && at.elapsed() < REMIND);
        (!told).then_some(version)
    }

    /// The user has seen that this version is ready.
    pub fn told(&self, version: Version) {
        self.state.lock().told = Some((version, Instant::now()));
    }

    /// The user opened Fynder: a look that is some time ago is made again soon.
    pub fn used(&self) {
        self.state.lock().schedule.used();
    }

    /// `Some(asked)` while a new portable program waits for Fynder to start again.
    pub fn restart_wanted(&self) -> Option<bool> {
        match self.state.lock().restart {
            Restart::Wanted { asked } => Some(asked),
            _ => None,
        }
    }

    /// The restart waits until nothing is in the way.
    pub fn restart_later(&self) {
        self.state.lock().restart = Restart::Wanted { asked: false };
    }

    /// Fynder ends now and starts the new program as its last act, see [`Updates::restart_into`].
    pub fn restart_now(&self) {
        self.state.lock().restart = Restart::Now;
    }

    pub fn restart_into(&self) -> Option<PathBuf> {
        (self.state.lock().restart == Restart::Now).then(|| self.exe.clone())
    }

    /// At quit: ends a look or download that runs and waits for a swap.
    pub fn stop(&self) {
        self.state.lock().stopping = true;
        self.end_child();
        let _swapped = self.swapping.try_lock_for(Duration::from_secs(30));
    }

    #[cfg(test)]
    fn set_found(&self, found: Found) {
        self.state.lock().found = found;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    #[test]
    fn who_looks_and_who_installs_by_itself() {
        use Installation::*;
        for (kind, installs, looks) in
            [(User, true, true), (AllUsers, false, true), (Portable, true, true), (Other, false, false)]
        {
            assert_eq!(installs_itself(kind, true), installs, "{kind:?}");
            assert_eq!(looks_by_itself(kind, true, false, false), looks, "{kind:?}");
            assert!(!installs_itself(kind, false) && !looks_by_itself(kind, false, false, false));
        }
        assert!(!looks_by_itself(User, true, true, false), "a test build without a test server");
        assert!(looks_by_itself(User, true, true, true));
    }

    fn view(found: Found, kind: Installation) -> View {
        View { found, looking: false, kind }
    }

    #[test]
    fn what_the_about_page_says() {
        let version = Version(0, 2, 0);
        let ready = Found::Ready { version, sha256: String::new(), untried: true, problem: None };
        let v = view(ready.clone(), Installation::AllUsers);
        assert_eq!(v.offer(), "Update now to 0.2.0");
        let (status, detail, button, enabled) = v.about();
        assert_eq!((status.as_str(), button, enabled), ("Fynder 0.2.0 is ready", "Update now", true));
        assert_eq!(detail, "Windows asks for permission.");
        let mut looking = view(ready, Installation::User);
        looking.looking = true;
        assert_eq!(looking.about().2, "Update now", "a look in the background changes nothing");
        looking.found = Found::Current;
        assert!(!looking.about().3);
        assert!(view(Found::Current, Installation::User).offer().is_empty());
        assert!(view(Found::Newer(version), Installation::Other).offer().is_empty());
    }

    #[test]
    fn a_ready_version_is_told_once_and_installed_by_itself_only_while_untried() {
        let mut updates = Updates::new(std::env::temp_dir().join("fynder-no-update"));
        // GitHub's runner is an administrator.
        updates.elevated = false;
        updates.kind.set(Installation::User).unwrap();
        assert!(!updates.wants_to_install(true) && updates.to_tell().is_none());
        let version = Version(9, 0, 0);
        let ready = |untried| Found::Ready { version, sha256: String::new(), untried, problem: None };
        updates.set_found(ready(true));
        assert!(updates.wants_to_install(true) && !updates.wants_to_install(false));
        assert_eq!(updates.to_tell(), Some(version));
        updates.told(version);
        assert_eq!(updates.to_tell(), None);
        updates.elevated = true;
        assert!(!updates.wants_to_install(true), "never by itself as administrator");
        updates.elevated = false;
        updates.set_found(ready(false));
        assert!(!updates.wants_to_install(true));
    }

    #[test]
    fn a_look_that_ends_during_an_installation_changes_nothing() {
        let updates = Updates::new(std::env::temp_dir().join("fynder-no-update"));
        let version = Version(9, 0, 0);
        updates.set_found(Found::Ready { version, sha256: "x".into(), untried: true, problem: None });
        {
            let mut s = updates.state.lock();
            (s.looking, s.look) = (true, 7);
        }
        assert_eq!(updates.begin_install(), Some((version, "x".into())));
        assert_eq!(updates.take_report(7, Report::Current), None);
        assert_eq!(updates.state.lock().found, Found::Installing(version));
        assert_eq!(updates.begin_install(), None, "one installation at a time");
    }

    #[test]
    fn nothing_is_installed_while_a_restart_waits() {
        let updates = Updates::new(std::env::temp_dir().join("fynder-no-update"));
        let version = Version(9, 0, 0);
        updates.set_found(Found::Ready { version, sha256: "x".into(), untried: true, problem: None });
        updates.restart_later();
        assert_eq!(updates.begin_install(), None);
        assert_eq!(updates.restart_wanted(), Some(false));
    }

    /// Serves `files` by name until `requests` were answered.
    fn serve(files: Vec<(&'static str, Vec<u8>)>, requests: usize) -> String {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/", server.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for _ in 0..requests {
                let Ok((mut stream, _)) = server.accept() else { return };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                let mut line = first.clone();
                while line != "\r\n" && !line.is_empty() {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                }
                let body = files.iter().find(|(name, _)| first.contains(name)).map(|f| f.1.clone());
                let status = if body.is_some() { "200 OK" } else { "404 Not Found" };
                let _ = write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\n\r\n");
                let _ = stream.write_all(&body.unwrap_or_default());
            }
        });
        url
    }

    fn latest(version: &str, file: &[u8], size: usize) -> Vec<u8> {
        let sha = windows::sha256(file).unwrap();
        let asset = format!(r#"{{"size":{size},"sha256":"{sha}"}}"#);
        format!(r#"{{"version":"{version}","setup":{asset},"portable":{asset}}}"#).into_bytes()
    }

    fn folder(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fynder-look-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_look_downloads_once_and_leaves_only_the_file() {
        let dir = folder("ready");
        let file = b"setup program".to_vec();
        let url = serve(vec![("latest.json", latest("0.2.0", &file, 13)), ("Fynder-Setup.exe", file)], 3);
        // Something planted next to where the download goes.
        fs::create_dir_all(dir.join("0.2.0")).unwrap();
        fs::write(dir.join("0.2.0/version.dll"), "planted").unwrap();
        let report = look(Kind::Setup, &dir, Some(&url), "0.1.0").unwrap();
        let Report::Ready { version, file, .. } = &report else { panic!("{report:?}") };
        assert_eq!(version, "0.2.0");
        assert_eq!(fs::read(file).unwrap(), b"setup program");
        assert_eq!(fs::read_dir(dir.join("0.2.0")).unwrap().count(), 1);
        // The second look asks for the list only.
        assert_eq!(look(Kind::Setup, &dir, Some(&url), "0.1.0").unwrap(), report);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_look_says_current_or_newer_without_downloading() {
        let dir = folder("current");
        let url = serve(vec![("latest.json", latest("0.2.0", b"x", 1))], 3);
        assert_eq!(look(Kind::Setup, &dir, Some(&url), "0.2.0").unwrap(), Report::Current);
        assert_eq!(look(Kind::Portable, &dir, Some(&url), "0.3.0").unwrap(), Report::Current);
        let newer = look(Kind::None, &dir, Some(&url), "0.1.0").unwrap();
        assert_eq!(newer, Report::Newer { version: "0.2.0".into() });
        assert!(!dir.exists());
    }

    #[test]
    fn a_wrong_file_is_not_kept() {
        for (tag, listed, served) in [("short", 20, "setup"), ("long", 3, "setup"), ("other", 5, "other")] {
            let dir = folder(tag);
            let url = serve(
                vec![
                    ("latest.json", latest("0.2.0", b"setup", listed)),
                    ("Fynder-Setup.exe", served.as_bytes().to_vec()),
                ],
                2,
            );
            assert!(look(Kind::Setup, &dir, Some(&url), "0.1.0").is_err(), "{tag}");
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "{tag}");
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_path_for_a_version_reaches_nothing() {
        let dir = folder("path");
        let url = serve(vec![("latest.json", latest("../x", b"x", 1))], 1);
        assert!(look(Kind::Setup, &dir, Some(&url), "0.1.0").is_err());
        assert!(!dir.exists());
    }
}
