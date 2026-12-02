//! Each bee's Natro Macro settings (`Natro\settings\nm_config.ini` in its
//! shared folder), editable while the macro runs.
//!
//! Natro reads its settings when it starts. So "live" editing = save the
//! file (after a backup), then ask the agent to restart the macro: a couple
//! of seconds later Natro runs again with the new settings.

use std::path::PathBuf;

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
