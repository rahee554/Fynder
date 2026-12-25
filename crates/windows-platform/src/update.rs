//! The Windows side of automatic updates (docs/UPDATE.md): how this copy was installed, a plain HTTPS
//! `GET`, SHA-256, holding the download so that it can not change, and running Setup or `tar.exe`.

use std::ffi::{c_void, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
    WINHTTP_DISABLE_AUTHENTICATION, WINHTTP_DISABLE_COOKIES, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
    WINHTTP_OPTION_AUTOLOGON_POLICY, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::Security::Cryptography::{
    BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData, BCRYPT_HASH_HANDLE,
    BCRYPT_SHA256_ALG_HANDLE,
};
use windows::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, GETFINALPATHNAMEBYHANDLE_FLAGS};
use windows::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// The entry that Setup writes: `AppId` of installer/fynder.iss.
const UNINSTALL_KEY: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{7E1B3C52-9A4D-4F0E-B6C8-2D5A91F4E37B}_is1");
const USER_AGENT: PCWSTR = w!("Fynder");
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_SHARE_READ: u32 = 1;

/// Takes the program folder out of the search for the DLLs that this process loads from now on.
pub fn system_dlls_only() -> io::Result<()> {
    // SAFETY: only changes where later loads look.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }.map_err(io::Error::other)
}

/// How the running program got onto this PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installation {
    /// Setup, for this user only.
    User,
    /// Setup, for all users.
    AllUsers,
    /// A folder `fynder-data` next to the program.
    Portable,
    /// Anything else, such as a build of one's own.
    Other,
}

/// How the program at `exe` was installed. Reads the registry and changes nothing.
pub fn installation(exe: &Path) -> Installation {
    let Some(folder) = exe.parent() else { return Installation::Other };
    let ours = |root| install_location(root).is_some_and(|at| same_folder(&at, &folder.to_string_lossy()));
    if ours(HKEY_CURRENT_USER) {
        Installation::User
    } else if ours(HKEY_LOCAL_MACHINE) {
        Installation::AllUsers
    } else if exe.with_file_name("fynder-data").is_dir() {
        Installation::Portable
    } else {
        Installation::Other
    }
}

fn install_location(root: HKEY) -> Option<String> {
    let mut buffer = [0u16; 520];
    let mut bytes = size_of_val(&buffer) as u32;
    // SAFETY: the buffer is passed with its size in bytes.
    let read = unsafe {
        RegGetValueW(
            root,
            UNINSTALL_KEY,
            w!("InstallLocation"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            Some(&mut bytes),
        )
    };
    read.ok().ok()?;
    let text = &buffer[..(bytes as usize / 2).min(buffer.len())];
    let end = text.iter().position(|&u| u == 0).unwrap_or(text.len());
    Some(String::from_utf16_lossy(&text[..end]))
}

fn same_folder(a: &str, b: &str) -> bool {
    let tidy = |p: &str| p.trim_end_matches('\\').to_lowercase();
    !a.is_empty() && tidy(a) == tidy(b)
}

// Download -------------------------------------------------------------------------------------------

struct Internet(*mut c_void);

impl Internet {
    fn new(handle: *mut c_void) -> io::Result<Internet> {
        if handle.is_null() {
            return Err(failed(windows::core::Error::from_thread()));
        }
        Ok(Internet(handle))
    }
}

impl Drop for Internet {
    fn drop(&mut self) {
        // SAFETY: opened by WinHTTP, closed once.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn failed(e: windows::core::Error) -> io::Error {
    let code = e.code().0 as u32 & 0xFFFF;
    let why = match code {
        12002 => "the server did not answer in time",
        12007 => "the server was not found",
        12029 => "no connection to the server",
        12175 => "the connection is not safe (certificate)",
        _ => return io::Error::other(format!("the download failed (error {code})")),
    };
    io::Error::other(why)
}

struct Url<'a> {
    secure: bool,
    host: &'a str,
    port: u16,
    path: &'a str,
}

/// HTTPS only. Plain HTTP is taken for this PC itself, which only test builds use.
fn split_url(url: &str) -> Option<Url<'_>> {
    let (secure, rest) = match url.strip_prefix("https://") {
        Some(rest) => (true, rest),
        None => (false, url.strip_prefix("http://")?),
    };
    let slash = rest.find('/')?;
    let (server, path) = rest.split_at(slash);
    let (host, port) = match server.split_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (server, if secure { 443 } else { 80 }),
    };
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-');
    let local = host == "127.0.0.1";
    (!host.is_empty() && host.bytes().all(plain) && (secure || local)).then_some(Url {
        secure,
        host,
        port,
        path,
    })
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn option(handle: &Internet, which: u32, value: u32) -> io::Result<()> {
    // SAFETY: an open handle and a DWORD option.
    unsafe { WinHttpSetOption(Some(handle.0), which, Some(&value.to_le_bytes())) }.map_err(failed)
}

