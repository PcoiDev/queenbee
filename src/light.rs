//! Keeps a bee's session as light as possible: it should only run Roblox
//! and its macro. Called by the agent (as the bee, inside its session) each
//! time the session opens, so no admin rights are needed: everything here
//! is the bee's own settings (`HKEY_CURRENT_USER`), its own programs and its
//! own copy of the Windows apps. Your account is never touched.
//!
//! Only for accounts Queenbee created (`Plan::light_session`): an existing
//! account you added may be one you also use yourself.
//!
//! What it does:
//! 1. turns off what Windows runs in the background for this account
//!    (background apps, tips and suggestions, Game Bar recording,
//!    transparency, animations) and hides Copilot, widgets and the search
//!    box from the taskbar;
//! 2. removes the programs this account starts at logon (OneDrive, Edge,
//!    Teams…: they install themselves for every new account), and turns off
//!    the Store apps that start with Windows;
//! 3. closes those programs if they are already running in this session;
//! 4. uninstalls, for this account only, the Windows apps a bee never uses
//!    (Copilot, Teams, Outlook, news, weather, Xbox app…): see [`APPS`].

use std::os::windows::process::CommandExt;
use std::process::Command;

use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::{jobs, registry};

const CURRENT_VERSION: &str = r"Software\Microsoft\Windows\CurrentVersion";

