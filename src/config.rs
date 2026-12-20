//! config.rs defines Queenbee's settings and reads and writes them in
//! `%APPDATA%\Queenbee\queenbee.toml`. The TOML text is turned into the
//! `Config` structure, checked by rules that TOML alone cannot express, and
//! saved back through a temporary file.
//!
//! The file is managed by the app (Settings dialogs): you never need to edit
//! it by hand. It describes the "bees": one bee = one local Windows account
//! that runs in its own RDP session, plus the Roblox account and the macro
//! used there.
//!
//! Security rules (see the project brief):
//! - no Windows password in this file: they live in the Windows Credential
//!   Manager (see `credentials.rs`);
//! - no Roblox password or cookie, ever.

use std::collections::{BTreeMap, HashSet};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

// Where the configuration lives: `app_dir` and `config_path` join these names
// to `%APPDATA%` unless `QUEENBEE_CONFIG` points somewhere else.

/// Name of the folder created in `%APPDATA%`.
const APP_DIR_NAME: &str = "Queenbee";
/// Name of the configuration file inside that folder.
const CONFIG_FILE_NAME: &str = "queenbee.toml";

/// Root of the TOML file. `Config::default()` is the empty configuration
/// used when the file does not exist yet.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)] // a typo in a key becomes an error instead of being ignored
pub struct Config {
    #[serde(default)]
    pub general: General, // `[general]` table
    #[serde(default)]
    pub bees: Vec<Bee>, // one `[[bees]]` table per bee
}

/// Settings shared by every bee. Options left at their default value are not
/// written to the file (`skip_serializing_if`), and a missing key reads as
/// that default, so the saved file only lists what you changed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct General {
    /// Custom path to mstsc.exe. `None` = use the one in
    /// `%SystemRoot%\System32` (see `rdp.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mstsc_path: Option<PathBuf>,
    /// Legacy key of older files: read and ignored, never written back.
    #[serde(default, skip_serializing)]
    #[allow(dead_code)]
    natro_folder: Option<PathBuf>,
    /// Path to RevolutionMacro.exe, prepared for each Revolution bee by
    /// `revolution::prepare_bee`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revolution_exe: Option<PathBuf>,
    /// Don't warn before opening or closing a bee session while your own
    /// Roblox or Discord runs (the PC freezes for about a second then).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_session_warning: bool,
    /// Light, dark, or follow Windows.
    #[serde(default, skip_serializing_if = "ThemeChoice::is_default")]
    pub theme: ThemeChoice,
    /// Close Queenbee without asking first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_close_confirm: bool,
    /// Stop every bee (macros and sessions) when Queenbee closes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stop_bees_on_close: bool,
    /// Legacy key of older files (Start all without the macros): read and
    /// ignored, never written back. Each bee's `start_macro` decides now.
    #[serde(default, skip_serializing)]
    #[allow(dead_code)]
    start_all_without_macros: bool,
    /// Keep the minimized session windows in the taskbar (by default they
    /// leave it: open them from Queenbee).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub session_windows_in_taskbar: bool,
    /// Quit when the window closes, instead of keeping running next to the
    /// clock (Settings > General > Keep running next to the clock off).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quit_on_close: bool,
    /// Let Windows sleep while sessions are on (Settings > General > Keep the
    /// PC awake off). By default Queenbee keeps it awake, since a sleeping
    /// PC stops every macro.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_sleep: bool,
    /// Show the window when Windows opens Queenbee at sign-in (Settings >
    /// Startup > Open minimized off); by default it opens minimized.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub show_window_at_startup: bool,
    /// Keep a session open when you close its Remote Desktop window ("Closing
    /// a session's window stops it" off, in Settings > General). By default
    /// closing the window signs the session out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_session_on_window_close: bool,
    /// Do Start all as soon as Queenbee opens (Settings > Startup > Start
    /// every session on launch).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub start_all_on_open: bool,
    /// Notifications that come back every so often (Automation > Reminders).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reminders: Vec<Reminder>,
    /// Which alerts are on and where they go (Automation > Alerts).
    #[serde(default, skip_serializing_if = "AlertSettings::is_default")]
    pub alerts: AlertSettings,
    /// When the sessions start and stop by themselves (Automation > Schedule).
    #[serde(default, skip_serializing_if = "Schedule::is_default")]
    pub schedule: Schedule,
}

