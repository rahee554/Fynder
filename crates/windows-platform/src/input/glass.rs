//! The background of the glass theme: what is on the screen behind a window, blurred, more saturated
//! and tinted. Nothing of the screen is kept or logged here.

use std::ffi::c_void;

use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC, ReleaseDC, SelectObject,
    SetBrushOrgEx, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HALFTONE,
    HBITMAP, HDC, HGDIOBJ, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use super::window::Rect;

/// Straight RGBA, opaque (alpha 255), row by row, width*height*4 bytes.
pub struct GlassPicture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Screen pixels per pixel of the captured picture, each way.
const SHRINK: usize = 8;
/// Three box passes of this radius on the shrunk picture are a blur of about 20 screen pixels sigma:
/// letters are gone, the shape of a window or a picture is still there.
const RADIUS: usize = 2;
const LARGEST_SIDE: i64 = 8192;
const LARGEST_AREA: i64 = 16 << 20;

/// What black and what white behind the glass become; every other colour lies in between, channel by
/// channel. So the lightest dark pixel and the darkest light pixel are known, and both keep a contrast
/// of 4.5 with the dim text of their mode.
const DARK: ([u8; 3], [u8; 3]) = ([14, 17, 23], [62, 66, 73]);
const LIGHT: ([u8; 3], [u8; 3]) = ([217, 219, 223], [250, 251, 254]);

/// 4x4 ordered dither, in 1/256 of a colour step.
const DITHER: [[u32; 4]; 4] =
    [[8, 136, 40, 168], [200, 72, 232, 104], [56, 184, 24, 152], [248, 120, 216, 88]];

/// The shrunk picture, row by row.
struct Small {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 3]>,
}

/// What is on the screen in `area` (physical pixels, may reach over screen edges), as a sheet of glass.
/// None: could not be read (locked screen, remote session, zero or absurd size). The window that is to
/// show it must be hidden or cloaked, or it is in its own picture.
pub fn behind(area: Rect, dark: bool) -> Option<GlassPicture> {
    let (width, height) = size(area)?;
    Some(glass(capture(area, width, height)?, width, height, dark))
}

fn size(area: Rect) -> Option<(usize, usize)> {
    let width = i64::from(area.right) - i64::from(area.left);
    let height = i64::from(area.bottom) - i64::from(area.top);
    let sane = |side| (1..=LARGEST_SIDE).contains(&side);
    (sane(width) && sane(height) && width * height <= LARGEST_AREA)
        .then_some((width as usize, height as usize))
}

/// The cells `first..end` of `count` that lie wholly inside `min..max`, with cell 0 at `start`.
fn cells_inside(start: i32, count: usize, min: i32, max: i32) -> Option<(usize, usize)> {
    let cell = SHRINK as i64;
    let first = (i64::from(min) - i64::from(start) + cell - 1).div_euclid(cell).max(0);
    let end = (i64::from(max) - i64::from(start)).div_euclid(cell).min(count as i64);
    (first < end).then_some((first as usize, end as usize))
}

/// Repeats the edges of the captured part over what is off the screen.
fn extend(small: &mut Small, (left, right): (usize, usize), (top, bottom): (usize, usize)) {
    let width = small.width;
    for row in small.pixels[top * width..bottom * width].chunks_exact_mut(width) {
        let (first, last) = (row[left], row[right - 1]);
        row[..left].fill(first);
        row[right..].fill(last);
    }
    for y in (0..top).chain(bottom..small.height) {
        let from = y.clamp(top, bottom - 1) * width;
        small.pixels.copy_within(from..from + width, y * width);
    }
}

struct Screen(HDC);

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: from GetDC(None), released once.
        unsafe { ReleaseDC(None, self.0) };
    }
}

struct Memory(HDC);

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: from CreateCompatibleDC, deleted once.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: from CreateDIBSection, no longer selected into a DC, deleted once.
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

/// Puts the DC's first bitmap back, so that ours can be deleted.
struct Selected(HDC, HGDIOBJ);

impl Drop for Selected {
    fn drop(&mut self) {
        // SAFETY: both came from the SelectObject call that made this.
        unsafe { SelectObject(self.0, self.1) };
    }
}

