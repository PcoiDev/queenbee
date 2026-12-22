//! rdp.rs opens a bee's Remote Desktop session with mstsc and manages the
//! mstsc windows that show it. For each bee it generates a `.rdp` file (the
//! format mstsc uses to remember a connection) in `%APPDATA%\Queenbee\rdp\`,
//! then launches `mstsc.exe` on it. The file fixes everything the macros
//! depend on: the session's resolution, 100% scaling, no sound, and a window
//! that opens minimized without taking the focus from your game.
//!
//! After the launch, Queenbee finds a bee's windows by the mstsc process it
//! started or, after a restart of Queenbee, by the window title that starts
//! with the bee's address. Those windows are shown, minimized or taken out
//! of the taskbar, and never closed: a minimized window still draws the
//! session, so the macro keeps seeing the game. Since April 2026 Windows
//! also asks for a click before opening any unsigned `.rdp` file; the
//! section about that warning below explains how Queenbee clicks it for
//! the bees, so they start without you.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use anyhow::Context;
use windows::Win32::Foundation::HWND;

use crate::config::{Bee, General};
use crate::rdpwrapkit::DEFAULT_RDP_PORT;

/// rdp_file_contents builds the text of the `.rdp` file for a bee that
/// connects to this PC's RDP `port`. The text never contains a password.
///
/// Each line has the form `name:type:value` (`s` = text, `i` = integer).
pub fn rdp_file_contents(bee: &Bee, port: u16) -> String {
    // The port is only written when it isn't the default one (3389).
    let address = if port == DEFAULT_RDP_PORT {
        bee.host.to_string()
    } else {
        format!("{}:{port}", bee.host)
    };
    let settings = [
        // Where and as whom to connect. The password is NOT here: mstsc reads it
        // from the Credential Manager (target "TERMSRV/<address>").
        format!("full address:s:{address}"),
        format!("username:s:{}", bee.windows_user),
        "prompt for credentials:i:0".into(),
        // The certificate of a loopback connection is self-signed: don't warn.
        "authentication level:i:0".into(),
        "enablecredsspsupport:i:1".into(),
        // Fixed resolution: 1 = windowed (2 would be full screen).
        "screen mode id:i:1".into(),
        format!("desktopwidth:i:{}", bee.width),
        format!("desktopheight:i:{}", bee.height),
        "session bpp:i:32".into(),
        // Resizing the window must NOT change the session resolution,
        // otherwise the macros' pixel detection breaks.
        "dynamic resolution:i:0".into(),
        // Resizing the window scales the image instead.
        "smart sizing:i:1".into(),
        // 100% scaling inside the session (macros expect it).
        "desktopscalefactor:i:100".into(),
        // 2 = play no sound (otherwise you hear every Roblox at the same time).
        "audiomode:i:2".into(),
        // Reconnect automatically after a network glitch.
        "autoreconnection enabled:i:1".into(),
        // Local connection: no need to save bandwidth.
        "connection type:i:6".into(),
        "networkautodetect:i:0".into(),
        // Copy / paste works (to paste a private server link into the macro)…
        "redirectclipboard:i:1".into(),
        // …but nothing else of your PC is brought into the session: each of
        // these makes the logon slower and the session heavier.
        "audiocapturemode:i:0".into(),
        "redirectprinters:i:0".into(),
        "redirectsmartcards:i:0".into(),
        "redirectwebauthn:i:0".into(),
        "redirectcomports:i:0".into(),
        "redirectposdevices:i:0".into(),
        "redirectlocation:i:0".into(),
        "drivestoredirect:s:".into(),
        "devicestoredirect:s:".into(),
        "camerastoredirect:s:".into(),
        "usbdevicestoredirect:s:".into(),
        // The window opens minimized ("0,7,…" = minimized, not activated), so
        // it never takes the focus from your game. It keeps drawing anyway
        // (see `prepare_this_pc` in main.rs). The +16 and +39 pixels leave
        // room for the window's borders and title bar around the session.
        format!("winposstr:s:0,7,0,0,{},{}", bee.width + 16, bee.height + 39),
        // Less work per frame = less lag with many sessions at once:
        // no wallpaper, no font smoothing, no window animations.
        "disable wallpaper:i:1".into(),
        "allow font smoothing:i:0".into(),
        "disable full window drag:i:1".into(),
        "disable menu anims:i:1".into(),
        // Keep drawn images in a cache on disk between connections.
        "bitmapcachepersistenable:i:1".into(),
    ];
    // .rdp files use Windows line endings.
    settings.join("\r\n") + "\r\n"
}

