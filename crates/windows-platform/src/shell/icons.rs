//! Icons as plain pixels, and a small cache with one background loader.
//!
//! Showing a row must never contact another computer (a UNC open sends the user's credentials) or
//! download a cloud file. The shell's per-item icon handlers follow paths written inside files
//! (shortcuts, `.url`, `desktop.ini`, library and theme files), so they are never asked about a file.
//! Only types that carry their icon inside themselves get their own icon; a shortcut's icon source is
//! read and checked here; everything else gets the icon of its extension.
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::{Condvar, Mutex};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::UI::Controls::IImageList;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Videos, IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName, SHDefExtractIconW,
    SHGetFileInfoW, SHGetImageList, SHGetKnownFolderPath, ShellLink, KF_FLAG_DONT_VERIFY, SHFILEINFOW,
    SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SLGP_RAWPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

use super::apps::{shell_name, AppEntry};
use super::commands::system_dir;
use super::{from_wide, reach, take_pwstr, wide, ComGuard, Reach};

/// Top-down RGBA rows with **premultiplied** alpha (Slint: `from_rgba8_premultiplied`). The size is
/// the nearest one Windows offers and may differ from the requested one; scale when drawing.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct IconPixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Reads a GDI bitmap as top-down BGRA. Does not free it.
fn read_bitmap(bitmap: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    let mut info = BITMAP::default();
    // SAFETY: info has the size passed.
    let got = unsafe {
        GetObjectW(bitmap.into(), std::mem::size_of::<BITMAP>() as i32, Some((&raw mut info).cast()))
    };
    let (w, h) = (info.bmWidth, info.bmHeight.abs());
    if got == 0 || w <= 0 || h <= 0 || w > 4096 || h > 4096 {
        return None;
    }
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; w as usize * h as usize * 4];
    // SAFETY: the buffer holds h rows of w 32 bit pixels, as the header describes; the DC is
    // released right after.
    let lines = unsafe {
        let dc = GetDC(None);
        let lines =
            GetDIBits(dc, bitmap, 0, h as u32, Some(pixels.as_mut_ptr().cast()), &mut header, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        lines
    };
    (lines == h).then_some((w as u32, h as u32, pixels))
}

/// Copies an HBITMAP from the image factory (already premultiplied) and deletes it.
pub(crate) fn take_hbitmap(bitmap: HBITMAP) -> Option<IconPixels> {
    let read = read_bitmap(bitmap);
    // SAFETY: the caller hands over ownership.
    let _ = unsafe { DeleteObject(bitmap.into()) };
    let (width, height, mut rgba) = read?;
    let no_alpha = rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
    for p in rgba.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
        if no_alpha {
            p[3] = 255;
        }
        // Resampled icons can exceed their alpha by a rounding step.
        let a = p[3];
        p[..3].iter_mut().for_each(|c| *c = (*c).min(a));
    }
    Some(IconPixels { width, height, rgba })
}

/// Copies an HICON (straight alpha) and destroys it.
fn take_hicon(icon: HICON) -> Option<IconPixels> {
    let mut info = ICONINFO::default();
    // SAFETY: on success both bitmaps are ours and deleted below; the icon is destroyed once.
    let got = unsafe { GetIconInfo(icon, &mut info) };
    let out = got.ok().and_then(|()| {
        let (width, height, mut rgba) = read_bitmap(info.hbmColor)?;
        if rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            // Old style icon: transparency is in the mask (white = transparent).
            let mask = read_bitmap(info.hbmMask).filter(|m| m.0 == width && m.1 >= height)?.2;
            for (p, m) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(mask.as_chunks::<4>().0.iter()) {
                p[3] = if m[0] == 0 { 255 } else { 0 };
            }
        }
        for p in rgba.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
            let a = u16::from(p[3]);
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
        Some(IconPixels { width, height, rgba })
    });
    // SAFETY: handles owned by this function; null handles are rejected harmlessly.
    unsafe {
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
        let _ = DestroyIcon(icon);
    }
    out
}

