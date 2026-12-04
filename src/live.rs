//! Live view of a bee's screen, shown small inside Queenbee.
//!
//! The bee's session draws its screen even while its Remote Desktop window
//! is minimized, so its agent (which runs inside that session) can take
//! pictures of it:
//!
//! 1. while the Live tab shows a bee, Queenbee touches
//!    `bees\<user>\live-wanted` every second;
//! 2. while that file is recent, the agent writes a small picture of its
//!    screen into `bees\<user>\live.bin` twice a second;
//! 3. Queenbee shows the latest picture.
//!
//! `live.bin` = width and height (two little-endian `u32`), then the
//! pixels, 4 bytes each (red, green, blue, alpha), line after line.
//! Nothing is kept: each picture replaces the previous one.
//!
//! To use the bee (mouse, keyboard), its Remote Desktop window is shown
//! instead, maximized ("Full screen" in the Live tab).

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use crate::shared;

/// Width of the pictures (the height follows the screen's shape).
const WIDTH: i32 = 640;
/// The agent stops taking pictures this long after Queenbee last asked.
const WANTED_FOR: Duration = Duration::from_secs(3);

fn wanted_path(user: &str) -> PathBuf {
    shared::bee_dir(user).join("live-wanted")
}

fn frame_path(user: &str) -> PathBuf {
    shared::bee_dir(user).join("live.bin")
}

// ----- Queenbee side -----

/// Asks the bee's agent for pictures for the next few seconds.
pub fn request(user: &str) {
    let _ = std::fs::write(wanted_path(user), "");
}

/// A picture of a bee's screen.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Red, green, blue, alpha for each pixel.
    pub pixels: Vec<u8>,
    /// When the agent took it.
    pub taken: SystemTime,
}

/// The latest picture, if it is newer than `after`.
pub fn read_frame(user: &str, after: Option<SystemTime>) -> Option<Frame> {
    let path = frame_path(user);
    let taken = path.metadata().and_then(|m| m.modified()).ok()?;
    if after.is_some_and(|after| taken <= after) {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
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

/// Did Queenbee ask for pictures a moment ago?
pub fn wanted(user: &str) -> bool {
    wanted_path(user)
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age < WANTED_FOR)
}

/// Takes a picture of this session's screen and writes it for Queenbee.
pub fn write_frame(user: &str) -> anyhow::Result<()> {
    let (width, height, pixels) = capture_screen(WIDTH)?;
    let mut bytes = Vec::with_capacity(8 + pixels.len());
    bytes.extend(width.to_le_bytes());
    bytes.extend(height.to_le_bytes());
    bytes.extend(pixels);
    // Written aside then renamed, so Queenbee never reads half a picture.
    let path = frame_path(user);
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, &path)?;
    Ok(())
}

/// Copies this session's screen, shrunk to `max_width` pixels wide, with
/// the classic Windows drawing functions (GDI). Returns width, height and
/// the pixels (red, green, blue, alpha).
fn capture_screen(max_width: i32) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HALFTONE, ReleaseDC, SRCCOPY,
        SelectObject, SetStretchBltMode, StretchBlt,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    // SAFETY: every handle created here is released before returning, and
    // `pixels` is exactly as big as GetDIBits writes (width × height × 4).
    unsafe {
        let (screen_width, screen_height) =
            (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        if screen_width <= 0 || screen_height <= 0 {
            anyhow::bail!("this session has no screen");
        }
        let width = max_width.min(screen_width);
        let height = (i64::from(screen_height) * i64::from(width) / i64::from(screen_width)) as i32;

        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let previous = SelectObject(memory, bitmap.into());
        // HALFTONE: shrinks smoothly instead of dropping pixels.
        SetStretchBltMode(memory, HALFTONE);
        let copied = StretchBlt(
            memory,
            0,
            0,
            width,
            height,
            Some(screen),
            0,
            0,
            screen_width,
            screen_height,
            SRCCOPY,
        )
        .as_bool();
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

        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);

        if !copied || lines == 0 {
            anyhow::bail!("cannot copy the screen");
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

    /// Takes a picture of this PC's screen (nothing is written):
    /// `cargo test live -- --ignored`.
    #[test]
    #[ignore]
    fn captures_this_screen() {
        let (width, height, pixels) = capture_screen(WIDTH).unwrap();
        assert!(width > 0 && width <= WIDTH as u32 && height > 0);
        assert_eq!(pixels.len(), width as usize * height as usize * 4);
        // Opaque, and not all black.
        assert!(pixels.chunks(4).all(|p| p[3] == 255));
        assert!(pixels.chunks(4).any(|p| p[0] > 0 || p[1] > 0 || p[2] > 0));
    }
}
