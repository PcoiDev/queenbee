//! Each bee's Natro Macro settings (`Natro\settings\nm_config.ini` in its
//! shared folder), editable while the macro runs.
//!
//! Natro reads its settings when it starts. So "live" editing = save the
//! file (after a backup), then ask the agent to restart the macro: a couple
//! of seconds later Natro runs again with the new settings.
//!
//! It also fixes each copy for several sessions on one PC: out of the box,
//! Natro closes *every* Roblox of the PC when it reconnects, including the
//! ones of the other bees and yours. [`patch_owner_check`] makes it close
//! only the Roblox of its own Windows account.

use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::ini::{IniFile, Setting};
use crate::shared;

/// Backups kept per bee (oldest deleted first).
const MAX_BACKUPS: usize = 20;

pub fn config_path(user: &str) -> PathBuf {
    shared::natro_dir(user).join(r"settings\nm_config.ini")
}

/// The bee's Natro settings. Natro creates the file on its first start.
pub fn load(user: &str) -> anyhow::Result<IniFile> {
    let path = config_path(user);
    let bytes = std::fs::read(&path).with_context(|| {
        format!(
            "{} doesn't exist yet: start the bee once so Natro creates its settings",
            path.display()
        )
    })?;
    Ok(IniFile::parse(&bytes))
}

/// Saves the changed settings, after copying the current file into the
/// bee's `backups` folder. Returns how many values changed.
pub fn save(user: &str, changes: &[Setting]) -> anyhow::Result<usize> {
    let path = config_path(user);
    let mut ini = load(user)?;
    let mut changed = 0;
    for setting in changes {
        if ini.set(&setting.section, &setting.key, &setting.value) {
            changed += 1;
        }
    }
    if changed == 0 {
        return Ok(0);
    }

    backup(user)?;
    // Write next to it then rename: never a half-written settings file.
    let temp = path.with_extension("ini.tmp");
    std::fs::write(&temp, ini.to_bytes())
        .with_context(|| format!("cannot write {}", temp.display()))?;
    std::fs::rename(&temp, &path).with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(changed)
}

/// Copies the current settings to `backups\nm_config-<time>.ini`.
fn backup(user: &str) -> anyhow::Result<()> {
    let dir = shared::backups_dir(user);
    std::fs::create_dir_all(&dir)?;
    let target = dir.join(format!("nm_config-{}.ini", shared::now_seconds()));
    std::fs::copy(config_path(user), &target).context("cannot back up the settings")?;

    // Keep only the most recent backups (names sort by time).
    let mut backups: Vec<PathBuf> = std::fs::read_dir(&dir)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("nm_config-"))
        })
        .collect();
    backups.sort();
    let excess = backups.len().saturating_sub(MAX_BACKUPS);
    for old in &backups[..excess] {
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// One Natro per session
// ---------------------------------------------------------------------------

/// Scripts of a Natro folder that close Roblox processes.
const SCRIPTS: [&str; 2] = [r"submacros\natro_macro.ahk", r"submacros\Heartbeat.ahk"];

/// Natro's line that closes a Roblox process, whoever it belongs to. It sits
/// in a `for p in ComObjGet("winmgmts:")…Roblox…` loop, alone on its line.
const CLOSE_ANY: &str = "ProcessClose p.ProcessID";

/// The replacement: ask Windows who owns the process (WMI `GetOwner`) and
/// close it only if it's this account. `try` skips processes we may not
/// inspect (other accounts' ones when not admin). Still one statement, so it
/// fits in the loop without braces.
const CLOSE_MINE: &str = r#"try (p.ExecMethod_("GetOwner").User = A_UserName) && ProcessClose(p.ProcessID) ; Queenbee: only this account's Roblox"#;

/// Marker left on patched lines.
const MARKER: &str = "Queenbee: only this account";

/// Is a Natro folder fixed to close only its own account's Roblox?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerCheck {
    /// No Natro there.
    Missing,
    /// Every line that closes Roblox checks the owner.
    Patched,
    /// At least one line still closes every Roblox of the PC.
    Unpatched,
    /// A Natro version we don't recognize: nothing to patch was found.
    Unknown,
}