/// `(key under HKEY_CURRENT_USER, value, data)`: settings of this account.
const SETTINGS: [(&str, &str, u32); 18] = [
    // Store apps may not run in the background.
    (
        r"Software\Microsoft\Windows\CurrentVersion\BackgroundAccessApplications",
        "GlobalUserDisabled",
        1,
    ),
    // Windows visual effects: "Adjust for best performance".
    (
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\VisualEffects",
        "VisualFXSetting",
        2,
    ),
    // No transparency in the taskbar and Start menu.
    (
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "EnableTransparency",
        0,
    ),
    // No tips, suggested apps or "Get even more out of Windows" screens.
    (
        r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
        "SilentInstalledAppsEnabled",
        0,
    ),
    (
        r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
        "SystemPaneSuggestionsEnabled",
        0,
    ),
    (
        r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
        "SoftLandingEnabled",
        0,
    ),
    (
        r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
        "SubscribedContent-338389Enabled",
        0,
    ),
    (
        r"Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement",
        "ScoobeSystemSettingEnabled",
        0,
    ),
    // No web results in the Start menu search.
    (
        r"Software\Microsoft\Windows\CurrentVersion\Search",
        "BingSearchEnabled",
        0,
    ),
    // No "tailored experiences" built from diagnostic data.
    (
        r"Software\Microsoft\Windows\CurrentVersion\Privacy",
        "TailoredExperiencesWithDiagnosticDataEnabled",
        0,
    ),
    // Taskbar: no Copilot button, no widgets, no chat, no search box.
    (
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "ShowCopilotButton",
        0,
    ),
    (
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "TaskbarDa",
        0,
    ),
    (
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "TaskbarMn",
        0,
    ),
    (
        r"Software\Microsoft\Windows\CurrentVersion\Search",
        "SearchboxTaskbarMode",
        0,
    ),
    // No recommendations in the Start menu.
    (
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
        "Start_IrisRecommendations",
        0,
    ),
    // Game Bar doesn't record the game in the background (costs FPS).
    (
        r"Software\Microsoft\Windows\CurrentVersion\GameDVR",
        "AppCaptureEnabled",
        0,
    ),
    (r"System\GameConfigStore", "GameDVR_Enabled", 0),
    // No "Press Win+G to open Game Bar" pop-ups over the game.
    (r"Software\Microsoft\GameBar", "ShowStartupPanel", 0),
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

/// Windows apps uninstalled for the bee's account (never for yours, and
/// Windows keeps them for new accounts). Only apps a bee never needs:
/// the Store, the app installer, system libraries, Edge, Paint, Notepad,
/// Photos… stay.
const APPS: [&str; 29] = [
    "Microsoft.Copilot",
    "Microsoft.Windows.Ai.Copilot.Provider",
    "Microsoft.MicrosoftOfficeHub",          // "Microsoft 365 Copilot"
    "MicrosoftWindows.Client.WebExperience", // widgets
    "MSTeams",
    "MicrosoftTeams",
    "Microsoft.OutlookForWindows",
    "microsoft.windowscommunicationsapps", // old Mail and Calendar
    "Microsoft.BingNews",
    "Microsoft.BingWeather",
    "Microsoft.BingSearch",
    "Microsoft.GetHelp",
    "Microsoft.Getstarted", // Tips
    "Microsoft.MicrosoftSolitaireCollection",
    "Microsoft.MicrosoftStickyNotes",
    "Microsoft.People",
    "Microsoft.PowerAutomateDesktop",
    "Microsoft.Todos",
    "Microsoft.WindowsFeedbackHub",
    "Microsoft.WindowsMaps",
    "Microsoft.WindowsAlarms",
    "Microsoft.WindowsSoundRecorder",
    "Microsoft.ZuneMusic", // Media Player
    "Microsoft.ZuneVideo", // Films & TV
    "Microsoft.YourPhone", // Phone Link
    "Microsoft.Windows.DevHome",
    "Microsoft.GamingApp",         // Xbox app
    "Microsoft.XboxGamingOverlay", // Game Bar
    "Clipchamp.Clipchamp",
];

/// Applies steps 1 to 3 (quick). Never fails: each step is best effort.
/// Returns a short summary for the agent's status.
pub fn lighten_session() -> String {
    for (key, value, data) in SETTINGS {
        let _ = registry::write_dword(HKEY_CURRENT_USER, key, value, data);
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
    removed += disable_store_startup_tasks();

    let closed = jobs::close_here(&EXTRAS);
    match (removed, closed) {
        (0, 0) => "Session is light.".into(),
        _ => format!("Session lightened: {removed} startup program(s) removed, {closed} closed."),
    }
}

/// Store apps (Teams, Copilot…) start with Windows through "startup tasks",
/// not the Run key. Each has a `State` value: 2 = on, 1 = turned off by the
/// user (what Settings > Apps > Startup does). Returns how many it turned off.
fn disable_store_startup_tasks() -> usize {
    const APP_DATA: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";
    let mut count = 0;
    for package in registry::subkey_names(HKEY_CURRENT_USER, APP_DATA) {
        let package_key = format!(r"{APP_DATA}\{package}");
        for task in registry::subkey_names(HKEY_CURRENT_USER, &package_key) {
            let task_key = format!(r"{package_key}\{task}");
            if registry::read_dword(HKEY_CURRENT_USER, &task_key, "State") == Some(2)
                && registry::write_dword(HKEY_CURRENT_USER, &task_key, "State", 1).is_ok()
            {
                count += 1;
            }
        }
    }
    count
}

/// Step 4: uninstalls [`APPS`] for this account. Slow (PowerShell, a few
/// seconds per app): run it in a background thread. Returns how many apps
/// were removed (0 once they're all gone, so it's cheap the next times).
pub fn remove_apps() -> usize {
    let names = APPS
        .iter()
        .map(|name| format!("'{name}'"))
        .collect::<Vec<_>>()
        .join(",");
    // Get-AppxPackage without -AllUsers: only this account's apps. Prints
    // one line per app removed.
    let script = format!(
        "$names = @({names}); \
         Get-AppxPackage | Where-Object {{ $names -contains $_.Name }} | ForEach-Object {{ \
           try {{ Remove-AppxPackage -Package $_.PackageFullName -ErrorAction Stop; $_.Name }} catch {{}} \
         }}"
    );
    Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count()
        })
        .unwrap_or(0)
}
