//! shared.rs manages `C:\ProgramData\Queenbee`, the folder that Queenbee
//! (your account) and the bee sessions share: it prepares each bee's
//! folder, copies the agent and the macros into it, and carries the files
//! through which Queenbee and the agents talk.
//!
//! Your `%APPDATA%` is private to your account, so the bot accounts can't
//! read it. ProgramData is readable by every account, so everything a bee
//! session needs lives there. Queenbee and the agents, which run in other
//! sessions under other accounts, never talk directly; they talk only
//! through files there: Queenbee writes the plan and leaves one order at a
//! time in `command.txt`; the agent checks both every 2 seconds, deletes
//! the order it takes, and writes `status.toml` back. A status older than
//! 10 seconds means the agent is gone.
//!
//! ```text
//! C:\ProgramData\Queenbee\
//!   bin\queenbee.exe          copy of Queenbee, run as the "agent" in each session
//!   bees\<user>\plan.toml     what the agent must start (written by Queenbee)
//!   bees\<user>\command.txt   order for the agent: restart-macro, stop-macro…
//!   bees\<user>\status.toml   what the agent is doing (written by the agent)
//!   bees\<user>\Natro\        this bee's own copy of Natro Macro
//!   bees\<user>\Revolution\   or of Revolution Macro (see `revolution.rs`)
//!   bees\<user>\backups\      macro settings saved before each change
//!   Drop\                     shared by your PC and every bee, to pass files
//! ```
//!
//! `bees\<user>` is made writable by that bot account (and only by it, plus
//! you), so the agent can write its status and the macro its settings. You
//! get the same rights explicitly because files the bot creates belong to
//! the bot, and Queenbee must still edit, rename and delete them. Folder
//! names use the account name in lowercase, since Windows account names
//! ignore case.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

use crate::config::{Bee, General, MacroKind};

/// Returns the root of the shared folder, `%ProgramData%\Queenbee`, with
/// `C:\ProgramData` when the variable is missing.
pub fn root() -> PathBuf {
    let program_data = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
    PathBuf::from(program_data).join("Queenbee")
}

/// Returns the folder holding the agent's copy of Queenbee.
pub fn bin_dir() -> PathBuf {
    root().join("bin")
}

/// Returns the path of the agent executable started in each session.
pub fn agent_exe() -> PathBuf {
    bin_dir().join("queenbee.exe")
}

/// Returns the bee's own folder, named after its account in lowercase.
pub fn bee_dir(user: &str) -> PathBuf {
    root().join("bees").join(user.to_lowercase())
}

/// Returns the folder of the bee's own Natro copy.
pub fn natro_dir(user: &str) -> PathBuf {
    bee_dir(user).join("Natro")
}

/// Returns the folder where the bee's macro settings are saved before
/// each change.
pub fn backups_dir(user: &str) -> PathBuf {
    bee_dir(user).join("backups")
}

/// Returns the Drop folder, which every bee and your account can read
/// and write, to pass files around.
pub fn drop_dir() -> PathBuf {
    root().join("Drop")
}

/// Returns the path of the plan Queenbee writes for the bee's agent.
fn plan_path(user: &str) -> PathBuf {
    bee_dir(user).join("plan.toml")
}

/// Returns the path of the file holding Queenbee's pending order.
fn command_path(user: &str) -> PathBuf {
    bee_dir(user).join("command.txt")
}

/// Returns the path of the status file the bee's agent writes.
fn status_path(user: &str) -> PathBuf {
    bee_dir(user).join("status.toml")
}

// ---------------------------------------------------------------------------
// Plan: what the agent starts
// ---------------------------------------------------------------------------

/// Plan is what the agent starts and how it runs the session, written by
/// Queenbee as `plan.toml`. The agent reads it again at each check, so a
/// new memory limit or low RAM setting applies without restarting the bee.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Plan {
    /// Program to run for the macro (Natro's START.bat or RevolutionMacro.exe).
    pub macro_command: Option<PathBuf>,
    pub start_macro: bool, // start the macro when the session opens
    pub open_roblox: bool, // open Bee Swarm Simulator too
    /// Memory limit for the macro + Roblox, in MB (0 = no limit).
    #[serde(default)]
    pub memory_limit_mb: u32,
    /// Strip the session down to Roblox and the macro (see `light.rs`).
    /// Only for accounts Queenbee created.
    #[serde(default)]
    pub light_session: bool,
    /// Low RAM mode (see `lowram.rs`).
    #[serde(default)]
    pub low_ram: bool,
    /// Most frames per second for Roblox (0 = Roblox's own setting).
    #[serde(default)]
    pub fps_cap: u32,
}