/// write_rdp_file writes the bee's `.rdp` file into `dir` (created if
/// needed) as `<windows user>.rdp`, replacing the previous one, and returns
/// its path. It fails when the folder or the file cannot be written.
pub fn write_rdp_file(bee: &Bee, port: u16, dir: &Path) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let path = dir.join(format!("{}.rdp", bee.windows_user));

    // mstsc itself writes .rdp files in UTF-16 LE with a BOM; doing the same
    // avoids any problem with accented user names.
    let mut bytes = vec![0xFF, 0xFE]; // BOM
    bytes.extend(
        rdp_file_contents(bee, port)
            .encode_utf16()
            .flat_map(u16::to_le_bytes),
    );

    std::fs::write(&path, bytes).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(path)
}

/// mstsc_path returns the mstsc.exe to launch: the one set in the config,
/// otherwise the one in `%SystemRoot%\System32` (`C:\Windows` when the
/// variable is missing). The path is not checked here; `launch` reports a
/// missing file when it cannot start it.
fn mstsc_path(general: &General) -> PathBuf {
    if let Some(custom) = &general.mstsc_path {
        return custom.clone();
    }
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(system_root)
        .join("System32")
        .join("mstsc.exe")
}

// ---------------------------------------------------------------------------
// The "Unknown remote connection" warning
// ---------------------------------------------------------------------------
//
// Since the April 2026 Windows update, mstsc shows a security warning every
// time it opens a .rdp file that isn't signed, and waits for a click: the
// bees never start on their own. Typing an address in mstsc doesn't show it,
// but then none of the settings above (minimized window, no sound, fixed
// resolution…) can be given. Signing the file doesn't help: signed files get
// a dialog too.
//
// So Queenbee answers the warning itself: `accept_warning` watches the
// mstsc process it started and clicks "Connect" on the warning that names
// the bee's address, ticking the clipboard on the way (the new warning
// leaves it unticked, and the bees need it to paste private server links).
//
// Windows also has one setting that brings back the warning of before (a
// machine policy, so admin rights: see `admin::allow_rdp_files`). That older
// warning has "Don't ask me again for connections to this computer",
// remembered per address under `LOCAL_DEVICES_KEY`; Queenbee fills that in
// itself for its bees (see `remember_bee_address`), and `accept_warning`
// clicks it too when an address is not remembered yet.

/// Machine policy of the Remote Desktop client (under HKEY_LOCAL_MACHINE),
/// written by the admin task "allow-rdp-files" and read by
/// `rdp_files_allowed`.
pub const CLIENT_POLICY_KEY: &str =
    r"SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services\Client";
/// 1 = the warning of before April 2026; absent or 0 = the new one.
pub const WARNING_VERSION_VALUE: &str = "RedirectionWarningDialogVersion";
/// Per user: the addresses ticked "Don't ask me again", with the resources
/// that were allowed.
const LOCAL_DEVICES_KEY: &str = r"Software\Microsoft\Terminal Server Client\LocalDevices";
/// What the old warning writes when you tick "Don't ask me again" for a
/// Queenbee .rdp file (read on a real PC).
const REMEMBERED_DEVICES: u32 = 76;
/// Per user (under HKEY_CURRENT_USER): `CONSENT_VALUE` = 1 in `CLIENT_KEY`
/// records that the one-time "I understand and allow RDP files to open on
/// this device" notice was accepted, so mstsc does not show it.
const CLIENT_KEY: &str = r"Software\Microsoft\Terminal Server Client";
const CONSENT_VALUE: &str = "RdpLaunchConsentAccepted";

/// rdp_files_allowed reports whether this PC's policy brings back the
/// warning of before April 2026, so the bees start alone. Anything other
/// than a stored 1 (missing, 0, unreadable) counts as not allowed.
pub fn rdp_files_allowed() -> bool {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    crate::registry::read_dword(HKEY_LOCAL_MACHINE, CLIENT_POLICY_KEY, WARNING_VERSION_VALUE)
        == Some(1)
}

