//! macroview.rs shows a bee's Revolution Macro window in Queenbee (the
//! Macro section of a bee) and lets you click, scroll and type in it,
//! without touching the bee session's real mouse and keyboard, which Roblox
//! and the running macro use. As for the Live tab (`live.rs`), Queenbee and
//! the bee's agent run in different Windows sessions and only share the
//! bee's folder in `C:\ProgramData\Queenbee`:
//!
//! 1. while the section is shown, Queenbee touches `bees\<user>\macro-wanted`
//!    once a second (`request`);
//! 2. while that file is fresh, the agent's view thread (`serve`) copies
//!    Revolution's window about 11 times a second with PrintWindow (it
//!    works without the focus, even off-screen) and writes it to `macro.bin`
//!    (the format of `live.rs`) when it changed, or once a second;
//! 3. what you do on the picture, Queenbee appends to `macro-input.txt`, one
//!    event per line (`send`); the agent takes the file every 30 ms (`take`)
//!    and posts the events as window messages to Revolution's web view
//!    (`Chrome_RenderWidgetHostHWND`). Never SendInput, never the real
//!    cursor, never the focus.
//!
//! The queue changes hands by renaming: Queenbee opens it without sharing
//! "delete", so the agent's rename fails during a write and succeeds only
//! between two writes, which never splits an event. Each line also carries
//! its time, and the agent drops events older than `STALE_MS`: a click is
//! never replayed long after it was made.
//!
//! Revolution is a WebView2 window with a normal title bar. Events are in
//! picture pixels (the picture is the whole window, title bar included); the
//! agent maps them into the web view and drops those outside it, so nothing
//! from Queenbee can move, close or minimize the window. A minimized window
//! has no picture: the agent restores it without activating it, outside
//! every screen so it never covers Roblox, and minimizes it again at its old
//! place once Queenbee stops asking.
//!
//! Never sent: function keys (F1, F2, F3 are Revolution's global Start,
//! Pause and Stop keys) and Ctrl or Alt shortcuts, because the web view reads
//! those modifiers from the real keyboard (Queenbee types Ctrl+V's text
//! instead, see `app.rs`).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetDoubleClickTime, MAPVK_VK_TO_VSC, MapVirtualKeyW};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GW_OWNER, GetClassNameW, GetClientRect, GetSystemMetrics,
    GetWindow, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId, HWND_BOTTOM, IsIconic,
    IsWindow, IsWindowVisible, PW_RENDERFULLCONTENT, PostMessageW, SM_CXDOUBLECLK, SM_CYDOUBLECLK,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, ShowWindowAsync, WINDOWPLACEMENT,
    WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP,
};
use windows::core::BOOL;

use crate::{jobs, live, revolution, shared};

/// Events older than this, in milliseconds, are dropped by the agent.
const STALE_MS: u64 = 2000;
/// How often the agent takes the queue while the view is wanted.
const POLL: Duration = Duration::from_millis(30);
/// One picture every this many polls: about 11 a second.
const PICTURE_EVERY: u32 = 3;
/// A queue bigger than this is not being read (old agent): Queenbee deletes
/// it instead of letting it grow.
const QUEUE_LIMIT: u64 = 64 * 1024;
/// Window class of the web view inside Revolution's window, which gets the
/// mouse and keyboard messages.
const WEB_VIEW: &str = "Chrome_RenderWidgetHostHWND";
/// The only keys the agent presses (virtual key codes): Backspace, Tab,
/// Enter, Escape, Page Up, Page Down, End, Home, the arrows, Insert, Delete.
/// Never a function key: F1 to F3 start, pause and stop the macro.
const KEYS: [u16; 14] = [
    0x08, 0x09, 0x0D, 0x1B, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2D, 0x2E,
];
/// `WM_MOUSELEAVE`: the pointer left the window (hover effects end).
const WM_MOUSELEAVE: u32 = 0x02A3;

/// wanted_path returns the bee's `macro-wanted` file, touched by Queenbee.
fn wanted_path(user: &str) -> PathBuf {
    shared::bee_dir(user).join("macro-wanted")
}