impl Plan {
    /// Reads the bee's plan. It fails when the file is missing (the bee
    /// was never prepared) or is not a valid plan; fields missing from an
    /// older plan take their defaults instead.
    pub fn read(user: &str) -> anyhow::Result<Self> {
        let path = plan_path(user);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        Ok(toml::from_str(&text)?)
    }
}

/// Returns the program that starts the bee's macro: Natro's START.bat in
/// the bee's Natro copy, or the bee's own RevolutionMacro.exe.
pub fn macro_command(bee: &Bee) -> PathBuf {
    match bee.roblox.macro_kind {
        MacroKind::Natro => natro_dir(&bee.windows_user).join("START.bat"),
        MacroKind::Revolution => crate::revolution::bee_exe(&bee.windows_user),
    }
}

/// Prepares everything a bee needs in the shared folder before its session
/// opens: its folder (writable by the bot account), the Drop folder, its
/// own macro copy, and its plan. It may copy a whole macro folder and runs
/// `icacls`, so Queenbee calls it from a background thread.
///
/// It is safe to call again: a Natro copy that already has START.bat is
/// kept with the bee's settings, and only the owner-check patch is applied
/// again. It fails when the chosen macro is not set up in Settings, when
/// your Natro folder has no START.bat, or when a copy or `icacls` fails;
/// steps done before the failure stay done, and the plan is then not
/// written.
pub fn prepare_bee(bee: &Bee, general: &General) -> anyhow::Result<()> {
    let user = &bee.windows_user;
    let dir = bee_dir(user);
    if !dir.exists() {
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
        // Rights are set once, when the folder is created: everything
        // created inside later inherits them.
        grant_modify(&dir, user)?;
    }

    // The Drop folder is shared by every bee, so each bee prepared adds its
    // own rights to it, at every preparation, even when it already exists.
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
            crate::revolution::prepare_bee(user, source)?;
        }
    }

    write_plan(bee)
}

/// Writes only the bee's plan from its settings: what its agent reads for
/// its memory limit, low RAM mode… It is instant, unlike `prepare_bee`,
/// which may copy a macro, so Queenbee calls it on the window's thread when
/// a setting other than the macro changes. It does nothing if the bee never
/// started (its folder doesn't exist yet: `prepare_bee` writes the plan
/// then).
pub fn write_plan(bee: &Bee) -> anyhow::Result<()> {
    if !bee_dir(&bee.windows_user).exists() {
        return Ok(());
    }
    let plan = Plan {
        macro_command: Some(macro_command(bee)),
        start_macro: bee.start_macro,
        open_roblox: bee.open_roblox,
        memory_limit_mb: bee.memory_limit_mb,
        // Only accounts Queenbee created are stripped down: an account you
        // brought may be one you also use yourself.
        light_session: bee.managed,
        low_ram: bee.low_ram,
        fps_cap: bee.fps_cap,
    };
    std::fs::write(plan_path(&bee.windows_user), toml::to_string_pretty(&plan)?)
        .context("cannot write the bee's plan")?;
    Ok(())
}

/// Copies the running Queenbee into `bin\` so the bee sessions run the same
/// version as their agent; `main` calls it at every start of the window. A
/// copy in use by a running agent is skipped (see `copy_if_changed`), so the
/// bees get the new version once their sessions are closed and Queenbee
/// starts again.
pub fn install_agent() -> anyhow::Result<()> {
    let current = std::env::current_exe()?;
    copy_if_changed(&current, &agent_exe())
}

/// Gives the bot account and you "modify" rights on `dir` and everything
/// inside, inherited by what is created there later. You own the folder
/// (you created it), so no admin rights are needed.
///
/// You get the same rights explicitly: files the bot creates (like Natro's
/// settings) belong to the bot, and you must still be able to edit them.
/// It fails when `USERNAME` is not set or `icacls` refuses; the error
/// carries `icacls`'s own message.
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

