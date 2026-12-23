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
//!   bees\<user>\Revolution\   this bee's own copy of Revolution Macro (see `revolution.rs`)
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

use crate::config::{Bee, General};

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

/// Returns the path of the file whose date says when you last used the bee.
fn in_use_path(user: &str) -> PathBuf {
    bee_dir(user).join("in-use")
}

/// Notes that you are using the bee's session right now: its window is in
/// front, or you clicked in the Macro view. The agent can't see that itself,
/// and needs it to tell a macro you stopped from one that stopped on a bug.
/// A failed write is ignored: the stop then counts as a bug.
pub fn mark_in_use(user: &str) {
    let _ = std::fs::write(in_use_path(user), b"1");
}

/// Returns when `mark_in_use` was last called for the bee.
pub fn in_use_at(user: &str) -> Option<SystemTime> {
    in_use_path(user).metadata().ok()?.modified().ok()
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
    /// Program to run for the macro (RevolutionMacro.exe).
    pub macro_command: Option<PathBuf>,
    pub start_macro: bool, // start the macro when the session opens
    pub open_roblox: bool, // open Bee Swarm Simulator too (never set any more)
    /// Press the macro's Start key once it has loaded after `start_macro`
    /// or a start order (see `agent.rs`).
    #[serde(default)]
    pub start_gathering: bool,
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

/// Returns the program that starts the bee's macro: the bee's own
/// RevolutionMacro.exe.
pub fn macro_command(bee: &Bee) -> PathBuf {
    crate::revolution::bee_exe(&bee.windows_user)
}

/// Prepares everything a bee needs in the shared folder before its session
/// opens: its folder (writable by the bot account), the Drop folder, its
/// own macro copy, and its plan. It may copy a whole macro folder and runs
/// `icacls`, so Queenbee calls it from a background thread.
///
/// It fails when RevolutionMacro.exe is not chosen in Settings or when a
/// copy or `icacls` fails; steps done before the failure stay done, and the
/// plan is then not written.
pub fn prepare_bee(bee: &Bee, general: &General) -> anyhow::Result<()> {
    let user = &bee.windows_user;
    let dir = bee_dir(user);
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    // Rights are given at every preparation, not only when the folder is
    // created: a folder made without them (opened from Queenbee before the
    // bee's first start, or a grant that failed) or an account deleted and
    // made again under the same name (a new identity for Windows) would
    // otherwise leave the bee unable to write its macro's settings, and
    // Revolution fails with "Access is denied" on settings.yaml. `/T` also
    // repairs the files already inside.
    grant_modify(&dir, user)?;
    reclaim_foreign(&dir, user)?;

    // The Drop folder is shared by every bee, so each bee prepared adds its
    // own rights to it, at every preparation, even when it already exists.
    let drop = drop_dir();
    std::fs::create_dir_all(&drop).context("cannot create the Drop folder")?;
    grant_modify(&drop, user)?;

    let Some(source) = &general.revolution_exe else {
        bail!("choose RevolutionMacro.exe in Settings first");
    };
    crate::revolution::prepare_bee(user, source)?;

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
        // Revolution opens the game itself: only plans of older Queenbees
        // still ask the agent to.
        open_roblox: false,
        start_gathering: bee.start_macro && bee.start_gathering,
        memory_limit_mb: bee.memory_limit_mb,
        // Only accounts Queenbee created are stripped down: an account you
        // brought may be one you also use yourself.
        light_session: bee.managed,
        low_ram: bee.low_ram,
        fps_cap: bee.fps_cap,
    };
    std::fs::write(plan_path(&bee.windows_user), toml::to_string_pretty(&plan)?)
        .context("cannot write the session's plan")?;
    Ok(())
}

/// Copies the running Queenbee into `bin\` so the bee sessions run the same
/// version as their agent; `main` calls it at every start of the window. The
/// agents running the previous copy notice it and give their place to the
/// new one (`handover.rs`), so no session has to be restarted.
pub fn install_agent() -> anyhow::Result<()> {
    let current = std::env::current_exe()?;
    replace_program(&current, &agent_exe())
}

