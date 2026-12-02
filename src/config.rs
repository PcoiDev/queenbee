//! Queenbee configuration, stored in a TOML file.
//!
//! The file lives in `%APPDATA%\Queenbee\queenbee.toml`. It describes the
//! "bees": one bee = one local Windows account (bot1, bot2…) that runs in
//! its own RDP session, plus the Roblox account and the macro used there.
//!
//! Security rules (see the project brief):
//! - no Windows password in this file: they live in the Windows Credential
//!   Manager (see `credentials.rs`);
//! - no Roblox password or cookie, ever.

use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::Deserialize;

/// Name of the folder created in `%APPDATA%`.
const APP_DIR_NAME: &str = "Queenbee";
/// Name of the configuration file inside that folder.
const CONFIG_FILE_NAME: &str = "queenbee.toml";

/// Commented template written the first time Queenbee starts.
/// We write a hand-made template (rather than serializing a struct) so the
/// user gets explanations right inside the file.
const DEFAULT_CONFIG: &str = r##"# Queenbee configuration file.
# Never put a password here: Windows passwords are stored in the
# Windows Credential Manager, Roblox passwords/cookies are never stored.

[general]
# Path to the Remote Desktop client. Leave commented to use the default one.
# mstsc_path = 'C:\Windows\System32\mstsc.exe'

# One [[bees]] block per bot. Copy this example and remove the leading "# ".
#
# [[bees]]
# windows_user = "bot1"     # existing local Windows account
# host = "127.0.0.2"        # one loopback address per bee (127.0.0.2, .3, .4…)
# width = 1280              # RDP session resolution
# height = 720
#
# [bees.roblox]
# username = "MyBeeAlt"     # Roblox username (display only)
# macro = "natro"           # "natro" or "revolution"
# notes = ""
"##;

/// Root of the TOML file.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)] // a typo in a key becomes an error instead of being ignored
pub struct Config {
    #[serde(default)]
    pub general: General,
    #[serde(default)]
    pub bees: Vec<Bee>,
}

/// Global settings.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct General {
    /// Custom path to mstsc.exe. `None` = use the one in System32.
    pub mstsc_path: Option<PathBuf>,
}

/// A bee: a Windows account dedicated to a bot and its RDP session.
#[derive(Debug, Clone, Deserialize)]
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
    /// Roblox account played in this session.
    #[serde(default)]
    pub roblox: RobloxAccount,
}

/// Roblox account associated with a bee. Informative only: Queenbee
/// never logs into Roblox itself.
#[derive(Debug, Clone, Default, Deserialize)]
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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")] // "natro" / "revolution" in the TOML file
pub enum MacroKind {
    #[default]
    Natro,
    Revolution,
}

impl MacroKind {
    /// Human-readable name for the interface.
    pub fn label(self) -> &'static str {
        match self {
            MacroKind::Natro => "Natro Macro",
            MacroKind::Revolution => "Revolution Macro",
        }
    }
}

fn default_width() -> u32 {
    1280
}

fn default_height() -> u32 {
    720
}

impl Config {
    /// Parses and validates a configuration from TOML text.
    pub fn from_toml(text: &str) -> anyhow::Result<Self> {
        let config: Config = toml::from_str(text)?;
        config.validate()?;
        Ok(config)
    }

    /// Loads the configuration from `path`. If the file does not exist yet,
    /// the commented template is written first, so the user has something to edit.
    pub fn load_or_create(path: &Path) -> anyhow::Result<Self> {
        if !path.exists() {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)
                    .with_context(|| format!("impossible de créer {}", dir.display()))?;
            }
            std::fs::write(path, DEFAULT_CONFIG)
                .with_context(|| format!("impossible d'écrire {}", path.display()))?;
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("impossible de lire {}", path.display()))?;
        Self::from_toml(&text)
            .with_context(|| format!("configuration invalide : {}", path.display()))
    }

    /// Checks the rules that TOML alone cannot express.
    fn validate(&self) -> anyhow::Result<()> {
        let mut users = HashSet::new();
        let mut hosts = HashSet::new();

        for bee in &self.bees {
            if bee.windows_user.trim().is_empty() {
                bail!("une abeille a un `windows_user` vide");
            }
            // Windows account names are case-insensitive: "Bot1" == "bot1".
            if !users.insert(bee.windows_user.to_lowercase()) {
                bail!(
                    "le compte Windows `{}` est utilisé deux fois",
                    bee.windows_user
                );
            }
            if !hosts.insert(bee.host) {
                bail!("l'adresse `{}` est utilisée par deux abeilles", bee.host);
            }
            if !bee.host.is_loopback() {
                bail!("`{}` n'est pas une adresse locale (127.x.x.x)", bee.host);
            }
            // Windows refuses RDP connections to 127.0.0.1 itself.
            if bee.host == Ipv4Addr::LOCALHOST {
                bail!("127.0.0.1 est refusé par Windows pour le RDP, utilise 127.0.0.2 ou plus");
            }
            if bee.width < 640 || bee.height < 480 {
                bail!(
                    "résolution trop petite pour `{}` (minimum 640x480)",
                    bee.windows_user
                );
            }
        }
        Ok(())
    }
}

/// Folder where Queenbee keeps its files: `%APPDATA%\Queenbee`.
pub fn app_dir() -> anyhow::Result<PathBuf> {
    let appdata =
        std::env::var_os("APPDATA").context("variable d'environnement APPDATA absente")?;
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
    fn default_template_is_valid() {
        let config = Config::from_toml(DEFAULT_CONFIG).unwrap();
        assert!(config.bees.is_empty());
    }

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
        assert_eq!(bee.roblox.macro_kind, MacroKind::Revolution);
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