/// accept_rdp_files_notice is your part of `admin::allow_rdp_files` (no
/// admin rights needed): it marks the one-time notice as accepted for your
/// account. A failed registry write is ignored; mstsc then shows the notice
/// once more.
pub fn accept_rdp_files_notice() {
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;
    let _ = crate::registry::write_dword(HKEY_CURRENT_USER, CLIENT_KEY, CONSENT_VALUE, 1);
}

/// remember_bee_address sets "Don't ask me again for connections to this
/// computer" for the bee's address, as if you had ticked it in the old
/// warning. It leaves an existing choice alone and ignores write failures,
/// in which case the old warning asks for a click until you tick the box.
fn remember_bee_address(host: Ipv4Addr) {
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;
    let address = host.to_string();
    if crate::registry::read_dword(HKEY_CURRENT_USER, LOCAL_DEVICES_KEY, &address).is_none() {
        let _ = crate::registry::write_dword(
            HKEY_CURRENT_USER,
            LOCAL_DEVICES_KEY,
            &address,
            REMEMBERED_DEVICES,
        );
    }
}

/// launch writes the bee's `.rdp` file into `rdp_dir`, remembers the bee's
/// address for the old warning, then starts mstsc on the file and returns at
/// once, with a background thread that accepts Windows' warning for it
/// (`accept_warning`). `port` is the RDP port of this machine (see
/// `rdpwrapkit::Status::rdp_port`).
///
/// The returned `Child` lets the caller know when the mstsc window gets
/// closed; its process id also finds the window later. It fails when the
/// file cannot be written or mstsc cannot be started.
pub fn launch(bee: &Bee, port: u16, general: &General, rdp_dir: &Path) -> anyhow::Result<Child> {
    let rdp_file = write_rdp_file(bee, port, rdp_dir)?;
    remember_bee_address(bee.host);
    let exe = mstsc_path(general);
    let child = Command::new(&exe)
        .arg(&rdp_file)
        .spawn()
        .with_context(|| format!("cannot start {}", exe.display()))?;
    accept_warning(child.id(), bee.host);
    Ok(child)
}

/// How long `accept_warning` watches a new mstsc for its warning. mstsc
/// shows it within a few seconds; a busy PC starting many bees at once can
/// be much slower, so the watch lasts a minute.
const WARNING_WATCH: std::time::Duration = std::time::Duration::from_secs(60);

/// Control ids of mstsc's warning dialog, read from the real dialog (Windows
/// 11, December 2026): "Connect" is the dialog's OK button, and the new
/// warning's "Clipboard" check box has its own id. They are the same in
/// every language, unlike the texts.
const CONNECT_BUTTON: i32 = 1;
const CLIPBOARD_BOX: i32 = 16335;