/// Type icon for an extension (with or without the dot) without touching the disk.
pub fn icon_for_ext(ext: &str, is_dir: bool, size_px: u32) -> Option<IconPixels> {
    let _com = ComGuard::new();
    let ext = ext.trim_start_matches('.');
    let fake = match (is_dir, ext.is_empty()) {
        (true, _) => wide("folder"),
        (false, true) => wide("file"),
        (false, false) => wide(format!("file.{}", ext.replace(['\\', '/', ':'], "_"))),
    };
    let attributes = if is_dir { FILE_ATTRIBUTE_DIRECTORY } else { FILE_ATTRIBUTE_NORMAL };
    system_icon(&fake, attributes, size_px)
}

fn system_icon(path: &[u16], attributes: FILE_FLAGS_AND_ATTRIBUTES, size_px: u32) -> Option<IconPixels> {
    // SHIL_SMALL, SHIL_LARGE, SHIL_EXTRALARGE, SHIL_JUMBO.
    let list = match size_px {
        0..=16 => 1,
        17..=32 => 0,
        33..=48 => 2,
        _ => 4,
    };
    // The shell fails concurrent first lookups while it builds the system image list.
    static LOOKUP: Mutex<()> = Mutex::new(());
    let _one = LOOKUP.lock();
    // Other parts of the shell may be building it too, so a failure is looked up again.
    (0..3).find_map(|again| {
        std::thread::sleep(std::time::Duration::from_millis(again * 50));
        look_up(path, attributes, list)
    })
}

/// `list` is the number of the system image list (SHIL_*).
fn look_up(path: &[u16], attributes: FILE_FLAGS_AND_ATTRIBUTES, list: i32) -> Option<IconPixels> {
    let mut info = SHFILEINFOW::default();
    // SAFETY: path is NUL terminated, info has the size passed; with USEFILEATTRIBUTES the file is
    // not opened. The image list is a shared system object, GetIcon gives us an owned HICON.
    unsafe {
        let ok = SHGetFileInfoW(
            PCWSTR(path.as_ptr()),
            attributes,
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES,
        );
        if ok == 0 {
            return None;
        }
        let images: IImageList = SHGetImageList(list).ok()?;
        take_hicon(images.GetIcon(info.iIcon, 1 /* ILD_TRANSPARENT */).ok()?)
    }
}

fn factory_icon(parsing_name: &str, size_px: u32) -> Option<IconPixels> {
    let name = wide(parsing_name);
    let side = size_px.clamp(16, 256) as i32;
    // SAFETY: name is NUL terminated; the returned bitmap is owned by take_hbitmap.
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None).ok()?;
        let bitmap =
            factory.GetImage(SIZE { cx: side, cy: side }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        take_hbitmap(bitmap)
    }
}