/// Puts `source` in place of the program `target`, even while it runs:
/// Windows refuses to write or delete a running program's file, but lets it
/// be renamed. The old file then waits under another name
/// (`queenbee-old-….exe`) and a later call deletes it, once nothing runs it.
/// Nothing is done when `target` is already that file.
///
/// The new file is complete before it takes the name, and an error puts the
/// old one back, so `target` is always a program that can be started.
fn replace_program(source: &Path, target: &Path) -> anyhow::Result<()> {
    let dir = target.parent().context("the program has no folder")?;
    let name = target.file_stem().unwrap_or_default().to_string_lossy();
    let old_start = format!("{name}-old-");
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(old_start.as_str())
        {
            // Still running somewhere: the next call deletes it.
            let _ = std::fs::remove_file(entry.path());
        }
    }
    if same_file(source, target) {
        return Ok(());
    }
    let failed = || format!("cannot replace {}", target.display());
    std::fs::create_dir_all(dir).with_context(failed)?;
    let new = target.with_extension("new");
    std::fs::copy(source, &new).with_context(failed)?;
    if !target.exists() {
        return std::fs::rename(&new, target).with_context(failed);
    }
    let old = dir.join(format!("{old_start}{}.exe", now_ms()));
    std::fs::rename(target, &old).with_context(failed)?;
    if let Err(e) = std::fs::rename(&new, target) {
        let _ = std::fs::rename(&old, target);
        return Err(e).with_context(failed);
    }
    let _ = std::fs::remove_file(&old);
    Ok(())
}

/// Milliseconds since 1970, to give the files put aside different names.
fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis())
}

/// Reports whether `target` has `source`'s size and is at least as recent:
/// nothing to copy then. `false` when either can't be read.
fn same_file(source: &Path, target: &Path) -> bool {
    let same = || -> Option<bool> {
        let (a, b) = (source.metadata().ok()?, target.metadata().ok()?);
        Some(a.len() == b.len() && a.modified().ok()? <= b.modified().ok()?)
    };
    same() == Some(true)
}

/// Gives the bot account and you "modify" rights on `dir` and everything
/// inside, inherited by what is created there later. You own the folder
/// (you created it), so no admin rights are needed.
///
/// You get the same rights explicitly: files the bot creates (like the macro's
/// settings) belong to the bot, and you must still be able to edit them.
///
/// Both accounts are named to `icacls` by SID (`*S-1-5-…`), not by name: a
/// name is looked up as a computer first, so with an account named like the
/// PC (user "pcoidev" on PC "PCOIDEV") the right went to the computer and you
/// never got it. A name is used only when the SID can't be read.
///
/// The rights are given in two passes. The folder itself must take them: it
/// fails when your account can't be found or `icacls` refuses there, and the
/// error carries `icacls`'s own message. Then every file and sub-folder already
/// inside gets them too, as far as possible: files the bot created belong to
/// it, so you may not change their rights, and those are skipped (they
/// already let the bot write), without failing the preparation.
fn grant_modify(dir: &Path, user: &str) -> anyhow::Result<()> {
    let me = match rights::my_sids().and_then(|sids| sids.into_iter().next()) {
        Some(sid) => format!("*{sid}"),
        None => std::env::var("USERNAME").context("USERNAME is not set")?,
    };
    let bee = rights::account_sid(user).map_or_else(|| user.to_owned(), |sid| format!("*{sid}"));
    // (OI)(CI)M = Modify, inherited by files (OI) and sub-folders (CI).
    let icacls = |tree: &[&str]| {
        Command::new("icacls")
            .arg(dir)
            .args(["/grant", &format!("{bee}:(OI)(CI)M")])
            .args(["/grant", &format!("{me}:(OI)(CI)M")])
            .args(tree)
            .arg("/Q")
            .output()
            .context("cannot run icacls")
    };
    let status = icacls(&[])?;
    if !status.status.success() {
        bail!(
            "cannot give {user} access to {}: {}",
            dir.display(),
            String::from_utf8_lossy(&status.stdout).trim()
        );
    }
    // /T: everything inside; /C: go on after a file it may not change.
    // Its result is ignored for that reason, see above.
    let _ = icacls(&["/T", "/C"])?;
    Ok(())
}