/// accept_warning clicks "Connect" on the "Unknown remote connection"
/// warning that the mstsc process `pid` shows for the bee at `host`, so the
/// bee's session opens without you. It returns at once: a background thread
/// checks every 250 ms for `WARNING_WATCH`, then ends by itself, and is
/// never joined.
///
/// Only a dialog of that process showing exactly the bee's address as a
/// line of its own ("Remote computer: 127.0.0.2", or with its port) is
/// answered, so mstsc's
/// error messages, which name the address inside a sentence, are left for
/// you to read. The clipboard box is ticked first when the dialog has one.
/// The click works while the dialog is behind your game and never takes
/// the focus; a minimized dialog flashes on screen for the click. It waits
/// until "Connect" is enabled, and clicks again every second while the
/// dialog stays open; mstsc closes it and goes on connecting.
pub fn accept_warning(pid: u32, host: Ipv4Addr) {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetDlgItem, GetWindowLongW, IsIconic, PostMessageW, SW_SHOWNOACTIVATE,
        SendMessageW, ShowWindow, WS_DISABLED,
    };
    // Button messages and state, from the Windows headers (WinUser.h).
    const BM_SETCHECK: u32 = 0x00F1;
    const BM_CLICK: u32 = 0x00F5;
    const BST_CHECKED: usize = 1;

    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        // When each dialog was last clicked, to click again a second later
        // if it is still open.
        let mut clicked: Vec<(isize, std::time::Instant)> = Vec::new();
        while start.elapsed() < WARNING_WATCH {
            for dialog in warning_dialogs(pid, host) {
                let id = dialog.0 as isize;
                if clicked.iter().any(|&(other, at)| {
                    other == id && at.elapsed() < std::time::Duration::from_secs(1)
                }) {
                    continue;
                }
                // SAFETY: plain calls on window handles of another process;
                // a dialog that closed in between just makes them fail.
                unsafe {
                    let Ok(connect) = GetDlgItem(Some(dialog), CONNECT_BUTTON) else {
                        continue;
                    };
                    // Windows keeps "Connect" disabled for a moment after
                    // the warning appears, and a disabled button ignores
                    // the click: wait until it is enabled.
                    if GetWindowLongW(connect, GWL_STYLE) as u32 & WS_DISABLED.0 != 0 {
                        continue;
                    }
                    if let Ok(clipboard) = GetDlgItem(Some(dialog), CLIPBOARD_BOX) {
                        SendMessageW(
                            clipboard,
                            BM_SETCHECK,
                            Some(WPARAM(BST_CHECKED)),
                            Some(LPARAM(0)),
                        );
                    }
                    // The dialog ignores a WM_COMMAND it did not get from
                    // its button, so the button itself is clicked
                    // (BM_CLICK). That click lands at the button's place on
                    // screen and misses while the dialog is minimized, so a
                    // minimized dialog is shown first, without the focus.
                    if IsIconic(dialog).as_bool() {
                        let _ = ShowWindow(dialog, SW_SHOWNOACTIVATE);
                    }
                    let _ = PostMessageW(Some(connect), BM_CLICK, WPARAM(0), LPARAM(0));
                }
                clicked.retain(|&(other, _)| other != id);
                clicked.push((id, std::time::Instant::now()));
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    });
}

