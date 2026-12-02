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
//! - `natro`, `ini`: live editing of Natro Macro settings
//! - `credentials` : Windows passwords in the Credential Manager
//! - `rdp`         : `.rdp` file generation and mstsc launch
//! - `rdpwrapkit`  : RDPWrapKit detection and installation
//! - `registry`    : registry helpers
//! - `shell`       : opening URLs, running a program as administrator
//! - `theme`, `list_view`, `app` : the interface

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
mod list_view;
mod natro;
mod rdp;
mod rdpwrapkit;
mod registry;
mod sessions;
mod shared;
mod shell;
mod theme;

use eframe::egui;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;

fn main() -> eframe::Result {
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

    prepare_this_pc();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Queenbee")
            .with_inner_size([1040.0, 640.0])
            .with_min_inner_size([760.0, 460.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Queenbee",
        options,
        Box::new(|creation_context| {
            // Fonts and colors, applied once at startup.
            theme::install(&creation_context.egui_ctx);
            Ok(Box::new(app::QueenbeeApp::new(&creation_context.egui_ctx)))
        }),
    )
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