fn capture(area: Rect, width: usize, height: usize) -> Option<Small> {
    let (cols, rows) = (width.div_ceil(SHRINK), height.div_ceil(SHRINK));
    // SAFETY: plain queries.
    let (x, y, w, h) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    let across = cells_inside(area.left, cols, x, x.saturating_add(w))?;
    let down = cells_inside(area.top, rows, y, y.saturating_add(h))?;

    // The guards are dropped in the reverse order of their making.
    // SAFETY: no window means the whole screen.
    let screen = Screen(unsafe { GetDC(None) });
    if screen.0.is_invalid() {
        return None;
    }
    // SAFETY: the screen DC is valid.
    let memory = Memory(unsafe { CreateCompatibleDC(Some(screen.0)) });
    if memory.0.is_invalid() {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: cols as i32,
            // Negative: the top row comes first.
            biHeight: -(rows as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: `info` describes a 32-bit picture without a colour table; `bits` is a local.
    let bitmap =
        Bitmap(unsafe { CreateDIBSection(Some(screen.0), &info, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?);
    if bits.is_null() {
        return None;
    }
    // SAFETY: the DC and the bitmap are valid and ours.
    let old = unsafe { SelectObject(memory.0, bitmap.0.into()) };
    if old.is_invalid() {
        return None;
    }
    let _selected = Selected(memory.0, old);
    let cell = SHRINK as i32;
    let (left, top) = (across.0 as i32, down.0 as i32);
    let (w, h) = ((across.1 - across.0) as i32, (down.1 - down.0) as i32);
    // SAFETY: both DCs are valid and the target lies inside the bitmap. GdiFlush ends the drawing
    // before the bits are read.
    unsafe {
        SetStretchBltMode(memory.0, HALFTONE);
        let _ = SetBrushOrgEx(memory.0, 0, 0, None);
        if !StretchBlt(
            memory.0,
            left,
            top,
            w,
            h,
            Some(screen.0),
            area.left + left * cell,
            area.top + top * cell,
            w * cell,
            h * cell,
            SRCCOPY,
        )
        .as_bool()
        {
            return None;
        }
        let _ = GdiFlush();
    }
    // SAFETY: the section holds cols * rows pixels of 4 bytes and lives as long as `bitmap`.
    let bgrx = unsafe { std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), cols * rows) };
    let pixels = bgrx.iter().map(|&[b, g, r, _]| [r, g, b]).collect();
    let mut small = Small { width: cols, height: rows, pixels };
    extend(&mut small, across, down);
    Some(small)
}

/// One box pass over the `len` pixels `from[start + i * step]`; the edge pixels repeat.
fn box_line(from: &[[u8; 3]], to: &mut [[u8; 3]], start: usize, step: usize, len: usize) {
    let at = |i: usize| from[start + i.min(len - 1) * step];
    let window = 2 * RADIUS as u32 + 1;
    let mut sum = [0u32; 3];
    for i in 0..window as usize {
        let pixel = at(i.saturating_sub(RADIUS));
        for c in 0..3 {
            sum[c] += u32::from(pixel[c]);
        }
    }
    for i in 0..len {
        to[start + i * step] = sum.map(|s| ((s + window / 2) / window) as u8);
        let (enters, leaves) = (at(i + RADIUS + 1), at(i.saturating_sub(RADIUS)));
        for c in 0..3 {
            sum[c] = sum[c] + u32::from(enters[c]) - u32::from(leaves[c]);
        }
    }
}

fn blur(small: &mut Small) {
    let (width, height) = (small.width, small.height);
    let mut other = vec![[0; 3]; small.pixels.len()];
    for _ in 0..3 {
        for y in 0..height {
            box_line(&small.pixels, &mut other, y * width, 1, width);
        }
        for x in 0..width {
            box_line(&other, &mut small.pixels, x, width, height);
        }
    }
}

/// Saturation 1.6, then into the range of the mode. In 1/256 of a colour step.
fn tint(pixel: [u8; 3], dark: bool) -> [u32; 4] {
    let (low, high) = if dark { DARK } else { LIGHT };
    let [r, g, b] = pixel.map(i32::from);
    let grey = (54 * r + 183 * g + 19 * b) >> 8;
    let mut out = [0; 4];
    for c in 0..3 {
        let strong = (grey + (i32::from(pixel[c]) - grey) * 8 / 5).clamp(0, 255) as u32;
        out[c] = u32::from(low[c]) * 256 + strong * u32::from(high[c] - low[c]) * 256 / 255;
    }
    out
}

/// The two shrunk pixels around screen pixel `at`, and the weight of the second in sixteenths.
fn between(at: usize, len: usize) -> (usize, usize, u32) {
    // The centre of `at`, counted from the centre of the first shrunk pixel, in sixteenths.
    let place = (2 * at + 1).saturating_sub(SHRINK).min((len - 1) * 2 * SHRINK);
    let first = place / (2 * SHRINK);
    (first, (first + 1).min(len - 1), (place % (2 * SHRINK)) as u32)
}

/// Fills screen pixels from `a` towards `b`: the first at `weight` sixteenths of the way, then every
/// second sixteenth. The fourth channel is unused and stays opaque.
#[inline]
fn fill(out: &mut [[u8; 4]], a: [u32; 4], b: [u32; 4], weight: u32, dither: [u32; 4]) {
    // Wrapping: the difference may be negative, the sum never is.
    let mut sum: [u32; 4] =
        std::array::from_fn(|c| (a[c] * 16).wrapping_add(b[c].wrapping_sub(a[c]).wrapping_mul(weight)));
    let step: [u32; 4] = std::array::from_fn(|c| b[c].wrapping_sub(a[c]).wrapping_mul(2));
    for (x, pixel) in out.iter_mut().enumerate() {
        *pixel = std::array::from_fn(|c| (((sum[c] >> 4) + dither[x % 4]) >> 8) as u8);
        pixel[3] = 255;
        sum = std::array::from_fn(|c| sum[c].wrapping_add(step[c]));
    }
}

/// The part without a screen. `small` covers `width` x `height` pixels at 1/[`SHRINK`].
fn glass(mut small: Small, width: usize, height: usize, dark: bool) -> GlassPicture {
    blur(&mut small);
    let tinted: Vec<[u32; 4]> = small.pixels.iter().map(|&p| tint(p, dark)).collect();
    let mut row = vec![[0; 4]; small.width];
    let mut rgba = vec![0; width * height * 4];
    for (y, line) in rgba.chunks_exact_mut(width * 4).enumerate() {
        let (above, below, weight) = between(y, small.height);
        let (above, below) = (&tinted[above * small.width..], &tinted[below * small.width..]);
        for ((pixel, a), b) in row.iter_mut().zip(above).zip(below) {
            *pixel = std::array::from_fn(|c| (a[c] * (16 - weight) + b[c] * weight) >> 4);
        }
        // Left of the first centre, then from centre to centre, the last pixel repeating. Every part
        // starts at a multiple of 4, so the dither pattern runs on.
        let dither = DITHER[y % 4];
        let line = line.as_chunks_mut::<4>().0;
        let (head, rest) = line.split_at_mut((SHRINK / 2).min(width));
        fill(head, row[0], row[0], 0, dither);
        for (i, part) in rest.chunks_mut(SHRINK).enumerate() {
            let left = row[i.min(small.width - 1)];
            let right = row[(i + 1).min(small.width - 1)];
            fill(part, left, right, 1, dither);
        }
    }
    GlassPicture { width: width as u32, height: height as u32, rgba }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };

    use super::*;

    fn small(width: usize, height: usize, colour: impl Fn(usize, usize) -> [u8; 3]) -> Small {
        let pixels = (0..width * height).map(|i| colour(i % width, i / width)).collect();
        Small { width, height, pixels }
    }

    /// Pseudo-random, the same on every run.
    fn noise(x: usize, y: usize) -> [u8; 3] {
        let mut n = (x as u64) << 32 | y as u64;
        n = n.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        n ^= n >> 29;
        n = n.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let bytes = (n >> 24).to_le_bytes();
        [bytes[0], bytes[1], bytes[2]]
    }

    fn luminance(colour: &[u8]) -> f64 {
        let linear = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(colour[0]) + 0.7152 * linear(colour[1]) + 0.0722 * linear(colour[2])
    }

    fn contrast(a: &[u8], b: &[u8]) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    const DIM_ON_DARK: [u8; 3] = [0xa9, 0xb1, 0xbc];
    const DIM_ON_LIGHT: [u8; 3] = [0x56, 0x60, 0x70];

    fn check_contrast(picture: &GlassPicture, dark: bool) {
        let text = if dark { DIM_ON_DARK } else { DIM_ON_LIGHT };
        for pixel in picture.rgba.as_chunks::<4>().0 {
            assert!(contrast(&text, pixel) >= 4.5, "dark={dark} {pixel:?}");
            assert_eq!(pixel[3], 255);
        }
    }

    #[test]
    fn dim_text_stays_readable_on_anything() {
        let corners = (0..8u8).map(|n| [(n & 1) * 255, (n >> 1 & 1) * 255, (n >> 2) * 255]);
        for dark in [true, false] {
            for colour in corners.clone() {
                check_contrast(&glass(small(9, 7, |_, _| colour), 70, 50, dark), dark);
            }
            check_contrast(&glass(small(40, 30, noise), 317, 233, dark), dark);
            let blocks = |x: usize, y: usize| noise(x / 12, y / 12).map(|v| (v >> 7) * 255);
            check_contrast(&glass(small(60, 48, blocks), 480, 384, dark), dark);
            // The limits themselves, one step past them for the dither.
            let (low, high) = if dark { DARK } else { LIGHT };
            let (worst, text) =
                if dark { (high.map(|v| v + 1), DIM_ON_DARK) } else { (low.map(|v| v - 1), DIM_ON_LIGHT) };
            assert!(contrast(&text, &worst) >= 4.5);
        }
    }

    #[test]
    fn colour_behind_shows() {
        for dark in [true, false] {
            let of = |colour| glass(small(8, 8, |_, _| colour), 64, 64, dark).rgba;
            let (red, blue) = (of([255, 0, 0]), of([0, 0, 255]));
            assert!(i32::from(red[0]) - i32::from(blue[0]) >= 25, "{red:?}");
            assert!(i32::from(blue[2]) - i32::from(red[2]) >= 25, "{blue:?}");
        }
    }

    #[test]
    fn fine_detail_is_gone_and_wide_shapes_stay() {
        // Stripes of 8 and of 16 screen pixels, as wide as the strokes of large text.
        for stripe in [1, 2] {
            let picture = glass(small(40, 20, |x, _| [(x / stripe % 2) as u8 * 255; 3]), 320, 160, false);
            let line = &picture.rgba[80 * 320 * 4..81 * 320 * 4];
            let middle = line.as_chunks::<4>().0.iter().skip(80).take(160).map(|p| p[1]);
            let (min, max) = middle.fold((255, 0), |(a, b), v| (v.min(a), v.max(b)));
            assert!(max - min <= 3, "{min}..{max}");
        }
        let halves = glass(small(40, 20, |x, _| [if x < 20 { 0 } else { 255 }; 3]), 320, 160, true);
        let at = |x: usize| halves.rgba[(80 * 320 + x) * 4];
        assert!(at(319) - at(0) >= 40);
        // No step at the border, only a slope.
        assert!((1..320).all(|x| at(x).abs_diff(at(x - 1)) <= 2));
    }

    #[test]
    fn sizes_and_absurd_areas() {
        let picture = glass(small(2, 1, noise), 9, 1, true);
        assert_eq!((picture.width, picture.height, picture.rgba.len()), (9, 1, 36));
        for (right, bottom) in [(0, 10), (10, 0), (-5, 10), (9000, 10), (8000, 8000)] {
            assert!(behind(Rect { left: 0, top: 0, right, bottom }, true).is_none());
        }
        let huge = Rect { left: i32::MIN, top: 0, right: i32::MAX, bottom: 1 };
        assert!(behind(huge, false).is_none());
    }

    #[test]
    fn edges_repeat_off_the_screen() {
        assert_eq!(cells_inside(-20, 10, 0, 1920), Some((3, 10)));
        assert_eq!(cells_inside(1900, 10, 0, 1920), Some((0, 2)));
        assert_eq!(cells_inside(1915, 10, 0, 1920), None);
        assert_eq!(cells_inside(-200, 10, 0, 1920), None);
        let mut picture = small(4, 4, |x, y| [x as u8, y as u8, 0]);
        extend(&mut picture, (1, 3), (1, 3));
        let places: Vec<_> = picture.pixels.iter().map(|p| (p[0], p[1])).collect();
        assert_eq!(places[..4], [(1, 1), (1, 1), (2, 1), (2, 1)]);
        assert_eq!(places[12..], [(1, 2), (1, 2), (2, 2), (2, 2)]);
    }

    /// Passes without a screen. The picture is only measured, never saved or printed.
    #[test]
    fn reads_the_screen_if_there_is_one() {
        for dark in [true, false] {
            if let Some(picture) = behind(Rect { left: -40, top: -40, right: 600, bottom: 400 }, dark) {
                assert_eq!(picture.rgba.len(), 640 * 440 * 4);
                check_contrast(&picture, dark);
            }
        }
    }

    /// Manual: `cargo test --release -p windows-platform glass -- --ignored --nocapture`
    #[test]
    #[ignore = "prints times"]
    fn times() {
        // As in the app, so that the screen is read in physical pixels.
        // SAFETY: plain call.
        let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        for (width, height) in [(1280usize, 1100usize), (640, 560)] {
            let area = Rect { left: 0, top: 0, right: width as i32, bottom: height as i32 };
            let (mut pure, mut whole) = (Vec::new(), Vec::new());
            for _ in 0..30 {
                let input = small(width.div_ceil(SHRINK), height.div_ceil(SHRINK), noise);
                let start = Instant::now();
                std::hint::black_box(glass(input, width, height, true));
                pure.push(start.elapsed());
                let start = Instant::now();
                if std::hint::black_box(behind(area, true)).is_some() {
                    whole.push(start.elapsed());
                }
            }
            for (name, mut times) in [("blur and upscale", pure), ("with capture", whole)] {
                times.sort();
                let what = format!("{width}x{height} {name}");
                match times.len() {
                    0 => println!("{what}: no screen"),
                    n => println!(
                        "{what}: min {:?} median {:?} max {:?}",
                        times[0],
                        times[n / 2],
                        times[n - 1]
                    ),
                }
            }
        }
    }
}