/// warning_dialogs lists the dialogs (window class `#32770`) of the mstsc
/// process `pid` that have a Connect button and show the bee's address
/// `host` as a whole line, as Windows' warning does. Hidden dialogs count
/// too: a dialog of a window opened minimized may never be shown on screen.
fn warning_dialogs(pid: u32, host: Ipv4Addr) -> Vec<HWND> {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, EnumWindows, GetClassNameW, GetDlgItem, GetWindowTextW,
        GetWindowThreadProcessId,
    };
    use windows::core::BOOL;

    /// Search carries the criteria and the results through EnumWindows.
    struct Search {
        pid: u32,            // mstsc process
        address: String,     // the bee's address, as the dialog writes it
        found: Vec<HWND>,    // matching dialogs
        shows_address: bool, // set by `child` for the dialog being checked
    }
    /// text returns a window's class name (`class`) or title.
    unsafe fn text(window: HWND, class: bool) -> String {
        let mut buffer = [0u16; 256];
        // SAFETY: the buffer is big enough for both calls.
        let len = unsafe {
            if class {
                GetClassNameW(window, &mut buffer)
            } else {
                GetWindowTextW(window, &mut buffer)
            }
        };
        String::from_utf16_lossy(&buffer[..usize::try_from(len).unwrap_or(0)])
    }
    /// child checks one control of a dialog; returning 0 stops at the first
    /// control that shows the address.
    unsafe extern "system" fn child(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` points to the `Search` below, alive during the
        // enumeration.
        unsafe {
            let search = &mut *(search.0 as *mut Search);
            // With a custom RDP port the address may carry it ("…:3390").
            let line = text(window, false);
            let line = line.trim();
            if line == search.address
                || line
                    .strip_prefix(&search.address)
                    .is_some_and(|rest| rest.starts_with(':'))
            {
                search.shows_address = true;
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    /// each checks one top-level window; returning 1 goes on.
    unsafe extern "system" fn each(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: as in `child`.
        unsafe {
            let pointer = search.0 as *mut Search;
            let mut owner = 0;
            GetWindowThreadProcessId(window, Some(&mut owner));
            // The "Connecting to…" window also shows the address on its
            // own line, but has no Connect button: it is left alone.
            if owner != (*pointer).pid
                || text(window, true) != "#32770"
                || GetDlgItem(Some(window), CONNECT_BUTTON).is_err()
            {
                return BOOL(1);
            }
            (*pointer).shows_address = false;
            let _ = EnumChildWindows(Some(window), Some(child), search);
            if (*pointer).shows_address {
                (*pointer).found.push(window);
            }
        }
        BOOL(1)
    }
    let mut search = Search {
        pid,
        address: host.to_string(),
        found: Vec::new(),
        shows_address: false,
    };
    // SAFETY: the callbacks only use `search` during the call.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut search as *mut Search as isize));
    }
    search.found
}

/// session_windows lists the visible top-level windows showing the bee at
/// `host`: those of the mstsc process `pid` if we started it, otherwise any
/// window whose title names the address (`title_shows`), e.g. opened before
/// Queenbee restarted. With a `pid`, titles are not checked, so every
/// visible window of that process counts, including its dialogs.
///
/// Missing a window here is costly: Queenbee then opens another one, whose
/// connection takes the session from the first (Windows disconnects it,
/// reason 5), so the session's window closes and comes back.
fn session_windows(pid: Option<u32>, host: Ipv4Addr) -> Vec<HWND> {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };
    use windows::core::BOOL;

    /// Search carries the criteria and the results through EnumWindows,
    /// which only passes one number (`LPARAM`) to the callback.
    struct Search {
        pid: Option<u32>, // mstsc process to match, if known
        host: String,     // address the title names, used without a pid
        found: Vec<HWND>, // matching windows, in Windows' order
    }
    /// each is called by EnumWindows for every top-level window and adds it
    /// to `found` when it matches; returning 1 continues the enumeration.
    unsafe extern "system" fn each(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` points to the `Search` below, alive during
        // EnumWindows; the title buffer is big enough for GetWindowTextW.
        unsafe {
            let search = &mut *(search.0 as *mut Search);
            if !IsWindowVisible(window).as_bool() {
                return BOOL(1);
            }
            let matches = match search.pid {
                Some(pid) => {
                    let mut owner = 0;
                    GetWindowThreadProcessId(window, Some(&mut owner));
                    owner == pid
                }
                None => {
                    let mut buffer = [0u16; 256];
                    let len = GetWindowTextW(window, &mut buffer).max(0) as usize;
                    title_shows(&String::from_utf16_lossy(&buffer[..len]), &search.host)
                }
            };
            if matches {
                search.found.push(window);
            }
        }
        BOOL(1)
    }
    let mut search = Search {
        pid,
        host: host.to_string(),
        found: Vec::new(),
    };
    // SAFETY: the callback only uses `search` during the call.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut search as *mut Search as isize));
    }
    // mstsc windows inside Queenbee's session windows (`viewer`) are no
    // longer top-level: EnumWindows skips them.
    for window in crate::viewer::sessions() {
        // SAFETY: as above, `search` outlives the call.
        let _ = unsafe { each(window, LPARAM(&mut search as *mut Search as isize)) };
    }
    search.found
}

/// title_shows reports whether a Remote Desktop window title names the
/// address `host`. mstsc titles a window opened from an .rdp file "<file
/// name> - <address> - Remote Desktop Connection" (Queenbee's files are
/// named after the account: "main-account - 127.0.0.2 - …"), and one opened
/// without a file "<address> - …", in the language of Windows. The address
/// may carry a port ("127.0.0.2:3390"). Parts are compared whole, so
/// 127.0.0.2 never matches 127.0.0.21.
fn title_shows(title: &str, host: &str) -> bool {
    title.split(" - ").any(|part| {
        part == host
            || part
                .strip_prefix(host)
                .is_some_and(|rest| rest.starts_with(':'))
    })
}

/// has_window reports whether a visible window shows the bee at `host`,
/// found by `pid` when given, otherwise by its title.
pub fn has_window(pid: Option<u32>, host: Ipv4Addr) -> bool {
    !session_windows(pid, host).is_empty()
}