/// frame_path returns the bee's `macro.bin`, the latest picture of its
/// Revolution window, written by its agent.
pub fn frame_path(user: &str) -> PathBuf {
    shared::bee_dir(user).join("macro.bin")
}

/// queue_path returns the bee's `macro-input.txt`, the events Queenbee sends.
fn queue_path(user: &str) -> PathBuf {
    shared::bee_dir(user).join("macro-input.txt")
}

/// Milliseconds since 1970, the time stamp of each event.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

impl Button {
    /// The letter of the button in the queue file.
    fn letter(self) -> &'static str {
        match self {
            Button::Left => "l",
            Button::Right => "r",
            Button::Middle => "m",
        }
    }

    /// Reads `letter`'s result back.
    fn parse(text: &str) -> Option<Self> {
        match text {
            "l" => Some(Button::Left),
            "r" => Some(Button::Right),
            "m" => Some(Button::Middle),
            _ => None,
        }
    }

    /// Its `MK_*` flag in the `wParam` of mouse messages.
    fn flag(self) -> usize {
        match self {
            Button::Left => 0x01,
            Button::Right => 0x02,
            Button::Middle => 0x10,
        }
    }

    /// Its down, double-click and up messages.
    fn messages(self) -> (u32, u32, u32) {
        match self {
            Button::Left => (WM_LBUTTONDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONUP),
            Button::Right => (WM_RBUTTONDOWN, WM_RBUTTONDBLCLK, WM_RBUTTONUP),
            Button::Middle => (WM_MBUTTONDOWN, WM_MBUTTONDBLCLK, WM_MBUTTONUP),
        }
    }
}

/// One thing done on the picture. Positions are in picture pixels, from
/// the window's top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Move { x: i32, y: i32 },
    Down { button: Button, x: i32, y: i32 },
    Up { button: Button, x: i32, y: i32 },
    /// Wheel turned, in Windows units (120 a notch), up and right positive.
    Wheel { x: i32, y: i32, dx: i32, dy: i32 },
    /// The pointer left the picture.
    Leave,
    /// A key of `KEYS`, pressed and released.
    Key(u16),
    /// A character typed.
    Char(char),
}

impl Input {
    /// The event as written in the queue, without its time.
    fn encode(self) -> String {
        match self {
            Input::Move { x, y } => format!("move {x} {y}"),
            Input::Down { button, x, y } => format!("down {} {x} {y}", button.letter()),
            Input::Up { button, x, y } => format!("up {} {x} {y}", button.letter()),
            Input::Wheel { x, y, dx, dy } => format!("wheel {x} {y} {dx} {dy}"),
            Input::Leave => "leave".to_owned(),
            Input::Key(key) => format!("key {key}"),
            Input::Char(c) => format!("char {}", u32::from(c)),
        }
    }
}

/// Reads one queue line, `<time> <event>`, back into its time and event.
/// A line that is not one (damaged, from a newer Queenbee) gives `None`.
fn decode(line: &str) -> Option<(u64, Input)> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let number = |i: usize| words.get(i)?.parse::<i32>().ok();
    let at = words.first()?.parse().ok()?;
    let input = match *words.get(1)? {
        "move" => Input::Move {
            x: number(2)?,
            y: number(3)?,
        },
        "down" => Input::Down {
            button: Button::parse(words.get(2)?)?,
            x: number(3)?,
            y: number(4)?,
        },
        "up" => Input::Up {
            button: Button::parse(words.get(2)?)?,
            x: number(3)?,
            y: number(4)?,
        },
        "wheel" => Input::Wheel {
            x: number(2)?,
            y: number(3)?,
            dx: number(4)?,
            dy: number(5)?,
        },
        "leave" => Input::Leave,
        "key" => Input::Key(u16::try_from(number(2)?).ok()?),
        "char" => Input::Char(char::from_u32(u32::try_from(number(2)?).ok()?)?),
        _ => return None,
    };
    Some((at, input))
}

/// parse reads one event written as in the queue, without its time
/// (`down l 10 20`), as Queenbee's window sends them.
pub fn parse(event: &str) -> Option<Input> {
    decode(&format!("0 {event}")).map(|(_, input)| input)
}