/// Reminder is one notification that comes back every `every` minutes,
/// counted from `since` (a boost to use, Puffshrooms, a Mondo Chick):
/// it rings at `since`, `since + every`, `since + 2 × every`… and goes where
/// `to` says. `reminders.rs` decides when.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reminder {
    /// What it reminds of, the notification's title.
    pub name: String,
    /// Minutes between two rings, at least 1.
    pub every: u32,
    /// Show `every` in hours (it is then a whole number of hours).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_hours: bool,
    /// The first ring, as `schedule::Moment` minutes (local time).
    pub since: i64,
    /// Rings; off keeps it in the list, silent.
    #[serde(default = "default_true")]
    pub on: bool,
    /// Where it shows up.
    #[serde(default, skip_serializing_if = "ReminderTarget::is_default")]
    pub to: ReminderTarget,
}

/// ReminderTarget is where a reminder shows up, written in lowercase in the
/// TOML file. It doesn't depend on where the alerts go, but Discord needs
/// the webhook of Automation > Discord.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReminderTarget {
    /// A Windows notification only.
    Windows,
    /// A Discord message only.
    Discord,
    /// Both.
    #[default]
    Both,
}

impl ReminderTarget {
    /// Every choice, in the order of the window's buttons.
    pub const ALL: [Self; 3] = [Self::Windows, Self::Discord, Self::Both];

    /// Reports whether this is `Both`, so serde can leave it out of the file.
    fn is_default(&self) -> bool {
        *self == Self::Both
    }

    /// Reports whether the reminder shows a Windows notification.
    pub fn windows(self) -> bool {
        self != Self::Discord
    }

    /// Reports whether the reminder is posted to Discord.
    pub fn discord(self) -> bool {
        self != Self::Windows
    }
}

/// AlertSettings says which alerts `alerts.rs` sends and where. Each alert
/// has its own default (`alerts::Kind::default_on`): `choices` keeps only
/// the ones you changed, by their `alerts::Kind::key`, so a new kind of
/// alert in a later version starts at its default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlertSettings {
    /// Show alerts as Windows notifications.
    #[serde(default = "default_true")]
    pub windows: bool,
    /// Post alerts to Discord too, once there is a webhook.
    #[serde(default = "default_true", skip_serializing_if = "Clone::clone")]
    pub discord: bool,
    /// Discord webhook URL of Automation > Discord, used by the alerts and the
    /// reminders ("" = none).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub discord_webhook: String,
    /// The Discord account every message mentions, as typed ("" = nobody);
    /// `alerts::mention_id` reads the user ID in it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub discord_mention: String,
    /// Alerts turned on or off by you, by key; the others use their default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub choices: BTreeMap<String, bool>,
    /// Whether Queenbee also fixes what an alert reports (restarts Roblox,
    /// reopens the session…), by key, where you changed it; the others use
    /// their default (`alerts::Kind::fixes`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fixes: BTreeMap<String, bool>,
}

impl Default for AlertSettings {
    /// Windows notifications on, no webhook, every alert at its default.
    fn default() -> Self {
        Self {
            windows: true,
            discord: true,
            discord_webhook: String::new(),
            discord_mention: String::new(),
            choices: BTreeMap::new(),
            fixes: BTreeMap::new(),
        }
    }
}

impl AlertSettings {
    /// Reports whether nothing was changed, so the file leaves the table out.
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Schedule turns the sessions that follow it (`Bee::follow_schedule`) on
/// and off at set times, on the days ticked; `schedule.rs` decides when.
/// Times are minutes after midnight, local time. A stop time at or before
/// the start time is the next morning's: 22:00 to 08:00 runs overnight, and
/// the day ticked is the day it starts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    /// Start the sessions at `start`.
    #[serde(default)]
    pub start_on: bool,
    /// Start time, minutes after midnight.
    #[serde(default = "default_schedule_start")]
    pub start: u16,
    /// Stop the sessions at `stop`.
    #[serde(default)]
    pub stop_on: bool,
    /// Stop time, minutes after midnight.
    #[serde(default = "default_schedule_stop")]
    pub stop: u16,
    /// Shut the PC down once every session is closed after the stop time
    /// (only with `stop_on`).
    #[serde(default)]
    pub shutdown: bool,
    /// Days it runs, Monday first.
    #[serde(default = "every_day")]
    pub days: [bool; 7],
}

impl Default for Schedule {
    /// Off, set to 22:00 to 08:00 every day for when you turn it on.
    fn default() -> Self {
        Self {
            start_on: false,
            start: default_schedule_start(),
            stop_on: false,
            stop: default_schedule_stop(),
            shutdown: false,
            days: every_day(),
        }
    }
}