/// keep_minimized keeps the new mstsc window `pid` minimized without taking
/// the focus, for its first 30 seconds (in case mstsc ignores `winposstr`).
/// Windows' warning is left alone so `accept_warning` can answer it.
/// It returns at once: the checks run on a background thread that is never
/// joined and ends by itself, even if the window closes earlier.
pub fn keep_minimized(pid: u32, host: Ipv4Addr) {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_SHOWMINNOACTIVE, ShowWindow};
    std::thread::spawn(move || {
        // 150 checks, 200 ms apart: 30 seconds.
        for _ in 0..150 {
            // The warning stays where it is: `accept_warning` can only click
            // it on screen, and would show it again after each minimize.
            let warnings = warning_dialogs(pid, host);
            for window in session_windows(Some(pid), host) {
                // In a session window you opened: left where it is.
                if warnings.contains(&window) || crate::viewer::frame_of(window).is_some() {
                    continue;
                }
                // SAFETY: plain calls on a window handle; a closed window
                // just makes them fail.
                unsafe {
                    if !IsIconic(window).as_bool() {
                        let _ = ShowWindow(window, SW_SHOWMINNOACTIVE);
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    });
}

/// Show says how a session window is presented, by `show` and when Queenbee
/// opens a new session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show {
    /// In the taskbar only, without taking the focus.
    Minimized,
    /// At its size, in front.
    Normal,
    /// Filling the screen, in front: the session's picture is scaled to it
    /// ("smart sizing"), and you use the bee with your mouse and keyboard.
    /// Minimize it to give it back.
    Maximized,
}

/// show brings the windows showing the bee at `host` back on screen, in
/// front, and gives them their taskbar button back. It returns `false` when
/// there is none, so the caller can open the session instead.
///
/// It looks for the windows of `pid` first and falls back to the title
/// search when that process has none. `Show::Minimized` changes nothing and
/// only reports whether a window exists.
pub fn show(pid: Option<u32>, host: Ipv4Addr, how: Show) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SW_MAXIMIZE, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    let mut windows = session_windows(pid, host);
    if windows.is_empty() && pid.is_some() {
        windows = session_windows(None, host);
    }
    let command = match how {
        Show::Minimized => return !windows.is_empty(),
        Show::Normal => SW_RESTORE,
        Show::Maximized => SW_MAXIMIZE,
    };
    // An mstsc window inside a session window of Queenbee's (`viewer`):
    // that window is shown instead.
    let mut windows: Vec<HWND> = windows
        .into_iter()
        .map(|window| crate::viewer::frame_of(window).unwrap_or(window))
        .collect();
    windows.dedup();
    // Its taskbar button comes back while it is on screen.
    with_taskbar(|taskbar| {
        for window in &windows {
            // SAFETY: plain COM call on a window handle.
            let _ = unsafe { taskbar.AddTab(*window) };
        }
    });
    for window in &windows {
        // SAFETY: plain calls on a window handle.
        unsafe {
            let _ = ShowWindow(*window, command);
            let _ = SetForegroundWindow(*window);
        }
    }
    !windows.is_empty()
}

/// main_window returns the mstsc window that shows the session among the
/// bee's windows: the one of class `TscShellContainerClass`, not a dialog.
/// It may be inside a session window of Queenbee's (`viewer`).
pub fn main_window(pid: Option<u32>, host: Ipv4Addr) -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut windows = session_windows(pid, host);
    if windows.is_empty() && pid.is_some() {
        windows = session_windows(None, host);
    }
    windows.into_iter().find(|window| {
        let mut name = [0u16; 64];
        // SAFETY: plain call on a window handle with a buffer of its size.
        let len = unsafe { GetClassNameW(*window, &mut name) }.max(0) as usize;
        String::from_utf16_lossy(&name[..len]) == "TscShellContainerClass"
    })
}

/// viewer_pid returns the id of the mstsc process that shows the bee's
/// session, also when Queenbee restarted since and lost its `pid`.
pub fn viewer_pid(pid: Option<u32>, host: Ipv4Addr) -> Option<u32> {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let window = main_window(pid, host)?;
    let mut owner = 0;
    // SAFETY: plain call on a window handle with a valid out-pointer.
    unsafe { GetWindowThreadProcessId(window, Some(&mut owner)) };
    (owner != 0).then_some(owner)
}

/// ProcessState is where a `WindowProcess` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessState {
    Running,
    Exited(u32), // with this exit code
}

/// is_crash reports whether a process that exited with `code` crashed:
/// Windows then gives the error itself as exit code (0xC0000005…), whose
/// highest bit is set. Ending it from the Task Manager gives 1.
pub fn is_crash(code: u32) -> bool {
    code & 0x8000_0000 != 0
}