fn extension_of(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// File types whose icon is part of the file, so reading it opens nothing else.
fn carries_icon(ext: &str) -> bool {
    matches!(ext, "exe" | "scr" | "ico" | "cur")
}

/// Metadata of `path` if an icon may be read from it: it stays on this computer, downloads nothing,
/// and is the path the shell will open (the shell expands `%NAME%` once more).
fn local_metadata(path: &Path) -> Option<std::fs::Metadata> {
    match reach(path, true) {
        Reach::Here(meta) => Some(meta),
        _ => None,
    }
}

/// What to draw for a shortcut.
#[derive(Debug, PartialEq, Eq)]
enum Source {
    /// The icon of the shortcut's own type.
    Generic,
    /// An icon read from a checked local file.
    File(PathBuf, i32),
    /// The type icon of the target.
    Type { ext: String, is_dir: bool },
}

fn expand_environment(text: &str) -> Option<String> {
    let source = wide(text);
    let mut buf = [0u16; 2048];
    // SAFETY: source is NUL terminated; the output length is passed with the buffer.
    let n = unsafe { ExpandEnvironmentStringsW(PCWSTR(source.as_ptr()), Some(&mut buf)) } as usize;
    (n > 0 && n <= buf.len()).then(|| from_wide(&buf).to_string_lossy().into_owned())
}

/// Decides from the target and icon location stored in a shortcut. Either one leading away from
/// this computer, relative or unreadable means the generic icon.
fn shortcut_source(target: &str, icon: &str, index: i32) -> Source {
    let (Some(target), Some(icon)) = (expand_environment(target), expand_environment(icon)) else {
        return Source::Generic;
    };
    let target = match target.is_empty() {
        // A shell item without a path.
        true => None,
        false => match local_metadata(Path::new(&target)) {
            Some(meta) => Some((PathBuf::from(target), meta.is_dir())),
            None => return Source::Generic,
        },
    };
    if !icon.is_empty() {
        return match local_metadata(Path::new(&icon)) {
            Some(meta) if !meta.is_dir() => Source::File(icon.into(), index),
            _ => Source::Generic,
        };
    }
    match target {
        None => Source::Generic,
        Some((_, true)) => Source::Type { ext: String::new(), is_dir: true },
        Some((path, false)) => {
            let ext = extension_of(&path);
            if carries_icon(&ext) {
                Source::File(path, 0)
            } else {
                Source::Type { ext, is_dir: false }
            }
        }
    }
}

/// Reads what a local shortcut stores, without resolving it.
fn read_shortcut(path: &Path) -> Source {
    let file = wide(path);
    let (mut target, mut icon) = ([0u16; 1024], [0u16; 1024]);
    let mut index = 0;
    // SAFETY: COM calls on a local object; buffers outlive them.
    let loaded = unsafe {
        CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER).and_then(|link| {
            link.cast::<IPersistFile>()?.Load(PCWSTR(file.as_ptr()), STGM_READ)?;
            link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
            link.GetIconLocation(&mut icon, &mut index)
        })
    };
    if loaded.is_err() {
        return Source::Generic;
    }
    shortcut_source(&from_wide(&target).to_string_lossy(), &from_wide(&icon).to_string_lossy(), index)
}

/// Reads an icon resource or icon file. `file` must have passed `local_metadata`.
fn extract_icon(file: &Path, index: i32, size_px: u32) -> Option<IconPixels> {
    let name = wide(file);
    let mut icon = HICON::default();
    // SAFETY: NUL terminated name; a returned icon is owned and destroyed by take_hicon.
    let found = unsafe {
        SHDefExtractIconW(PCWSTR(name.as_ptr()), index, 0, Some(&mut icon), None, size_px.clamp(16, 256))
    };
    if found.is_err() || icon.is_invalid() {
        return None;
    }
    take_hicon(icon)
}

/// The fixed icon of a user's known folder, chosen by folder id. The folder's own `desktop.ini`
/// plays no part, and the folder is not opened.
fn known_folder_icon(dir: &Path, size_px: u32) -> Option<IconPixels> {
    // Resource ids in imageres.dll.
    let known = [
        (FOLDERID_Desktop, -183),
        (FOLDERID_Documents, -112),
        (FOLDERID_Downloads, -184),
        (FOLDERID_Music, -108),
        (FOLDERID_Pictures, -113),
        (FOLDERID_Videos, -189),
    ];
    let dir = dir.to_string_lossy().to_lowercase();
    let (_, id) = known.iter().find(|(folder, _)| {
        // SAFETY: the returned string is owned and freed by take_pwstr.
        unsafe { SHGetKnownFolderPath(folder, KF_FLAG_DONT_VERIFY, None) }
            .is_ok_and(|p| take_pwstr(p).to_lowercase() == dir)
    })?;
    // A file of Windows itself, so no check of the path is needed.
    extract_icon(&system_dir().join("imageres.dll"), *id, size_px)
}

/// The item's own icon where that is safe, otherwise the type icon.
pub fn icon_for_path(path: &Path, size_px: u32) -> Option<IconPixels> {
    let _com = ComGuard::new();
    if let Some(icon) = known_folder_icon(path, size_px) {
        return Some(icon);
    }
    let ext = extension_of(path);
    let generic = |is_dir| icon_for_ext(&ext, is_dir, size_px);
    let Some(meta) = local_metadata(path) else { return generic(false) };
    if meta.is_dir() {
        return generic(true);
    }
    let own = match ext.as_str() {
        "lnk" => match read_shortcut(path) {
            Source::Generic => None,
            Source::File(file, index) => extract_icon(&file, index, size_px),
            Source::Type { ext, is_dir } => icon_for_ext(&ext, is_dir, size_px),
        },
        e if carries_icon(e) => extract_icon(path, 0, size_px),
        _ => None,
    };
    own.or_else(|| generic(false))
}

