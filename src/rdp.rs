//! Opening an RDP session with mstsc (phase 1).
//!
//! For each bee we generate a `.rdp` file (the format mstsc uses to remember a
//! connection) in `%APPDATA%\Queenbee\rdp\`, then launch `mstsc.exe` on it.
//! In phase 2 this external window will be replaced by an RDP control
//! embedded in Queenbee, but the settings below will stay the same.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use anyhow::Context;
use windows::Win32::Foundation::HWND;

use crate::config::{Bee, General};
use crate::rdpwrapkit::DEFAULT_RDP_PORT;

/// Builds the content of the `.rdp` file for a bee.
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
        // Copy / paste works (to paste a private server link into Natro)…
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
        // (see `prepare_this_pc` in main.rs).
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

/// Writes the bee's `.rdp` file into `dir` and returns its path.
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

/// Path to mstsc.exe: the one from the config, otherwise `%SystemRoot%\System32`.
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
// Windows has one setting that brings back the warning of before (a machine
// policy, so admin rights: see `admin::allow_rdp_files`). That older warning
// has "Don't ask me again for connections to this computer", remembered per
// address under `LOCAL_DEVICES_KEY`; Queenbee fills that in itself for its
// bees (see `remember_bee_address`).

/// Machine policy of the Remote Desktop client.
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
/// Per user: the one-time "I understand and allow RDP files to open on this
/// device" notice was accepted.
const CLIENT_KEY: &str = r"Software\Microsoft\Terminal Server Client";
const CONSENT_VALUE: &str = "RdpLaunchConsentAccepted";

/// `true` if this PC shows the warning of before (the bees start alone).
pub fn rdp_files_allowed() -> bool {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    crate::registry::read_dword(HKEY_LOCAL_MACHINE, CLIENT_POLICY_KEY, WARNING_VERSION_VALUE)
        == Some(1)
}

/// Your part of `admin::allow_rdp_files` (no admin rights needed): the
/// one-time notice counts as accepted.
pub fn accept_rdp_files_notice() {
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;
    let _ = crate::registry::write_dword(HKEY_CURRENT_USER, CLIENT_KEY, CONSENT_VALUE, 1);
}

/// "Don't ask me again for connections to this computer" for the bee's
/// address, as if you had ticked it. Leaves an existing choice alone.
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

/// Generates the `.rdp` file then launches mstsc. `port` is the RDP port of
/// this machine (see `rdpwrapkit::Status::rdp_port`). The returned `Child` lets
/// the caller know when the mstsc window gets closed.
pub fn launch(bee: &Bee, port: u16, general: &General, rdp_dir: &Path) -> anyhow::Result<Child> {
    let rdp_file = write_rdp_file(bee, port, rdp_dir)?;
    remember_bee_address(bee.host);
    let exe = mstsc_path(general);
    Command::new(&exe)
        .arg(&rdp_file)
        .spawn()
        .with_context(|| format!("cannot start {}", exe.display()))
}

/// Visible top-level windows showing the bee at `host`: those of the mstsc
/// process `pid` if we started it, otherwise any window whose title starts
/// with the address ("127.0.0.2 - Remote Desktop Connection", in any
/// language), e.g. opened before Queenbee restarted.
fn session_windows(pid: Option<u32>, host: Ipv4Addr) -> Vec<HWND> {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };
    use windows::core::BOOL;

    struct Search {
        pid: Option<u32>,
        title: String,
        found: Vec<HWND>,
    }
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
                    let len = GetWindowTextW(window, &mut buffer) as usize;
                    String::from_utf16_lossy(&buffer[..len]).starts_with(&search.title)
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
        title: format!("{host} - "),
        found: Vec::new(),
    };
    // SAFETY: the callback only uses `search` during the call.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut search as *mut Search as isize));
    }
    search.found
}

/// Is there a window showing the bee at `host`?
pub fn has_window(pid: Option<u32>, host: Ipv4Addr) -> bool {
    !session_windows(pid, host).is_empty()
}

/// Keeps the new mstsc window `pid` minimized without taking the focus,
/// for its first 30 seconds (in case mstsc ignores `winposstr`). Runs in
/// the background.
pub fn keep_minimized(pid: u32, host: Ipv4Addr) {
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_SHOWMINNOACTIVE, ShowWindow};
    std::thread::spawn(move || {
        for _ in 0..150 {
            for window in session_windows(Some(pid), host) {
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

/// How to show a session window.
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

/// Brings the window showing the bee at `host` back on screen, in front
/// (`Show::Minimized` does nothing). Returns `false` if there is none.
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

/// Takes the taskbar buttons of the bee's minimized session windows away
/// (`hide`), or puts them back. A minimized window without a button is
/// out of sight but unchanged: the session keeps drawing, the macro keeps
/// seeing. Windows may add a button back (Explorer restarting…): Queenbee
/// calls this again every 2 seconds.
pub fn taskbar_buttons(pid: Option<u32>, host: Ipv4Addr, hide: bool) {
    use windows::Win32::UI::WindowsAndMessaging::IsIconic;
    let windows: Vec<HWND> = session_windows(pid, host)
        .into_iter()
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

/// Calls `f` with the taskbar's COM interface (ITaskbarList), if Windows
/// gives it.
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
}