/// WindowProcess keeps hold of an mstsc process, started by this Queenbee or
/// an earlier one, to know how it ended after it is gone.
pub struct WindowProcess {
    pub pid: u32,
    handle: windows::core::Owned<windows::Win32::Foundation::HANDLE>,
}

impl WindowProcess {
    /// open takes hold of the process `pid`, or returns `None` when it is
    /// gone or Windows refuses.
    pub fn open(pid: u32) -> Option<Self> {
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
        };
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
        // SAFETY: the handle returned is ours alone; `Owned` closes it once.
        let handle = unsafe { windows::core::Owned::new(OpenProcess(access, false, pid).ok()?) };
        Some(Self { pid, handle })
    }

    /// state reads whether the process still runs, or how it ended.
    pub fn state(&self) -> ProcessState {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
        let mut code = 0;
        // SAFETY: plain calls on our open handle, with a valid out-pointer.
        unsafe {
            if WaitForSingleObject(*self.handle, 0) == WAIT_OBJECT_0
                && GetExitCodeProcess(*self.handle, &mut code).is_ok()
            {
                return ProcessState::Exited(code);
            }
        }
        ProcessState::Running
    }

    /// end closes the process; one already gone is left as it is.
    pub fn end(&self) {
        // SAFETY: plain call on our open handle.
        let _ = unsafe {
            windows::Win32::System::Threading::TerminateProcess(*self.handle, 1)
        };
    }
}

/// is_in_front reports whether the bee's session is what you are using:
/// its mstsc window, or the session window holding it, is in front.
pub fn is_in_front(pid: Option<u32>, host: Ipv4Addr) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: plain call.
    let front = unsafe { GetForegroundWindow() };
    main_window(pid, host)
        .is_some_and(|window| window == front || crate::viewer::frame_of(window) == Some(front))
}

/// taskbar_buttons takes the taskbar buttons of the bee's minimized session
/// windows away (`hide`), or puts them back on all its windows. A minimized
/// window without a button is out of sight but unchanged: the session keeps
/// drawing, the macro keeps seeing. Windows on screen keep their button, so
/// a window you opened stays reachable. Windows may add a button back
/// (Explorer restarting…): Queenbee calls this again every 2 seconds.
pub fn taskbar_buttons(pid: Option<u32>, host: Ipv4Addr, hide: bool) {
    use windows::Win32::UI::WindowsAndMessaging::IsIconic;
    let windows: Vec<HWND> = session_windows(pid, host)
        .into_iter()
        // Inside a session window of Queenbee's: that window has the button.
        .filter(|window| crate::viewer::frame_of(*window).is_none())
        // SAFETY: plain call on a window handle.
        .filter(|window| !hide || unsafe { IsIconic(*window).as_bool() })
        .collect();
    if windows.is_empty() {
        return;
    }
    with_taskbar(|taskbar| {
        for window in windows {
            // SAFETY: plain COM calls on a window handle.
            let _ = unsafe {
                if hide {
                    taskbar.DeleteTab(window)
                } else {
                    taskbar.AddTab(window)
                }
            };
        }
    });
}

