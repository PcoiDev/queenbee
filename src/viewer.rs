//! viewer.rs is a session's own window, like a virtual machine's: a window
//! you can move, resize and maximize, with the session in its middle at its
//! real size, where you click and type as in the session. It is shrunk when
//! the window is smaller, keeping its shape (mstsc's "smart sizing" scales
//! the picture), never stretched past its size: around it is empty space.
//! The session's resolution never changes, so the macro isn't disturbed.
//!
//! The window is a plain Win32 window of Queenbee's, the "frame", and the
//! session's mstsc window is moved into it as a child (`SetParent`): Windows
//! then links the two programs' keyboards, so typing in the frame goes to
//! the session. Closing the frame gives the mstsc window back, minimized as
//! Queenbee keeps it, and the session goes on. The frames live on the
//! window's thread, the one that runs Slint's event loop: every function
//! here that changes one must be called there.
//!
//! A frame destroyed with its mstsc window still inside would destroy that
//! window too, and disconnect the session: `release_all` gives every window
//! back before Queenbee quits.

use std::sync::Mutex;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, GetMonitorInfoW, HBRUSH, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint,
};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_STYLE,
    GetClientRect, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, IsIconic,
    IsWindow, IsZoomed, MINMAXINFO, PostMessageW, RegisterClassW, SW_MAXIMIZE, SW_RESTORE,
    SW_SHOW, SW_SHOWMINNOACTIVE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER,
    SetForegroundWindow, SetParent, SetWindowLongPtrW, SetWindowPos, ShowWindow, WINDOW_EX_STYLE,
    WM_APP, WM_CLOSE, WM_DESTROY, WM_GETMINMAXINFO, WM_PARENTNOTIFY, WM_SETFOCUS, WM_SIZE,
    WNDCLASSW, WS_CAPTION, WS_CHILD, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_OVERLAPPEDWINDOW,
    WS_POPUP, WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE,
};
use windows::core::{HSTRING, PCWSTR, w};

/// CLASS names the frames' window class.
const CLASS: PCWSTR = w!("QueenbeeSessionWindow");
/// GONE is posted to a frame whose session window was destroyed (mstsc
/// closed): the frame closes itself then, out of that window's destruction.
const GONE: u32 = WM_APP + 1;
/// BACKGROUND is the color around the session, as 0x00BBGGRR.
const BACKGROUND: u32 = 0x0020_1C1A;

/// Hosted is one frame and the mstsc window inside it. Handles are kept as
/// numbers: a window handle can't be shared between threads, and the
/// session search (`rdp::session_windows`) runs on others.
#[derive(Clone, Copy)]
struct Hosted {
    frame: isize,
    session: isize,
    /// The mstsc window's style before it moved in, given back with it.
    style: isize,
    /// Its place on screen before it moved in.
    rect: RECT,
    /// The session's resolution: the most the window is shown at.
    width: i32,
    height: i32,
}

/// HOSTED lists the open frames.
static HOSTED: Mutex<Vec<Hosted>> = Mutex::new(Vec::new());

fn handle(number: isize) -> HWND {
    HWND(number as *mut _)
}

fn number(window: HWND) -> isize {
    window.0 as isize
}

fn hosted() -> Vec<Hosted> {
    HOSTED.lock().map(|list| list.clone()).unwrap_or_default()
}

fn by_frame(frame: HWND) -> Option<Hosted> {
    hosted().into_iter().find(|h| h.frame == number(frame))
}

fn forget(frame: HWND) {
    if let Ok(mut list) = HOSTED.lock() {
        list.retain(|h| h.frame != number(frame));
    }
}

/// sessions returns the mstsc windows inside a frame, which are no longer
/// top-level windows: `rdp::session_windows` adds them to its own search.
pub fn sessions() -> Vec<HWND> {
    hosted().iter().map(|h| handle(h.session)).collect()
}

/// frame_of returns the frame showing the mstsc window `session`, if any.
pub fn frame_of(session: HWND) -> Option<HWND> {
    hosted()
        .into_iter()
        .find(|h| h.session == number(session))
        .map(|h| handle(h.frame))
}

/// front_session returns the mstsc window of the frame you are using, if
/// the window in front is one.
pub fn front_session() -> Option<HWND> {
    // SAFETY: plain call.
    let front = unsafe { GetForegroundWindow() };
    by_frame(front).map(|h| handle(h.session))
}