/// A plain `GET` of `url` into `out`, at most `limit` bytes and until `deadline`. The certificate is
/// checked by Windows, the proxy of Windows is used, a redirect to plain HTTP is refused, and no cookies
/// or credentials are sent. Returns how many bytes came.
pub fn download(url: &str, limit: u64, deadline: Instant, out: &mut dyn Write) -> io::Result<u64> {
    let url = split_url(url).ok_or_else(|| io::Error::other("the address is not allowed"))?;
    // SAFETY: the strings outlive the calls, and every handle is closed by `Internet`.
    unsafe {
        let session = Internet::new(WinHttpOpen(
            USER_AGENT,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 30_000).map_err(failed)?;
        let host = wide(url.host);
        let connection = Internet::new(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), url.port, 0))?;
        let path = wide(url.path);
        let flags = if url.secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let request = Internet::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ))?;
        option(
            &request,
            WINHTTP_OPTION_DISABLE_FEATURE,
            WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION,
        )?;
        option(&request, WINHTTP_OPTION_AUTOLOGON_POLICY, WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH)?;
        option(
            &request,
            WINHTTP_OPTION_REDIRECT_POLICY,
            WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
        )?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(failed)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(failed)?;
        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )
        .map_err(failed)?;
        if status != 200 {
            return Err(io::Error::other(format!("the server answered {status}")));
        }
        let mut buffer = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            if Instant::now() > deadline {
                return Err(io::Error::other("the download took too long"));
            }
            let mut read = 0u32;
            WinHttpReadData(request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut read)
                .map_err(failed)?;
            if read == 0 {
                return Ok(total);
            }
            total += u64::from(read);
            if total > limit {
                return Err(io::Error::other("the server sent more than expected"));
            }
            out.write_all(&buffer[..read as usize])?;
        }
    }
}

// Checking and running -------------------------------------------------------------------------------

struct Hash(BCRYPT_HASH_HANDLE);

impl Drop for Hash {
    fn drop(&mut self) {
        // SAFETY: created in `sha256`, destroyed once.
        let _ = unsafe { BCryptDestroyHash(self.0) };
    }
}

/// SHA-256 of all that `from` holds, as 64 lower case hex digits.
pub fn sha256(mut from: impl Read) -> io::Result<String> {
    let ok = |status: windows::Win32::Foundation::NTSTATUS| status.ok().map_err(io::Error::other);
    let mut hash = BCRYPT_HASH_HANDLE::default();
    // SAFETY: the pseudo handle needs no provider; the hash is destroyed by `Hash`.
    ok(unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut hash, None, None, 0) })?;
    let hash = Hash(hash);
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = from.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        // SAFETY: a live hash and a slice with its length.
        ok(unsafe { BCryptHashData(hash.0, &buffer[..read], 0) })?;
    }
    let mut digest = [0u8; 32];
    // SAFETY: SHA-256 has 32 bytes.
    ok(unsafe { BCryptFinishHash(hash.0, &mut digest, 0) })?;
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// Opens the download so that nobody can write, replace or delete it while the handle lives, and checks
/// size and SHA-256 through that handle. A link is refused.
pub fn hold_checked(path: &Path, size: Option<u64>, expected: &str) -> io::Result<File> {
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("the download is not a plain file"));
    }
    if size.is_some_and(|size| meta.len() != size) || sha256(&mut file)? != expected {
        return Err(io::Error::other("the download is not the file that was released"));
    }
    Ok(file)
}

/// Where an open file really is, without links. As long as [`hold_checked`] holds it, its folders can
/// not be renamed, and a folder that is not empty can not be turned into a link.
pub fn held_path(file: &File) -> io::Result<PathBuf> {
    let mut buffer = vec![0u16; 32 * 1024];
    // SAFETY: an open file, and a buffer that is passed with its length.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            HANDLE(file.as_raw_handle()),
            &mut buffer,
            GETFINALPATHNAMEBYHANDLE_FLAGS(0),
        )
    } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(io::Error::last_os_error());
    }
    let real = OsString::from_wide(&buffer[..length]);
    // Setup is not given the `\\?\` form of a path on a drive.
    Ok(match real.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        Some(plain) if plain.as_bytes().get(1) == Some(&b':') => PathBuf::from(plain),
        _ => PathBuf::from(real),
    })
}

/// The arguments of a silent update by Setup.
pub fn setup_args(all_users: bool) -> [&'static str; 5] {
    let (quiet, mode) = if all_users { ("/SILENT", "/ALLUSERS") } else { ("/VERYSILENT", "/CURRENTUSER") };
    [quiet, "/SUPPRESSMSGBOXES", "/NORESTART", "/UPDATE=1", mode]
}

/// Starts Setup with the rights of this program. It asks for more by itself if it needs them.
pub fn start_setup(setup: &Path, all_users: bool) -> io::Result<Child> {
    // Not from the folder of the download, which other programs can write to.
    Command::new(setup).args(setup_args(all_users)).current_dir(crate::shell::commands::system_dir()).spawn()
}

