//! Queenbee: orchestrates the RDP sessions in which the Bee Swarm Simulator
//! macros run.
//!
//! Modules:
//! - `config`      : TOML file (bees, Roblox accounts, paths)
//! - `credentials` : Windows passwords in the Credential Manager
//! - `rdp`         : `.rdp` file generation and mstsc launch
//! - `rdpwrapkit`  : RDPWrapKit detection and installation
//! - `registry`    : registry reading helpers
//! - `shell`       : opening URLs, running a program as administrator
//! - `theme`       : classic Windows look (native controls, like tkinter)
//! - `list_view`   : "details" list with column headers
//! - `app`         : egui interface

// In release builds, don't open a console window next to the app.
// In debug builds we keep it to see error messages and `println!`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod credentials;
mod list_view;
mod rdp;
mod rdpwrapkit;
mod registry;
mod shell;
mod theme;

use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Queenbee")
            .with_inner_size([900.0, 480.0])
            .with_min_inner_size([640.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Queenbee",
        options,
        Box::new(|creation_context| {
            // Classic Windows fonts and colors, applied once at startup.
            theme::install(&creation_context.egui_ctx);
            Ok(Box::new(app::QueenbeeApp::new()))
        }),
    )
}
