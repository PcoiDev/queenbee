//! macroview.rs shows a bee's Revolution Macro windows in Queenbee (the
//! Macro section of a bee) and lets you click, scroll and type in them,
//! without touching the bee session's real mouse and keyboard, which Roblox
//! and the running macro use. As for the Live tab (`live.rs`), Queenbee and
//! the bee's agent run in different Windows sessions and only share the
//! bee's folder in `C:\ProgramData\Queenbee`:
//!
//! 1. while the section is shown, Queenbee rewrites `bees\<user>\macro-wanted`
//!    once a second (`request`), with the window chosen in its tabs, if any;
//! 2. while that file is fresh, the agent's view thread (`serve`) lists
//!    Revolution's windows in `macro-windows.txt` (`windows`) and copies the
//!    one shown with PrintWindow (it works without the focus, even
//!    off-screen) into `macro.bin` (the format of `live.rs`), about 11 times
//!    a second, or every 25 ms for a second after something was done on it;
//! 3. what you do on the picture, Queenbee appends to `macro-input.txt`, one
//!    event per line (`send`); the agent takes the file every 10 ms (`take`)
//!    and posts the events as window messages to the window under the
//!    pointer inside the one shown. Never SendInput, never the real cursor,
//!    never the focus (only `bring_to_front`, which is not part of the view,
//!    takes it, to start the macro).
//!
//! The agent also uses these messages by itself, to click Revolution's Start
//! button when its key doesn't get through (`click_start`).
//!
//! Revolution opens more than its main window: dialogs (AI Studio's Import),
//! Explorer folders (AI Studio's Folder), and in a browser its account's
//! sign-in and its links. The agent lists them all
//! (`find_windows`), shows the newest one as soon as it appears, the one picked in
//! Queenbee's tabs when you pick one, and the first one left when the one
//! shown closes. Roblox, which Revolution launches, and the overlays it
//! draws over Roblox are left out: they are watched in the Live section
//! (`live.rs`). A pick carries a number that grows at each click, so
//! picking the same window again after a new one opened still counts, and
//! a pick read again every second is applied once.
//!
//! The queue changes hands by renaming: Queenbee opens it without sharing
//! "delete", so the agent's rename fails during a write and succeeds only
//! between two writes, which never splits an event. Each line also carries
//! its time, and the agent drops events older than `STALE_MS`: a click is
//! never replayed long after it was made.
//!
//! The picture is the window's client area: its title bar and borders are
//! cut off, so they are never shown, and events, in picture pixels, can't
//! reach them either (the agent also drops any outside the client area):
//! nothing from Queenbee can move, close or minimize a window. It drops all
//! of them while the window is disabled (a dialog of it is open, which the
//! agent shows instead). Inside, Revolution's web view
//! (`Chrome_RenderWidgetHostHWND`) gets them, or in a native window (a file
//! dialog) the deepest control under the pointer. A minimized window has no
//! picture: the agent restores it without activating it, outside every
//! screen so it never covers Roblox, and minimizes it again at its old
//! place once Queenbee stops asking.
//!
//! Never sent: function keys (F1, F2, F3 are Revolution's global Start,
//! Pause and Stop keys) and Ctrl or Alt shortcuts, because the web view reads
//! those modifiers from the real keyboard (Queenbee types Ctrl+V's text
//! instead, see `app.rs`).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, INPUT, INPUT_MOUSE, IsWindowEnabled, MAPVK_VK_TO_VSC, MapVirtualKeyW,
    SendInput,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CWP_SKIPDISABLED, CWP_SKIPINVISIBLE, CWP_SKIPTRANSPARENT, ChildWindowFromPointEx,
    EnumChildWindows, EnumWindows, GCL_STYLE, GWL_EXSTYLE, GetClassLongPtrW, GetClassNameW,
    GetClientRect, GetForegroundWindow, GetSystemMetrics, GetWindowLongW, GetWindowPlacement,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HWND_BOTTOM, HWND_NOTOPMOST,
    HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible, PW_RENDERFULLCONTENT, PostMessageW,
    SM_CXDOUBLECLK, SM_CYDOUBLECLK, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_RESTORE,
    SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SetForegroundWindow, SetWindowPos, ShowWindowAsync, WINDOWPLACEMENT, WM_CHAR, WM_KEYDOWN,
    WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDBLCLK, WM_MBUTTONDOWN,
    WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};
use windows::core::BOOL;

use crate::{jobs, live, revolution, shared};

/// Events older than this, in milliseconds, are dropped by the agent.
const STALE_MS: u64 = 2000;
/// How often the agent takes the queue while the view is wanted.
const POLL: Duration = Duration::from_millis(10);
// Time between two pictures: `IDLE_GAP` (about 11 a second) while nothing
// is done on the view, `BUSY_GAP` for `BUSY_FOR` after an event, so what a
// click or a hover changes reaches Queenbee within a few frames.
const IDLE_GAP: Duration = Duration::from_millis(90);
const BUSY_GAP: Duration = Duration::from_millis(25);
const BUSY_FOR: Duration = Duration::from_secs(1);
/// How often the agent lists Revolution's windows again while the view is
/// wanted, to show a new one (AI Studio, a dialog) soon after it opens.
const SCAN: Duration = Duration::from_millis(250);
/// Windows narrower or lower than this, in pixels, are never listed:
/// helper windows and tooltips, not something to look at.
const MIN_SIDE: i32 = 40;
/// Window titles are cut to this many characters in Queenbee's tabs.
const TITLE_LIMIT: usize = 40;
/// A queue bigger than this is not being read (old agent): Queenbee deletes
/// it instead of letting it grow.
const QUEUE_LIMIT: u64 = 64 * 1024;
/// Window class of the web view inside Revolution's windows, which gets the
/// mouse and keyboard messages.
const WEB_VIEW: &str = "Chrome_RenderWidgetHostHWND";
/// How the title of Revolution's main window starts.
const MAIN_TITLE: &str = "Revolution Macro";
/// The only keys the agent presses (virtual key codes): Backspace, Tab,
/// Enter, Escape, Page Up, Page Down, End, Home, the arrows, Insert, Delete.
/// Never a function key: F1 to F3 start, pause and stop the macro.
const KEYS: [u16; 14] = [
    0x08, 0x09, 0x0D, 0x1B, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2D, 0x2E,
];
/// `WM_MOUSELEAVE`: the pointer left the window (hover effects end).
const WM_MOUSELEAVE: u32 = 0x02A3;