/// Applications are named by the Start menu (`shell:AppsFolder`) or by a program path; a path
/// follows the same rule as any file. The exception to the rule at the top: a Start menu entry's icon
/// is read by the shell, wherever its shortcut points. Whoever can write to the Start menu can also
/// run programs at logon.
pub fn icon_for_app(app: &AppEntry, size_px: u32) -> Option<IconPixels> {
    let _com = ComGuard::new();
    let name = shell_name(app);
    if Path::new(&name).is_absolute() {
        return icon_for_path(Path::new(&name), size_px);
    }
    factory_icon(&name, size_px)
}

/// What an icon is for; equal keys share one cache entry.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum IconKey {
    Ext {
        ext: String,
        is_dir: bool,
        size: u32,
    },
    /// Programs, shortcuts, icon files and folders (which may be a known folder).
    Path {
        path: PathBuf,
        is_dir: bool,
        size: u32,
    },
    /// `AppEntry::id`.
    App {
        id: String,
        size: u32,
    },
}

impl IconKey {
    /// Pure: safe to call on the UI thread.
    pub fn for_file(path: &Path, is_dir: bool, size: u32) -> IconKey {
        let ext = extension_of(path);
        if is_dir || ext == "lnk" || carries_icon(&ext) {
            IconKey::Path { path: path.to_path_buf(), is_dir, size }
        } else {
            IconKey::Ext { ext, is_dir, size }
        }
    }

    pub fn for_app(app: &AppEntry, size: u32) -> IconKey {
        IconKey::App { id: app.id.clone(), size }
    }
}

const CACHE_BYTES: usize = 8 << 20;
const MAX_QUEUE: usize = 256;
const ENTRY_OVERHEAD: usize = 128;

struct Entry {
    icon: Arc<IconPixels>,
    cost: usize,
    stamp: u64,
}

/// Least recently used, bounded by bytes.
struct Lru {
    map: HashMap<IconKey, Entry>,
    order: BTreeMap<u64, IconKey>,
    bytes: usize,
    limit: usize,
    clock: u64,
}

impl Lru {
    fn new(limit: usize) -> Lru {
        Lru { map: HashMap::new(), order: BTreeMap::new(), bytes: 0, limit, clock: 0 }
    }

    fn get(&mut self, key: &IconKey) -> Option<Arc<IconPixels>> {
        self.clock += 1;
        let entry = self.map.get_mut(key)?;
        self.order.remove(&entry.stamp);
        entry.stamp = self.clock;
        self.order.insert(self.clock, key.clone());
        Some(entry.icon.clone())
    }

    /// `shared` pixels are already paid for by another entry.
    fn insert(&mut self, key: IconKey, icon: Arc<IconPixels>, shared: bool) {
        if let Some(old) = self.map.remove(&key) {
            self.order.remove(&old.stamp);
            self.bytes -= old.cost;
        }
        let cost = ENTRY_OVERHEAD + if shared { 0 } else { icon.rgba.len() };
        if cost > self.limit {
            return;
        }
        self.clock += 1;
        self.order.insert(self.clock, key.clone());
        self.map.insert(key, Entry { icon, cost, stamp: self.clock });
        self.bytes += cost;
        while self.bytes > self.limit {
            let Some((_, oldest)) = self.order.pop_first() else { break };
            if let Some(entry) = self.map.remove(&oldest) {
                self.bytes -= entry.cost;
            }
        }
    }
}

#[derive(Default)]
struct Queue {
    /// Last in, first out: the most recently asked rows are the visible ones.
    keys: Vec<IconKey>,
    loading: Option<IconKey>,
    closed: bool,
}

impl Queue {
    fn push(&mut self, key: IconKey) {
        if self.loading.as_ref() == Some(&key) {
            return;
        }
        self.keys.retain(|k| *k != key);
        if self.keys.len() >= MAX_QUEUE {
            self.keys.remove(0);
        }
        self.keys.push(key);
    }
}