/// key_input turns a key pressed in Queenbee's Macro view (Slint's text for
/// it, and whether Ctrl and Alt are held) into what is sent to the bee:
/// a key of `KEYS`, or the characters typed. Shortcuts with Ctrl or Alt,
/// function keys and other special keys give nothing; Ctrl and Alt together
/// are AltGr, which types a character on many keyboards (`@`, `€`…).
pub fn key_input(text: &str, control: bool, alt: bool) -> Vec<Input> {
    if control != alt {
        return Vec::new();
    }
    // Slint's codes for special keys.
    let key = match text {
        "\u{8}" => 0x08,
        "\t" => 0x09,
        "\n" => 0x0D,
        "\u{1b}" => 0x1B,
        "\u{F72C}" => 0x21,
        "\u{F72D}" => 0x22,
        "\u{F72B}" => 0x23,
        "\u{F729}" => 0x24,
        "\u{F702}" => 0x25,
        "\u{F700}" => 0x26,
        "\u{F703}" => 0x27,
        "\u{F701}" => 0x28,
        "\u{F727}" => 0x2D,
        "\u{7f}" => 0x2E,
        _ => 0,
    };
    if key != 0 {
        return vec![Input::Key(key)];
    }
    typed(text)
}

/// typed returns the characters of `text` that can be typed: control
/// characters (line breaks too) and Slint's special keys (function keys,
/// Shift…) are left out.
pub fn typed(text: &str) -> Vec<Input> {
    text.chars()
        .filter(|c| !c.is_control() && !('\u{F700}'..='\u{F8FF}').contains(c))
        .map(Input::Char)
        .collect()
}

// ----- Queenbee side -----

/// request asks the bee's agent for pictures of its Revolution window for
/// the next 3 seconds, as `live::request` does for its screen.
pub fn request(user: &str) {
    let _ = live::touch(&wanted_path(user));
}

/// send appends `events` to the bee's queue, stamped with the current time.
/// An error (no bee folder) means the events are lost, which is all a
/// caller could do anyway.
pub fn send(user: &str, events: &[Input]) -> std::io::Result<()> {
    send_to(&queue_path(user), now_ms(), events)
}

/// send_to is `send` into the queue file `path`, with the time `at`.
fn send_to(path: &Path, at: u64, events: &[Input]) -> std::io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    if events.is_empty() {
        return Ok(());
    }
    if path.metadata().is_ok_and(|m| m.len() > QUEUE_LIMIT) {
        let _ = std::fs::remove_file(path);
    }
    let text: String = events
        .iter()
        .map(|event| format!("{at} {}\n", event.encode()))
        .collect();
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        // FILE_SHARE_READ | FILE_SHARE_WRITE, without FILE_SHARE_DELETE: the
        // agent cannot rename the file away while this write is under way.
        .share_mode(0x1 | 0x2)
        .open(path)?
        .write_all(text.as_bytes())
}

// ----- Agent side -----

/// take_from takes every event queued in `path`: the file is renamed, so
/// what Queenbee writes next goes to a new file, then read and deleted.
/// Returns nothing when there is no queue or Queenbee is writing it (the
/// next call takes it).
fn take_from(path: &Path) -> Vec<(u64, Input)> {
    let taken = path.with_extension("taken");
    if std::fs::rename(path, &taken).is_err() {
        return Vec::new();
    }
    let text = std::fs::read_to_string(&taken).unwrap_or_default();
    let _ = std::fs::remove_file(&taken);
    text.lines().filter_map(decode).collect()
}

/// window_open reports whether Revolution Macro shows a window in this
/// session, for the agent's status.
pub fn window_open() -> bool {
    find_window().is_some()
}

