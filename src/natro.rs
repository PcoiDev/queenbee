//! natro.rs edits each bee's Natro Macro settings
//! (`Natro\settings\nm_config.ini` in its shared folder) and patches each
//! bee's Natro copy so several copies can run on one PC. Natro reads its
//! settings when it starts. So "live" editing means: back up the file, save
//! it, then ask the agent to restart the macro, and a couple of seconds
//! later Natro runs again with the new settings. The backup is taken before
//! the new file replaces the old one in a single rename, so a failed save
//! leaves either the old settings or the new ones, never half of each.
//!
//! Out of the box, Natro closes *every* Roblox of the PC when it reconnects,
//! including the ones of the other bees and yours. [`patch_owner_check`]
//! rewrites the closing line so each copy closes only the Roblox of its own
//! Windows account. The patch must survive being applied again after every
//! Natro update (`shared::recopy_natro`), so it keeps line endings and only
//! matches the original line, never its own replacement.

use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::ini::{IniFile, Setting};
use crate::shared;

/// Number of settings backups kept per bee; the oldest are deleted first
/// once a new backup goes over this count.
const MAX_BACKUPS: usize = 20;

/// config_path returns the path of the bee's Natro settings file.
pub fn config_path(user: &str) -> PathBuf {
    shared::natro_dir(user).join(r"settings\nm_config.ini")
}

/// start_hotkey returns the key that starts the bee's Natro
/// (`StartHotkey` in its settings, "F1" by default), in AutoHotkey's form.
/// A missing or unreadable settings file gives the default.
pub fn start_hotkey(user: &str) -> String {
    load(user)
        .ok()
        .and_then(|ini| {
            ini.settings()
                .into_iter()
                .find(|s| s.key.eq_ignore_ascii_case("StartHotkey") && !s.value.trim().is_empty())
        })
        .map_or_else(|| "F1".to_owned(), |s| s.value.trim().to_owned())
}

/// load reads and parses the bee's Natro settings. Natro creates the file on
/// its first start, so a bee that never ran gets an error telling the user
/// to start it once.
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

/// save writes `changes` into the bee's Natro settings file and returns how
/// many of them it found there. Settings whose key is not in the file are
/// skipped, because Natro decides which keys exist. The count includes
/// settings whose value is unchanged, so the caller passes only edited ones.
///
/// When at least one setting is found, the current file is first copied into
/// the bee's `backups` folder; a failed backup stops the save and leaves the
/// file untouched. The new text then replaces the file through a temporary
/// file and a rename. Nothing is written when no setting was found. The
/// running macro keeps its old settings until it restarts.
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