struct Shared {
    lru: Mutex<Lru>,
    queue: Mutex<Queue>,
    wake: Condvar,
}

/// Cache plus one loader thread. Dropping it stops the thread.
pub struct IconCache {
    shared: Arc<Shared>,
}

impl IconCache {
    /// `on_ready` runs on the loader thread after an icon became available.
    pub fn new(on_ready: impl Fn(&IconKey) + Send + 'static) -> IconCache {
        let shared = Arc::new(Shared {
            lru: Mutex::new(Lru::new(CACHE_BYTES)),
            queue: Mutex::new(Queue::default()),
            wake: Condvar::new(),
        });
        let worker = shared.clone();
        let spawned = std::thread::Builder::new().name("icons".into()).spawn(move || run(&worker, on_ready));
        if spawned.is_err() {
            shared.queue.lock().closed = true;
        }
        IconCache { shared }
    }

    /// The icon if cached; otherwise it is queued and `None` returned. Never blocks on the shell.
    pub fn request(&self, key: &IconKey) -> Option<Arc<IconPixels>> {
        if let Some(icon) = self.shared.lru.lock().get(key) {
            return Some(icon);
        }
        let mut queue = self.shared.queue.lock();
        if !queue.closed {
            queue.push(key.clone());
            self.shared.wake.notify_one();
        }
        None
    }

    /// Bytes currently charged to the cache.
    pub fn bytes(&self) -> usize {
        self.shared.lru.lock().bytes
    }

    pub fn clear(&self) {
        let mut lru = self.shared.lru.lock();
        *lru = Lru::new(lru.limit);
    }
}

impl Drop for IconCache {
    fn drop(&mut self) {
        self.shared.queue.lock().closed = true;
        self.shared.wake.notify_one();
    }
}

/// Returns the pixels and whether another entry already holds them.
fn load(shared: &Shared, key: &IconKey) -> (Option<Arc<IconPixels>>, bool) {
    let icon = match key {
        IconKey::Ext { ext, is_dir, size } => icon_for_ext(ext, *is_dir, *size),
        IconKey::Path { path, is_dir: true, size } => {
            if let Some(icon) = known_folder_icon(path, *size) {
                return (Some(Arc::new(icon)), false);
            }
            let generic = IconKey::Ext { ext: String::new(), is_dir: true, size: *size };
            if let Some(icon) = shared.lru.lock().get(&generic) {
                return (Some(icon), true);
            }
            let icon = icon_for_ext("", true, *size).map(Arc::new);
            if let Some(icon) = &icon {
                shared.lru.lock().insert(generic, icon.clone(), false);
            }
            return (icon, true);
        }
        IconKey::Path { path, size, .. } => icon_for_path(path, *size),
        IconKey::App { id, size } => {
            let app = AppEntry {
                name: String::new(),
                id: id.clone(),
                target: None,
                path: None,
                keywords: Vec::new(),
            };
            icon_for_app(&app, *size).or_else(|| icon_for_ext("exe", false, *size))
        }
    };
    (icon.map(Arc::new), false)
}

