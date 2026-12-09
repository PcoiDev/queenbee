//! tray.rs is Queenbee's icon in the notification area, next to the clock.
//! While Queenbee keeps running there (Settings > General), closing the
//! window only hides it: a click on the icon opens it again, and a
//! right-click gives Start all, Pause all, Stop all and Quit. The icon itself
//! is `alerts::Notifier`'s, which also shows the alerts through it; this
//! file makes its window, which receives the clicks, and turns them into
//! `Event`s that `app.rs` takes at every tick (`take_events`).
//!
//! The window is hidden and never shown: a tool window of its own class,
//! `CLASS`, so a second Queenbee can find it and ask the first to show
//! itself (`ask_running_to_show`) instead of opening a second window.

use std::sync::Mutex;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetCursorPos,
    MF_SEPARATOR, MF_STRING, PostMessageW, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP,
    WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_USER, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::WM_HOTKEY;
use windows::core::{PCWSTR, w};

/// CLASS names the icon's window class, found by `ask_running_to_show`.
const CLASS: PCWSTR = w!("QueenbeeTray");
/// CALLBACK is the message Windows sends the window about the icon: the
/// mouse event is in the low word of its `lParam`.
pub const CALLBACK: u32 = WM_APP + 1;
/// SHOW is the message a second Queenbee posts to ask this one to show its
/// window.
const SHOW: u32 = WM_APP + 2;
/// NIN_BALLOONUSERCLICK: a click on one of the icon's notifications.
const BALLOON_CLICKED: u32 = WM_USER + 5;

/// Event is what the icon asks of Queenbee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Open,     // show the window
    StartAll, // the menu's Start all
    PauseAll, // the menu's Pause all
    StopAll,  // the menu's Stop all
    Quit,     // the menu's Quit Queenbee
    /// Explorer restarted and forgot every icon: add it again.
    IconLost,
    /// Ctrl+Alt+F was pressed, anywhere in Windows: open the session in its
    /// own window, or maximize that window and back (`viewer`).
    Viewer,
}

/// VIEWER_ID is the number of the Ctrl+Alt+F shortcut for Windows.
const VIEWER_ID: i32 = 1;

/// EVENTS holds the icon's events until `take_events`. The window's
/// procedure runs on the window's thread, between two ticks, where it can't
/// reach the app: it leaves them here.
static EVENTS: Mutex<Vec<Event>> = Mutex::new(Vec::new());

/// take_events returns the icon's events since the last call, oldest first.
pub fn take_events() -> Vec<Event> {
    EVENTS
        .lock()
        .map(|mut events| std::mem::take(&mut *events))
        .unwrap_or_default()
}

/// push adds an event for `take_events`.
fn push(event: Event) {
    if let Ok(mut events) = EVENTS.lock() {
        events.push(event);
    }
}

/// create_window makes the icon's hidden window, `None` if Windows refuses.
/// Call it on the thread that runs the window's event loop, which then
/// delivers the icon's messages to it.
pub fn create_window() -> Option<HWND> {
    // SAFETY: the class names a procedure that lives as long as the
    // program; registering it twice fails harmlessly. The window is a
    // plain hidden popup of that class.
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            // Not "Queenbee", which names the real window (`raise_window`).
            w!("Queenbee tray"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .ok()?;
        // Ctrl+Alt+F, held down without repeating. Taken by another program,
        // the shortcut just doesn't work: the buttons still do.
        let _ = RegisterHotKey(
            Some(window),
            VIEWER_ID,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            u32::from(b'F'),
        );
        Some(window)
    }
}

/// procedure receives the window's messages: the icon's clicks, a second
/// Queenbee's request, and Explorer's "taskbar created" after a restart.
unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: plain calls; the menu is made and destroyed here.
    unsafe {
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        match message {
            CALLBACK => match (lparam.0 & 0xFFFF) as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK | BALLOON_CLICKED => push(Event::Open),
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    if let Some(event) = menu(window) {
                        push(event);
                    }
                }
                _ => {}
            },
            SHOW => push(Event::Open),
            WM_HOTKEY if wparam.0 == VIEWER_ID as usize => push(Event::Viewer),
            _ if message == taskbar_created && taskbar_created != 0 => push(Event::IconLost),
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
        LRESULT(0)
    }
}

/// menu shows the icon's menu at the pointer and returns the chosen entry,
/// `None` when it was closed without a choice.
unsafe fn menu(window: HWND) -> Option<Event> {
    const ENTRIES: [(u32, PCWSTR); 5] = [
        (1, w!("Open Queenbee")),
        (2, w!("Start all")),
        (3, w!("Pause all")),
        (4, w!("Stop all")),
        (5, w!("Quit Queenbee")),
    ];
    // SAFETY: plain calls on a menu made here and destroyed before
    // returning.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (id, text) in ENTRIES {
            // Separators after Open and before Quit.
            if id == 2 || id == 5 {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            }
            let _ = AppendMenuW(menu, MF_STRING, id as usize, text);
        }
        let mut point = Default::default();
        let _ = GetCursorPos(&mut point);
        // Without the focus, the menu wouldn't close on a click elsewhere;
        // the message after it is Windows' documented fix for the same.
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            point.x,
            point.y,
            None,
            window,
            None,
        )
        .0;
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        match chosen {
            1 => Some(Event::Open),
            2 => Some(Event::StartAll),
            3 => Some(Event::PauseAll),
            4 => Some(Event::StopAll),
            5 => Some(Event::Quit),
            _ => None,
        }
    }
}

/// ask_running_to_show asks the Queenbee already running to show its
/// window, through its icon's window, and reports whether it found one.
/// It also lets that Queenbee take the focus, which Windows only gives to
/// the program you just used: this one.
pub fn ask_running_to_show() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId,
    };
    // SAFETY: plain calls on the window found, if any.
    unsafe {
        let Ok(window) = FindWindowW(CLASS, None) else {
            return false;
        };
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        PostMessageW(Some(window), SHOW, WPARAM(0), LPARAM(0)).is_ok()
    }
}

/// raise_window brings this process's window titled "Queenbee" to the
/// front, restored if it was minimized.
pub fn raise_window() {
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        SW_RESTORE, ShowWindow,
    };
    use windows::core::BOOL;
    unsafe extern "system" fn each(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` points to the Option below, alive during
        // EnumWindows; the title buffer is big enough for GetWindowTextW.
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            let mut title = [0u16; 16];
            let len = GetWindowTextW(window, &mut title).max(0) as usize;
            if pid == std::process::id()
                && IsWindowVisible(window).as_bool()
                && String::from_utf16_lossy(&title[..len]) == "Queenbee"
            {
                *(found.0 as *mut Option<HWND>) = Some(window);
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut found: Option<HWND> = None;
    // SAFETY: the callback only uses `found` during the call; the rest are
    // plain calls on a window handle.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut found as *mut Option<HWND> as isize));
        if let Some(window) = found {
            if IsIconic(window).as_bool() {
                let _ = ShowWindow(window, SW_RESTORE);
            }
            let _ = SetForegroundWindow(window);
        }
    }
}