/// toggle_maximized maximizes the frame of `session`, or gives it back its
/// size when it already is. Returns `false` when no frame shows it.
pub fn toggle_maximized(session: HWND) -> bool {
    let Some(frame) = frame_of(session) else {
        return false;
    };
    // SAFETY: plain calls on a window handle.
    unsafe {
        let how = if IsZoomed(frame).as_bool() {
            SW_RESTORE
        } else {
            SW_MAXIMIZE
        };
        let _ = ShowWindow(frame, how);
        let _ = SetForegroundWindow(frame);
    }
    true
}

/// open shows the mstsc window `session` in a frame titled `title`, sized
/// for the session's `width` x `height` (shrunk to fit 90% of the screen
/// under the mouse pointer) and centered there, maximized if asked. A
/// session already in a frame just brings that frame in front. Returns
/// `false` when Windows refuses to make the frame.
pub fn open(session: HWND, title: &str, width: u32, height: u32, maximized: bool) -> bool {
    if let Some(frame) = frame_of(session) {
        // SAFETY: plain calls on a window handle.
        unsafe {
            if IsIconic(frame).as_bool() {
                let _ = ShowWindow(frame, SW_RESTORE);
            }
            if maximized {
                let _ = ShowWindow(frame, SW_MAXIMIZE);
            }
            let _ = SetForegroundWindow(frame);
        }
        return true;
    }
    let (width, height) = (width.max(1) as i32, height.max(1) as i32);
    // SAFETY: the class names a procedure that lives as long as the
    // program, registering it twice fails harmlessly; the other calls are
    // plain calls on window handles and on structures made here.
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            lpszClassName: CLASS,
            hbrBackground: HBRUSH(CreateSolidBrush(windows::Win32::Foundation::COLORREF(
                BACKGROUND,
            ))
            .0),
            hIcon: crate::alerts::app_icon(),
            hCursor: windows::Win32::UI::WindowsAndMessaging::LoadCursorW(
                None,
                windows::Win32::UI::WindowsAndMessaging::IDC_ARROW,
            )
            .unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&class);

        // Where: the free area of the screen under the pointer.
        let mut pointer = POINT::default();
        let _ = GetCursorPos(&mut pointer);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(
            MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST),
            &mut info,
        );
        let area = info.rcWork;
        let (free_w, free_h) = (
            f64::from(area.right - area.left) * 0.9,
            f64::from(area.bottom - area.top) * 0.9,
        );
        let scale = (free_w / f64::from(width))
            .min(free_h / f64::from(height))
            .min(1.0);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: (f64::from(width) * scale) as i32,
            bottom: (f64::from(height) * scale) as i32,
        };
        let _ = AdjustWindowRectEx(&mut rect, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0));
        let (outer_w, outer_h) = (rect.right - rect.left, rect.bottom - rect.top);
        let Ok(frame) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            &HSTRING::from(title),
            WS_OVERLAPPEDWINDOW,
            area.left + (area.right - area.left - outer_w) / 2,
            area.top + (area.bottom - area.top - outer_h) / 2,
            outer_w,
            outer_h,
            None,
            None,
            None,
            None,
        ) else {
            return false;
        };

        // The mstsc window moves in: restored first (a minimized window
        // keeps no size), then a child without its own frame. Windows asks
        // for the style to change before the parent.
        if IsIconic(session).as_bool() || IsZoomed(session).as_bool() {
            let _ = ShowWindow(session, SW_RESTORE);
        }
        let style = GetWindowLongPtrW(session, GWL_STYLE);
        let mut old = RECT::default();
        let _ = GetWindowRect(session, &mut old);
        let frame_bits =
            (WS_POPUP | WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX)
                .0 as isize;
        if let Ok(mut list) = HOSTED.lock() {
            list.push(Hosted {
                frame: number(frame),
                session: number(session),
                style,
                rect: old,
                width,
                height,
            });
        }
        SetWindowLongPtrW(
            session,
            GWL_STYLE,
            (style & !frame_bits) | (WS_CHILD | WS_VISIBLE).0 as isize,
        );
        let _ = SetParent(session, Some(frame));
        layout(frame);
        let _ = ShowWindow(frame, if maximized { SW_MAXIMIZE } else { SW_SHOW });
        let _ = SetForegroundWindow(frame);
        let _ = SetFocus(Some(session));
    }
    true
}