/// reclaim_foreign gives back to the bee the files and folders in its
/// folder that belong to a third account, so `grant_modify` could not open
/// them to it. A bee deleted while its files were in use leaves some behind;
/// a new bee made later under the same name is a new account for Windows,
/// and those files still belong to the old one, which alone may change their
/// rights: Revolution then fails with "Access is denied" on settings.yaml.
/// Files written by an elevated program belong to the Administrators group
/// and fail the same way.
///
/// You can still read and delete them (the folder gives you Modify), so each
/// one is made again as yours: a file is copied and the copy takes the
/// original's place; a folder is made again and its content moved into it.
/// The new ones take the folder's rights, the bee's included. Read-only
/// files are made writable on the way, since Revolution can't save them
/// either.
///
/// It does nothing when the bee's account or yours cannot be looked up. It
/// fails, naming the first file, when one could not be made again (in use,
/// or not even readable by you); the others are still handled.
fn reclaim_foreign(dir: &Path, user: &str) -> anyhow::Result<()> {
    let (Some(mut mine), Some(bee)) = (rights::my_sids(), rights::account_sid(user)) else {
        return Ok(());
    };

    mine.push(bee);

    let mut failed = Vec::new();
    reclaim_inside(dir, &mine, &mut failed);
    match failed.first() {
        None => Ok(()),
        Some((path, e)) => bail!(
            "cannot give {user} access to {}: {e} (close the program using it, or delete it)",
            path.display()
        ),
    }
}

/// reclaim_inside is `reclaim_foreign`'s walk over `dir`: a folder's content
/// is handled before the folder itself, so a folder made again only moves
/// entries that are already the bee's or yours. Entries owned by an account
/// in `keep` stay as they are; the ones that could not be made again are
/// added to `failed` with their error.
fn reclaim_inside(dir: &Path, keep: &[String], failed: &mut Vec<(PathBuf, std::io::Error)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        // Links point outside the bee's folder: neither followed nor remade.
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            reclaim_inside(&path, keep, failed);
        } else if let Ok(meta) = entry.metadata()
            && meta.permissions().readonly()
        {
            // A read-only file can't be saved by Revolution, whatever its
            // rights; on Windows this only clears that attribute.
            let mut permissions = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = std::fs::set_permissions(&path, permissions);
        }
        let foreign = rights::owner_sid(&path).is_some_and(|owner| !keep.contains(&owner));
        if foreign && let Err(e) = remake(&path, kind.is_dir()) {
            failed.push((path, e));
        }
    }
}

/// remake makes `path` (a file, or a folder when `is_dir`) again as a new
/// entry of the same name and content, created by this process, so it
/// belongs to you and takes its parent folder's inherited rights.
///
/// The new entry is built next to the old one under a `.queenbee-new` name
/// and only takes its place once complete. On failure the old entry is left
/// as it was: a folder's moved content goes back into it and the partial
/// copy is removed, so nothing is lost or split between two folders.
fn remake(path: &Path, is_dir: bool) -> std::io::Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(".queenbee-new");
    let fresh = PathBuf::from(name);
    if is_dir {
        std::fs::create_dir(&fresh)?;
        let moved = (|| {
            for entry in std::fs::read_dir(path)? {
                let entry = entry?;
                std::fs::rename(entry.path(), fresh.join(entry.file_name()))?;
            }
            std::fs::remove_dir(path)
        })();
        if let Err(e) = moved {
            // Put back what was moved, so the old folder stays whole.
            if let Ok(entries) = std::fs::read_dir(&fresh) {
                for entry in entries.flatten() {
                    let _ = std::fs::rename(entry.path(), path.join(entry.file_name()));
                }
            }
            let _ = std::fs::remove_dir(&fresh);
            return Err(e);
        }
    } else {
        std::fs::copy(path, &fresh)?;
        if let Err(e) = std::fs::remove_file(path) {
            // The original is in use: it stays, the copy goes.
            let _ = std::fs::remove_file(&fresh);
            return Err(e);
        }
    }
    std::fs::rename(&fresh, path)
}

