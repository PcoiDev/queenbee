//! Folder shared between Queenbee (your account) and the bee sessions:
//! `C:\ProgramData\Queenbee`.
//!
//! Your `%APPDATA%` is private to your account, so the bot accounts can't
//! read it. ProgramData is readable by every account, so it's where we put
//! what the bee sessions need:
//!
//! ```text
//! C:\ProgramData\Queenbee\
//!   bin\queenbee.exe          copy of Queenbee, run as the "agent" in each session
//!   bin\RevolutionMacro.exe   copy of Revolution Macro (its data stays per account)
//!   bees\<user>\plan.toml     what the agent must start (written by Queenbee)
//!   bees\<user>\command.txt   order for the agent: restart-macro, stop-macro…
//!   bees\<user>\status.toml   what the agent is doing (written by the agent)
//!   bees\<user>\Natro\        this bee's own copy of Natro Macro
//!   bees\<user>\backups\      macro settings saved before each change
//! ```
//!
//! `bees\<user>` is made writable by that bot account (and only by it, plus
//! you), so the agent can write its status and the macro its settings.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

use crate::config::{Bee, General, MacroKind};

/// Root of the shared folder.
pub fn root() -> PathBuf {
    let program_data = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
    PathBuf::from(program_data).join("Queenbee")
}

pub fn bin_dir() -> PathBuf {
    root().join("bin")
}

/// Path of the agent executable started in each session.
pub fn agent_exe() -> PathBuf {
    bin_dir().join("queenbee.exe")
}

pub fn bee_dir(user: &str) -> PathBuf {
    root().join("bees").join(user.to_lowercase())
}

/// Folder of the bee's own Natro copy.
pub fn natro_dir(user: &str) -> PathBuf {
    bee_dir(user).join("Natro")
}

pub fn backups_dir(user: &str) -> PathBuf {
    bee_dir(user).join("backups")
}

/// Folder every bee and your PC can read and write, to pass files around.
pub fn drop_dir() -> PathBuf {
    root().join("Drop")
}

/// Revolution Macro settings, as exported (inside the Drop folder).
pub fn revolution_export_dir() -> PathBuf {
    drop_dir().join("RevolutionMacro")
}

/// What is copied of `%APPDATA%\RevolutionMacro`: settings, presets (movement
/// profiles, patterns), last state and the window's own saved choices. Never
/// `.auth`, nor the DLLs, fonts and models it downloads again.
const REVOLUTION_PARTS: [&str; 4] = [
    "settings",
    "profiles",
    ".state",
    r"WebView2\EBWebView\Default\Local Storage",
];

/// Copies the Revolution Macro settings of the account whose `%APPDATA%` is
/// `appdata` into the Drop folder, replacing the previous export.
pub fn revolution_export(appdata: &Path) -> anyhow::Result<()> {
    let (from, to) = (appdata.join("RevolutionMacro"), revolution_export_dir());
    if !REVOLUTION_PARTS.iter().any(|part| from.join(part).exists()) {
        bail!("no Revolution Macro settings in {}: start it once", from.display());
    }
    let _ = std::fs::remove_dir_all(&to);
    for part in REVOLUTION_PARTS {
        copy_part(&from.join(part), &to.join(part))?;
    }
    Ok(())
}

/// Copies a file or a folder, if it exists.
fn copy_part(from: &Path, to: &Path) -> anyhow::Result<()> {
    if from.is_dir() {
        copy_dir(from, to)
    } else if from.is_file() {
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::copy(from, to).with_context(|| format!("cannot copy {}", from.display()))?;
        Ok(())
    } else {
        Ok(())
    }
}

/// Copies the exported settings over those of the account whose
/// `%APPDATA%` is `appdata`. Revolution Macro must be closed.
pub fn revolution_import(appdata: &Path) -> anyhow::Result<()> {
    let (from, to) = (revolution_export_dir(), appdata.join("RevolutionMacro"));
    if !from.exists() {
        bail!("nothing exported yet: export settings from a bee or from this PC first");
    }
    for part in REVOLUTION_PARTS {
        copy_part(&from.join(part), &to.join(part))?;
    }
    Ok(())
}

fn plan_path(user: &str) -> PathBuf {
    bee_dir(user).join("plan.toml")
}

fn command_path(user: &str) -> PathBuf {
    bee_dir(user).join("command.txt")
}

fn status_path(user: &str) -> PathBuf {
    bee_dir(user).join("status.toml")
}

// ---------------------------------------------------------------------------
// Plan: what the agent starts
// ---------------------------------------------------------------------------

/// What the agent starts when the session opens.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Plan {
    /// Program to run for the macro (Natro's START.bat or RevolutionMacro.exe).
    pub macro_command: Option<PathBuf>,
    pub start_macro: bool,
    pub open_roblox: bool,
    /// Memory limit for the macro + Roblox, in MB (0 = no limit).
    #[serde(default)]
    pub memory_limit_mb: u32,
    /// Strip the session down to Roblox and the macro (see `light.rs`).
    /// Only for accounts Queenbee created.
    #[serde(default)]
    pub light_session: bool,
}