fn run(shared: &Shared, on_ready: impl Fn(&IconKey)) {
    let _com = ComGuard::new();
    loop {
        let key = {
            let mut queue = shared.queue.lock();
            queue.loading = None;
            loop {
                if queue.closed {
                    return;
                }
                if let Some(key) = queue.keys.pop() {
                    queue.loading = Some(key.clone());
                    break key;
                }
                shared.wake.wait(&mut queue);
            }
        };
        if let (Some(icon), shared_pixels) = load(shared, &key) {
            shared.lru.lock().insert(key.clone(), icon, shared_pixels);
            on_ready(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testutil::{junction, unassigned_drive, TempDir};
    use super::*;

    fn visible(icon: &IconPixels) -> bool {
        icon.rgba.len() == (icon.width * icon.height * 4) as usize
            && icon.rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 0)
            && icon.rgba.as_chunks::<4>().0.iter().all(|p| p[..3].iter().all(|&c| c <= p[3]))
    }

    #[test]
    fn extracts_known_icons() {
        let dir = TempDir::new("icons");
        let txt = dir.path().join("a.txt");
        std::fs::write(&txt, "x").expect("write");
        let dll =
            PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot")).join(r"System32\shell32.dll");
        for size in [16, 32, 48] {
            let t = std::time::Instant::now();
            let a = icon_for_path(&txt, size).expect("txt icon");
            let b = icon_for_path(&dll, size).expect("dll icon");
            let c = icon_for_ext("txt", false, size).expect("ext icon");
            let d = icon_for_ext("", true, size).expect("folder icon");
            println!(
                "size {size}: {}x{} {}x{} {}x{} {}x{} in {:?}",
                a.width,
                a.height,
                b.width,
                b.height,
                c.width,
                c.height,
                d.width,
                d.height,
                t.elapsed()
            );
            for i in [a, b, c, d] {
                assert!(visible(&i), "size {size}");
            }
        }
        // Remote paths are never opened.
        assert!(icon_for_path(Path::new(r"\\no-such-host\share\x.exe"), 32).is_some());
    }

    /// A solid magenta 32x32 icon file.
    fn magenta(at: &Path) {
        let mut v: Vec<u8> = vec![0, 0, 1, 0, 1, 0, 32, 32, 0, 0, 1, 0, 32, 0];
        let len = 40 + 32 * 32 * 4 + 32 * 4;
        v.extend((len as u32).to_le_bytes());
        v.extend(22u32.to_le_bytes());
        for n in [40u32, 32, 64] {
            v.extend(n.to_le_bytes());
        }
        v.extend([1, 0, 32, 0]);
        v.extend([0u8; 24]);
        for _ in 0..32 * 32 {
            v.extend([255, 0, 255, 255]);
        }
        v.extend([0u8; 128]);
        std::fs::write(at, v).expect("icon file");
    }

    fn is_magenta(i: &IconPixels) -> bool {
        let n = i.rgba.as_chunks::<4>().0.iter().filter(|p| **p == [255, 0, 255, 255]).count();
        n * 2 > (i.width * i.height) as usize
    }

    fn shortcut(at: &Path, target: &Path, icon: &str) {
        let (target, icon, at) = (wide(target), wide(icon), wide(at));
        // SAFETY: COM calls on a local object with NUL terminated strings.
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).expect("link");
            link.SetPath(PCWSTR(target.as_ptr())).expect("target");
            link.SetIconLocation(PCWSTR(icon.as_ptr()), 0).expect("icon");
            link.cast::<IPersistFile>().expect("file").Save(PCWSTR(at.as_ptr()), true).expect("save");
        }
    }

    // Only the decision is taken for these names; nothing is loaded from them.
    const AWAY: [&str; 6] = [
        r"\\host.invalid\s\x.ico",
        r"//host.invalid/s/x.ico",
        r"\\?\UNC\host.invalid\s\x.ico",
        r"\\.\pipe\x.ico",
        r"x.ico",
        r"C:x.ico",
    ];

    #[test]
    fn shortcuts_that_lead_away_are_generic() {
        let dir = TempDir::new("lnk-rule");
        let ico = dir.path().join("m.ico");
        magenta(&ico);
        let here = ico.to_string_lossy();
        for away in AWAY {
            assert!(local_metadata(Path::new(away)).is_none(), "{away}");
            assert_eq!(shortcut_source(&here, away, 0), Source::Generic, "icon {away}");
            assert_eq!(shortcut_source(away, &here, 0), Source::Generic, "target {away}");
        }
        assert_eq!(shortcut_source(&here, "%sf16_not_set%", 0), Source::Generic);
        assert_eq!(shortcut_source("", "", 0), Source::Generic);
        assert_eq!(shortcut_source("", &here, 2), Source::File(ico.clone(), 2));
        assert_eq!(shortcut_source(&here, "", 0), Source::File(ico.clone(), 0));
        let notepad = system_dir().join("notepad.exe");
        assert_eq!(shortcut_source(r"%SystemRoot%\System32\notepad.exe", "", 0).file(), lower(&notepad));
        let _com = ComGuard::new();
        let lnk = dir.path().join("a.lnk");
        shortcut(&lnk, &notepad, r"\\host.invalid\s\x.ico");
        assert_eq!(read_shortcut(&lnk), Source::Generic);
    }

    fn lower(path: &Path) -> Option<PathBuf> {
        Some(path.to_string_lossy().to_lowercase().into())
    }

    #[test]
    fn the_checked_path_is_the_opened_path() {
        let dir = TempDir::new("same-path");
        // The shell would expand `%OS%` to another folder than the one checked.
        for folder in ["%OS%", "a"] {
            std::fs::create_dir(dir.path().join(folder)).expect("folder");
            magenta(&dir.path().join(folder).join("x.ico"));
        }
        let root = dir.path().display();
        for name in [format!(r"{root}\%OS%\x.ico"), format!(r"{root}\a \x.ico"), format!(r"{root}\a..\x.ico")]
        {
            assert!(local_metadata(Path::new(&name)).is_none(), "{name}");
            assert_eq!(shortcut_source("", &name, 0), Source::Generic, "{name}");
            assert_eq!(shortcut_source(&name, "", 0), Source::Generic, "{name}");
        }
        // The shell cuts longer names, and would open the file with the shorter one.
        let folder = dir.path().join("f".repeat(120));
        std::fs::create_dir(&folder).expect("folder");
        let room = 258 - folder.as_os_str().len() - 1;
        for (len, own) in [(room, true), (room + 1, false)] {
            let ico = folder.join(format!("{}.ico", "n".repeat(len - 4)));
            // Verbatim, because Windows may not have long paths switched on.
            magenta(Path::new(&format!(r"\\?\{}", ico.display())));
            assert_eq!(matches!(reach(&ico, true), Reach::Here(_)), own, "{len}");
        }
        // Unset variables stay in the text after the first expansion.
        assert_eq!(shortcut_source("", r"%sf16_not_set%\x.ico", 0), Source::Generic);
        assert!(local_metadata(&dir.path().join(r"a\.\..\a\x.ico")).is_some());
    }

    #[test]
    fn links_are_followed_only_to_checked_places() {
        let dir = TempDir::new("links");
        for folder in ["real", "%OS%", "b"] {
            std::fs::create_dir(dir.path().join(folder)).expect("folder");
            magenta(&dir.path().join(folder).join("x.ico"));
        }
        let at = |name: &str| dir.path().join(name);
        junction(&at("near"), &at("real"));
        assert!(local_metadata(&at(r"near\x.ico")).is_some());
        junction(&at("percent"), &at("%OS%"));
        assert!(local_metadata(&at(r"percent\x.ico")).is_none());
        // `..` is removed from the text first, as Windows does: this is `b\x.ico`.
        assert!(local_metadata(&at(r"near\..\b\x.ico")).is_some());
        if let Some(d) = unassigned_drive() {
            junction(&at("away"), Path::new(&format!(r"{d}:\s")));
            junction(&at("chain"), &at("away"));
            for name in [r"away\x.ico", r"chain\x.ico"] {
                assert!(matches!(reach(&at(name), true), Reach::Away), "{name}");
            }
        }
    }

    impl Source {
        fn file(self) -> Option<PathBuf> {
            match self {
                // The variable's own spelling of the folder may differ in case.
                Source::File(p, _) => lower(&p),
                _ => None,
            }
        }
    }

    #[test]
    fn only_self_contained_types_show_their_own_icon() {
        let dir = TempDir::new("own-icon");
        let ico = dir.path().join("m.ico");
        magenta(&ico);
        let own = |p: &Path| is_magenta(&icon_for_path(p, 32).expect("icon"));
        assert!(own(&ico));
        let _com = ComGuard::new();
        let lnk = dir.path().join("b.lnk");
        shortcut(&lnk, &system_dir().join("notepad.exe"), &ico.to_string_lossy());
        assert!(own(&lnk));
        // Each names a local icon, standing in for a remote one; none may be followed.
        let named = ico.display();
        for (name, body) in [
            ("c.url", format!("[InternetShortcut]\r\nURL=https://example.invalid/\r\nIconFile={named}\r\n")),
            (
                "d.website",
                format!("[InternetShortcut]\r\nURL=https://example.invalid/\r\nIconFile={named}\r\n"),
            ),
            ("e.scf", format!("[Shell]\r\nCommand=2\r\nIconFile={named},0\r\n")),
            (
                "f.library-ms",
                format!("<libraryDescription><iconReference>{named},0</iconReference></libraryDescription>"),
            ),
        ] {
            let file = dir.path().join(name);
            std::fs::write(&file, body).expect("write");
            assert!(!own(&file), "{name}");
            assert!(matches!(IconKey::for_file(&file, false, 32), IconKey::Ext { .. }), "{name}");
        }
        let sub = dir.path().join("folder");
        std::fs::create_dir(&sub).expect("folder");
        std::fs::write(sub.join("desktop.ini"), format!("[.ShellClassInfo]\r\nIconResource={named},0\r\n"))
            .expect("ini");
        // Read-only, as Explorer marks customised folders.
        let mut permissions = std::fs::metadata(&sub).expect("meta").permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&sub, permissions.clone()).expect("read only");
        let shown = own(&sub);
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(&sub, permissions).expect("writable");
        assert!(!shown);
        let exe = icon_for_path(&system_dir().join("notepad.exe"), 32).expect("exe");
        assert_ne!(Some(exe), icon_for_ext("exe", false, 32));
    }

    #[test]
    fn known_folders_keep_their_icon() {
        let _com = ComGuard::new();
        // SAFETY: the returned string is owned and freed by take_pwstr.
        let path = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DONT_VERIFY, None) };
        let downloads = PathBuf::from(take_pwstr(path.expect("downloads")));
        assert!(known_folder_icon(&downloads, 32).is_some_and(|i| visible(&i)));
        assert!(known_folder_icon(&downloads.join("sub"), 32).is_none());
    }

    #[test]
    fn app_icons() {
        let apps = super::super::apps::list().expect("apps");
        let t = std::time::Instant::now();
        let n = apps.iter().take(20).filter(|a| icon_for_app(a, 32).is_some_and(|i| visible(&i))).count();
        println!("{n}/{} app icons in {:?}", apps.len().min(20), t.elapsed());
        assert!(n > 0);
    }

    fn pixels(bytes: usize) -> Arc<IconPixels> {
        Arc::new(IconPixels { width: 1, height: 1, rgba: vec![0; bytes] })
    }

    fn key(n: u32) -> IconKey {
        IconKey::Ext { ext: n.to_string(), is_dir: false, size: 32 }
    }

    #[test]
    fn lru_stays_within_bytes_and_keeps_recent() {
        let mut lru = Lru::new(10_000);
        for n in 0..100 {
            lru.insert(key(n), pixels(1000), false);
            assert!(lru.get(&key(0)).is_some(), "recently used entry evicted");
            assert!(lru.bytes <= 10_000 && lru.map.len() == lru.order.len());
        }
        assert!(lru.get(&key(1)).is_none() && lru.get(&key(99)).is_some());
        lru.insert(key(500), pixels(20_000), false);
        assert!(lru.get(&key(500)).is_none());
        let before = lru.bytes;
        lru.insert(key(99), pixels(1000), false);
        assert_eq!(lru.bytes, before);
    }

    #[test]
    fn queue_is_lifo_bounded_and_deduplicated() {
        let mut q = Queue::default();
        for n in 0..1000 {
            q.push(key(n));
        }
        q.push(key(900));
        assert_eq!(q.keys.len(), MAX_QUEUE);
        assert_eq!(q.keys.pop(), Some(key(900)));
        assert_eq!(q.keys.pop(), Some(key(999)));
    }

    #[test]
    fn cache_loads_in_the_background() {
        let (tx, rx) = std::sync::mpsc::channel();
        let cache = IconCache::new(move |k| drop(tx.send(k.clone())));
        let k = IconKey::for_file(Path::new(r"C:\x\a.TXT"), false, 32);
        assert!(cache.request(&k).is_none());
        let ready = rx.recv_timeout(std::time::Duration::from_secs(20));
        assert_eq!(ready, Ok(k.clone()), "icon now: {}", icon_for_ext("txt", false, 32).is_some());
        assert!(cache.request(&k).is_some());
        assert!(cache.bytes() > 0 && cache.bytes() <= CACHE_BYTES);
    }
}
