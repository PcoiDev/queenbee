//! Keeps a bee's session as light as possible: it should only run Roblox
//! and its macro. Called by the agent (as the bee, inside its session) each
//! time the session opens, so no admin rights are needed: everything here
//! is the bee's own settings (`HKEY_CURRENT_USER`) and its own programs.
//!
//! Only for accounts Queenbee created (`Plan::light_session`): an existing
//! account you added may be one you also use yourself.
//!
//! What it does:
//! 1. turns off what Windows runs in the background for this account
//!    (background apps, tips and suggestions, transparency, animations);
//! 2. removes the programs this account starts at logon (OneDrive, Edge,
//!    Teams…: they install themselves for every new account);
//! 3. closes those programs if they are already running in this session.

use windows::Win32::System::Registry::HKEY_CURRENT_USER;

use crate::{jobs, registry};

const CURRENT_VERSION: &str = r"Software\Microsoft\Windows\CurrentVersion";

/// `(key under CurrentVersion, value, data)`: Windows settings of this account.
const SETTINGS: [(&str, &str, u32); 10] = [
    // Store apps may not run in the background.
    ("BackgroundAccessApplications", "GlobalUserDisabled", 1),
    // Windows visual effects: "Adjust for best performance".
    (r"Explorer\VisualEffects", "VisualFXSetting", 2),
    // No transparency in the taskbar and Start menu.
    (r"Themes\Personalize", "EnableTransparency", 0),
    // No tips, suggested apps or "Get even more out of Windows" screens.
    ("ContentDeliveryManager", "SilentInstalledAppsEnabled", 0),
    ("ContentDeliveryManager", "SystemPaneSuggestionsEnabled", 0),
    ("ContentDeliveryManager", "SoftLandingEnabled", 0),
    (
        "ContentDeliveryManager",
        "SubscribedContent-338389Enabled",
        0,
    ),
    ("UserProfileEngagement", "ScoobeSystemSettingEnabled", 0),
    // No web results in the Start menu search.
    ("Search", "BingSearchEnabled", 0),
    // No "tailored experiences" built from diagnostic data.
    ("Privacy", "TailoredExperiencesWithDiagnosticDataEnabled", 0),
];

/// Programs that have nothing to do in a bee session.
const EXTRAS: [&str; 8] = [
    "OneDrive.exe",
    "OneDriveSetup.exe",
    "msedge.exe",
    "ms-teams.exe",
    "Teams.exe",
    "PhoneExperienceHost.exe",
    "Widgets.exe",
    "Copilot.exe",
];

/// Applies everything above. Never fails: each step is best effort.
/// Returns a short summary for the agent's status.
pub fn lighten_session() -> String {
    for (key, value, data) in SETTINGS {
        let _ = registry::write_dword(
            HKEY_CURRENT_USER,
            &format!(r"{CURRENT_VERSION}\{key}"),
            value,
            data,
        );
    }

    // Programs started at logon. Queenbee's own agent is a scheduled task,
    // not in this list; still, never remove anything that looks like it.
    let run_key = format!(r"{CURRENT_VERSION}\Run");
    let mut removed = 0;
    for name in registry::value_names(HKEY_CURRENT_USER, &run_key) {
        if name.to_lowercase().contains("queenbee") {
            continue;
        }
        if registry::delete_value(HKEY_CURRENT_USER, &run_key, &name).is_ok() {
            removed += 1;
        }
    }

    let closed = jobs::close_here(&EXTRAS);
    match (removed, closed) {
        (0, 0) => "Session is light.".into(),
        _ => format!("Session lightened: {removed} startup program(s) removed, {closed} closed."),
    }
}
