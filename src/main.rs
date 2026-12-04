//! Queenbee: orchestrates the RDP sessions in which the Bee Swarm Simulator
//! macros run.
//!
//! The same program has three roles, chosen by its command line:
//! - `queenbee.exe`            : the window you use (normal rights);
//! - `queenbee.exe --agent`    : runs hidden inside each bee session and
//!   starts / watches its macro (see `agent.rs`);
//! - `queenbee.exe --admin …`  : short admin task, started with the UAC
//!   prompt when needed (see `admin.rs`).
//!
//! Modules:
//! - `config`      : Queenbee settings (bees, Roblox accounts, paths), TOML
//! - `shared`      : `C:\ProgramData\Queenbee`, shared with the bee sessions
//! - `admin`       : Windows accounts (create / delete), admin rights only
//! - `agent`       : the in-session macro starter
//! - `jobs`        : process groups with a memory limit (macro + Roblox)
//! - `sessions`    : which bee sessions are open
//! - `light`       : keeps a bee session down to Roblox and its macro
//! - `natro`, `ini`: each bee's Natro copy (fixed for several sessions) and
//!   live editing of its settings
//! - `credentials` : Windows passwords in the Credential Manager
//! - `rdp`         : `.rdp` file generation and mstsc launch
//! - `rdpwrapkit`  : RDPWrapKit detection and installation
//! - `registry`    : registry helpers
//! - `shell`       : opening URLs, running a program as administrator
//! - `app`         : the interface: its logic here, its look in `ui/*.slint`
//!   (Slint, Windows 11 Fluent style, compiled by `build.rs`)

// In release builds, don't open a console window next to the app.
// In debug builds we keep it to see error messages and `println!`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod admin;
mod agent;
mod app;
mod config;
mod credentials;
mod ini;
mod jobs;
mod light;
mod live;
mod lowram;
mod natro;
mod rdp;
mod rdpwrapkit;
mod registry;
mod revolution;
mod sessions;
mod shared;
mod shell;

use windows::Win32::System::Registry::HKEY_CURRENT_USER;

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

/// Small things checked at every start (no admin rights needed).
fn prepare_this_pc() {
    // A minimized Remote Desktop window normally stops drawing the session,
    // which blinds the macros. 2 = keep drawing it.
    let _ = registry::write_dword(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Terminal Server Client",
        "RemoteDesktop_SuppressWhenMinimized",
        2,
    );
    // Keep the agent copy (started in the bee sessions) up to date.
    if let Err(e) = shared::install_agent() {
        eprintln!("cannot update the agent: {e:#}");
    }
}