impl Schedule {
    /// Reports whether nothing was changed, so the file leaves the table out.
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Default start time of the schedule: 22:00, in minutes.
fn default_schedule_start() -> u16 {
    22 * 60
}

/// Default stop time of the schedule: 08:00, in minutes.
fn default_schedule_stop() -> u16 {
    8 * 60
}

/// Every day ticked, the default days of the schedule.
fn every_day() -> [bool; 7] {
    [true; 7]
}

/// Look of the window, written in lowercase in the TOML file ("system",
/// "light" or "dark").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// Same as Windows.
    #[default]
    System,
    /// Always the light theme.
    Light,
    /// Always the dark theme.
    Dark,
}

impl ThemeChoice {
    /// Reports whether this is `System`, so serde can leave it out of the file.
    fn is_default(&self) -> bool {
        *self == Self::System
    }
}

/// A bee: a Windows account dedicated to a bot and its RDP session.
/// `windows_user` and `host` are required in the file; the other fields
/// take the same defaults as `Bee::new` when they are missing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bee {
    /// Name of the local Windows account (e.g. "bot1").
    pub windows_user: String,
    /// Loopback address used to connect to this bee.
    ///
    /// Why one address per bee? Saved RDP credentials are keyed by the
    /// target ("TERMSRV/127.0.0.2"). If all bees used 127.0.0.2, they would
    /// share a single saved password. Any 127.x.x.x address reaches the local
    /// machine, so giving each bee its own address solves the problem.
    pub host: Ipv4Addr,
    /// Session width in pixels.
    #[serde(default = "default_width")]
    pub width: u32,
    /// Session height in pixels.
    #[serde(default = "default_height")]
    pub height: u32,
    /// Open the macro (Revolution) as soon as the session opens
    /// ("Open Revolution at startup").
    #[serde(default = "default_true")]
    pub start_macro: bool,
    /// Once the macro opened at startup has loaded, press its Start key so
    /// it gathers at once ("Start macro when opened"). Only used while
    /// `start_macro` is on.
    #[serde(default = "default_true")]
    pub start_gathering: bool,
    /// Legacy key of older files ("Open Bee Swarm"): read and ignored,
    /// never written back. Revolution opens the game itself.
    #[serde(default, skip_serializing)]
    #[allow(dead_code)]
    open_roblox: bool,
    /// Roblox account played in this session.
    #[serde(default)]
    pub roblox: RobloxAccount,
    /// Most memory the macro and Roblox may use together, in MB (0 = no
    /// limit). A hard cap: Windows refuses them anything above it.
    #[serde(default = "default_memory_limit")]
    pub memory_limit_mb: u32,
    /// The Windows account was created by Queenbee (so deleting the bee may
    /// delete the account). `false` for an existing account you added.
    /// Only managed accounts get a light session (`shared::write_plan`) and a
    /// new random password when renamed (`app.rs`).
    #[serde(default)]
    pub managed: bool,
    /// Low RAM mode: Roblox at its lowest graphics, unused memory given back
    /// every minute (see `lowram.rs`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub low_ram: bool,
    /// Most frames per second Roblox draws in this session (0 = Roblox's
    /// own setting). The agent writes it into Roblox's settings before
    /// Roblox starts (see `lowram::cap_fps`).
    #[serde(default = "default_fps_cap")]
    pub fps_cap: u32,
    /// The schedule starts and stops this session (Automation > Schedule).
    #[serde(default = "default_true", skip_serializing_if = "Clone::clone")]
    pub follow_schedule: bool,
}

/// Roblox account associated with a bee, plus the macro it plays with.
/// Informative only: Queenbee never logs into Roblox itself.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RobloxAccount {
    #[serde(default)]
    pub username: String, // Roblox name shown in the app, may be empty
    /// Legacy key of older files (`macro = "natro"`): read and ignored,
    /// never written back. Every bee runs Revolution Macro.
    #[serde(default, rename = "macro", skip_serializing)]
    #[allow(dead_code)]
    legacy_macro: Option<String>,
    /// Free text kept in the file. No code in Queenbee reads or shows it.
    #[serde(default)]
    pub notes: String,
}

/// Resolutions offered in the interface, as (width, height) in pixels.
pub const RESOLUTIONS: [(u32, u32); 5] = [
    (1280, 720),
    (1366, 768),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
];

/// FPS caps offered in the interface, in its order; 0 leaves Roblox's own
/// setting alone. A bee needs few frames: fewer frames free CPU and GPU for
/// the other bees.
pub const FPS_CAPS: [u32; 5] = [0, 15, 30, 60, 120];

