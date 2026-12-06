//! live.rs passes pictures of a bee's screen from its agent to the
//! Queenbee window, for the Live section of a bee. Two processes in different Windows
//! sessions take part, and they only share the bee's folder in
//! `C:\ProgramData\Queenbee`. The bee's session draws its screen even while
//! its Remote Desktop window is minimized, so its agent (which runs inside
//! that session) can take pictures of it:
//!
//! 1. while the Live tab shows a bee, Queenbee touches
//!    `bees\<user>\live-wanted` once a second (`request`);
//! 2. while that file is less than `WANTED_FOR` old, the agent's live
//!    thread (`serve`) writes a picture of its screen into
//!    `bees\<user>\live.bin` about 11 times a second, as the Macro view
//!    does for Revolution's window (`macroview.rs`);
//! 3. Queenbee reads the picture again only when its file date is newer
//!    than the one it shows (`read_frame`), and shrinks it to the size it is
//!    drawn at, as the Macro view does.
//!
//! The picture is the session's whole screen at its own size (shrunk only
//! past `MAX_WIDTH`), copied with `CAPTUREBLT`: layered windows, such as the
//! debug overlay Revolution Macro draws over Roblox (where the tokens are,
//! stats…), are in it, on top of the game as in the session. It is only
//! watched: nothing done on it reaches the session.
//!
//! The file date of `live-wanted` is the whole request: when the Live tab
//! closes or Queenbee exits, nothing has to be cancelled, and the agent
//! stops a few seconds later on its own. `live.bin` is written under
//! another name and then renamed, so Queenbee never reads half a picture;
//! a file of the wrong size is skipped anyway. Its format: width and height
//! (two little-endian `u32`), then the pixels, 4 bytes each (red, green,
//! blue, alpha), line after line. Nothing is kept: each picture replaces
//! the previous one.
//!
//! To use the bee (mouse, keyboard), its Remote Desktop window is shown
//! instead, maximized ("Open session" in the Live section).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Graphics::Gdi::HDC;

use crate::shared;

/// Largest width of the pictures, in pixels; the height follows the
/// screen's shape, and a narrower screen keeps its own width. A bee's
/// session is rarely wider, so its pictures are usually at full size.
const MAX_WIDTH: i32 = 1920;
/// Time between two pictures while Queenbee watches: about 11 a second, as
/// the Macro view's.
const GAP: Duration = Duration::from_millis(90);
/// The agent stops taking pictures this long after Queenbee last asked.
/// It is three times Queenbee's one-second request interval, so one late
/// request does not interrupt the pictures.
const WANTED_FOR: Duration = Duration::from_secs(3);

/// wanted_path returns the bee's `live-wanted` file, touched by Queenbee.
fn wanted_path(user: &str) -> PathBuf {
    shared::bee_dir(user).join("live-wanted")
}

/// frame_path returns the bee's `live.bin` file, written by its agent.
fn frame_path(user: &str) -> PathBuf {
    shared::bee_dir(user).join("live.bin")
}

// ----- Queenbee side -----

/// request asks the bee's agent for pictures for the next `WANTED_FOR`, by
/// touching `live-wanted`. Call it again before that time runs out to keep
/// the pictures coming. A failed write (the bee's folder does not exist yet)
/// is ignored: no pictures arrive, and the Live tab shows none.
pub fn request(user: &str) {
    let _ = touch(&wanted_path(user));
}

/// touch creates the file at `path` if needed and sets its modification
/// date to now. The date is set by hand: rewriting an empty file leaves its
/// date unchanged on Windows, so the agent would stop 3 seconds after the
/// first request and the picture would freeze.
pub fn touch(path: &Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?
        .set_modified(SystemTime::now())
}

/// Frame is one picture of a bee's screen, as read from `live.bin`.
pub struct Frame {
    pub width: u32,  // in pixels
    pub height: u32, // in pixels
    /// Red, green, blue, alpha for each pixel, top line first.
    pub pixels: Vec<u8>,
    /// When the agent took it: the modification date of `live.bin`. Pass it
    /// back to `read_frame` as `after` to skip the same picture next time.
    pub taken: SystemTime,
}