/// Unpacks a zip file into the folder `into` with the `tar.exe` of Windows. No window appears.
pub fn unpack(zip: &Path, into: &Path) -> io::Result<()> {
    let system = crate::shell::commands::system_dir();
    let status = Command::new(system.join("tar.exe"))
        .arg("-xf")
        .arg(zip)
        .arg("-C")
        .arg(into)
        .current_dir(&system)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .status()?;
    status.success().then_some(()).ok_or_else(|| io::Error::other("the download could not be unpacked"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::time::Duration;

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(20)
    }

    /// Answers one request with `head` and `body` and returns the request.
    fn serve(head: &'static str, body: &'static [u8]) -> (String, std::thread::JoinHandle<String>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/latest.json", server.local_addr().unwrap().port());
        let thread = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") && reader.read_line(&mut request).unwrap() > 0 {}
            let _ = write!(stream, "HTTP/1.1 {head}\r\nConnection: close\r\n\r\n");
            let _ = stream.write_all(body);
            request
        });
        (url, thread)
    }

    #[test]
    fn a_get_sends_the_name_and_nothing_else_about_us() {
        let (url, server) = serve("200 OK", b"hello");
        let mut out = Vec::new();
        assert_eq!(download(&url, 5, soon(), &mut out).unwrap(), 5);
        assert_eq!(out, b"hello");
        let request = server.join().unwrap().to_lowercase();
        assert!(request.starts_with("get /latest.json http/1.1"), "{request}");
        assert!(request.contains("user-agent: fynder\r\n"), "{request}");
        assert!(!request.contains("cookie") && !request.contains("authorization"), "{request}");
    }

    #[test]
    fn too_much_and_errors_are_refused() {
        let (url, server) = serve("200 OK", b"too long");
        assert!(download(&url, 3, soon(), &mut Vec::new()).is_err());
        let _ = server.join();
        let (url, server) = serve("404 Not Found", b"");
        assert!(download(&url, 3, soon(), &mut Vec::new()).unwrap_err().to_string().contains("404"));
        let _ = server.join();
        // Shorter than promised.
        let (url, server) = serve("200 OK\r\nContent-Length: 10", b"abc");
        let got = download(&url, 10, soon(), &mut Vec::new());
        assert!(got.as_ref().map_or(true, |n| *n < 10), "{got:?}");
        let _ = server.join();
    }

    #[test]
    fn only_https_leaves_this_pc() {
        assert!(split_url("https://github.com/x").is_some_and(|u| u.secure && u.port == 443));
        assert!(split_url("http://127.0.0.1:8000/x").is_some_and(|u| !u.secure && u.port == 8000));
        for bad in [
            "http://github.com/x",
            "http://127.0.0.1.example.com/x",
            "ftp://127.0.0.1/x",
            "https://user@github.com/x",
            "https://github.com",
            "file:///c:/x",
        ] {
            assert!(split_url(bad).is_none(), "{bad}");
        }
    }

    fn file(tag: &str, text: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("fynder-update-{tag}-{}", std::process::id()));
        std::fs::write(&path, text).unwrap();
        path
    }

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn hashes_and_holds_the_file() {
        assert_eq!(sha256(&b"abc"[..]).unwrap(), ABC);
        let path = file("hold", "abc");
        assert!(hold_checked(&path, Some(4), ABC).is_err());
        assert!(hold_checked(&path, None, &"0".repeat(64)).is_err());
        let held = hold_checked(&path, Some(3), ABC).unwrap();
        // Others can read it, and nothing else.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "abc");
        assert!(std::fs::write(&path, "new").is_err());
        assert!(std::fs::remove_file(&path).is_err());
        assert!(std::fs::rename(&path, path.with_extension("x")).is_err());
        drop(held);
        std::fs::remove_file(&path).unwrap();
    }

    /// What is started is the file that was checked, wherever the link leads afterwards.
    #[test]
    fn a_held_file_is_found_behind_a_link() {
        let base = std::env::temp_dir().join(format!("fynder-held-{}", std::process::id()));
        let (real, link) = (base.join("real"), base.join("link"));
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("setup"), "abc").unwrap();
        let made = Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).args([&link, &real]).output();
        assert!(made.unwrap().status.success());
        let held = hold_checked(&link.join("setup"), Some(3), ABC).unwrap();
        let path = held_path(&held).unwrap();
        assert!(path.ends_with(r"real\setup") && !path.to_string_lossy().starts_with('\\'), "{path:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "abc");
        assert!(std::fs::rename(&real, base.join("moved")).is_err());
        drop(held);
        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn setup_is_told_which_installation_it_updates() {
        assert_eq!(
            setup_args(false),
            ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/UPDATE=1", "/CURRENTUSER"]
        );
        assert_eq!(
            setup_args(true),
            ["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/UPDATE=1", "/ALLUSERS"]
        );
    }

    #[test]
    fn folders_are_compared_without_case_and_trailing_slash() {
        assert!(same_folder(r"C:\Users\A\Fynder\", r"c:\users\a\fynder"));
        assert!(!same_folder(r"C:\Users\A\Fynder2\", r"c:\users\a\fynder"));
        assert!(!same_folder("", ""));
    }
}
