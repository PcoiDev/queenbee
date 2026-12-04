//! Queenbee settings, stored in `%APPDATA%\Queenbee\queenbee.toml`.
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

use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

/// Name of the folder created in `%APPDATA%`.
const APP_DIR_NAME: &str = "Queenbee";
/// Name of the configuration file inside that folder.
const CONFIG_FILE_NAME: &str = "queenbee.toml";

/// Root of the TOML file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)] // a typo in a key becomes an error instead of being ignored
pub struct Config {
    #[serde(default)]
    pub general: General,
    #[serde(default)]
    pub bees: Vec<Bee>,
}

/// Settings shared by every bee.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct General {
    /// Custom path to mstsc.exe. `None` = use the one in System32.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mstsc_path: Option<PathBuf>,
    /// Folder of a downloaded Natro Macro. Each bee gets its own copy of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub natro_folder: Option<PathBuf>,
    /// Path to RevolutionMacro.exe.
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
    /// Start all opens the sessions without starting the macros.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub start_all_without_macros: bool,
    /// Keep the minimized session windows in the taskbar (by default they
    /// leave it: open them from Queenbee).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub session_windows_in_taskbar: bool,
}

/// Look of the window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// Same as Windows.
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    fn is_default(&self) -> bool {
        *self == Self::System
    }
}

/// A bee: a Windows account dedicated to a bot and its RDP session.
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
    /// Start the macro as soon as the session opens.
    #[serde(default = "default_true")]
    pub start_macro: bool,
    /// Also open Bee Swarm Simulator in Roblox when the session opens
    /// (useful if the macro doesn't do it itself).
    #[serde(default)]
    pub open_roblox: bool,
    /// Roblox account played in this session.
    #[serde(default)]
    pub roblox: RobloxAccount,
    /// Most memory the macro and Roblox may use together, in MB (0 = no
    /// limit). A hard cap: Windows refuses them anything above it.
    #[serde(default = "default_memory_limit")]
    pub memory_limit_mb: u32,
    /// The Windows account was created by Queenbee (so deleting the bee may
    /// delete the account). `false` for an existing account you added.
    #[serde(default)]
    pub managed: bool,
    /// Low RAM mode: Roblox at its lowest graphics, unused memory given back
    /// every minute (see `lowram.rs`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub low_ram: bool,
}

/// Roblox account associated with a bee. Informative only: Queenbee
/// never logs into Roblox itself.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RobloxAccount {
    #[serde(default)]
    pub username: String,
    #[serde(default, rename = "macro")] // `macro` is a reserved word in Rust
    pub macro_kind: MacroKind,
    #[serde(default)]
    pub notes: String,
}

/// Macro that runs in the session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")] // "natro" / "revolution" in the TOML file
pub enum MacroKind {
    #[default]
    Natro,
    Revolution,
}

impl MacroKind {
    pub const ALL: [MacroKind; 2] = [MacroKind::Natro, MacroKind::Revolution];

    /// Human-readable name for the interface.
    pub fn label(self) -> &'static str {
        match self {
            MacroKind::Natro => "Natro Macro",
            MacroKind::Revolution => "Revolution Macro",
        }
    }
}

/// Resolutions offered in the interface.
pub const RESOLUTIONS: [(u32, u32); 5] = [
    (1280, 720),
    (1366, 768),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
];

fn default_width() -> u32 {
    1280
}

fn default_height() -> u32 {
    720
}

/// Enough for Bee Swarm Simulator and its macro with some margin.
pub const DEFAULT_MEMORY_LIMIT_MB: u32 = 4096;
/// Below this, Roblox can't even start.
pub const MIN_MEMORY_LIMIT_MB: u32 = 1024;

fn default_memory_limit() -> u32 {
    DEFAULT_MEMORY_LIMIT_MB
}

fn default_true() -> bool {
    true
}

impl Bee {
    /// A new bee with default settings.
    pub fn new(windows_user: String, host: Ipv4Addr) -> Self {
        Self {
            windows_user,
            host,
            width: default_width(),
            height: default_height(),
            start_macro: true,
            open_roblox: false,
            roblox: RobloxAccount::default(),
            memory_limit_mb: default_memory_limit(),
            managed: false,
            low_ram: false,
        }
    }
}

impl Config {
    /// Parses and validates a configuration from TOML text.
    pub fn from_toml(text: &str) -> anyhow::Result<Self> {
        let config: Config = toml::from_str(text)?;
        config.validate()?;
        Ok(config)
    }

    /// Loads the configuration from `path`; an absent file means "no bees yet".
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

    /// Bee using the Windows account `user` (case-insensitive).
    pub fn bee(&self, user: &str) -> Option<&Bee> {
        self.bees
            .iter()
            .find(|bee| bee.windows_user.eq_ignore_ascii_case(user))
    }

    /// First loopback address not used by a bee yet (127.0.0.2, .3, …).
    pub fn next_free_host(&self) -> Ipv4Addr {
        (2..=254)
            .map(|last| Ipv4Addr::new(127, 0, 0, last))
            .find(|host| self.bees.iter().all(|bee| bee.host != *host))
            .unwrap_or(Ipv4Addr::new(127, 0, 1, 2))
    }

    /// First "botN" account name not used by a bee yet.
    pub fn next_free_user(&self) -> String {
        (1..)
            .map(|n| format!("bot{n}"))
            .find(|name| self.bee(name).is_none())
            .unwrap_or_default()
    }

    /// Checks the rules that TOML alone cannot express.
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
                bail!("the address `{}` is used by two bees", bee.host);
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
            if bee.width < 640 || bee.height < 480 {
                bail!(
                    "resolution too small for `{}` (minimum 640x480)",
                    bee.windows_user
                );
            }
        }
        Ok(())
    }
}

/// A Windows account name Queenbee accepts: 1 to 20 letters, digits, `-`,
/// `_` or `.`. Stricter than Windows on purpose: the name ends up in folder
/// names and in the command line of the admin helper.
pub fn validate_user_name(name: &str) -> anyhow::Result<()> {
    let valid_chars = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if name.is_empty() || name.len() > 20 || !valid_chars || name.starts_with('.') {
        bail!("account names use 1 to 20 letters, digits, '-', '_' or '.' (got `{name}`)");
    }
    Ok(())
}

/// Folder where Queenbee keeps its files: `%APPDATA%\Queenbee`.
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
        assert_eq!(bee.width, 1280);
        assert_eq!(bee.memory_limit_mb, DEFAULT_MEMORY_LIMIT_MB);
        assert!(bee.start_macro);
        assert_eq!(bee.roblox.macro_kind, MacroKind::Revolution);
    }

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