/// read_frame returns the latest picture of the bee's screen, if its file is
/// newer than `after` (`None` for `after` accepts any picture). It also
/// returns `None` when there is no picture yet, or when the file cannot be
/// read or has the wrong size; the caller keeps showing what it had.
pub fn read_frame(user: &str, after: Option<SystemTime>) -> Option<Frame> {
    read_frame_file(&frame_path(user), after)
}

/// read_frame_file is `read_frame` for any picture file in the same format
/// (the Macro view's `macro.bin` too).
pub fn read_frame_file(path: &Path, after: Option<SystemTime>) -> Option<Frame> {
    let taken = path.metadata().and_then(|m| m.modified()).ok()?;
    if after.is_some_and(|after| taken <= after) {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let number = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let (width, height) = (number(0)?, number(4)?);
    let pixels = bytes.get(8..)?;
    // A picture being written, or damaged: skip it.
    if width == 0 || pixels.len() != width as usize * height as usize * 4 {
        return None;
    }
    Some(Frame {
        width,
        height,
        pixels: pixels.to_vec(),
        taken,
    })
}

// ----- Agent side -----

/// wanted reports whether Queenbee touched `live-wanted` less than
/// `WANTED_FOR` ago. A missing file, or a date in the future, counts as not
/// wanted, so the agent takes no pictures.
pub fn wanted(user: &str) -> bool {
    touched_lately(&wanted_path(user))
}

/// touched_lately is `wanted` for any "wanted" file (the Macro view's too).
pub fn touched_lately(path: &Path) -> bool {
    path.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age < WANTED_FOR)
}

/// serve is the agent's live thread: it never returns. While Queenbee wants
/// the pictures it copies the screen every `GAP` and writes it when it
/// changed, or when the last one is a second old (so Queenbee still sees the
/// picture is live); otherwise it sleeps. A copy or a write that fails is
/// tried again at the next picture.
pub fn serve(user: &str) {
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
    };
    // The screen in real pixels, whatever its scale.
    // SAFETY: plain call for this thread only.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let mut last: (u32, u32, Vec<u8>) = (0, 0, Vec::new());
    let mut written_at: Option<Instant> = None;
    loop {
        if !wanted(user) {
            // Forgotten, so the first picture of the next watch is written.
            last = (0, 0, Vec::new());
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }
        let started = Instant::now();
        if let Ok(picture) = capture_screen(MAX_WIDTH) {
            let recent = written_at.is_some_and(|at| at.elapsed() < Duration::from_secs(1));
            if !(recent && picture == last) {
                let (width, height, pixels) = &picture;
                if write_frame_file(&frame_path(user), *width, *height, pixels).is_ok() {
                    last = picture;
                    written_at = Some(Instant::now());
                }
            }
        }
        std::thread::sleep(GAP.saturating_sub(started.elapsed()));
    }
}

/// write_frame_file writes one picture (red, green, blue, alpha pixels, top
/// line first) in the format `read_frame_file` reads, replacing `path`.
pub fn write_frame_file(
    path: &Path,
    width: u32,
    height: u32,
    pixels: &[u8],
) -> std::io::Result<()> {
    let mut bytes = Vec::with_capacity(8 + pixels.len());
    bytes.extend(width.to_le_bytes());
    bytes.extend(height.to_le_bytes());
    bytes.extend(pixels);
    // Written aside then renamed, so Queenbee never reads half a picture.
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, path)
}

/// shrink resizes a `width` x `height` picture (red, green, blue, alpha
/// pixels, top line first) down to `new_width` x `new_height` by area
/// averaging: each new pixel is the mean of the source pixels it covers,
/// part pixels weighted by how much of them it covers. Thin lines and small
/// text stay readable, where the smoothing of a picture drawn smaller only
/// blends neighbors and drops strokes. Sizes larger than the source are
/// clamped to it, so nothing is enlarged; a size of 0 counts as 1.
pub fn shrink(pixels: &[u8], width: u32, height: u32, new_width: u32, new_height: u32) -> Vec<u8> {
    let new_width = new_width.clamp(1, width.max(1));
    let new_height = new_height.clamp(1, height.max(1));
    // Lines first, then columns, as lines of the turned picture.
    let narrow = shrink_lines(pixels, width, height, new_width);
    let turned = transpose(&narrow, new_width, height);
    let low = shrink_lines(&turned, height, new_width, new_height);
    transpose(&low, new_height, new_width)
}