/// with_taskbar calls `f` with the taskbar's COM interface (ITaskbarList).
/// When Windows cannot create or initialize it, `f` is not called and the
/// taskbar stays as it is; callers treat that as a harmless no-op.
fn with_taskbar(f: impl FnOnce(&windows::Win32::UI::Shell::ITaskbarList)) {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
    // SAFETY: COM is initialized for this thread before use (a second call
    // just says it already is); the interface is released when dropped.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(taskbar) =
            CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
        else {
            return;
        };
        if taskbar.HrInit().is_ok() {
            f(&taskbar);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    /// a_window_process_tells_how_it_ended follows real processes: one that
    /// exits with a crash's code, and one ended while it runs.
    #[test]
    fn a_window_process_tells_how_it_ended() {
        let run = |line: &str| Command::new("cmd").args(["/c", line]).spawn().unwrap();
        let mut crashed = run("ping -n 2 127.0.0.1 >nul & exit -1073741819");
        let process = WindowProcess::open(crashed.id()).unwrap();
        assert_eq!(process.state(), ProcessState::Running);
        crashed.wait().unwrap();
        assert_eq!(process.state(), ProcessState::Exited(0xC000_0005));
        assert!(is_crash(0xC000_0005));

        let mut ended = run("ping -n 3 127.0.0.1 >nul");
        let process = WindowProcess::open(ended.id()).unwrap();
        process.end();
        ended.wait().unwrap();
        assert_eq!(process.state(), ProcessState::Exited(1));
        assert!(!is_crash(1) && !is_crash(0));
    }

    /// titles_name_the_address checks real mstsc titles: opened from
    /// Queenbee's .rdp file (the account name first, as seen on a French
    /// Windows), opened by address, with a port, and never another address
    /// that only begins the same.
    #[test]
    fn titles_name_the_address() {
        let host = "127.0.0.2";
        assert!(title_shows(
            "main-account - 127.0.0.2 - Connexion Bureau à distance",
            host
        ));
        assert!(title_shows("127.0.0.2 - Remote Desktop Connection", host));
        assert!(title_shows("bot1 - 127.0.0.2:3390 - Remote Desktop Connection", host));
        assert!(!title_shows("bot1 - 127.0.0.21 - Remote Desktop Connection", host));
        assert!(!title_shows("Remote Desktop Connection", host));
    }

    /// rdp_file_has_address_user_and_resolution builds the file for one bee
    /// on the default port and on port 3390. It protects the settings the
    /// macros depend on (address, user, fixed resolution, minimized light
    /// window), the absence of any password, and the custom-port address.
    #[test]
    fn rdp_file_has_address_user_and_resolution() {
        let config = Config::from_toml(
            r#"
            [[bees]]
            windows_user = "bot3"
            host = "127.0.0.4"
            width = 1920
            height = 1080
            "#,
        )
        .unwrap();
        let text = rdp_file_contents(&config.bees[0], DEFAULT_RDP_PORT);
        assert!(text.contains("full address:s:127.0.0.4\r\n"));
        assert!(text.contains("username:s:bot3\r\n"));
        assert!(text.contains("desktopwidth:i:1920\r\n"));
        assert!(text.contains("dynamic resolution:i:0\r\n"));
        // Light session, window minimized.
        assert!(text.contains("redirectprinters:i:0\r\n"));
        assert!(text.contains("winposstr:s:0,7,"));
        // Never any password in the file.
        assert!(!text.to_lowercase().contains("password"));

        // A custom port is appended to the address.
        let text = rdp_file_contents(&config.bees[0], 3390);
        assert!(text.contains("full address:s:127.0.0.4:3390\r\n"));
    }

    /// accepts_the_warning opens a real mstsc on an unsigned `.rdp` file for
    /// an address no bee uses, and checks that `accept_warning` answers the
    /// "Unknown remote connection" warning within 10 seconds. It protects
    /// the control ids read from Windows' dialog, which an update could
    /// change. It shows windows on screen, so it only runs on request:
    /// `cargo test accepts_the_warning -- --ignored`.
    #[test]
    #[ignore]
    fn accepts_the_warning() {
        let host = Ipv4Addr::new(127, 0, 0, 250);
        let dir = std::env::temp_dir().join("queenbee-rdp-test");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("warning.rdp");
        let text = format!("full address:s:{host}\r\nusername:s:nobody\r\n");
        std::fs::write(&file, text).unwrap();
        let mut mstsc = Command::new("mstsc.exe").arg(&file).spawn().unwrap();
        let pid = mstsc.id();
        // Wait for the warning, so the test knows it was there to answer.
        let shown = (0..40).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(250));
            !warning_dialogs(pid, host).is_empty()
        });
        accept_warning(pid, host);
        let answered = (0..40).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(250));
            warning_dialogs(pid, host).is_empty()
        });
        let _ = mstsc.kill();
        let _ = mstsc.wait();
        assert!(shown, "mstsc showed no warning");
        assert!(answered, "the warning is still open");
    }
}

#[cfg(test)]
mod live_check {
    /// finds_the_open_session_window looks for the window of the session at
    /// 127.0.0.2 by its title, as a restarted Queenbee does. Only run it
    /// while that session's window is open:
    /// `cargo test finds_the_open_session_window -- --ignored`.
    #[test]
    #[ignore]
    fn finds_the_open_session_window() {
        assert!(super::has_window(None, "127.0.0.2".parse().unwrap()));
    }
}