/// rights reads who owns a file and the SIDs of accounts, as text
/// ("S-1-5-21-…"), for `reclaim_foreign`.
mod rights {
    use std::path::Path;

    use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
    };
    use windows::Win32::Security::{
        GetTokenInformation, LookupAccountNameW, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        PSID, SID_NAME_USE, TOKEN_OWNER, TOKEN_QUERY, TOKEN_USER, TokenOwner, TokenUser,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{HSTRING, PWSTR};

    /// sid_text turns a SID into its text form, `None` if Windows can't.
    ///
    /// # Safety
    /// `sid` must point to a valid SID for the length of the call.
    unsafe fn sid_text(sid: PSID) -> Option<String> {
        let mut text = PWSTR::null();
        // SAFETY: the caller vouches for `sid`; `text` is freed below.
        unsafe {
            ConvertSidToStringSidW(sid, &mut text).ok()?;
            let result = text.to_string().ok();
            LocalFree(Some(HLOCAL(text.0.cast())));
            result
        }
    }

    /// owner_sid returns the SID of the account that owns `path`, `None`
    /// when its owner can't be read.
    pub fn owner_sid(path: &Path) -> Option<String> {
        let name = HSTRING::from(path.as_os_str());
        let mut owner = PSID::default();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `owner` points into `descriptor`, which is freed only
        // after the owner was turned into text.
        unsafe {
            let status = GetNamedSecurityInfoW(
                &name,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                Some(&mut owner),
                None,
                None,
                None,
                &mut descriptor,
            );
            if status != ERROR_SUCCESS {
                return None;
            }
            let text = sid_text(owner);
            LocalFree(Some(HLOCAL(descriptor.0)));
            text
        }
    }

    /// my_sid returns the SID of the account running Queenbee, read from
    /// its own token (not from `USERNAME`, which a Microsoft or domain
    /// account may share with a local one).
    pub fn my_sids() -> Option<Vec<String>> {
        let mut buffer = [0u64; 64];
        let mut token = HANDLE::default();
        let mut length = 0u32;

        unsafe {
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;

            let result = (|| {
                GetTokenInformation(
                    token,
                    TokenUser,
                    Some(buffer.as_mut_ptr().cast()),
                    std::mem::size_of_val(&buffer) as u32,
                    &mut length,
                )
                .ok()?;

                let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
                let user_sid = sid_text(user.User.Sid)?;

                GetTokenInformation(
                    token,
                    TokenOwner,
                    Some(buffer.as_mut_ptr().cast()),
                    std::mem::size_of_val(&buffer) as u32,
                    &mut length,
                )
                .ok()?;

                let owner = &*buffer.as_ptr().cast::<TOKEN_OWNER>();
                let owner_sid = sid_text(owner.Owner)?;

                Some(vec![user_sid, owner_sid])
            })();

            let _ = CloseHandle(token);
            result
        }
    }

    /// account_sid returns the SID of the Windows account `user`, `None`
    /// when it doesn't exist.
    pub fn account_sid(user: &str) -> Option<String> {
        let name = HSTRING::from(user);
        // 256 bytes is more than the largest SID; 256 characters hold a
        // computer or domain name.
        let mut sid = [0u64; 32];
        let mut sid_len = std::mem::size_of_val(&sid) as u32;
        let mut domain = [0u16; 256];
        let mut domain_len = domain.len() as u32;
        let mut kind = SID_NAME_USE::default();
        // SAFETY: buffers and lengths match.
        unsafe {
            LookupAccountNameW(
                None,
                &name,
                Some(PSID(sid.as_mut_ptr().cast())),
                &mut sid_len,
                Some(PWSTR(domain.as_mut_ptr())),
                &mut domain_len,
                &mut kind,
            )
            .ok()?;
            sid_text(PSID(sid.as_mut_ptr().cast()))
        }
    }
}