/// shrink_lines is `shrink` along the lines only: each of the `height`
/// lines of `width` pixels becomes `new_width` pixels (at most `width`).
fn shrink_lines(pixels: &[u8], width: u32, height: u32, new_width: u32) -> Vec<u8> {
    let ratio = width as f32 / new_width as f32;
    // For each new pixel, the source pixels it covers and their weights,
    // the same for every line.
    let spans: Vec<Vec<(usize, f32)>> = (0..new_width)
        .map(|x| {
            let (start, end) = (x as f32 * ratio, (x + 1) as f32 * ratio);
            (start as usize..(end.ceil() as usize).min(width as usize))
                .filter_map(|i| {
                    let cover = end.min(i as f32 + 1.0) - start.max(i as f32);
                    (cover > 0.0).then_some((i, cover / ratio))
                })
                .collect()
        })
        .collect();
    let mut out = Vec::with_capacity(new_width as usize * height as usize * 4);
    for line in pixels
        .chunks_exact(width as usize * 4)
        .take(height as usize)
    {
        for span in &spans {
            let mut sum = [0f32; 4];
            for &(i, weight) in span {
                for (total, value) in sum.iter_mut().zip(&line[i * 4..i * 4 + 4]) {
                    *total += f32::from(*value) * weight;
                }
            }
            out.extend(sum.map(|total| total.round().clamp(0.0, 255.0) as u8));
        }
    }
    out
}

/// transpose turns a `width` x `height` picture (4 bytes a pixel) on its
/// diagonal: its columns become lines.
fn transpose(pixels: &[u8], width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![0u8; pixels.len()];
    for y in 0..h {
        for x in 0..w {
            let (from, to) = ((y * w + x) * 4, (x * h + y) * 4);
            out[to..to + 4].copy_from_slice(&pixels[from..from + 4]);
        }
    }
    out
}

/// capture_screen copies this session's screen, shrunk to at most
/// `max_width` pixels wide, with the classic Windows drawing functions
/// (GDI). `CAPTUREBLT` adds the layered windows, which a plain copy leaves
/// out: Revolution's overlay over Roblox is one. Returns width, height and
/// the pixels (red, green, blue, alpha), top line first. Fails when the
/// session has no screen or the copy fails.
fn capture_screen(max_width: i32) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    let (screen_width, screen_height) = screen_size();
    if screen_width <= 0 || screen_height <= 0 {
        anyhow::bail!("this session has no screen");
    }
    capture_area(0, 0, screen_width, screen_height, max_width)
}

/// screen_size returns the width and height of this session's screen, in
/// pixels (0 when it has none).
fn screen_size() -> (i32, i32) {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    // SAFETY: plain calls.
    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
}

/// capture_area is `capture_screen` for the `area_width` x `area_height`
/// part of the screen whose top left corner is at `left`, `top`.
fn capture_area(
    left: i32,
    top: i32,
    area_width: i32,
    area_height: i32,
    max_width: i32,
) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    use windows::Win32::Graphics::Gdi::{
        CAPTUREBLT, HALFTONE, SRCCOPY, SetStretchBltMode, StretchBlt,
    };

    if area_width <= 0 || area_height <= 0 {
        anyhow::bail!("nothing to copy");
    }
    let width = max_width.min(area_width);
    // Same shape as the area; the division rounds the height down.
    let height = (i64::from(area_height) * i64::from(width) / i64::from(area_width)) as i32;
    capture(width, height, |memory, screen| {
        // SAFETY: both device contexts are valid during the call.
        unsafe {
            // HALFTONE: shrinks smoothly instead of dropping pixels (an
            // area no wider than `max_width` is copied as is).
            SetStretchBltMode(memory, HALFTONE);
            StretchBlt(
                memory,
                0,
                0,
                width,
                height,
                Some(screen),
                left,
                top,
                area_width,
                area_height,
                SRCCOPY | CAPTUREBLT,
            )
            .as_bool()
        }
    })
}