/// What [`patch_owner_check`] would find in `dir` (a Natro folder).
pub fn owner_check(dir: &Path) -> OwnerCheck {
    if !dir.join("START.bat").exists() {
        return OwnerCheck::Missing;
    }
    let (mut mine, mut any) = (0, 0);
    for script in SCRIPTS {
        let Ok(text) = std::fs::read_to_string(dir.join(script)) else {
            continue;
        };
        mine += text.matches(MARKER).count();
        any += patch_text(&text).1;
    }
    match (mine, any) {
        (_, 1..) => OwnerCheck::Unpatched,
        (1.., 0) => OwnerCheck::Patched,
        _ => OwnerCheck::Unknown,
    }
}

/// Rewrites Natro's scripts in `dir` so they only close the Roblox processes
/// of the account running them (same fix as the community guide "Fixing
/// Natro Macro with 2+ RDPs"). Safe to call again: patched lines no longer
/// match. Returns how many lines changed.
pub fn patch_owner_check(dir: &Path) -> anyhow::Result<usize> {
    let mut changed = 0;
    for script in SCRIPTS {
        let path = dir.join(script);
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue; // older or newer Natro without this script
        };
        let (patched, count) = patch_text(&text);
        if count > 0 {
            std::fs::write(&path, patched)
                .with_context(|| format!("cannot patch {}", path.display()))?;
            changed += count;
        }
    }
    Ok(changed)
}

/// The text part of [`patch_owner_check`]: keeps indentation and line
/// endings (CRLF or LF), and only replaces a [`CLOSE_ANY`] line when the
/// line above lists Roblox processes.
fn patch_text(text: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len() + 256);
    let mut count = 0;
    let mut previous = "";
    // split_inclusive keeps each line's own ending.
    for line in text.split_inclusive('\n') {
        let content = line.trim_end_matches(['\r', '\n']);
        let in_roblox_loop = previous.contains("Win32_Process") && previous.contains("Roblox");
        if content.trim() == CLOSE_ANY && in_roblox_loop {
            let indent = &content[..content.len() - content.trim_start().len()];
            out.push_str(indent);
            out.push_str(CLOSE_MINE);
            out.push_str(&line[content.len()..]); // the original line ending
            count += 1;
        } else {
            out.push_str(line);
        }
        if !content.trim().is_empty() {
            previous = content;
        }
    }
    (out, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOP: &str = "\tfor p in ComObjGet(\"winmgmts:\").ExecQuery(\"SELECT * FROM Win32_Process WHERE Name LIKE '%Roblox%'\")\r\n\t\tProcessClose p.ProcessID\r\n}\r\n";

    #[test]
    fn patches_the_roblox_loop_and_keeps_line_endings() {
        let (text, count) = patch_text(LOOP);
        assert_eq!(count, 1);
        assert!(text.contains("\r\n\t\ttry (p.ExecMethod_(\"GetOwner\").User = A_UserName)"));
        assert!(text.ends_with("Roblox\r\n}\r\n"));
        assert!(!text.lines().any(|line| line.trim() == CLOSE_ANY));
    }

    #[test]
    fn patching_twice_changes_nothing() {
        let (once, _) = patch_text(LOOP);
        assert_eq!(patch_text(&once), (once.clone(), 0));
    }

    /// With `QUEENBEE_NATRO_SAMPLE` set to a folder holding Natro's
    /// `submacros` scripts, checks the fix still finds its two lines there
    /// (one per script). Skipped otherwise.
    #[test]
    fn fixes_a_real_natro() {
        let Some(dir) = std::env::var_os("QUEENBEE_NATRO_SAMPLE") else {
            return;
        };
        for script in SCRIPTS {
            let text = std::fs::read_to_string(Path::new(&dir).join(script)).unwrap();
            let (patched, count) = patch_text(&text);
            assert_eq!(count, 1, "{script}");
            assert_eq!(patch_text(&patched).1, 0);
        }
    }

    #[test]
    fn leaves_other_process_close_lines_alone() {
        let text = "x := 1\n\tProcessClose p.ProcessID\n";
        assert_eq!(patch_text(text).1, 0);
    }
}