/// wanted_path returns the bee's `macro-wanted` file, rewritten by Queenbee.
fn wanted_path(user: &str) -> PathBuf {
    shared::bee_dir(user).join("macro-wanted")
}

/// frame_path returns the bee's `macro.bin`, the latest picture of the
/// Revolution window shown, written by its agent.
pub fn frame_path(user: &str) -> PathBuf {
    shared::bee_dir(user).join("macro.bin")
}

/// queue_path returns the bee's `macro-input.txt`, the events Queenbee sends.
fn queue_path(user: &str) -> PathBuf {
    shared::bee_dir(user).join("macro-input.txt")
}

/// list_path returns the bee's `macro-windows.txt`, Revolution's windows as
/// the agent last listed them.
fn list_path(user: &str) -> PathBuf {
    shared::bee_dir(user).join("macro-windows.txt")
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
    Move {
        x: i32,
        y: i32,
    },
    Down {
        button: Button,
        x: i32,
        y: i32,
    },
    Up {
        button: Button,
        x: i32,
        y: i32,
    },
    /// Wheel turned, in Windows units (120 a notch), up and right positive.
    Wheel {
        x: i32,
        y: i32,
        dx: i32,
        dy: i32,
    },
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

/// Pick is a window chosen in Queenbee's tabs, as written in `macro-wanted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pick {
    /// Grows at each click in the tabs: the agent applies a pick only when
    /// this number differs from the last one it applied, so the pick read
    /// again every second does not undo a window that opened since.
    pub seq: u64,
    pub window: isize, // `WindowEntry::id` of the window chosen
}

/// Reads the pick in a `macro-wanted` file's text, `<seq> <window>`, or
/// `None` for an empty or damaged text (nothing picked yet).
fn decode_pick(text: &str) -> Option<Pick> {
    let mut words = text.split_whitespace();
    Some(Pick {
        seq: words.next()?.parse().ok()?,
        window: words.next()?.parse().ok()?,
    })
}

/// WindowEntry is one of Revolution's windows, as listed in
/// `macro-windows.txt` for Queenbee's tabs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowEntry {
    /// The window's handle in the bee's session: only the agent uses it,
    /// Queenbee sends it back in a `Pick`.
    pub id: isize,
    pub title: String, // its title, one line, never empty
    pub shown: bool,   // its pictures are the ones in `macro.bin`
}

/// Writes `entries` as `macro-windows.txt` holds them, one line each:
/// `<id> <1 if shown, else 0> <title>`.
fn encode_list(entries: &[WindowEntry]) -> String {
    entries
        .iter()
        .map(|entry| format!("{} {} {}\n", entry.id, u8::from(entry.shown), entry.title))
        .collect()
}

/// Reads `encode_list`'s text back; damaged lines are left out.
fn decode_list(text: &str) -> Vec<WindowEntry> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.splitn(3, ' ');
            Some(WindowEntry {
                id: words.next()?.parse().ok()?,
                shown: words.next()? == "1",
                title: words.next()?.to_owned(),
            })
        })
        .collect()
}

/// clean_title turns a window's title into a tab label: one line, at most
/// `TITLE_LIMIT` characters, and "Window" when the window has no title.
fn clean_title(title: &str) -> String {
    let line: String = title
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let short: String = line.trim().chars().take(TITLE_LIMIT).collect();
    if short.is_empty() {
        "Window".to_owned()
    } else {
        short
    }
}

// ----- Queenbee side -----

/// request asks the bee's agent for pictures of its Revolution windows for
/// the next 3 seconds, as `live::request` does for its screen, and passes
/// the window picked in Queenbee's tabs, if any. The date is set by hand,
/// as `live::touch` explains. A failed write (no bee folder) is ignored: no
/// pictures arrive, and the section says so.
pub fn request(user: &str, pick: Option<Pick>) {
    let text = pick
        .map(|pick| format!("{} {}", pick.seq, pick.window))
        .unwrap_or_default();
    let write = || -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(wanted_path(user))?;
        file.write_all(text.as_bytes())?;
        file.set_modified(SystemTime::now())
    };
    let _ = write();
}

/// windows returns Revolution's windows as the bee's agent last listed
/// them, or `None` when the list can't be read (not written yet, or being
/// replaced): the caller keeps what it showed.
pub fn windows(user: &str) -> Option<Vec<WindowEntry>> {
    std::fs::read_to_string(list_path(user))
        .ok()
        .map(|text| decode_list(&text))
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
    !find_windows().is_empty()
}

/// bring_to_front puts Revolution's window in front in this session, so the
/// Start key the agent presses next reaches it: Revolution misses the key
/// when another window took the focus after it loaded. It returns whether a
/// window of Revolution is in front at the end, after waiting a moment for
/// it; without any window it returns `false` at once.
///
/// Windows lets a program change the front window only if it made the last
/// input, so an empty mouse move (it moves nothing) is sent first. The view
/// itself never does any of this (see the top of this file): the agent calls
/// it only while the macro stands idle, when nobody plays in the session.
pub fn bring_to_front() -> bool {
    let (own, _) = jobs::family_here(revolution::EXE_NAME, &HIDDEN_HELPERS, &BROWSERS);
    let is_own = |window: HWND| {
        let mut pid = 0;
        // SAFETY: plain call with a valid out-pointer; a null window gives 0.
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        own.contains(&pid)
    };
    // SAFETY: plain call.
    let in_front = || is_own(unsafe { GetForegroundWindow() });
    if in_front() {
        return true;
    }
    let Some((window, _)) = find_windows().into_iter().find(|(w, _)| is_own(*w)) else {
        return false;
    };
    let nothing = INPUT {
        r#type: INPUT_MOUSE,
        ..Default::default()
    };
    // SAFETY: plain calls on a window handle and a valid INPUT structure.
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_RESTORE);
        }
        SendInput(&[nothing], size_of::<INPUT>() as i32);
        let _ = SetForegroundWindow(window);
    }
    wait_until(in_front);
    in_front()
}

