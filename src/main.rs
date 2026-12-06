//! main.rs starts Queenbee and picks which of its three roles this process
//! plays, based on the first command-line argument. Queenbee runs Bee Swarm
//! Simulator macros in local Remote Desktop sessions, one hidden Windows
//! account per bee, and the same executable is used in all of these places:
//! - `queenbee.exe`            : the window you use (normal rights);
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
//! - `admin`       : Windows accounts (create, rename, delete) and other
//!   tasks that need admin rights
//! - `agent`       : the in-session macro starter
//! - `jobs`        : process groups with a memory limit (macro + Roblox)
//! - `sessions`    : which bee sessions are open
//! - `light`       : keeps a bee session down to Roblox and its macro
//! - `lowram`      : Roblox at its lowest graphics for "Low RAM" bees
//! - `live`        : the small live picture of a bee's screen
//! - `macroview`   : a bee's Revolution Macro windows, shown and used from
//!   Queenbee (pictures one way, mouse and keyboard events the other)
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
mod hotkey;
mod jobs;
mod light;
mod live;
mod lowram;
mod macroview;
mod rdp;
mod rdpwrapkit;
mod registry;
mod revolution;
mod schedule;
mod sessions;
mod shared;
mod shell;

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
            if let Err(e) = agent::run() {
                eprintln!("agent: {e:#}");
            }
            return Ok(());
        }
        Some("--admin") => std::process::exit(admin::run(&args[1..])),
        _ => {}
    }

    // Debug previews drawn off-screen (`QUEENBEE_SNAPSHOT`) leave this PC
    // alone: they must not replace the bees' agent with a debug build.
    #[cfg(debug_assertions)]
    let preview = std::env::var_os("QUEENBEE_SNAPSHOT").is_some();
    #[cfg(not(debug_assertions))]
    let preview = false;
    if !preview {
        prepare_this_pc();
    }

    // A fixed-size window (720 x 520, see `ui/app.slint`).
    app::run()
}

/// prepare_this_pc applies the per-user settings the bees need at every start
/// of the window, without admin rights. Both steps are best effort: a failed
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
    // Keep the agent copy (started in the bee sessions) up to date. A copy
    // that fails because a running agent holds the file is skipped quietly
    // by `copy_if_changed`; the next start tries again.
    if let Err(e) = shared::install_agent() {
        eprintln!("cannot update the agent: {e:#}");
    }
}