/// Copies a file unless the target already has the same size and is at
/// least as recent, creating the target's folder if needed.
///
/// A target that exists but is in use (a running agent or macro) is left as
/// it is and the call succeeds: the copy happens at a later call, once the
/// program has closed. Any other copy error is returned.
pub fn copy_if_changed(source: &Path, target: &Path) -> anyhow::Result<()> {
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
        // 32 = ERROR_SHARING_VIOLATION: the file is running somewhere. The
        // old copy still works, so the bee keeps running it until the next
        // try instead of failing to start.
        Err(e) if e.raw_os_error() == Some(32) && target.exists() => Ok(()),
        Err(e) => Err(e).with_context(|| format!("cannot copy to {}", target.display())),
    }
}

/// Copies a file unless the target is at least as recent, so a program
/// that updates itself in the bee's folder keeps its newer version. When
/// either date can't be read, the copy goes ahead; a target in use is
/// skipped as in `copy_if_changed`.
pub fn copy_if_newer(source: &Path, target: &Path) -> anyhow::Result<()> {
    let date = |path: &Path| path.metadata().and_then(|m| m.modified()).ok();
    if let (Some(source_date), Some(target_date)) = (date(source), date(target))
        && target_date >= source_date
    {
        return Ok(());
    }
    copy_if_changed(source, target)
}

/// Copies your Natro folder again over the bee's copy to update Natro, then
/// applies the owner-check patch again. The bee's top-level `settings`
/// folder is skipped, so its fields, hive and planters stay as they are;
/// files the bee has and your folder doesn't are kept too.
///
/// It fails when no Natro folder is chosen, when it has no START.bat, or
/// when the bee never started (no folder yet). A copy error stops it
/// midway, leaving a mix of old and new files: running it again finishes
/// the update. A running macro keeps its old code until it restarts.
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

/// Copies the folder `source` into `target` with everything inside,
/// overwriting files that exist and creating folders as needed.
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

/// Moves the bee's shared folder to its new name after the account is
/// renamed. Nothing happens when the bee has no folder or the name only
/// changed case (folder names are lowercase). It fails while a program of
/// the bee still uses a file inside.
pub fn rename_bee(old: &str, new: &str) -> anyhow::Result<()> {
    let (from, to) = (bee_dir(old), bee_dir(new));
    if from == to || !from.exists() {
        return Ok(());
    }
    std::fs::rename(&from, &to)
        .with_context(|| format!("cannot rename {} (close what uses it)", from.display()))
}

/// Deletes the bee's shared folder with everything inside (its macro copy,
/// backups, plan and status). A bee that has no folder is not an error; a
/// file in use stops the deletion partway.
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

/// AgentCommand is an order Queenbee leaves for a bee's agent, written in
/// `command.txt` as the text of `as_str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentCommand {
    StartMacro,   // start the macro if it isn't running
    RestartMacro, // close the macro and start it again
    StopMacro,    // close the macro and don't restart it
    /// Stop the macro and sign the bee's session out.
    SignOut,
    /// Apply the Revolution Macro settings Queenbee sent (closes the macro
    /// meanwhile, see `revolution.rs`).
    ImportSettings,
}

impl AgentCommand {
    /// Returns the text written in `command.txt` for this order.
    fn as_str(self) -> &'static str {
        match self {
            AgentCommand::StartMacro => "start-macro",
            AgentCommand::RestartMacro => "restart-macro",
            AgentCommand::StopMacro => "stop-macro",
            AgentCommand::SignOut => "sign-out",
            AgentCommand::ImportSettings => "import-settings",
        }
    }

    /// Reads an order written by `as_str`, ignoring surrounding spaces;
    /// unknown text gives `None`.
    fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "start-macro" => Some(AgentCommand::StartMacro),
            "restart-macro" => Some(AgentCommand::RestartMacro),
            "stop-macro" => Some(AgentCommand::StopMacro),
            "sign-out" => Some(AgentCommand::SignOut),
            "import-settings" => Some(AgentCommand::ImportSettings),
            _ => None,
        }
    }
}