/// capture lets `draw` paint a `width` x `height` picture into a memory
/// device context (first argument; the second is the screen's), then
/// returns its pixels as `capture_screen` does. `draw` returns whether it
/// managed; a failure, or an empty picture, is an error.
pub fn capture(
    width: i32,
    height: i32,
    draw: impl FnOnce(HDC, HDC) -> bool,
) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
    };

    if width <= 0 || height <= 0 {
        anyhow::bail!("nothing to copy");
    }
    // SAFETY: every handle created here is released before returning, and
    // `pixels` is exactly as big as GetDIBits writes (width × height × 4).
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let previous = SelectObject(memory, bitmap.into());
        let copied = draw(memory, screen);
        SelectObject(memory, previous);

        // Negative height: the first line is the top one.
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let lines = GetDIBits(
            memory,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );

        // Release the GDI objects before checking for errors, so a failed
        // copy does not leak them several times a second.
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);

        if !copied || lines == 0 {
            anyhow::bail!("cannot copy the picture");
        }
        // Windows gives blue, green, red, unused: make it red, green, blue,
        // opaque.
        for [blue, _, red, alpha] in pixels.as_chunks_mut::<4>().0 {
            std::mem::swap(blue, red);
            *alpha = 255;
        }
        Ok((width as u32, height as u32, pixels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// touch_moves_the_date_forward touches the same empty file twice, a
    /// second apart, and checks that its date moved. Without that, the
    /// agent stops sending pictures 3 seconds after the Live tab opens.
    #[test]
    fn touch_moves_the_date_forward() {
        let path = std::env::temp_dir().join(format!("queenbee-touch-{}", std::process::id()));
        let date = |path: &std::path::Path| path.metadata().unwrap().modified().unwrap();
        touch(&path).unwrap();
        let first = date(&path);
        std::thread::sleep(Duration::from_millis(1100));
        touch(&path).unwrap();
        let second = date(&path);
        let _ = std::fs::remove_file(&path);
        assert!(second.duration_since(first).unwrap() >= Duration::from_secs(1));
    }

    /// shrink_averages_areas shrinks a 4 x 2 picture to 2 x 1, where each
    /// new pixel is the mean of a 2 x 2 block, and a 3 x 1 line to 2 x 1,
    /// where the middle pixel is split between both. A larger target size
    /// gives the picture back unchanged. Small text in the Macro view relies
    /// on this averaging.
    #[test]
    fn shrink_averages_areas() {
        let picture =
            |values: &[u8]| -> Vec<u8> { values.iter().flat_map(|&v| [v, v, 0, 255]).collect() };
        let pixels = picture(&[0, 100, 10, 30, 200, 100, 50, 70]);
        assert_eq!(shrink(&pixels, 4, 2, 2, 1), picture(&[100, 40]));
        // 3 -> 2: the new pixels cover 1.5 source pixels each.
        assert_eq!(
            shrink(&picture(&[0, 90, 180]), 3, 1, 2, 1),
            picture(&[30, 150])
        );
        assert_eq!(shrink(&pixels, 4, 2, 9, 9), pixels);
    }

    /// captures_this_screen takes a real picture of this PC's screen and
    /// writes nothing. It checks the size limit, the buffer length, opaque
    /// pixels and that the picture is not all black. It needs a screen, so
    /// it only runs on request: `cargo test live -- --ignored`.
    #[test]
    #[ignore]
    fn captures_this_screen() {
        let (width, height, pixels) = capture_screen(MAX_WIDTH).unwrap();
        assert!(width > 0 && width <= MAX_WIDTH as u32 && height > 0);
        assert_eq!(pixels.len(), width as usize * height as usize * 4);
        // Opaque, and not all black.
        assert!(pixels.chunks(4).all(|p| p[3] == 255));
        assert!(pixels.chunks(4).any(|p| p[0] > 0 || p[1] > 0 || p[2] > 0));
    }
}