/// layout puts the session in the middle of `frame`: at its real size, or
/// smaller when the frame is, keeping its shape.
fn layout(frame: HWND) {
    let Some(h) = by_frame(frame) else {
        return;
    };
    // SAFETY: plain calls on window handles.
    unsafe {
        let mut client = RECT::default();
        let _ = GetClientRect(frame, &mut client);
        let (cw, ch) = (client.right, client.bottom);
        if cw <= 0 || ch <= 0 {
            return; // minimized
        }
        let scale = (f64::from(cw) / f64::from(h.width))
            .min(f64::from(ch) / f64::from(h.height))
            .min(1.0);
        let (w, hh) = (
            (f64::from(h.width) * scale) as i32,
            (f64::from(h.height) * scale) as i32,
        );
        let _ = SetWindowPos(
            handle(h.session),
            None,
            (cw - w) / 2,
            (ch - hh) / 2,
            w,
            hh,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// release gives the mstsc window in `frame` back: a top-level window
/// again, with its style and place, minimized as Queenbee keeps it. The
/// frame is forgotten, not destroyed.
fn release(frame: HWND) {
    let Some(h) = by_frame(frame) else {
        return;
    };
    forget(frame);
    let session = handle(h.session);
    // SAFETY: plain calls on a window handle; a closed window makes them
    // fail.
    unsafe {
        if !IsWindow(Some(session)).as_bool() {
            return;
        }
        let _ = ShowWindow(session, windows::Win32::UI::WindowsAndMessaging::SW_HIDE);
        let _ = SetParent(session, None);
        SetWindowLongPtrW(session, GWL_STYLE, h.style & !(WS_VISIBLE.0 as isize));
        let _ = SetWindowPos(
            session,
            None,
            h.rect.left,
            h.rect.top,
            h.rect.right - h.rect.left,
            h.rect.bottom - h.rect.top,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        let _ = ShowWindow(session, SW_SHOWMINNOACTIVE);
    }
}

/// release_all gives every mstsc window back and closes the frames. Called
/// before Queenbee quits: a frame that dies with its process would take
/// the mstsc window inside with it.
pub fn release_all() {
    for h in hosted() {
        let frame = handle(h.frame);
        release(frame);
        // SAFETY: plain call on a window of this thread.
        let _ = unsafe { DestroyWindow(frame) };
    }
}

/// prune closes the frames whose mstsc window is gone, in case Windows
/// didn't say so (`WM_PARENTNOTIFY`). Called at every tick.
pub fn prune() {
    for h in hosted() {
        // SAFETY: plain calls on window handles of this thread or gone.
        unsafe {
            if !IsWindow(Some(handle(h.session))).as_bool() {
                forget(handle(h.frame));
                let _ = DestroyWindow(handle(h.frame));
            }
        }
    }
}

/// procedure receives a frame's messages.
unsafe extern "system" fn procedure(
    frame: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: plain calls; `lparam` of WM_GETMINMAXINFO points to the
    // structure Windows passes.
    unsafe {
        match message {
            WM_SIZE => layout(frame),
            WM_GETMINMAXINFO => {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                info.ptMinTrackSize = POINT { x: 320, y: 240 };
            }
            // Typing in the frame goes to the session.
            WM_SETFOCUS => {
                if let Some(h) = by_frame(frame) {
                    let _ = SetFocus(Some(handle(h.session)));
                }
            }
            WM_CLOSE => {
                release(frame);
                let _ = DestroyWindow(frame);
            }
            // Destroyed some other way: the mstsc window goes back first,
            // while it still exists.
            WM_DESTROY => release(frame),
            // The mstsc window inside was destroyed: close, but not from
            // inside its destruction, which runs on mstsc's thread.
            // Windows also says so for the windows inside mstsc's, which come
            // and go: closing for one of them would cut the session.
            WM_PARENTNOTIFY
                if (wparam.0 & 0xFFFF) as u32 == WM_DESTROY
                    && by_frame(frame).is_some_and(|h| h.session == lparam.0) =>
            {
                forget(frame);
                let _ = PostMessageW(Some(frame), GONE, WPARAM(0), LPARAM(0));
            }
            GONE => {
                let _ = DestroyWindow(frame);
            }
            _ => return DefWindowProcW(frame, message, wparam, lparam),
        }
        LRESULT(0)
    }
}
