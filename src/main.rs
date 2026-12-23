//! main.rs starts Queenbee and picks which of its three roles this process
//! plays, based on the first command-line argument. Queenbee runs Bee Swarm
//! Simulator macros in local Remote Desktop sessions, one hidden Windows
//! account per bee, and the same executable is used in all of these places:
//! - `queenbee.exe`            : the window you use (normal rights);
//!   `queenbee.exe --startup` is the same window, opened by Windows at
//!   sign-in (see `startup.rs`);
//! - `queenbee.exe --agent`    : runs hidden inside each bee session and
//!   starts and watches its macro (see `agent.rs`);
//! - `queenbee.exe --admin …`  : a short admin task, started through the UAC
//!   prompt when needed (see `admin.rs` and `shell.rs`).
//!
//! The window role also refreshes the agent copy in the shared folder at
//! every start, so the bee sessions always run the same build as the window.
//! The modules, by job:
//! - `config`      : Queenbee settings (bees, Roblox accounts, paths), TOML
//! - `shared`      : `C:\ProgramData\Queenbee`, shared with the bee sessions
//! - `alerts`      : alerts when a session needs you (Windows, Discord)
//! - `schedule`    : when the schedule starts and stops the sessions
//! - `startup`     : opening Queenbee when you sign in to Windows
//! - `update`      : newer Queenbee releases and their setup
//! - `tray`        : the icon next to the clock and its menu
//! - `admin`       : Windows accounts (create, rename, delete) and other
//!   tasks that need admin rights
//! - `agent`       : the in-session macro starter
//! - `handover`    : an agent giving its session to a newer one
//! - `jobs`        : process groups with a memory limit (macro + Roblox)
//! - `sessions`    : which bee sessions are open
//! - `light`       : keeps a bee session down to Roblox and its macro
//! - `lowram`      : Roblox at its lowest graphics for "Low RAM" bees
//! - `live`        : the small live picture of a bee's screen
//! - `macroview`   : a bee's Revolution Macro windows, shown and used from
//!   Queenbee (pictures one way, mouse and keyboard events the other)
//! - `robloxlog`   : Roblox disconnected from its game, from its log
//! - `revolution`  : copying Revolution Macro settings between your PC,
//!   the bees and saved exports
//! - `credentials` : Windows passwords in the Credential Manager
//! - `rdp`         : `.rdp` file generation, mstsc launch, session windows
//! - `rdpwrapkit`  : RDPWrapKit detection and installation
//! - `registry`    : registry helpers
//! - `shell`       : opening URLs, running a program as administrator
//! - `app`         : the interface: its logic in `app.rs`, its look in
//!   `ui/*.slint` (Slint, Windows 11 Fluent style, compiled by `build.rs`)

// In release builds, don't open a console window next to the app.
// In debug builds the console stays, to see error messages and `println!`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod admin;
mod agent;
mod alerts;
mod app;
mod config;
mod credentials;
mod handover;
mod hotkey;
mod jobs;
mod light;
mod live;
mod lowram;
mod macrolog;
mod macroview;
mod rdp;
mod rdpwrapkit;
mod registry;
mod reminders;
mod revolution;
mod robloxlog;
mod schedule;
mod sessions;
mod shared;
mod shell;
mod startup;
mod tray;
mod update;
mod viewer;

use windows::Win32::System::Registry::HKEY_CURRENT_USER;

/// main runs the role named by the first argument and returns when that role
/// ends. `--agent` runs the in-session agent, which returns at once when its
/// session already has one; its final error is only printed, and nobody sees
/// it in a release build without a console. `--admin` exits the process with the admin task's own exit
/// code. Anything else opens the window, after `prepare_this_pc`; the
/// returned error only comes from Slint failing to create or run the window.
fn main() -> Result<(), slint::PlatformError> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--agent") => {
            if let Err(e) = agent::run(&args[1..]) {
                eprintln!("agent: {e:#}");
            }
            return Ok(());
        }
        Some("--admin") => std::process::exit(admin::run(&args[1..])),
        _ => {}
    }

    // Debug previews, drawn off-screen (`QUEENBEE_SNAPSHOT`) or with made-up
    // bees (`QUEENBEE_DEMO`), leave this PC alone: they must not replace the
    // bees' agent with a debug build. They open next to a real Queenbee.
    #[cfg(debug_assertions)]
    let preview = ["QUEENBEE_SNAPSHOT", "QUEENBEE_DEMO"]
        .iter()
        .any(|name| std::env::var_os(name).is_some());
    #[cfg(not(debug_assertions))]
    let preview = false;
    if !preview {
        // One window only: a second Queenbee wouldn't see the session
        // windows the first one opened, and would open others, which take
        // the sessions from them. It brings the first one up instead.
        if another_window_runs() {
            // Through its icon's window, which also works while it is hidden
            // next to the clock; by its title for a Queenbee without one.
            if !tray::ask_running_to_show() {
                show_other_window();
            }
            return Ok(());
        }
        prepare_this_pc();
    }

    // A fixed-size window (720 x 520, see `ui/app.slint`).
    let opened_by = |arg: &str| args.first().is_some_and(|first| first == arg);
    app::run(opened_by(startup::ARG), opened_by(update::ARG))
}