/// Default FPS cap of a bee (see `FPS_CAPS`), for new bees and missing keys.
fn default_fps_cap() -> u32 {
    30
}

/// DEFAULT_RESOLUTION is the session size of a new bee, in pixels. It is
/// the size both macros are made for, and Revolution's own default
/// (`virtualMonitorResolution`). At 1280x720 the Roblox window came out
/// larger than the screen and its size changed between runs, so Revolution
/// found its interface at the wrong height and clicked in the wrong places.
pub const DEFAULT_RESOLUTION: (u32, u32) = (1920, 1080);

/// Default session width in pixels, for new bees and missing keys.
fn default_width() -> u32 {
    DEFAULT_RESOLUTION.0
}

/// Default session height in pixels, for new bees and missing keys.
fn default_height() -> u32 {
    DEFAULT_RESOLUTION.1
}

// Memory limits of a bee, in MB. The app passes both to the interface, and
// `Config::validate` refuses any limit between 0 and the minimum.

/// Enough for Bee Swarm Simulator and its macro with some margin. With
/// 4 GB, Revolution Macro and Roblox together ran out of memory every 10 to
/// 30 minutes (Revolution's logs: "Failed to allocate memory").
pub const DEFAULT_MEMORY_LIMIT_MB: u32 = 6144;
/// Below this, Roblox can't even start.
pub const MIN_MEMORY_LIMIT_MB: u32 = 1024;

/// Default memory limit for serde, which needs a function, not a constant.
fn default_memory_limit() -> u32 {
    DEFAULT_MEMORY_LIMIT_MB
}

/// Returns `true`, the serde default of `Bee::start_macro`.
fn default_true() -> bool {
    true
}

impl Bee {
    /// A new bee with default settings: 1920x1080, macro started at logon,
    /// default memory limit. `managed` starts `false`; the
    /// caller sets it for an account Queenbee creates.
    pub fn new(windows_user: String, host: Ipv4Addr) -> Self {
        Self {
            windows_user,
            host,
            width: default_width(),
            height: default_height(),
            start_macro: true,
            start_gathering: true,
            open_roblox: false,
            roblox: RobloxAccount::default(),
            memory_limit_mb: default_memory_limit(),
            managed: false,
            low_ram: false,
            fps_cap: default_fps_cap(),
            follow_schedule: true,
        }
    }
}

impl Config {
    /// Parses and validates a configuration from TOML text. Fails on a TOML
    /// syntax error, an unknown key, or a rule checked by `validate`.
    pub fn from_toml(text: &str) -> anyhow::Result<Self> {
        let config: Config = toml::from_str(text)?;
        config.validate()?;
        Ok(config)
    }