/// Copies a file unless the target already has the same size and is at
/// least as recent, creating the target's folder if needed.
///
/// A target that exists but is in use (a running macro) is left as
/// it is and the call succeeds: the copy happens at a later call, once the
/// program has closed.
///
/// A target you may not write (the bee made it, e.g. Revolution updating
/// itself, so it belongs to the bee) is deleted and copied again: the bee's
/// folder lets you delete inside it, and the new copy is yours with the
/// folder's rights. Any other copy error is returned.
pub fn copy_if_changed(source: &Path, target: &Path) -> anyhow::Result<()> {
    if same_file(source, target) {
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
        // 5 = ERROR_ACCESS_DENIED: the target belongs to someone else.
        Err(e) if e.raw_os_error() == Some(5) && target.exists() => {
            match std::fs::remove_file(target) {
                Ok(()) => std::fs::copy(source, target)
                    .map(|_| ())
                    .with_context(|| format!("cannot copy to {}", target.display())),
                // Running: the old copy stays, as above.
                Err(gone) if gone.raw_os_error() == Some(32) => Ok(()),
                Err(_) => Err(e).with_context(|| format!("cannot copy to {}", target.display())),
            }
        }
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
    /// Close Roblox and the macro and start the macro again, which opens
    /// Roblox and joins the game: what fixes a Roblox disconnected from the
    /// game, or one using too much memory.
    RestartRoblox,
    StopMacro, // close the macro and don't restart it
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
            AgentCommand::RestartRoblox => "restart-roblox",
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
            "restart-roblox" => Some(AgentCommand::RestartRoblox),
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

/// Reads the order the bee's agent has not taken yet, if any, and leaves it
/// there.
pub fn pending_command(user: &str) -> Option<AgentCommand> {
    AgentCommand::parse(&std::fs::read_to_string(command_path(user)).ok()?)
}

/// Takes back the order the bee's agent has not taken yet, if any.
pub fn clear_command(user: &str) {
    let _ = std::fs::remove_file(command_path(user));
}

/// Takes the pending order, if any, on the agent's side, and deletes the
/// file so the order runs once. Text that is not an order is deleted and
/// ignored.
pub fn take_command(user: &str) -> Option<AgentCommand> {
    take_command_from(&command_path(user))
}

/// Does `take_command` on the order file at `path`.
fn take_command_from(path: &Path) -> Option<AgentCommand> {
    let text = std::fs::read_to_string(path).ok()?;
    // Caught empty while Queenbee writes it: deleting it now would lose the
    // order, so it is read at the next check.
    if text.is_empty() {
        return None;
    }
    // When the file can't be deleted, the same order is taken again at the
    // next check. The agent has nowhere to report the error, and the bee's
    // own folder is writable by the bee, so it is ignored.
    let _ = std::fs::remove_file(path);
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
    /// Revolution Macro's window is open in the session. `None`: an agent
    /// from before the Macro view, which can't show it.
    pub revolution_window: Option<bool>,
    /// Crashed macros the agent restarted since it started; `alerts.rs`
    /// alerts when it grows. Always 0 from older agents.
    pub macro_restarts: u32,
    /// Roblox lost the game server, with the reason it gave ("Lost
    /// connection to the game server, please reconnect (Error Code: 277)"),
    /// until it joins a game again (`robloxlog.rs`). `None` from older
    /// agents.
    pub roblox_disconnected: Option<String>,
    /// You turned the macro off (in Revolution, or with Pause): nothing may
    /// start it again but you. Always false from older agents.
    pub macro_off_by_you: bool,
    /// Revolution is open but its macro was stopped or paused, whoever did
    /// it. Always false from older agents.
    pub macro_stopped: bool,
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

    /// remake_keeps_name_and_content makes a file and a folder (with a file
    /// inside) again in a temporary folder. Both must keep their name and
    /// content, nothing named `.queenbee-new` may stay behind, and the new
    /// entries belong to this account, as `reclaim_foreign` relies on.
    #[test]
    fn remake_keeps_name_and_content() {
        let root = std::env::temp_dir().join(format!("queenbee-remake-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("folder")).unwrap();
        std::fs::write(root.join("settings.yaml"), "a: 1").unwrap();
        std::fs::write(root.join("folder").join("inside.txt"), "b").unwrap();

        remake(&root.join("settings.yaml"), false).unwrap();
        remake(&root.join("folder"), true).unwrap();

        assert_eq!(
            std::fs::read_to_string(root.join("settings.yaml")).unwrap(),
            "a: 1"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("folder").join("inside.txt")).unwrap(),
            "b"
        );
        let names: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names.iter().all(|name| !name.ends_with(".queenbee-new")),
            "{names:?}"
        );
        let mine = rights::my_sids().expect("this process's SIDs");
        let owner =
            rights::owner_sid(&root.join("settings.yaml")).expect("the recreated file's owner");

        assert!(
            mine.contains(&owner),
            "expected owner {owner} to be one of the process SIDs: {mine:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Writes every order as text and reads it back, as Queenbee and the
    /// agent do through `command.txt`. It also checks that unknown text is
    /// refused rather than read as some order.
    #[test]
    fn commands_round_trip() {
        for command in [
            AgentCommand::StartMacro,
            AgentCommand::RestartMacro,
            AgentCommand::RestartRoblox,
            AgentCommand::StopMacro,
            AgentCommand::SignOut,
            AgentCommand::ImportSettings,
        ] {
            assert_eq!(AgentCommand::parse(command.as_str()), Some(command));
        }
        assert_eq!(AgentCommand::parse("format c:"), None);
    }

    /// A program is replaced while it runs: the running one goes on, its
    /// name holds the new file, and the old file is deleted by a later call
    /// once it ended. This is what lets an update reach open sessions.
    #[test]
    fn a_running_program_is_replaced() {
        let dir = std::env::temp_dir().join(format!("queenbee-replace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let target = dir.join("queenbee.exe");
        std::fs::copy(system.join("ping.exe"), &target).unwrap();
        let mut running = Command::new(&target)
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();

        let source = system.join("whoami.exe");
        replace_program(&source, &target).unwrap();
        assert!(running.try_wait().unwrap().is_none(), "it still runs");
        assert_eq!(
            std::fs::read(&target).unwrap(),
            std::fs::read(&source).unwrap()
        );
        let files = || std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(files(), 2, "the old file waits");

        running.kill().unwrap();
        running.wait().unwrap();
        // Windows may hold the file a moment after the program ended.
        for _ in 0..50 {
            replace_program(&source, &target).unwrap();
            if files() == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(files(), 1, "the old file is gone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An order is taken once, and a file caught empty while Queenbee writes
    /// it is left for the next check: deleting it lost the order.
    #[test]
    fn an_order_being_written_is_not_lost() {
        let path = std::env::temp_dir().join(format!("queenbee-order-{}", std::process::id()));
        std::fs::write(&path, "").unwrap();
        assert_eq!(take_command_from(&path), None);
        assert!(path.exists());
        std::fs::write(&path, AgentCommand::SignOut.as_str()).unwrap();
        assert_eq!(take_command_from(&path), Some(AgentCommand::SignOut));
        assert_eq!(take_command_from(&path), None);
        assert!(!path.exists());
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