/// WINDOW_MUTEX is held by the Queenbee window for as long as it runs.
/// "Local\" keeps it to this Windows session: the agents in the bee sessions
/// never take it, and another account signed in on the PC may have its own
/// Queenbee.
const WINDOW_MUTEX: windows::core::PCWSTR = windows::core::w!("Local\\Queenbee-window");

/// another_window_runs takes `WINDOW_MUTEX` and reports whether another
/// Queenbee window already held it. The mutex is never released: Windows
/// frees it when this process ends, which lets the next Queenbee open. When
/// it can't be made at all, Queenbee opens anyway.
fn another_window_runs() -> bool {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    // SAFETY: plain calls; GetLastError is read right after CreateMutexW,
    // which sets ERROR_ALREADY_EXISTS when it opened an existing mutex.
    unsafe {
        CreateMutexW(None, false, WINDOW_MUTEX).is_ok() && GetLastError() == ERROR_ALREADY_EXISTS
    }
}

/// show_other_window brings the window of the Queenbee already running up,
/// restored if it was minimized: the window titled "Queenbee" of another
/// queenbee.exe of this session. Nothing happens if it can't be found.
fn show_other_window() {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsIconic, SW_RESTORE,
        SetForegroundWindow, ShowWindow,
    };
    use windows::core::BOOL;

    struct Search {
        pids: Vec<u32>,       // the other queenbee.exe of this session
        found: Option<HWND>,  // their window
    }
    unsafe extern "system" fn each(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` points to the Search below, alive during
        // EnumWindows; the title buffer is big enough for GetWindowTextW.
        unsafe {
            let search = &mut *(search.0 as *mut Search);
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            let mut title = [0u16; 16];
            let len = GetWindowTextW(window, &mut title).max(0) as usize;
            if search.pids.contains(&pid) && String::from_utf16_lossy(&title[..len]) == "Queenbee"
            {
                search.found = Some(window);
                return BOOL(0); // found: stop
            }
        }
        BOOL(1)
    }
    let me = std::process::id();
    let (pids, _) = jobs::family_here("queenbee.exe", &[], &[]);
    let mut search = Search {
        pids: pids.into_iter().filter(|&pid| pid != me).collect(),
        found: None,
    };
    // SAFETY: the callback only uses `search` during the call; the window
    // calls are plain calls on a window handle.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut search as *mut Search as isize));
        if let Some(window) = search.found {
            if IsIconic(window).as_bool() {
                let _ = ShowWindow(window, SW_RESTORE);
            }
            let _ = SetForegroundWindow(window);
        }
    }
}

/// prepare_this_pc applies the per-user settings the bees need at every start
/// of the window, without admin rights. Every step is best effort: a failed
/// registry write is ignored and a failed agent copy is only printed, so the
/// window still opens.
fn prepare_this_pc() {
    // A minimized Remote Desktop window normally stops drawing the session,
    // which blinds the macros. 2 = keep drawing it.
    let _ = registry::write_dword(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Terminal Server Client",
        "RemoteDesktop_SuppressWhenMinimized",
        2,
    );
    // Keep the agent copy (started in the bee sessions) up to date: the
    // agents already running hand their session over to it.
    if let Err(e) = shared::install_agent() {
        eprintln!("cannot update the agent: {e:#}");
    }
    // Keep the startup entry on this copy of Queenbee, if it is on.
    startup::refresh();
}