impl Plan {
    pub fn read(user: &str) -> anyhow::Result<Self> {
        let path = plan_path(user);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        Ok(toml::from_str(&text)?)
    }
}

/// Program that starts the bee's macro.
pub fn macro_command(bee: &Bee) -> PathBuf {
    match bee.roblox.macro_kind {
        MacroKind::Natro => natro_dir(&bee.windows_user).join("START.bat"),
        MacroKind::Revolution => bin_dir().join("RevolutionMacro.exe"),
    }
}

/// Prepares everything a bee needs in the shared folder: its folder (writable
/// by the bot account), its macro, and its plan. Safe to call again: existing
/// files (like the bee's Natro settings) are kept.
pub fn prepare_bee(bee: &Bee, general: &General) -> anyhow::Result<()> {
    let user = &bee.windows_user;
    let dir = bee_dir(user);
    if !dir.exists() {
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
        // Everything created inside later inherits these rights.
        grant_modify(&dir, user)?;
    }

    let drop = drop_dir();
    std::fs::create_dir_all(&drop).context("cannot create the Drop folder")?;
    grant_modify(&drop, user)?;

    match bee.roblox.macro_kind {
        MacroKind::Natro => {
            let target = natro_dir(user);
            if !target.join("START.bat").exists() {
                let Some(source) = &general.natro_folder else {
                    bail!("choose your Natro Macro folder in Settings first");
                };
                if !source.join("START.bat").exists() {
                    bail!(
                        "{} has no START.bat: choose the folder extracted from Natro's zip in Settings",
                        source.display()
                    );
                }
                // Copied files inherit the folder's rights (bot + you).
                copy_dir(source, &target)?;
            }
            // Each bee runs its own Natro: make it close only this bee's
            // Roblox, never the other sessions' ones (or yours).
            crate::natro::patch_owner_check(&target)?;
        }
        MacroKind::Revolution => {
            let Some(source) = &general.revolution_exe else {
                bail!("choose RevolutionMacro.exe in Settings first");
            };
            copy_if_changed(source, &bin_dir().join("RevolutionMacro.exe"))?;
        }
    }

    let plan = Plan {
        macro_command: Some(macro_command(bee)),
        start_macro: bee.start_macro,
        open_roblox: bee.open_roblox,
        memory_limit_mb: bee.memory_limit_mb,
        light_session: bee.managed,
    };
    std::fs::write(plan_path(user), toml::to_string_pretty(&plan)?)
        .context("cannot write the bee's plan")?;
    Ok(())
}

/// Copies the running Queenbee into `bin\` so the bee sessions can run it as
/// their agent (they can't read your Desktop or Program Files build folder).
pub fn install_agent() -> anyhow::Result<()> {
    let current = std::env::current_exe()?;
    copy_if_changed(&current, &agent_exe())
}

/// Gives the bot account "modify" rights on `dir` and everything inside.
/// You own the folder (you created it), so no admin rights are needed.
///
/// You get the same rights explicitly: files the bot creates (like Natro's
/// settings) belong to the bot, and you must still be able to edit them.
fn grant_modify(dir: &Path, user: &str) -> anyhow::Result<()> {
    let me = std::env::var("USERNAME").context("USERNAME is not set")?;
    // (OI)(CI)M = Modify, inherited by files (OI) and sub-folders (CI).
    let status = Command::new("icacls")
        .arg(dir)
        .args(["/grant", &format!("{user}:(OI)(CI)M")])
        .args(["/grant", &format!("{me}:(OI)(CI)M")])
        .args(["/T", "/Q"])
        .output()
        .context("cannot run icacls")?;
    if !status.status.success() {
        bail!(
            "cannot give {user} access to {}: {}",
            dir.display(),
            String::from_utf8_lossy(&status.stdout).trim()
        );
    }
    Ok(())
}

/// Copies a file unless the target already has the same size and date.
/// If the target is in use (agent running), the copy is skipped: the next
/// start will pick up the new version.
fn copy_if_changed(source: &Path, target: &Path) -> anyhow::Result<()> {
    let same = |a: &Path, b: &Path| -> Option<bool> {
        let (a, b) = (a.metadata().ok()?, b.metadata().ok()?);
        Some(a.len() == b.len() && a.modified().ok()? <= b.modified().ok()?)
    };
    if same(source, target) == Some(true) {
        return Ok(());
    }
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match std::fs::copy(source, target) {
        Ok(_) => Ok(()),
        // 32 = ERROR_SHARING_VIOLATION: the file is running somewhere.
        Err(e) if e.raw_os_error() == Some(32) && target.exists() => Ok(()),
        Err(e) => Err(e).with_context(|| format!("cannot copy to {}", target.display())),
    }
}