/// backup copies the current settings to `backups\nm_config-<time>.ini`
/// (time in seconds since 1970), then deletes the oldest backups beyond
/// `MAX_BACKUPS`. Two backups in the same second share a name, so the
/// second one replaces the first. Failing to delete an old one is ignored.
fn backup(user: &str) -> anyhow::Result<()> {
    let dir = shared::backups_dir(user);
    std::fs::create_dir_all(&dir)?;
    let target = dir.join(format!("nm_config-{}.ini", shared::now_seconds()));
    std::fs::copy(config_path(user), &target).context("cannot back up the settings")?;

    // Keep only the most recent backups. Names sort by time because the
    // seconds since 1970 keep the same number of digits until 2286.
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

/// Scripts of a Natro folder that close Roblox processes, relative to the
/// Natro folder. `patch_owner_check` patches both and `owner_check` reads
/// both.
const SCRIPTS: [&str; 2] = [r"submacros\natro_macro.ahk", r"submacros\Heartbeat.ahk"];

/// Natro's line that closes a Roblox process, whoever it belongs to. It sits
/// in a `for p in ComObjGet("winmgmts:")…Roblox…` loop, alone on its line.
const CLOSE_ANY: &str = "ProcessClose p.ProcessID";

/// The replacement: ask Windows who owns the process (WMI `GetOwner`) and
/// close it only if it's this account. `try` skips processes we may not
/// inspect (other accounts' ones when not admin). Still one statement, so it
/// fits in the loop without braces.
const CLOSE_MINE: &str = r#"try (p.ExecMethod_("GetOwner").User = A_UserName) && ProcessClose(p.ProcessID) ; Queenbee: only this account's Roblox"#;

/// Marker left on patched lines (part of `CLOSE_MINE`'s comment), counted
/// by `owner_check` to tell a patched folder from an unknown one.
const MARKER: &str = "Queenbee: only this account";

/// OwnerCheck tells whether a Natro folder is fixed to close only its own
/// account's Roblox. The window shows it as a badge for each Natro bee.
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

/// owner_check reports what [`patch_owner_check`] would find in `dir` (a
/// Natro folder), without changing anything. A folder without `START.bat` is
/// `Missing`. One unpatched line anywhere makes it `Unpatched`, even when
/// other lines carry the marker; with neither, it is `Unknown`.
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

/// patch_owner_check rewrites Natro's scripts in `dir` so they only close
/// the Roblox processes of the account running them (same fix as the
/// community guide "Fixing Natro Macro with 2+ RDPs"). Returns how many
/// lines changed.
///
/// It is safe to call again: patched lines no longer match, so a second
/// call changes nothing and returns 0. A missing script is skipped, and a
/// script that cannot be written stops the call with an error; scripts
/// patched before it stay patched.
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

/// patch_text is the text part of [`patch_owner_check`]: it returns the
/// patched script and how many lines it replaced. It keeps indentation and
/// line endings (CRLF or LF), and only replaces a [`CLOSE_ANY`] line when
/// the last non-blank line above it queries `Win32_Process` for Roblox, so
/// other `ProcessClose` lines in Natro stay as they are.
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
        // Blank lines don't count as "the line above", so a blank line
        // between the query and the closing line still lets it match.
        if !content.trim().is_empty() {
            previous = content;
        }
    }
    (out, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Natro's Roblox-closing loop as it appears in its scripts, with CRLF
    /// line endings and tab indentation, used as input by the tests below.
    const LOOP: &str = "\tfor p in ComObjGet(\"winmgmts:\").ExecQuery(\"SELECT * FROM Win32_Process WHERE Name LIKE '%Roblox%'\")\r\n\t\tProcessClose p.ProcessID\r\n}\r\n";

    /// patches_the_roblox_loop_and_keeps_line_endings patches the sample
    /// loop once. The closing line must get the owner check with its tabs
    /// and CRLF ending kept, and no unpatched closing line may remain.
    #[test]
    fn patches_the_roblox_loop_and_keeps_line_endings() {
        let (text, count) = patch_text(LOOP);
        assert_eq!(count, 1);
        assert!(text.contains("\r\n\t\ttry (p.ExecMethod_(\"GetOwner\").User = A_UserName)"));
        assert!(text.ends_with("Roblox\r\n}\r\n"));
        assert!(!text.lines().any(|line| line.trim() == CLOSE_ANY));
    }

    /// patching_twice_changes_nothing patches the sample loop and then
    /// patches the result again. The second pass must return the same text
    /// and a count of 0, which keeps repeated bee starts harmless.
    #[test]
    fn patching_twice_changes_nothing() {
        let (once, _) = patch_text(LOOP);
        assert_eq!(patch_text(&once), (once.clone(), 0));
    }

    /// fixes_a_real_natro runs the patch on a real Natro download, with
    /// `QUEENBEE_NATRO_SAMPLE` set to a folder holding its `submacros`
    /// scripts. It checks the fix still finds exactly one line per script
    /// and that a second pass finds none. Without the variable it passes
    /// without checking anything.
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

    /// leaves_other_process_close_lines_alone feeds a closing line whose
    /// previous line is not a Roblox process query. Nothing may be replaced,
    /// so Natro's other `ProcessClose` calls keep working as written.
    #[test]
    fn leaves_other_process_close_lines_alone() {
        let text = "x := 1\n\tProcessClose p.ProcessID\n";
        assert_eq!(patch_text(text).1, 0);
    }
}