/// serve is the agent's view thread: it never returns. While Queenbee
/// wants the view it applies the queued events and sends pictures of
/// Revolution's window; otherwise it sleeps, after giving back the window
/// it restored.
pub fn serve(user: &str) {
    // Window positions and pictures in real pixels, whatever the scale of
    // the session's screen.
    // SAFETY: plain call for this thread only.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let mut view = View::default();
    let mut polls: u32 = 0;
    loop {
        // Wanted for 3 seconds after each request, as the Live tab.
        if live::touched_lately(&wanted_path(user)) {
            view.step(user, polls.is_multiple_of(PICTURE_EVERY));
            polls = polls.wrapping_add(1);
            std::thread::sleep(POLL);
        } else {
            view.give_back();
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

/// What the view thread keeps between two polls.
#[derive(Default)]
struct View {
    /// Revolution's window, and when it was last looked for.
    window: Option<HWND>,
    found_at: Option<Instant>,
    /// A window the agent restored, with where it was before.
    restored: Option<(HWND, WINDOWPLACEMENT)>,
    /// Mouse buttons held, as `MK_*` flags.
    buttons: usize,
    /// The last press (button, time, position), to make double clicks.
    last_down: Option<(Button, u64, i32, i32)>,
    /// The last picture written (width, height, pixels), and when.
    last_picture: (u32, u32, Vec<u8>),
    written_at: Option<Instant>,
}

/// Where the events go: Revolution's web view, and where it is.
struct Target {
    view: HWND,                 // the web view
    window: (i32, i32),         // the window's top-left corner on screen
    view_origin: (i32, i32),    // the web view's top-left corner on screen
    view_size: (i32, i32),      // the web view's size
}

impl Target {
    /// Returns where the web view is in Revolution's `window`, or `None`
    /// while it has none (minimized, loading).
    fn of(window: HWND) -> Option<Self> {
        let view = find_child(window, WEB_VIEW)?;
        let (mut outer, mut inner, mut origin) = (RECT::default(), RECT::default(), POINT::default());
        // SAFETY: plain calls with valid out-pointers.
        unsafe {
            GetWindowRect(window, &mut outer).ok()?;
            GetClientRect(view, &mut inner).ok()?;
            ClientToScreen(view, &mut origin).as_bool().then_some(())?;
        }
        Some(Self {
            view,
            window: (outer.left, outer.top),
            view_origin: (origin.x, origin.y),
            view_size: (inner.right, inner.bottom),
        })
    }

    /// Picture pixel (x, y) in the web view's own coordinates, inside or not.
    fn point(&self, x: i32, y: i32) -> (i32, i32) {
        (
            self.window.0 + x - self.view_origin.0,
            self.window.1 + y - self.view_origin.1,
        )
    }

    /// `point`, or `None` outside the web view (title bar, border).
    fn inside(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        to_view(x, y, self.window, self.view_origin, self.view_size)
    }

    /// Posts one message to the web view; a refused one is dropped.
    fn post(&self, message: u32, wparam: usize, lparam: isize) {
        // SAFETY: posting copies the values; nothing is borrowed.
        let _ = unsafe { PostMessageW(Some(self.view), message, WPARAM(wparam), LPARAM(lparam)) };
    }
}

/// to_view maps picture pixel (x, y) into the web view: `window` is the
/// window's top-left corner on screen (the picture's 0, 0), `view` the web
/// view's top-left corner on screen and `size` its size. Points outside the
/// web view (title bar, borders) give `None`.
fn to_view(
    x: i32,
    y: i32,
    window: (i32, i32),
    view: (i32, i32),
    size: (i32, i32),
) -> Option<(i32, i32)> {
    let (vx, vy) = (window.0 + x - view.0, window.1 + y - view.1);
    ((0..size.0).contains(&vx) && (0..size.1).contains(&vy)).then_some((vx, vy))
}

/// Packs a position in the `lParam` of a mouse message (two 16-bit values).
fn pack((x, y): (i32, i32)) -> isize {
    ((y as u16 as u32) << 16 | x as u16 as u32) as i32 as isize
}

impl View {
    /// One poll while the view is wanted: applies the fresh events, and
    /// writes a picture when `picture`. Without a window, the events are
    /// dropped.
    fn step(&mut self, user: &str, picture: bool) {
        let events = take_from(&queue_path(user));
        let Some(window) = self.window() else {
            return;
        };
        self.unminimize(window);
        if let Some(target) = Target::of(window) {
            let now = now_ms();
            for (at, input) in events {
                if now.saturating_sub(at) <= STALE_MS {
                    self.apply(&target, at, input);
                }
            }
        }
        if picture {
            // A missed picture is retried at the next one.
            let _ = self.write_picture(user, window);
        }
    }

    /// Returns Revolution's window, looked for again every 2 seconds or
    /// when the one known closed.
    fn window(&mut self) -> Option<HWND> {
        // SAFETY: plain call; any handle value is accepted.
        let alive = self.window.is_some_and(|w| unsafe { IsWindow(Some(w)) }.as_bool());
        if !alive || self.found_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(2)) {
            self.window = find_window();
            self.found_at = Some(Instant::now());
        }
        self.window
    }

    /// Restores a minimized `window` without activating it, behind every
    /// window, then moves it left of every screen: it never covers Roblox,
    /// which the macro watches. Its place before is kept for `give_back`.
    ///
    /// The window's own thread restores it (`ShowWindowAsync`), so the
    /// agent's start-up show command can never replace `SW_SHOWNOACTIVATE`.
    fn unminimize(&mut self, window: HWND) {
        // SAFETY: plain calls on a window handle; failures change nothing.
        unsafe {
            if !IsIconic(window).as_bool() {
                return;
            }
            let mut placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if GetWindowPlacement(window, &mut placement).is_err() {
                return;
            }
            let quiet = SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = SetWindowPos(window, Some(HWND_BOTTOM), 0, 0, 0, 0, quiet | SWP_NOMOVE);
            let _ = ShowWindowAsync(window, SW_SHOWNOACTIVATE);
            wait_until(|| !IsIconic(window).as_bool());
            let width = placement.rcNormalPosition.right - placement.rcNormalPosition.left;
            let (left, top) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
            let _ = SetWindowPos(window, Some(HWND_BOTTOM), left - width - 100, top, 0, 0, quiet);
            // If Revolution minimizes itself again, the first place is kept.
            if self.restored.is_none_or(|(known, _)| known != window) {
                self.restored = Some((window, placement));
            }
        }
    }

    /// Puts the window `unminimize` restored back at its old place, behind
    /// every window, and minimizes it without activating it; then forgets
    /// the view's state.
    fn give_back(&mut self) {
        if let Some((window, placement)) = self.restored.take() {
            // shortcut: the old place is in work-area coordinates, the same
            // as the screen's unless the taskbar is on the top or left.
            let old = placement.rcNormalPosition;
            // SAFETY: plain calls; a closed window makes them fail harmlessly.
            unsafe {
                if IsWindow(Some(window)).as_bool() && !IsIconic(window).as_bool() {
                    let quiet = SWP_NOSIZE | SWP_NOACTIVATE;
                    let _ = SetWindowPos(window, Some(HWND_BOTTOM), old.left, old.top, 0, 0, quiet);
                    let _ = ShowWindowAsync(window, SW_SHOWMINNOACTIVE);
                }
            }
        }
        self.buttons = 0;
        self.last_down = None;
        self.last_picture = (0, 0, Vec::new());
        self.written_at = None;
    }

    /// Posts one event to the web view. Presses outside it are dropped, a
    /// release goes wherever it is (a drag may end outside), a second press
    /// of the same button close in time and place becomes a double click.
    fn apply(&mut self, target: &Target, at: u64, input: Input) {
        match input {
            Input::Move { x, y } => {
                if let Some(point) = target.inside(x, y) {
                    target.post(WM_MOUSEMOVE, self.buttons, pack(point));
                }
            }
            Input::Down { button, x, y } => {
                let Some(point) = target.inside(x, y) else {
                    return;
                };
                // SAFETY: plain calls.
                let (time, width, height) = unsafe {
                    (
                        u64::from(GetDoubleClickTime()),
                        GetSystemMetrics(SM_CXDOUBLECLK),
                        GetSystemMetrics(SM_CYDOUBLECLK),
                    )
                };
                let double = self.last_down.is_some_and(|(b, t, x0, y0)| {
                    b == button
                        && at.saturating_sub(t) <= time
                        && (x - x0).abs() <= width / 2
                        && (y - y0).abs() <= height / 2
                });
                self.last_down = (!double).then_some((button, at, x, y));
                self.buttons |= button.flag();
                let (down, double_click, _) = button.messages();
                let message = if double { double_click } else { down };
                target.post(message, self.buttons, pack(point));
            }
            Input::Up { button, x, y } => {
                // Its press was dropped (outside the web view): nothing to end.
                if self.buttons & button.flag() == 0 {
                    return;
                }
                self.buttons &= !button.flag();
                target.post(button.messages().2, self.buttons, pack(target.point(x, y)));
            }
            Input::Wheel { x, y, dx, dy } => {
                if target.inside(x, y).is_none() {
                    return;
                }
                // Wheel messages take screen coordinates.
                let screen = pack((target.window.0 + x, target.window.1 + y));
                let wheel = |delta: i32| (delta.clamp(-32768, 32767) as i16 as u16 as usize) << 16;
                if dy != 0 {
                    target.post(WM_MOUSEWHEEL, wheel(dy) | self.buttons, screen);
                }
                if dx != 0 {
                    target.post(WM_MOUSEHWHEEL, wheel(dx) | self.buttons, screen);
                }
            }
            Input::Leave => target.post(WM_MOUSELEAVE, 0, 0),
            Input::Key(key) if KEYS.contains(&key) => {
                // SAFETY: plain call.
                let scan = unsafe { MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC) };
                let extended = matches!(key, 0x21..=0x28 | 0x2D | 0x2E);
                let lparam = 1 | (scan << 16) | (u32::from(extended) << 24);
                target.post(WM_KEYDOWN, usize::from(key), lparam as isize);
                // Bits 30 and 31: the key was down and is being released.
                target.post(WM_KEYUP, usize::from(key), (lparam | 0xC000_0000) as i32 as isize);
            }
            Input::Key(_) => {}
            Input::Char(c) if !c.is_control() => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    target.post(WM_CHAR, usize::from(*unit), 1);
                }
            }
            Input::Char(_) => {}
        }
    }

    /// Copies `window` and writes the picture for Queenbee, when it changed
    /// or the last one is a second old (so Queenbee sees the view is live).
    fn write_picture(&mut self, user: &str, window: HWND) -> anyhow::Result<()> {
        let picture = capture_window(window)?;
        let recent = self.written_at.is_some_and(|at| at.elapsed() < Duration::from_secs(1));
        if recent && picture == self.last_picture {
            return Ok(());
        }
        let (width, height, pixels) = &picture;
        live::write_frame_file(&frame_path(user), *width, *height, pixels)?;
        self.last_picture = picture;
        self.written_at = Some(Instant::now());
        Ok(())
    }
}