/// click_start clicks the Start button in Revolution's main window, with
/// the messages the view uses for your own clicks, and reports whether there
/// was a window to click. It needs neither the focus nor the keyboard:
/// when a program with more rights than the agent is in front (an antivirus,
/// an admin prompt), Windows drops the keys `hotkey.rs` sends without saying
/// so and refuses to bring Revolution back in front, but Revolution still
/// gets these messages.
///
/// The button has a fixed place, so nothing tells it was really there: the
/// agent checks Revolution's log. While the macro runs the button is
/// disabled, and a click does nothing.
pub fn click_start() -> bool {
    // Positions in real pixels, as for the view; only for this call.
    // SAFETY: plain call for this thread only.
    let before =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    // By title: AI Studio and the dialogs are Revolution's too.
    let clicked = find_windows()
        .into_iter()
        .find(|(_, title)| title.starts_with(MAIN_TITLE))
        .is_some_and(|(window, _)| click_start_in(window));
    // SAFETY: as above, with the context the thread had.
    unsafe { SetThreadDpiAwarenessContext(before) };
    clicked
}

/// click_start_in is `click_start` in `window`, once positions are in real
/// pixels. A minimized window can't be clicked: `bring_to_front`, called
/// before, restores it.
///
/// A window covered by others loses its web view until it shows again, so
/// this one goes above them for the click, still without the focus.
fn click_start_in(window: HWND) -> bool {
    // SAFETY: plain calls on a window handle; failures change nothing.
    let (minimized, on_top) = unsafe {
        let style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
        (
            IsIconic(window).as_bool(),
            style & WS_EX_TOPMOST.0 != 0, // Revolution's own "on top" setting
        )
    };
    if minimized {
        return false;
    }
    let place = |after: HWND| {
        let quiet = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        // SAFETY: plain call on a window handle; a refusal changes nothing.
        let _ = unsafe { SetWindowPos(window, Some(after), 0, 0, 0, 0, quiet) };
    };
    place(HWND_TOPMOST);
    wait_until(|| find_child(window, WEB_VIEW).is_some());
    let target = Target::of(window).filter(|target| target.web_view.is_some());
    if let Some(target) = &target {
        // SAFETY: plain call on a window handle; 0 for a window just closed.
        let dpi = unsafe { GetDpiForWindow(window) };
        let (x, y) = start_button(target.client.3 - target.client.1, dpi);
        let button = Button::Left;
        let mut view = View::default();
        for input in [
            Input::Move { x, y },
            Input::Down { button, x, y },
            Input::Up { button, x, y },
            Input::Leave,
        ] {
            view.apply(target, now_ms(), input);
            // Long enough for the page to see the pointer, then the press.
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    if !on_top {
        place(HWND_NOTOPMOST);
    }
    target.is_some()
}

/// start_button returns the middle of Revolution's Start button in picture
/// pixels, for a client area `height` pixels high on a screen of `dpi`. The
/// button is at the bottom left: 6 to 111 pixels from the left and 6 to 32
/// from the bottom at 96 dpi (seen in 0.9d).
fn start_button(height: i32, dpi: u32) -> (i32, i32) {
    let scale = |pixels: i32| pixels * dpi.max(96) as i32 / 96;
    (scale(58), height - scale(19))
}

/// serve is the agent's view thread: it never returns. While Queenbee
/// wants the view it applies the queued events and sends pictures of the
/// Revolution window shown; otherwise it sleeps, after giving back the
/// windows it restored.
pub fn serve(user: &str) {
    // Window positions and pictures in real pixels, whatever the scale of
    // the session's screen.
    // SAFETY: plain call for this thread only.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let mut view = View::default();
    loop {
        // Wanted for 3 seconds after each request, as the Live tab.
        if live::touched_lately(&wanted_path(user)) {
            view.step(user);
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
    /// Revolution's windows with their titles, in the order they were
    /// found (a new one last, so Queenbee's tabs never swap places), as of
    /// the last scan, and when that was.
    windows: Vec<(HWND, String)>,
    scanned_at: Option<Instant>,
    /// The window whose pictures are sent and which gets the events.
    shown: Option<HWND>,
    /// `Pick::seq` of the last pick applied (0 before the first).
    pick_seq: u64,
    /// The text last written to `macro-windows.txt`, to write it only when
    /// it changes ("" also after `give_back`, so it is written again).
    listed: String,
    /// Windows the agent restored, with where each was before.
    restored: Vec<(HWND, WINDOWPLACEMENT)>,
    /// Mouse buttons held, as `MK_*` flags.
    buttons: usize,
    /// The last press (button, time, position), to make double clicks.
    last_down: Option<(Button, u64, i32, i32)>,
    // Windows inside the one shown that got the press being held (it gets
    // the moves and the release, as a captured mouse would), the last press
    // (it gets the keys, as the focus would), and the last move (it gets
    // `WM_MOUSELEAVE` when the pointer goes elsewhere).
    pressed: Option<HWND>,
    focus: Option<HWND>,
    hovered: Option<HWND>,
    /// The last picture written (width, height, pixels), and when.
    last_picture: (u32, u32, Vec<u8>),
    written_at: Option<Instant>,
    /// When the window was last copied, written or not.
    captured_at: Option<Instant>,
    /// Pictures follow each other `BUSY_GAP` apart until then.
    busy_until: Option<Instant>,
}

/// Where the events go: the window shown, and where it is on screen.
struct Target {
    window: HWND,
    origin: (i32, i32), // the client area's top-left corner on screen: the picture's (0, 0)
    /// The window's client area on screen: left, top, right, bottom.
    client: (i32, i32, i32, i32),
    web_view: Option<HWND>, // Revolution's web view, when the window has one
}

impl Target {
    /// Returns where `window` is, or `None` while it can't take events:
    /// gone, or disabled because a dialog of it is open.
    fn of(window: HWND) -> Option<Self> {
        let (mut inner, mut origin) = (RECT::default(), POINT::default());
        // SAFETY: plain calls with valid out-pointers.
        unsafe {
            if !IsWindowEnabled(window).as_bool() {
                return None;
            }
            GetClientRect(window, &mut inner).ok()?;
            ClientToScreen(window, &mut origin)
                .as_bool()
                .then_some(())?;
        }
        Some(Self {
            window,
            origin: (origin.x, origin.y),
            client: (
                origin.x,
                origin.y,
                origin.x + inner.right,
                origin.y + inner.bottom,
            ),
            web_view: find_child(window, WEB_VIEW),
        })
    }

    /// Picture pixel (x, y) on screen, inside the window or not.
    fn screen(&self, x: i32, y: i32) -> (i32, i32) {
        (self.origin.0 + x, self.origin.1 + y)
    }

    /// Returns the window that gets a press at picture pixel (x, y): the
    /// web view under it, otherwise the deepest enabled control under it,
    /// or the window itself. Outside the client area (title bar, borders)
    /// it gives `None`, so nothing moves, closes or minimizes the window.
    fn receiver(&self, x: i32, y: i32) -> Option<HWND> {
        let point = client_point(x, y, self.origin, self.client)?;
        if let Some(view) = self.web_view {
            let mut rect = RECT::default();
            // SAFETY: plain call with a valid out-pointer.
            if unsafe { GetWindowRect(view, &mut rect) }.is_ok()
                && client_point(
                    point.0,
                    point.1,
                    (0, 0),
                    (rect.left, rect.top, rect.right, rect.bottom),
                )
                .is_some()
            {
                return Some(view);
            }
        }
        Some(deepest_child(self.window, point))
    }

    /// Picture pixel (x, y) in `receiver`'s own coordinates, inside or not.
    fn local(&self, receiver: HWND, x: i32, y: i32) -> (i32, i32) {
        let (sx, sy) = self.screen(x, y);
        let mut point = POINT { x: sx, y: sy };
        // SAFETY: plain call with a valid out-pointer; on failure the point
        // stays on screen, which only misplaces a message.
        let _ = unsafe { ScreenToClient(receiver, &mut point) };
        (point.x, point.y)
    }

    /// The window that gets the keys: the last one pressed, else the web
    /// view, else the window shown.
    fn keys(&self, focus: Option<HWND>) -> HWND {
        focus.or(self.web_view).unwrap_or(self.window)
    }

    /// Posts one message to `receiver`; a refused one is dropped.
    fn post(&self, receiver: HWND, message: u32, wparam: usize, lparam: isize) {
        // SAFETY: posting copies the values; nothing is borrowed.
        let _ = unsafe { PostMessageW(Some(receiver), message, WPARAM(wparam), LPARAM(lparam)) };
    }
}

/// client_point returns picture pixel (x, y) on screen when it falls inside
/// `client` (left, top, right, bottom, on screen), the picture's (0, 0)
/// being `origin` on screen; points outside (title bar, borders) give
/// `None`.
fn client_point(
    x: i32,
    y: i32,
    origin: (i32, i32),
    client: (i32, i32, i32, i32),
) -> Option<(i32, i32)> {
    let (sx, sy) = (origin.0 + x, origin.1 + y);
    ((client.0..client.2).contains(&sx) && (client.1..client.3).contains(&sy)).then_some((sx, sy))
}

/// deepest_child returns the innermost visible, enabled window of `window`
/// under the screen point (x, y), or `window` itself when no child is
/// there. Controls can sit inside panels, so it goes down level by level,
/// at most 16, which no dialog reaches.
fn deepest_child(window: HWND, (x, y): (i32, i32)) -> HWND {
    let mut current = window;
    for _ in 0..16 {
        let mut point = POINT { x, y };
        // SAFETY: plain calls; any handle value is accepted.
        let child = unsafe {
            if !ScreenToClient(current, &mut point).as_bool() {
                break;
            }
            ChildWindowFromPointEx(
                current,
                point,
                CWP_SKIPINVISIBLE | CWP_SKIPDISABLED | CWP_SKIPTRANSPARENT,
            )
        };
        if child.is_invalid() || child == current {
            break;
        }
        current = child;
    }
    current
}

/// takes_double_clicks reports whether `window`'s class asks for
/// double-click messages (`CS_DBLCLKS`); other windows get a second press
/// instead, as Windows itself would send them.
fn takes_double_clicks(window: HWND) -> bool {
    // SAFETY: plain call; an invalid handle gives 0.
    let style = unsafe { GetClassLongPtrW(window, GCL_STYLE) };
    style & CS_DBLCLKS.0 as usize != 0
}

/// Packs a position in the `lParam` of a mouse message (two 16-bit values).
fn pack((x, y): (i32, i32)) -> isize {
    ((y as u16 as u32) << 16 | x as u16 as u32) as i32 as isize
}

impl View {
    /// One poll while the view is wanted: lists the windows again when it is
    /// time, applies the fresh events to the window shown, and writes a
    /// picture of it when the gap since the last one is over. Without a
    /// window, the events are dropped.
    fn step(&mut self, user: &str) {
        let events = take_from(&queue_path(user));
        // A closed window is replaced at once; without any window, the list
        // waits for its usual time, so a closed Revolution costs little.
        // SAFETY: plain call; any handle value is accepted.
        let gone = self
            .shown
            .is_some_and(|w| !unsafe { IsWindow(Some(w)) }.as_bool());
        if gone || self.scanned_at.is_none_or(|at| at.elapsed() >= SCAN) {
            self.scan(user);
        }
        let Some(window) = self.shown else {
            return;
        };
        self.unminimize(window);
        let now = now_ms();
        let fresh: Vec<(u64, Input)> = events
            .into_iter()
            .filter(|(at, _)| now.saturating_sub(*at) <= STALE_MS)
            .collect();
        if !fresh.is_empty()
            && let Some(target) = Target::of(window)
        {
            for (at, input) in fresh {
                self.apply(&target, at, input);
            }
            self.busy_until = Some(Instant::now() + BUSY_FOR);
        }
        let busy = self.busy_until.is_some_and(|until| Instant::now() < until);
        let gap = if busy { BUSY_GAP } else { IDLE_GAP };
        if self.captured_at.is_none_or(|at| at.elapsed() >= gap) {
            self.captured_at = Some(Instant::now());
            // A missed picture is retried at the next one.
            let _ = self.write_picture(user, window);
        }
    }

    /// Lists Revolution's windows again and decides which one is shown: a
    /// new pick from Queenbee first, else a window that just opened, else
    /// the one shown if it is still there, else the first one found (the
    /// topmost). Then writes the list for Queenbee when it changed.
    fn scan(&mut self, user: &str) {
        self.scanned_at = Some(Instant::now());
        let found = find_windows();
        let known = |list: &[(HWND, String)], window: HWND| list.iter().any(|(w, _)| *w == window);
        // Topmost first, as EnumWindows gives them: of several new windows,
        // the one in front.
        let opened = found
            .iter()
            .find(|(w, _)| !known(&self.windows, *w))
            .map(|(w, _)| *w);
        let mut windows: Vec<(HWND, String)> = self
            .windows
            .iter()
            .filter_map(|(w, _)| found.iter().find(|(f, _)| f == w).cloned())
            .collect();
        windows.extend(
            found
                .iter()
                .filter(|(w, _)| !known(&self.windows, *w))
                .cloned(),
        );
        self.windows = windows;

        let mut shown = self.shown.filter(|w| known(&self.windows, *w));
        if opened.is_some() {
            shown = opened;
        }
        if let Some(pick) = std::fs::read_to_string(wanted_path(user))
            .ok()
            .and_then(|text| decode_pick(&text))
            && pick.seq != self.pick_seq
        {
            self.pick_seq = pick.seq;
            if let Some((w, _)) = self
                .windows
                .iter()
                .find(|(w, _)| w.0 as isize == pick.window)
            {
                shown = Some(*w);
            }
        }
        let shown = shown.or_else(|| found.first().map(|(w, _)| *w));
        if shown != self.shown {
            self.show(shown);
        }

        let entries: Vec<WindowEntry> = self
            .windows
            .iter()
            .map(|(w, title)| WindowEntry {
                id: w.0 as isize,
                title: title.clone(),
                shown: Some(*w) == self.shown,
            })
            .collect();
        let text = encode_list(&entries);
        if text != self.listed {
            // Written aside then renamed, so Queenbee never reads half a
            // list; a failed write is tried again at the next scan.
            let (path, temporary) = (list_path(user), list_path(user).with_extension("tmp"));
            if std::fs::write(&temporary, &text).is_ok()
                && std::fs::rename(&temporary, &path).is_ok()
            {
                self.listed = text;
            }
        }
    }

    /// Shows `window` from now on: forgets the buttons, presses and focus
    /// of the one before (they belong to its controls), and takes its
    /// picture at the next poll.
    fn show(&mut self, window: Option<HWND>) {
        self.shown = window;
        self.buttons = 0;
        self.last_down = None;
        self.pressed = None;
        self.focus = None;
        self.hovered = None;
        self.captured_at = None;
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
            let (left, top) = (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
            );
            let _ = SetWindowPos(
                window,
                Some(HWND_BOTTOM),
                left - width - 100,
                top,
                0,
                0,
                quiet,
            );
            // If Revolution minimizes it again, the first place is kept.
            if !self.restored.iter().any(|(known, _)| *known == window) {
                self.restored.push((window, placement));
            }
        }
    }

    /// Puts each window `unminimize` restored back at its old place, behind
    /// every window, and minimizes it without activating it; then forgets
    /// the view's state.
    fn give_back(&mut self) {
        for (window, placement) in self.restored.drain(..) {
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
        self.show(None);
        self.windows.clear();
        self.scanned_at = None;
        self.listed.clear();
        self.last_picture = (0, 0, Vec::new());
        self.written_at = None;
        self.busy_until = None;
    }

    /// Posts one event to the window shown. Presses outside its client area
    /// are dropped; the release and the moves of a drag go to the window
    /// pressed, wherever the pointer is; a second press of the same button
    /// close in time and place becomes a double click; keys go to the window
    /// pressed last.
    fn apply(&mut self, target: &Target, at: u64, input: Input) {
        match input {
            Input::Move { x, y } => {
                let receiver = if self.buttons != 0 {
                    self.pressed
                } else {
                    target.receiver(x, y)
                };
                // Moving onto another control ends the hover of the one before.
                if self.hovered != receiver {
                    if let Some(old) = self.hovered {
                        target.post(old, WM_MOUSELEAVE, 0, 0);
                    }
                    self.hovered = receiver;
                }
                if let Some(receiver) = receiver {
                    target.post(
                        receiver,
                        WM_MOUSEMOVE,
                        self.buttons,
                        pack(target.local(receiver, x, y)),
                    );
                }
            }
            Input::Down { button, x, y } => {
                let Some(receiver) = target.receiver(x, y) else {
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
                self.pressed = Some(receiver);
                self.focus = Some(receiver);
                let (down, double_click, _) = button.messages();
                let message = if double && takes_double_clicks(receiver) {
                    double_click
                } else {
                    down
                };
                target.post(
                    receiver,
                    message,
                    self.buttons,
                    pack(target.local(receiver, x, y)),
                );
            }
            Input::Up { button, x, y } => {
                // Its press was dropped (outside the client area): nothing to end.
                if self.buttons & button.flag() == 0 {
                    return;
                }
                self.buttons &= !button.flag();
                let Some(receiver) = self.pressed else {
                    return;
                };
                if self.buttons == 0 {
                    self.pressed = None;
                }
                target.post(
                    receiver,
                    button.messages().2,
                    self.buttons,
                    pack(target.local(receiver, x, y)),
                );
            }
            Input::Wheel { x, y, dx, dy } => {
                let Some(receiver) = target.receiver(x, y) else {
                    return;
                };
                // Wheel messages take screen coordinates.
                let screen = pack(target.screen(x, y));
                let wheel = |delta: i32| (delta.clamp(-32768, 32767) as i16 as u16 as usize) << 16;
                if dy != 0 {
                    target.post(receiver, WM_MOUSEWHEEL, wheel(dy) | self.buttons, screen);
                }
                if dx != 0 {
                    target.post(receiver, WM_MOUSEHWHEEL, wheel(dx) | self.buttons, screen);
                }
            }
            Input::Leave => {
                if let Some(old) = self.hovered.take() {
                    target.post(old, WM_MOUSELEAVE, 0, 0);
                }
            }
            Input::Key(key) if KEYS.contains(&key) => {
                let receiver = target.keys(self.focus);
                // SAFETY: plain call.
                let scan = unsafe { MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC) };
                let extended = matches!(key, 0x21..=0x28 | 0x2D | 0x2E);
                let lparam = 1 | (scan << 16) | (u32::from(extended) << 24);
                target.post(receiver, WM_KEYDOWN, usize::from(key), lparam as isize);
                // Bits 30 and 31: the key was down and is being released.
                target.post(
                    receiver,
                    WM_KEYUP,
                    usize::from(key),
                    (lparam | 0xC000_0000) as i32 as isize,
                );
            }
            Input::Key(_) => {}
            Input::Char(c) if !c.is_control() => {
                let receiver = target.keys(self.focus);
                for unit in c.encode_utf16(&mut [0; 2]) {
                    target.post(receiver, WM_CHAR, usize::from(*unit), 1);
                }
            }
            Input::Char(_) => {}
        }
    }

    /// Copies `window` and writes the picture for Queenbee, when it changed
    /// or the last one is a second old (so Queenbee sees the view is live).
    fn write_picture(&mut self, user: &str, window: HWND) -> anyhow::Result<()> {
        let picture = capture_window(window)?;
        let recent = self
            .written_at
            .is_some_and(|at| at.elapsed() < Duration::from_secs(1));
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

/// capture_window copies `window`'s client area, without its title bar and
/// borders, with PrintWindow, which asks the window to draw itself: it works
/// without the focus and while other windows cover it or it is off-screen.
/// The whole window is drawn, then cut down to its client area.
fn capture_window(window: HWND) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    let (mut rect, mut inner, mut origin) = (RECT::default(), RECT::default(), POINT::default());
    // SAFETY: plain calls with valid out-pointers.
    unsafe {
        GetWindowRect(window, &mut rect)?;
        GetClientRect(window, &mut inner)?;
        if !ClientToScreen(window, &mut origin).as_bool() {
            anyhow::bail!("the window has no client area");
        }
    }
    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
    // shortcut: a maximized window is sent at full size (8 MB a picture at
    // 1920 x 1080); scale it down if that ever matters.
    if width > 4096 || height > 4096 {
        anyhow::bail!("the window is too big: {width} x {height}");
    }
    let (_, _, pixels) = live::capture(width, height, |memory, _| {
        // SAFETY: `memory` is a valid device context during the call.
        unsafe { PrintWindow(window, memory, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)) }.as_bool()
    })?;
    let area = (
        origin.x - rect.left,
        origin.y - rect.top,
        inner.right,
        inner.bottom,
    );
    crop(&pixels, width, height, area).context("the window has no client area")
}

/// crop cuts the part (left, top, width, height) out of a `width` x
/// `height` picture (4 bytes a pixel, top line first), clipped to the
/// picture. Returns its width, height and pixels, or `None` when nothing of
/// it is inside.
fn crop(
    pixels: &[u8],
    width: i32,
    height: i32,
    (left, top, w, h): (i32, i32, i32, i32),
) -> Option<(u32, u32, Vec<u8>)> {
    let (x0, y0) = (left.clamp(0, width), top.clamp(0, height));
    let (x1, y1) = ((left + w).clamp(0, width), (top + h).clamp(0, height));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut out = Vec::with_capacity(((x1 - x0) * (y1 - y0) * 4) as usize);
    for y in y0..y1 {
        let start = ((y * width + x0) * 4) as usize;
        out.extend_from_slice(&pixels[start..start + ((x1 - x0) * 4) as usize]);
    }
    Some(((x1 - x0) as u32, (y1 - y0) as u32, out))
}

/// Programs Revolution starts whose windows are never shown: WebView2, which
/// draws inside Revolution's own windows, and whose other windows are menus
/// and tooltips, and Roblox, which Revolution launches: the game and the
/// overlay drawn over it are watched in the Live section, not used here.
const HIDDEN_HELPERS: [&str; 2] = ["msedgewebview2.exe", jobs::ROBLOX_PLAYER];
/// Browsers, whose windows are shown even when Revolution did not start them
/// itself: links and the Revolution account's sign-in open in the default
/// browser, which may already run. A bee session runs nothing else that
/// opens a browser.
const BROWSERS: [&str; 5] = [
    "msedge.exe",
    "chrome.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
];

/// find_windows returns the windows to show in this session while
/// Revolution runs, with their tab labels: the visible top-level windows of
/// RevolutionMacro.exe (its main window, its dialogs, such as the file
/// picker of AI Studio's Import) first, topmost first, then those of the
/// programs it started, of a browser (a sign-in page, a link) and the
/// Explorer folder windows (AI Studio's Folder), topmost first. `listable`
/// leaves out the ones not worth showing.
fn find_windows() -> Vec<(HWND, String)> {
    struct Search {
        own: Vec<u32>,
        others: Vec<u32>,
        found: Vec<(HWND, String, bool)>,
    }
    unsafe extern "system" fn each(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` points to the Search below, alive during EnumWindows.
        unsafe {
            let search = &mut *(search.0 as *mut Search);
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            let own = search.own.contains(&pid);
            if (own || search.others.contains(&pid) || is_folder_window(window))
                && IsWindowVisible(window).as_bool()
                && listable(window, own)
            {
                // Another process's title is read without sending it a
                // message, so a hung program can't block this.
                let mut title = [0u16; 256];
                let len = GetWindowTextW(window, &mut title).max(0) as usize;
                let title = clean_title(&String::from_utf16_lossy(&title[..len]));
                search.found.push((window, title, own));
            }
        }
        BOOL(1)
    }
    let (own, others) = jobs::family_here(revolution::EXE_NAME, &HIDDEN_HELPERS, &BROWSERS);
    if own.is_empty() && others.is_empty() {
        return Vec::new();
    }
    let mut search = Search {
        own,
        others,
        found: Vec::new(),
    };
    // SAFETY: the callback only uses `search` during the call.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut search as *mut Search as isize));
    }
    // Revolution's own windows first: the one shown when the one before
    // closes is then Revolution's, not a browser. The sort keeps the order
    // of each group.
    search.found.sort_by_key(|(_, _, own)| !own);
    search
        .found
        .into_iter()
        .map(|(window, title, _)| (window, title))
        .collect()
}

/// is_folder_window reports whether `window` is an Explorer folder window
/// (class `CabinetWClass`). Explorer runs the desktop and the taskbar too, so
/// its windows are taken by class, not by program; in a bee session, a folder
/// window is one Revolution opened.
fn is_folder_window(window: HWND) -> bool {
    let mut class = [0u16; 64];
    // SAFETY: plain call with a valid buffer.
    let len = unsafe { GetClassNameW(window, &mut class) }.max(0) as usize;
    String::from_utf16_lossy(&class[..len]) == "CabinetWClass"
}

/// listable reports whether a visible window is worth showing: not cloaked
/// (hidden by Windows while it reports itself visible), not a tooltip, and
/// at least `MIN_SIDE` pixels each way, unless it is minimized (then its
/// size is the minimized one, and `unminimize` brings the real one back).
/// Windows of other programs than Revolution (`own` false) must also not be
/// tool windows, which browsers use for their popups and menus.
///
/// Overlays are never listed either: the windows Revolution draws over
/// Roblox (tokens, stats…) let the clicks through (`WS_EX_TRANSPARENT`) or
/// never take the focus (`WS_EX_NOACTIVATE`), which a window meant to be
/// used never does. They are part of the game's picture, in the Live
/// section.
fn listable(window: HWND, own: bool) -> bool {
    // SAFETY: plain calls with valid out-pointers; failures count as "no".
    unsafe {
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4).is_ok()
            && cloaked != 0
        {
            return false;
        }
        let style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
        if style & (WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0) != 0 {
            return false;
        }
        if !own && style & WS_EX_TOOLWINDOW.0 != 0 {
            return false;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(window, &mut class).max(0) as usize;
        if String::from_utf16_lossy(&class[..len]) == "tooltips_class32" {
            return false;
        }
        if IsIconic(window).as_bool() {
            return true;
        }
        let mut rect = RECT::default();
        GetWindowRect(window, &mut rect).is_ok()
            && rect.right - rect.left >= MIN_SIDE
            && rect.bottom - rect.top >= MIN_SIDE
    }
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
    // SAFETY: the callback only uses `search` during the call. EnumChildWindows
    // reports an error when the callback stops it early: that is a find.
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
            Input::Down {
                button: Button::Left,
                x: 430,
                y: 61,
            },
            Input::Up {
                button: Button::Right,
                x: 1,
                y: 2,
            },
            Input::Down {
                button: Button::Middle,
                x: 0,
                y: 0,
            },
            Input::Wheel {
                x: 5,
                y: 6,
                dx: 0,
                dy: -240,
            },
            Input::Leave,
            Input::Key(0x0D),
            Input::Char('é'),
            Input::Char('😀'),
        ];
        for event in events {
            let line = format!("1234 {}", event.encode());
            assert_eq!(decode(&line), Some((1234, event)), "{line}");
        }
        for bad in [
            "",
            "12",
            "12 jump 1 2",
            "x move 1 2",
            "12 down q 1 2",
            "12 move 1",
            "12 char 55296",
        ] {
            assert_eq!(decode(bad), None, "{bad}");
        }
    }

    /// The window list and the pick survive their files' text: titles keep
    /// their spaces, damaged lines are left out, and an empty pick file
    /// means nothing was picked. A title with a line break or no text at
    /// all still gives a one-line label.
    #[test]
    fn window_list_and_pick_round_trip() {
        let entries = vec![
            WindowEntry {
                id: 1_312_024,
                title: "Revolution Macro".into(),
                shown: false,
            },
            WindowEntry {
                id: -5,
                title: "AI Studio".into(),
                shown: true,
            },
        ];
        assert_eq!(decode_list(&encode_list(&entries)), entries);
        assert_eq!(decode_list("12 1\nx 0 Title\n7 0 Ok\n").len(), 1);
        assert_eq!(decode_pick("3 -5"), Some(Pick { seq: 3, window: -5 }));
        assert_eq!(decode_pick(""), None);
        assert_eq!(decode_pick("3"), None);
        assert_eq!(clean_title(" AI\r\nStudio "), "AI  Studio");
        assert_eq!(clean_title(""), "Window");
        assert_eq!(clean_title(&"x".repeat(100)).len(), TITLE_LIMIT);
    }

    /// crop keeps the client area of a 4 x 3 picture whose pixels are
    /// numbered: the window's 1-pixel frame is cut away, and a part reaching
    /// past the picture is clipped instead of read out of bounds.
    #[test]
    fn crop_keeps_the_client_area() {
        let pixels: Vec<u8> = (0..12u8).flat_map(|i| [i, 0, 0, 255]).collect();
        let (w, h, out) = crop(&pixels, 4, 3, (1, 1, 2, 1)).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(out, [5, 0, 0, 255, 6, 0, 0, 255]);
        assert_eq!(crop(&pixels, 4, 3, (3, 2, 5, 5)).unwrap().0, 1);
        assert_eq!(crop(&pixels, 4, 3, (9, 0, 2, 2)), None);
    }

    /// The title bar and borders map to nothing; the client area's corners
    /// map to their place on screen. The window is at (100, 50) on screen,
    /// its client area 9 pixels right and 38 down, 747 x 491 pixels.
    #[test]
    fn picture_points_outside_the_client_area_are_dropped() {
        let map = |x, y| client_point(x, y, (100, 50), (109, 88, 109 + 747, 88 + 491));
        assert_eq!(map(430, 61), Some((530, 111)));
        assert_eq!(map(9, 38), Some((109, 88)));
        assert_eq!(map(755, 528), Some((855, 578)));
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
            assert!(
                key_input(&f.to_string(), false, false).is_empty(),
                "F key {f:?}"
            );
        }
        assert!(key_input("\u{10}", false, false).is_empty()); // Shift
        assert_eq!(
            typed("a\r\nb\tc"),
            vec![Input::Char('a'), Input::Char('b'), Input::Char('c')]
        );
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
        let first = [
            Input::Down {
                button: Button::Left,
                x: 1,
                y: 2,
            },
            Input::Up {
                button: Button::Left,
                x: 1,
                y: 2,
            },
        ];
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

    /// The Start button of a 596 x 392 window is where it was seen at 100 %,
    /// and follows the bottom of the window and the screen's scale.
    #[test]
    fn start_button_follows_the_window() {
        assert_eq!(start_button(392, 96), (58, 373));
        assert_eq!(start_button(500, 96), (58, 481));
        assert_eq!(start_button(588, 144), (87, 560));
    }

    /// Clicks the Start button of a page laid out as Revolution's, shown by
    /// Edge (the engine of Revolution's window) outside the screen: the page
    /// must get the click although its window never has the focus. Opens an
    /// Edge window for a few seconds.
    /// `cargo test clicks_start_without -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn clicks_start_without_the_focus() {
        use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
        use windows::core::{HSTRING, PCWSTR};
        // SAFETY: plain call for this thread only.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let dir = std::env::temp_dir().join("queenbee-test-click");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let page = dir.join("page.html");
        std::fs::write(
            &page,
            "<title>queenbee-test-idle</title><button style='position:fixed;left:6px;bottom:6px;\
             width:105px;height:26px' onclick=\"document.title='queenbee-test-started'\">Start</button>",
        )
        .unwrap();
        let mut edge = std::process::Command::new(
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        )
        .arg(format!("--user-data-dir={}", dir.join("profile").display()))
        .args([
            "--no-first-run",
            "--window-position=-3000,0",
            "--window-size=620,440",
            // Outside the screen, the page would count as covered.
            "--disable-features=CalculateNativeWinOcclusion",
        ])
        .arg(format!("--app={}", page.display()))
        .spawn()
        .unwrap();
        let find = |title: &str| {
            let end = Instant::now() + Duration::from_secs(15);
            loop {
                // SAFETY: plain call with a valid string.
                let found = unsafe { FindWindowW(PCWSTR::null(), &HSTRING::from(title)) };
                match found {
                    Ok(window) => return Some(window),
                    Err(_) if Instant::now() > end => return None,
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        };
        let window = find("queenbee-test-idle");
        // Edge keeps its window disabled while it starts, and the page comes
        // last: as the agent does, click again until it started.
        let end = Instant::now() + Duration::from_secs(20);
        let is_started = || {
            let title = HSTRING::from("queenbee-test-started");
            // SAFETY: plain call with a valid string.
            unsafe { FindWindowW(PCWSTR::null(), &title) }.is_ok()
        };
        let mut clicks = 0;
        while !is_started() && Instant::now() < end {
            // Looked for again each time, as `click_start` does.
            // SAFETY: plain call with a valid string.
            let now =
                unsafe { FindWindowW(PCWSTR::null(), &HSTRING::from("queenbee-test-idle")) }.ok();
            clicks += u32::from(now.is_some_and(click_start_in));
            std::thread::sleep(Duration::from_millis(500));
        }
        let started = is_started();
        // SAFETY: plain call.
        let front = unsafe { GetForegroundWindow() };
        let _ = edge.kill();
        let _ = edge.wait();
        println!("window {window:?}, in front {front:?}, clicks {clicks}, started {started}");
        assert!(started);
        // Edge sometimes takes the focus as it opens: run it again then.
        assert_ne!(Some(front), window, "it had the focus: proves nothing");
        std::thread::sleep(Duration::from_millis(500));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Debug harness against a real Revolution Macro of this session (yours,
    /// not a bee's): lists its windows, shows the topmost one, applies the
    /// events of `QB_EVENTS` (queue lines without time, separated by `;`)
    /// through a queue file, waits, writes the window's picture to
    /// `%TEMP%\qbmv\frame.bin` (`live.rs`'s format) and prints how long a
    /// picture takes. Never moves the real mouse. `QB_GIVE_BACK=1` minimizes
    /// the window again if it restored it.
    /// `cargo test harness -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn harness() {
        // SAFETY: plain call for this thread only.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let found = find_windows();
        for (window, title) in &found {
            println!("window {window:?}: {title}");
        }
        let window = found.first().expect("Revolution Macro is not open").0;
        let mut view = View::default();
        view.show(Some(window));
        // SAFETY: plain call.
        let foreground =
            || unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        let before = foreground();
        view.unminimize(window);
        std::thread::sleep(Duration::from_millis(300));
        println!(
            "foreground before {before:?}, after restoring {:?}",
            foreground()
        );
        let dir = std::env::temp_dir().join("qbmv");
        std::fs::create_dir_all(&dir).unwrap();
        let queue = dir.join("macro-input.txt");
        let events: Vec<Input> = std::env::var("QB_EVENTS")
            .unwrap_or_default()
            .split(';')
            .filter_map(parse)
            .collect();
        send_to(&queue, now_ms(), &events).unwrap();
        let target = Target::of(window).expect("the window is disabled");
        println!(
            "window at {:?}, client {:?}, web view {:?}",
            target.origin, target.client, target.web_view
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
        } else if let Some((_, placement)) = view.restored.first() {
            let r = placement.rcNormalPosition;
            println!(
                "restored; old place {} {} {} {}",
                r.left, r.top, r.right, r.bottom
            );
        }
    }
}