    /// Loads the configuration from `path`; an absent file means "no bees yet"
    /// and gives the default configuration. A file that exists but cannot be
    /// read or is invalid is an error naming the path.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        Self::from_toml(&text).with_context(|| format!("invalid configuration: {}", path.display()))
    }

    /// Writes the configuration to `path`.
    ///
    /// We write a temporary file and then rename it: if the PC crashes in the
    /// middle, the old file is still intact instead of half-written.
    ///
    /// The configuration is validated first, so an invalid one is never
    /// written. The parent folder is created if needed, and a header line
    /// reminds anyone opening the file that the app manages it.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        self.validate()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("cannot create {}", dir.display()))?;
        }
        let header = "# Queenbee settings. Managed by the app: change them from Queenbee.\n\n";
        let text = format!("{header}{}", toml::to_string_pretty(self)?);
        let temp = path.with_extension("toml.tmp");
        std::fs::write(&temp, text).with_context(|| format!("cannot write {}", temp.display()))?;
        std::fs::rename(&temp, path)
            .with_context(|| format!("cannot replace {}", path.display()))?;
        Ok(())
    }

    /// Returns the bee using the Windows account `user` (case-insensitive),
    /// or `None` when no bee uses it.
    pub fn bee(&self, user: &str) -> Option<&Bee> {
        self.bees
            .iter()
            .find(|bee| bee.windows_user.eq_ignore_ascii_case(user))
    }

    /// Returns the first loopback address not used by a bee yet (127.0.0.2,
    /// .3, …, up to 127.0.0.254). When all 253 are taken it returns
    /// 127.0.1.2 without checking it, and saving fails if that one is used too.
    pub fn next_free_host(&self) -> Ipv4Addr {
        (2..=254)
            .map(|last| Ipv4Addr::new(127, 0, 0, last))
            .find(|host| self.bees.iter().all(|bee| bee.host != *host))
            // Fallback for more than 253 bees: any 127.x.x.x address reaches
            // this PC, so the next range still works for Remote Desktop.
            .unwrap_or(Ipv4Addr::new(127, 0, 1, 2))
    }

    /// Returns the first "botN" account name not used by a bee yet, starting
    /// at "bot1". It only checks the bees: a Windows account with that name may
    /// still exist, which the admin task reports when it creates the account.
    pub fn next_free_user(&self) -> String {
        (1..)
            .map(|n| format!("bot{n}"))
            .find(|name| self.bee(name).is_none())
            .unwrap_or_default()
    }

    /// Checks the rules that TOML alone cannot express: valid and unique
    /// account names, unique loopback addresses other than 127.0.0.1, a memory
    /// limit of 0 or at least the minimum, a resolution of at least
    /// 640x480, and schedule times within a day. Returns the first broken
    /// rule as an error.
    fn validate(&self) -> anyhow::Result<()> {
        let mut users = HashSet::new();
        let mut hosts = HashSet::new();

        for bee in &self.bees {
            validate_user_name(&bee.windows_user)?;
            // Windows account names are case-insensitive: "Bot1" == "bot1".
            if !users.insert(bee.windows_user.to_lowercase()) {
                bail!("the Windows account `{}` is used twice", bee.windows_user);
            }
            if !hosts.insert(bee.host) {
                bail!("the address `{}` is used by two sessions", bee.host);
            }
            if !bee.host.is_loopback() {
                bail!("`{}` is not a local address (127.x.x.x)", bee.host);
            }
            // Windows refuses RDP connections to 127.0.0.1 itself.
            if bee.host == Ipv4Addr::LOCALHOST {
                bail!("Windows refuses RDP to 127.0.0.1, use 127.0.0.2 or higher");
            }
            if bee.memory_limit_mb != 0 && bee.memory_limit_mb < MIN_MEMORY_LIMIT_MB {
                bail!(
                    "memory limit too small for `{}` (minimum {MIN_MEMORY_LIMIT_MB} MB)",
                    bee.windows_user
                );
            }
            // Smallest session size accepted for a bee.
            if bee.width < 640 || bee.height < 480 {
                bail!(
                    "resolution too small for `{}` (minimum 640x480)",
                    bee.windows_user
                );
            }
        }
        let schedule = &self.general.schedule;
        if schedule.start >= 24 * 60 || schedule.stop >= 24 * 60 {
            bail!("schedule times go from 0 to 1439 minutes (00:00 to 23:59)");
        }
        Ok(())
    }
}

/// Checks that `name` is a Windows account name Queenbee accepts: 1 to 20
/// ASCII letters, digits, `-`, `_` or `.`, not starting with `.`. Stricter
/// than Windows on purpose: the name ends up in folder names and in the
/// command line of the admin helper, which checks it again on its side.
pub fn validate_user_name(name: &str) -> anyhow::Result<()> {
    let valid_chars = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if name.is_empty() || name.len() > 20 || !valid_chars || name.starts_with('.') {
        bail!("account names use 1 to 20 letters, digits, '-', '_' or '.' (got `{name}`)");
    }
    Ok(())
}

/// Folder where Queenbee keeps its files: `%APPDATA%\Queenbee`. Fails only
/// when the `APPDATA` environment variable is missing; the folder itself is
/// not created here.
pub fn app_dir() -> anyhow::Result<PathBuf> {
    let appdata = std::env::var_os("APPDATA").context("APPDATA environment variable is missing")?;
    Ok(PathBuf::from(appdata).join(APP_DIR_NAME))
}