/// wait_until waits, at most half a second, for `done`.
fn wait_until(done: impl Fn() -> bool) {
    for _ in 0..50 {
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// capture_window copies the whole `window` (title bar included) with
/// PrintWindow, which asks the window to draw itself: it works without the
/// focus and while other windows cover it or it is off-screen.
fn capture_window(window: HWND) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    let mut rect = RECT::default();
    // SAFETY: plain call with a valid out-pointer.
    unsafe { GetWindowRect(window, &mut rect)? };
    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
    // shortcut: a maximized window is sent at full size (8 MB a picture at
    // 1920 x 1080); scale it down if that ever matters.
    if width > 4096 || height > 4096 {
        anyhow::bail!("the window is too big: {width} x {height}");
    }
    live::capture(width, height, |memory, _| {
        // SAFETY: `memory` is a valid device context during the call.
        unsafe { PrintWindow(window, memory, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)) }.as_bool()
    })
}

/// find_window returns Revolution Macro's main window in this session: a
/// visible window without owner of a RevolutionMacro.exe process.
fn find_window() -> Option<HWND> {
    struct Search {
        pids: Vec<u32>,
        found: Option<HWND>,
    }
    unsafe extern "system" fn each(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` points to the Search below, alive during EnumWindows.
        unsafe {
            let search = &mut *(search.0 as *mut Search);
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            if search.pids.contains(&pid)
                && IsWindowVisible(window).as_bool()
                && GetWindow(window, GW_OWNER).is_err()
            {
                search.found = Some(window);
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let pids = jobs::pids_here(revolution::EXE_NAME);
    if pids.is_empty() {
        return None;
    }
    let mut search = Search { pids, found: None };
    // SAFETY: the callback only uses `search` during the call. EnumWindows
    // reports an error when the callback stops it early: that is a find.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut search as *mut Search as isize));
    }
    search.found
}

/// find_child returns the first window inside `parent`, at any depth, whose
/// class is `class`.
fn find_child(parent: HWND, class: &str) -> Option<HWND> {
    struct Search<'a> {
        class: &'a str,
        found: Option<HWND>,
    }
    unsafe extern "system" fn each(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` points to the Search below, alive during the call.
        unsafe {
            let search = &mut *(search.0 as *mut Search);
            let mut name = [0u16; 64];
            let len = GetClassNameW(window, &mut name).max(0) as usize;
            if String::from_utf16_lossy(&name[..len]) == search.class {
                search.found = Some(window);
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut search = Search { class, found: None };
    // SAFETY: as in `find_window`.
    unsafe {
        let _ = EnumChildWindows(
            Some(parent),
            Some(each),
            LPARAM(&mut search as *mut Search as isize),
        );
    }
    search.found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every kind of event survives the queue's text, and lines that are
    /// not events are refused.
    #[test]
    fn events_round_trip() {
        let events = [
            Input::Move { x: 10, y: -3 },
            Input::Down { button: Button::Left, x: 430, y: 61 },
            Input::Up { button: Button::Right, x: 1, y: 2 },
            Input::Down { button: Button::Middle, x: 0, y: 0 },
            Input::Wheel { x: 5, y: 6, dx: 0, dy: -240 },
            Input::Leave,
            Input::Key(0x0D),
            Input::Char('é'),
            Input::Char('😀'),
        ];
        for event in events {
            let line = format!("1234 {}", event.encode());
            assert_eq!(decode(&line), Some((1234, event)), "{line}");
        }
        for bad in ["", "12", "12 jump 1 2", "x move 1 2", "12 down q 1 2", "12 move 1", "12 char 55296"] {
            assert_eq!(decode(bad), None, "{bad}");
        }
    }

    /// The title bar and borders map to nothing; the web view's corners map
    /// to its own coordinates. The window is at (100, 50) on screen, its web
    /// view 9 pixels right and 38 down, 747 x 491 pixels.
    #[test]
    fn picture_points_map_into_the_web_view() {
        let map = |x, y| to_view(x, y, (100, 50), (109, 88), (747, 491));
        assert_eq!(map(430, 61), Some((421, 23)));
        assert_eq!(map(9, 38), Some((0, 0)));
        assert_eq!(map(755, 528), Some((746, 490)));
        assert_eq!(map(430, 20), None); // title bar
        assert_eq!(map(740, 15), None); // close button
        assert_eq!(map(756, 100), None); // right border
        assert_eq!(map(4, 100), None); // left border
        assert_eq!(pack((421, 23)), (23 << 16) | 421);
        assert_eq!(pack((-5, 2)), (2 << 16) | 0xFFFB);
    }

    /// Special keys become keys, text becomes characters, and function keys
    /// and Ctrl or Alt shortcuts send nothing; AltGr still types.
    #[test]
    fn keys_are_filtered() {
        assert_eq!(key_input("\u{8}", false, false), vec![Input::Key(0x08)]);
        assert_eq!(key_input("\n", false, false), vec![Input::Key(0x0D)]);
        assert_eq!(key_input("\u{F702}", false, false), vec![Input::Key(0x25)]);
        assert_eq!(key_input("a", false, false), vec![Input::Char('a')]);
        assert_eq!(key_input("@", true, true), vec![Input::Char('@')]);
        assert!(key_input("a", true, false).is_empty());
        assert!(key_input("\u{8}", false, true).is_empty());
        for f in '\u{F704}'..='\u{F71B}' {
            assert!(key_input(&f.to_string(), false, false).is_empty(), "F key {f:?}");
        }
        assert!(key_input("\u{10}", false, false).is_empty()); // Shift
        assert_eq!(typed("a\r\nb\tc"), vec![Input::Char('a'), Input::Char('b'), Input::Char('c')]);
        assert!(KEYS.iter().all(|key| !(0x70..=0x87).contains(key)));
    }

    /// Events go through the queue file in order, once; a queue being
    /// written (open without "delete" sharing) is left alone until the
    /// write ends.
    #[test]
    fn queue_hands_over_whole_events() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("queenbee-queue-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("macro-input.txt");
        let first = [Input::Down { button: Button::Left, x: 1, y: 2 }, Input::Up { button: Button::Left, x: 1, y: 2 }];
        send_to(&path, 7, &first).unwrap();
        send_to(&path, 8, &[Input::Char('z')]).unwrap();
        assert_eq!(
            take_from(&path),
            vec![(7, first[0]), (7, first[1]), (8, Input::Char('z'))]
        );
        assert!(take_from(&path).is_empty());

        send_to(&path, 9, &[Input::Leave]).unwrap();
        let writing = std::fs::OpenOptions::new()
            .append(true)
            .share_mode(0x1 | 0x2)
            .open(&path)
            .unwrap();
        assert!(take_from(&path).is_empty(), "taken during a write");
        drop(writing);
        assert_eq!(take_from(&path), vec![(9, Input::Leave)]);

        // A queue nobody reads is restarted instead of growing.
        let big = vec![Input::Move { x: 1, y: 1 }; 10_000];
        send_to(&path, 1, &big).unwrap();
        send_to(&path, 2, &[Input::Leave]).unwrap();
        assert_eq!(take_from(&path), vec![(2, Input::Leave)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Debug harness against a real Revolution Macro window of this session
    /// (yours, not a bee's): applies the events of `QB_EVENTS` (queue lines
    /// without time, separated by `;`) through a queue file, waits, writes
    /// the window's picture to `%TEMP%\qbmv\frame.bin` (`live.rs`'s format)
    /// and prints how long a picture takes. Never moves the real mouse.
    /// `QB_GIVE_BACK=1` minimizes the window again if it restored it.
    /// `cargo test harness -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn harness() {
        // SAFETY: plain call for this thread only.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let mut view = View::default();
        let window = view.window().expect("Revolution Macro is not open");
        // SAFETY: plain call.
        let foreground = || unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        let before = foreground();
        view.unminimize(window);
        std::thread::sleep(Duration::from_millis(300));
        println!("foreground before {before:?}, after restoring {:?}", foreground());
        let dir = std::env::temp_dir().join("qbmv");
        std::fs::create_dir_all(&dir).unwrap();
        let queue = dir.join("macro-input.txt");
        let events: Vec<Input> = std::env::var("QB_EVENTS")
            .unwrap_or_default()
            .split(';')
            .filter_map(parse)
            .collect();
        send_to(&queue, now_ms(), &events).unwrap();
        let target = Target::of(window).expect("no web view");
        println!(
            "window {:?} view {:?} size {:?}",
            target.window, target.view_origin, target.view_size
        );
        for (at, input) in take_from(&queue) {
            view.apply(&target, at, input);
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(600));
        let started = Instant::now();
        for _ in 0..10 {
            capture_window(window).unwrap();
        }
        println!("one picture: {:?}", started.elapsed() / 10);
        let (width, height, pixels) = capture_window(window).unwrap();
        live::write_frame_file(&dir.join("frame.bin"), width, height, &pixels).unwrap();
        println!("picture {width} x {height}");
        println!("foreground {:?}, Revolution {window:?}", foreground());
        if std::env::var_os("QB_GIVE_BACK").is_some() {
            view.give_back();
            std::thread::sleep(Duration::from_millis(1000));
            println!("given back; foreground {:?}", foreground());
        } else if let Some((_, placement)) = view.restored {
            let r = placement.rcNormalPosition;
            println!("restored; old place {} {} {} {}", r.left, r.top, r.right, r.bottom);
        }
    }
}