/// Copies your Natro folder again over the bee's copy (to update Natro),
/// keeping the bee's own `settings` folder, then patches it again.
pub fn recopy_natro(user: &str, general: &General) -> anyhow::Result<()> {
    let Some(source) = &general.natro_folder else {
        bail!("choose your Natro Macro folder first");
    };
    if !source.join("START.bat").exists() {
        bail!("{} has no START.bat", source.display());
    }
    let target = natro_dir(user);
    if !bee_dir(user).exists() {
        bail!("this bee has no folder yet: start it once");
    }
    for entry in
        std::fs::read_dir(source).with_context(|| format!("cannot read {}", source.display()))?
    {
        let entry = entry?;
        if entry.file_name().eq_ignore_ascii_case("settings") {
            continue; // the bee's fields, hive, planters… stay as they are
        }
        let to = target.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &to)?;
        } else {
            std::fs::create_dir_all(&target)?;
            std::fs::copy(entry.path(), &to)
                .with_context(|| format!("cannot copy {}", entry.path().display()))?;
        }
    }
    crate::natro::patch_owner_check(&target)?;
    Ok(())
}

/// Recursive folder copy.
fn copy_dir(source: &Path, target: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(target)?;
    for entry in
        std::fs::read_dir(source).with_context(|| format!("cannot read {}", source.display()))?
    {
        let entry = entry?;
        let to = target.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), &to)
                .with_context(|| format!("cannot copy {}", entry.path().display()))?;
        }
    }
    Ok(())
}

/// Deletes the bee's shared folder (its Natro copy, backups…).
pub fn remove_bee(user: &str) -> anyhow::Result<()> {
    let dir = bee_dir(user);
    if dir.exists() {
        std::fs::remove_dir_all(&dir)
            .with_context(|| format!("cannot delete {}", dir.display()))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Commands: Queenbee -> agent
// ---------------------------------------------------------------------------

/// Orders Queenbee can give to a bee's agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentCommand {
    StartMacro,
    RestartMacro,
    StopMacro,
    /// Stop the macro and sign the bee's session out.
    SignOut,
    /// Copy the Revolution Macro settings of this bee into the Drop folder.
    ExportSettings,
    /// Replace them with the ones in the Drop folder (restarts the macro).
    ImportSettings,
}

impl AgentCommand {
    fn as_str(self) -> &'static str {
        match self {
            AgentCommand::StartMacro => "start-macro",
            AgentCommand::RestartMacro => "restart-macro",
            AgentCommand::StopMacro => "stop-macro",
            AgentCommand::SignOut => "sign-out",
            AgentCommand::ExportSettings => "export-settings",
            AgentCommand::ImportSettings => "import-settings",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "start-macro" => Some(AgentCommand::StartMacro),
            "restart-macro" => Some(AgentCommand::RestartMacro),
            "stop-macro" => Some(AgentCommand::StopMacro),
            "sign-out" => Some(AgentCommand::SignOut),
            "export-settings" => Some(AgentCommand::ExportSettings),
            "import-settings" => Some(AgentCommand::ImportSettings),
            _ => None,
        }
    }
}

/// Leaves an order for the bee's agent (picked up within 2 seconds).
pub fn send_command(user: &str, command: AgentCommand) -> anyhow::Result<()> {
    std::fs::write(command_path(user), command.as_str())
        .with_context(|| format!("cannot send the order to {user}"))
}

/// Takes the pending order, if any (agent side).
pub fn take_command(user: &str) -> Option<AgentCommand> {
    let path = command_path(user);
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    AgentCommand::parse(&text)
}

// ---------------------------------------------------------------------------
// Status: agent -> Queenbee
// ---------------------------------------------------------------------------

/// What the agent reports every couple of seconds.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentStatus {
    /// Seconds since 1970 when this status was written.
    pub updated: u64,
    pub macro_running: bool,
    pub roblox_running: bool,
    /// Memory used by the macro + Roblox, in MB.
    pub memory_used_mb: u64,
    /// Their limit, in MB (0 = no limit).
    pub memory_limit_mb: u32,
    /// Last thing worth telling (error, "Roblox installed"…).
    pub message: String,
}

impl AgentStatus {
    /// Is the agent still alive? (status written in the last 10 seconds)
    pub fn is_fresh(&self) -> bool {
        now_seconds().saturating_sub(self.updated) < 10
    }
}

pub fn write_status(user: &str, status: &AgentStatus) {
    if let Ok(text) = toml::to_string(status) {
        let _ = std::fs::write(status_path(user), text);
    }
}

pub fn read_status(user: &str) -> Option<AgentStatus> {
    let text = std::fs::read_to_string(status_path(user)).ok()?;
    toml::from_str(&text).ok()
}

pub fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_round_trip() {
        for command in [
            AgentCommand::StartMacro,
            AgentCommand::RestartMacro,
            AgentCommand::StopMacro,
            AgentCommand::SignOut,
            AgentCommand::ExportSettings,
            AgentCommand::ImportSettings,
        ] {
            assert_eq!(AgentCommand::parse(command.as_str()), Some(command));
        }
        assert_eq!(AgentCommand::parse("format c:"), None);
    }

    #[test]
    fn bee_folders_are_lowercase_and_inside_program_data() {
        let dir = bee_dir("Bot1");
        assert!(dir.ends_with(r"Queenbee\bees\bot1"));
    }
}