/// Leaves an order for the bee's agent, which picks it up within 2
/// seconds. There is room for one order: a second order sent before the
/// agent took the first replaces it. It fails when the bee's folder
/// doesn't exist (the bee never started) or can't be written.
pub fn send_command(user: &str, command: AgentCommand) -> anyhow::Result<()> {
    std::fs::write(command_path(user), command.as_str())
        .with_context(|| format!("cannot send the order to {user}"))
}

/// Takes the pending order, if any, on the agent's side, and deletes the
/// file so the order runs once. Text that is not an order (unknown, or a
/// file caught empty while Queenbee writes it) is deleted and ignored.
pub fn take_command(user: &str) -> Option<AgentCommand> {
    let path = command_path(user);
    let text = std::fs::read_to_string(&path).ok()?;
    // When the file can't be deleted, the same order is taken again at the
    // next check. The agent has nowhere to report the error, and the bee's
    // own folder is writable by the bee, so it is ignored.
    let _ = std::fs::remove_file(&path);
    AgentCommand::parse(&text)
}

// ---------------------------------------------------------------------------
// Status: agent -> Queenbee
// ---------------------------------------------------------------------------

/// AgentStatus is what the agent writes in `status.toml` every 2 seconds
/// and Queenbee shows for the bee. Fields missing from the file take their
/// defaults.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentStatus {
    /// Seconds since 1970 when this status was written.
    pub updated: u64,
    pub macro_running: bool,  // the macro the agent started still runs
    pub roblox_running: bool, // Roblox runs in the bee's session
    /// Memory used by the macro + Roblox, in MB.
    pub memory_used_mb: u64,
    /// Their limit, in MB (0 = no limit).
    pub memory_limit_mb: u32,
    /// Last thing worth telling (error, "Roblox installed"…).
    pub message: String,
}

impl AgentStatus {
    /// Reports whether the agent still answers: its status was written
    /// in the last 10 seconds, five missed reports. A date in the future
    /// (the clock moved back) also counts as fresh.
    pub fn is_fresh(&self) -> bool {
        now_seconds().saturating_sub(self.updated) < 10
    }
}

/// Writes the agent's status for Queenbee. A failed write is ignored: the
/// status goes stale and Queenbee shows the agent as not answering, which
/// is all it could do with the error anyway.
pub fn write_status(user: &str, status: &AgentStatus) {
    if let Ok(text) = toml::to_string(status) {
        let _ = std::fs::write(status_path(user), text);
    }
}

/// Deletes the bee's status file, so a status left by a session that ended
/// is not read as the new session's. A missing file is fine, and a file
/// that can't be deleted stays: Queenbee then shows the agent as not
/// answering until the new agent writes its first status.
pub fn clear_status(user: &str) {
    let _ = std::fs::remove_file(status_path(user));
}

/// Reads the bee's last status, or `None` when the agent never wrote one
/// or the file can't be read (for example while the agent rewrites it).
pub fn read_status(user: &str) -> Option<AgentStatus> {
    let text = std::fs::read_to_string(status_path(user)).ok()?;
    toml::from_str(&text).ok()
}

/// Returns the current time in seconds since 1970, the unit of
/// `AgentStatus::updated`; a clock set before 1970 gives 0.
pub fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes every order as text and reads it back, as Queenbee and the
    /// agent do through `command.txt`. It also checks that unknown text is
    /// refused rather than read as some order.
    #[test]
    fn commands_round_trip() {
        for command in [
            AgentCommand::StartMacro,
            AgentCommand::RestartMacro,
            AgentCommand::StopMacro,
            AgentCommand::SignOut,
            AgentCommand::ImportSettings,
        ] {
            assert_eq!(AgentCommand::parse(command.as_str()), Some(command));
        }
        assert_eq!(AgentCommand::parse("format c:"), None);
    }

    /// Checks that a bee's folder uses its account name in lowercase under
    /// `Queenbee\bees`. `Bot1` and `bot1` are one Windows account, so they
    /// must share one folder.
    #[test]
    fn bee_folders_are_lowercase_and_inside_program_data() {
        let dir = bee_dir("Bot1");
        assert!(dir.ends_with(r"Queenbee\bees\bot1"));
    }
}
