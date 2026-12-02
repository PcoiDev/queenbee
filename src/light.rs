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
//!    (background apps, tips and suggestions, Game Bar, transparency,
//!    animations) and hides Copilot, widgets and the search box;
//! 2. removes the programs this account starts at logon (OneDrive, Edge,
//!    Teams…: they install themselves for every new account);
//! 3. closes those programs if they are already running in this session;
//! 4. uninstalls, for this account only, the Windows apps a bee never uses
//!    (Copilot, Teams, Outlook, news, Xbox…): see [`APPS`] and [`remove_apps`].

use windows::Win32::System::Registry::HKEY_CURRENT_USER;

use crate::{jobs, registry};

const CURRENT_VERSION: &str = r"Software\Microsoft\Windows\CurrentVersion";

/// `(key under CurrentVersion, value, data)`: Windows settings of this account.
const SETTINGS: [(&str, &str, u32); 15] = [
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
    // No Game Bar recording.
    ("GameDVR", "AppCaptureEnabled", 0),
    // Taskbar: no Copilot button, widgets, chat or search box.
    (r"Explorer\Advanced", "ShowCopilotButton", 0),
    (r"Explorer\Advanced", "TaskbarDa", 0),
    (r"Explorer\Advanced", "TaskbarMn", 0),
    ("Search", "SearchboxTaskbarMode", 0),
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

/// Windows apps removed for this account (PowerShell `-Name` patterns).
const APPS: [&str; 33] = [
    "*Copilot*",
    "MSTeams",
    "MicrosoftTeams",
    "Microsoft.OutlookForWindows",
    "microsoft.windowscommunicationsapps",
    "Microsoft.BingNews",
    "Microsoft.BingWeather",
    "Microsoft.BingSearch",
    "Microsoft.GamingApp",
    "Microsoft.XboxApp",
    "Microsoft.XboxGamingOverlay",
    "Microsoft.Xbox.TCUI",
    "Microsoft.XboxSpeechToTextOverlay",
    "Microsoft.WindowsFeedbackHub",
    "Microsoft.GetHelp",
    "Microsoft.Getstarted",
    "Microsoft.MicrosoftSolitaireCollection",
    "Microsoft.MicrosoftOfficeHub",
    "Microsoft.People",
    "Microsoft.PowerAutomateDesktop",
    "Microsoft.Todos",
    "Microsoft.YourPhone",
    "MicrosoftWindows.CrossDevice",
    "Microsoft.ZuneMusic",
    "Microsoft.ZuneVideo",
    "Clipchamp.Clipchamp",
    "Microsoft.MicrosoftStickyNotes",
    "Microsoft.WindowsMaps",
    "MicrosoftCorporationII.QuickAssist",
    "Microsoft.549981C3F5F10",
    "Microsoft.Windows.DevHome",
    "Microsoft.MixedReality.Portal",
    "Microsoft.SkypeApp",
];

/// Uninstalls [`APPS`] for this account only (no admin rights; the PC and
/// your account are untouched). Slow (up to a minute): call it from a
/// thread. Done once per bee: a marker file stops later sessions from
/// starting PowerShell again.
pub fn remove_apps() {
    use std::os::windows::process::CommandExt;
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let marker = std::path::Path::new(&local).join("Queenbee-apps-removed");
    if marker.exists() {
        return;
    }
    let names = APPS.map(|n| format!("'{n}'")).join(",");
    let script = format!(
        "foreach($n in {names}){{Get-AppxPackage -Name $n | Remove-AppxPackage -ErrorAction SilentlyContinue}}"
    );
    let done = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .status()
        .is_ok_and(|s| s.success());
    if done {
        let _ = std::fs::write(marker, "");
    }
}

/// Puts a "Queenbee Drop" shortcut on this account's desktop: the folder
/// shared with your PC and the other bees (see `shared::drop_dir`).
pub fn drop_shortcut() {
    let Some(profile) = std::env::var_os("USERPROFILE") else {
        return;
    };
    let folder = crate::shared::drop_dir().to_string_lossy().replace('\\', "/");
    let _ = std::fs::write(
        std::path::Path::new(&profile).join(r"Desktop\Queenbee Drop.url"),
        format!("[InternetShortcut]\r\nURL=file:///{folder}\r\n"),
    );
}
