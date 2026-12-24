//! Icons as plain pixels, and a small cache with one background loader.
//!
//! Nothing here reads cloud placeholders or network files: those get the icon of their extension.
use std::collections::{BTreeMap, HashMap};
use std::os::windows::fs::MetadataExt;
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
use windows::Win32::UI::Controls::IImageList;
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName, SHGetFileInfoW, SHGetImageList,
    ShellLink, SHFILEINFOW, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES, SIIGBF_BIGGERSIZEOK,
    SIIGBF_ICONONLY, SLGP_RAWPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

use super::apps::{shell_name, AppEntry};
use super::{is_offline_attributes, is_remote, wide, ComGuard};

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

/// Reads the stored target of a shortcut without resolving it.
fn shortcut_is_remote(path: &Path) -> bool {
    let file = wide(path);
    let mut buf = [0u16; 1024];
    // SAFETY: COM calls on a local object; buffers outlive them.
    let loaded = unsafe {
        CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER).and_then(|link| {
            link.cast::<IPersistFile>()?.Load(PCWSTR(file.as_ptr()), STGM_READ)?;
            link.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
        })
    };
    let target = PathBuf::from(super::from_wide(&buf));
    // Shortcuts to shell items have no path; those are local.
    loaded.is_err()
        || target.to_string_lossy().starts_with(r"\\")
        || (target.is_absolute() && is_remote(&target))
}

fn extension_of(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// The item's own icon. Falls back to the type icon for remote and offline items.
pub fn icon_for_path(path: &Path, size_px: u32) -> Option<IconPixels> {
    let _com = ComGuard::new();
    let generic = |is_dir| icon_for_ext(&extension_of(path), is_dir, size_px);
    if is_remote(path) {
        return generic(false);
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else { return generic(false) };
    let is_dir = meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    if is_offline_attributes(meta.file_attributes())
        || meta.file_type().is_symlink()
        || (extension_of(path) == "lnk" && shortcut_is_remote(path))
    {
        return generic(is_dir);
    }
    factory_icon(&path.to_string_lossy(), size_px).or_else(|| generic(is_dir))
}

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
    /// Programs, shortcuts, icon files and folders (which may be customised).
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
        if is_dir || matches!(ext.as_str(), "exe" | "lnk" | "ico" | "scr" | "cur" | "url" | "appref-ms") {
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

fn has_custom_icon(dir: &Path) -> bool {
    // Explorer only reads desktop.ini for folders marked read-only or system.
    !is_remote(dir) && std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_attributes() & 0x5 != 0)
}

/// Returns the pixels and whether another entry already holds them.
fn load(shared: &Shared, key: &IconKey) -> (Option<Arc<IconPixels>>, bool) {
    let icon = match key {
        IconKey::Ext { ext, is_dir, size } => icon_for_ext(ext, *is_dir, *size),
        IconKey::Path { path, is_dir: true, size } if !has_custom_icon(path) => {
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
    use super::super::testutil::TempDir;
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
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(20)).expect("ready"), k);
        assert!(cache.request(&k).is_some());
        assert!(cache.bytes() > 0 && cache.bytes() <= CACHE_BYTES);
    }
}