/// Full path of the configuration file.
///
/// The `QUEENBEE_CONFIG` environment variable can point to another file,
/// handy to try things without touching the real configuration.
pub fn config_path() -> anyhow::Result<PathBuf> {
    if let Some(custom) = std::env::var_os("QUEENBEE_CONFIG") {
        return Ok(PathBuf::from(custom));
    }
    Ok(app_dir()?.join(CONFIG_FILE_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parses a bee that only sets its account, address and Roblox table.
    /// The missing keys must take their defaults, and `macro = "revolution"`
    /// must select the Revolution Macro.
    #[test]
    fn parses_a_bee_with_defaults() {
        let config = Config::from_toml(
            r#"
            [[bees]]
            windows_user = "bot1"
            host = "127.0.0.2"
            [bees.roblox]
            username = "Alt1"
            macro = "revolution"
            "#,
        )
        .unwrap();
        let bee = &config.bees[0];
        assert_eq!(bee.width, 1920);
        assert_eq!(bee.memory_limit_mb, DEFAULT_MEMORY_LIMIT_MB);
        assert_eq!(bee.fps_cap, 30);
        assert!(bee.start_macro);
    }

    /// Files written when Natro Macro was supported still load, and the old
    /// keys are not written back.
    #[test]
    fn loads_legacy_natro_keys() {
        let config = Config::from_toml(
            r#"
            [general]
            natro_folder = 'C:/Natro'
            revolution_exe = 'C:/Rev/RevolutionMacro.exe'
            [[bees]]
            windows_user = "bot1"
            host = "127.0.0.2"
            [bees.roblox]
            macro = "natro"
            "#,
        )
        .unwrap();
        let text = toml::to_string(&config).unwrap();
        assert!(!text.contains("natro") && !text.contains("macro = \"")); // start_macro is fine
        assert!(text.contains("revolution_exe"));
    }

    /// A reminder written before `to` existed goes to both places, as it
    /// did, and a chosen place survives the file.
    #[test]
    fn reminders_keep_where_they_go() {
        let mut config = Config::from_toml(
            r#"
            [[general.reminders]]
            name = "Boost"
            every = 15
            since = 0
            "#,
        )
        .unwrap();
        assert_eq!(config.general.reminders[0].to, ReminderTarget::Both);
        assert!(!toml::to_string(&config).unwrap().contains("to = "));
        config.general.reminders[0].to = ReminderTarget::Discord;
        let text = toml::to_string(&config).unwrap();
        assert!(text.contains("to = \"discord\""));
        let loaded = Config::from_toml(&text).unwrap();
        assert_eq!(loaded.general.reminders[0].to, ReminderTarget::Discord);
    }

    /// Adds two bees with the "next free" helpers, saves them to a temporary
    /// file and loads them back. The second bee must be "bot2" on 127.0.0.3,
    /// and both bees must survive the round trip.
    #[test]
    fn save_then_load_gives_the_same_bees() {
        let mut config = Config::default();
        config
            .bees
            .push(Bee::new("bot1".into(), config.next_free_host()));
        config
            .bees
            .push(Bee::new(config.next_free_user(), config.next_free_host()));
        assert_eq!(config.bees[1].windows_user, "bot2");
        assert_eq!(config.bees[1].host, Ipv4Addr::new(127, 0, 0, 3));

        let path = std::env::temp_dir().join("queenbee-test-config.toml");
        config.save(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(loaded.bees.len(), 2);
        assert_eq!(loaded.bees[1].windows_user, "bot2");
    }

    /// Loads two bees sharing an address, then a bee on 127.0.0.1. Both must
    /// be refused: shared addresses would share one saved password, and
    /// Windows refuses Remote Desktop to 127.0.0.1.
    #[test]
    fn rejects_duplicate_hosts_and_localhost() {
        let duplicate = r#"
            [[bees]]
            windows_user = "bot1"
            host = "127.0.0.2"
            [[bees]]
            windows_user = "bot2"
            host = "127.0.0.2"
        "#;
        assert!(Config::from_toml(duplicate).is_err());

        let localhost = r#"
            [[bees]]
            windows_user = "bot1"
            host = "127.0.0.1"
        "#;
        assert!(Config::from_toml(localhost).is_err());
    }

    /// Checks valid names and names with spaces, quotes, `&`, a leading dot or
    /// more than 20 characters. The bad ones must be refused because the name
    /// goes into folder names and the admin helper's command line.
    #[test]
    fn rejects_bad_account_names() {
        assert!(validate_user_name("bot1").is_ok());
        assert!(validate_user_name("my-bee_2").is_ok());
        for bad in [
            "",
            "bot 1",
            "bot\"1",
            "a&b",
            ".hidden",
            "averyveryverylongname1",
        ] {
            assert!(validate_user_name(bad).is_err(), "{bad} should be refused");
        }
    }

    /// Loads a bee with the misspelled key `widht`. Loading must fail, so a
    /// typo in a hand-edited file is reported instead of silently ignored.
    #[test]
    fn rejects_unknown_keys() {
        let typo = r#"
            [[bees]]
            windows_user = "bot1"
            host = "127.0.0.2"
            widht = 800
        "#;
        assert!(Config::from_toml(typo).is_err());
    }
}
