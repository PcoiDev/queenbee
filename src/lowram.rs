//! lowram.rs edits the Roblox files of the current account for a bee's
//! "Low RAM" mode: Roblox at its lowest graphics, so it keeps less in
//! memory. The agent calls it (as the bee, in its session) when the session
//! opens, before Roblox starts: Roblox reads these files at start and writes
//! its own settings back when it closes, so a change made while it runs
//! would be lost. Two kinds of file are changed:
//!
//! 1. `%LOCALAPPDATA%\Roblox\GlobalBasicSettings_*.xml`: the in-game
//!    "Graphics quality" set to 1 (the lowest), not automatic;
//! 2. `ClientSettings\ClientAppSettings.json` next to each installed
//!    RobloxPlayerBeta.exe: lowest textures, no anti-aliasing. Roblox only
//!    accepts a short list of such settings and ignores the others.
//!
//! Turning the mode off removes the client settings of point 2 but leaves
//! the graphics quality of point 1 where it is. The other half of the mode
//! is in the agent: every minute, the bee's programs give back the memory
//! they don't use right now (`jobs::BeeJob::trim_memory`).
//!
//! The bee's FPS cap (`cap_fps`) goes in the same GlobalBasicSettings files,
//! at the same moment and for the same reason, whether low RAM mode is on
//! or not.

use std::path::{Path, PathBuf};

/// CLIENT_FLAGS lists the Roblox client settings (name, value) that low RAM
/// mode adds to `ClientAppSettings.json`, and removes again when it is off.
const CLIENT_FLAGS: [(&str, &str); 4] = [
    // Textures at their lowest resolution: the biggest part of the memory.
    ("DFFlagTextureQualityOverrideEnabled", "True"),
    ("DFIntTextureQualityOverride", "0"),
    // No anti-aliasing: smaller frame buffers.
    ("FIntDebugForceMSAASamples", "0"),
    // Lowest rendering quality level.
    ("DFIntDebugFRMQualityLevelOverride", "1"),
];

/// apply turns low RAM mode on or off for the account running this process.
/// Roblox must be closed, otherwise it writes its own settings back over
/// these when it exits.
///
/// It never fails: files that cannot be read or written are skipped. It
/// returns a short summary for the agent's status message, or an empty
/// string when nothing changed (or `%LOCALAPPDATA%` is not set), so the
/// agent keeps its previous message.
pub fn apply(on: bool) -> String {
    let Some(roblox) = roblox_dir() else {
        return String::new();
    };
    let mut changed = 0;
    if on {
        for file in basic_settings_files(&roblox) {
            changed += usize::from(lowest_graphics(&file));
        }
    }
    for dir in client_settings_dirs(&roblox) {
        changed += usize::from(set_client_flags(&dir, on));
    }
    match (on, changed) {
        (_, 0) => String::new(),
        (true, _) => "Low RAM mode: Roblox set to its lowest graphics.".into(),
        (false, _) => "Low RAM mode off: Roblox's textures are back to normal.".into(),
    }
}

/// cap_fps sets Roblox's maximum frame rate (`FramerateCap`) to `fps` in
/// this account's GlobalBasicSettings files; 0 changes nothing. Roblox must
/// be closed, as for `apply`. Roblox creates these files the first time it
/// runs, so a bee's very first session keeps Roblox's own cap.
///
/// It never fails: unreadable or unwritable files are skipped. It returns a
/// short summary for the agent's status message, or an empty string when
/// nothing changed.
pub fn cap_fps(fps: u32) -> String {
    let Some(roblox) = roblox_dir().filter(|_| fps > 0) else {
        return String::new();
    };
    let mut changed = false;
    for file in basic_settings_files(&roblox) {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let mut new = text.clone();
        set_xml_value(&mut new, "FramerateCap", &fps.to_string());
        changed |= new != text && std::fs::write(&file, new).is_ok();
    }
    if changed {
        format!("Roblox capped at {fps} FPS.")
    } else {
        String::new()
    }
}

/// roblox_dir returns `%LOCALAPPDATA%\Roblox`, or `None` when the variable
/// is not set.
fn roblox_dir() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(Path::new(&local).join("Roblox"))
}

/// basic_settings_files lists the game's own settings files
/// (`GlobalBasicSettings_13.xml`…), leaving out Roblox Studio's. An
/// unreadable or missing Roblox folder gives an empty list.
fn basic_settings_files(roblox: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(roblox)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    name.starts_with("GlobalBasicSettings_")
                        && name.ends_with(".xml")
                        && !name.contains("Studio")
                })
                .collect()
        })
        .unwrap_or_default()
}

/// client_settings_dirs returns the `ClientSettings` folder of every
/// installed version that holds RobloxPlayerBeta.exe. The folder itself may
/// not exist yet; `set_client_flags` creates it when it writes.
fn client_settings_dirs(roblox: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(roblox.join("Versions"))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|dir| dir.join(crate::jobs::ROBLOX_PLAYER).exists())
                .map(|dir| dir.join("ClientSettings"))
                .collect()
        })
        .unwrap_or_default()
}

/// lowest_graphics sets "Graphics quality" to 1 in a GlobalBasicSettings
/// file and turns off its maximum quality. Only values that are already in
/// the file are changed (Roblox writes them all). Returns `true` if the file
/// was rewritten; an unreadable or unwritable file gives `false`.
fn lowest_graphics(file: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(file) else {
        return false;
    };
    let mut new = text.clone();
    // 1 = level 1 (0 would be "automatic").
    set_xml_value(&mut new, "SavedQualityLevel", "1");
    set_xml_value(&mut new, "GraphicsQualityLevel", "1");
    set_xml_value(&mut new, "MaxQualityEnabled", "false");
    new != text && std::fs::write(file, new).is_ok()
}

/// set_xml_value replaces the text of the first element whose `name`
/// attribute is `name`: in `<int name="GraphicsQualityLevel">5</int>`, `5`
/// becomes `value`. A name that is not in `text` leaves it unchanged.
fn set_xml_value(text: &mut String, name: &str, value: &str) {
    let marker = format!("name=\"{name}\">");
    let Some(start) = text.find(&marker).map(|at| at + marker.len()) else {
        return;
    };
    if let Some(length) = text[start..].find('<') {
        text.replace_range(start..start + length, value);
    }
}

/// set_client_flags adds (`on`) or removes the `CLIENT_FLAGS` settings in
/// `dir\ClientAppSettings.json`, keeping any other setting it has. Returns
/// `true` if the file was written.
///
/// A file that is not a valid JSON object counts as empty, so it is
/// replaced by Queenbee's settings alone (or by `{}` when turning off). No
/// file is created when turning off and there was none.
fn set_client_flags(dir: &Path, on: bool) -> bool {
    let path = dir.join("ClientAppSettings.json");
    let before = std::fs::read_to_string(&path).ok();
    let mut flags: serde_json::Map<String, serde_json::Value> = before
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    for (name, value) in CLIENT_FLAGS {
        if on {
            flags.insert(name.into(), value.into());
        } else {
            flags.remove(name);
        }
    }
    let Ok(after) = serde_json::to_string_pretty(&flags) else {
        return false;
    };
    if before.as_deref() == Some(after.as_str()) || (before.is_none() && flags.is_empty()) {
        return false;
    }
    std::fs::create_dir_all(dir).is_ok() && std::fs::write(&path, after).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// graphics_level_is_replaced edits a small GlobalBasicSettings sample
    /// with an `int` and a `token` element. Both values become 1 whatever
    /// the element type, and a missing name leaves the text unchanged.
    #[test]
    fn graphics_level_is_replaced() {
        let mut text = r#"<Properties><int name="GraphicsQualityLevel">7</int><token name="SavedQualityLevel">0</token></Properties>"#.to_owned();
        set_xml_value(&mut text, "GraphicsQualityLevel", "1");
        set_xml_value(&mut text, "SavedQualityLevel", "1");
        set_xml_value(&mut text, "Missing", "1");
        assert_eq!(
            text,
            r#"<Properties><int name="GraphicsQualityLevel">1</int><token name="SavedQualityLevel">1</token></Properties>"#
        );
    }

    /// client_flags_are_added_then_removed_keeping_others turns the flags on
    /// twice and then off in a temporary folder whose file already holds a
    /// setting of its own. The second call must report no change, and the
    /// player's own setting must survive both directions.
    #[test]
    fn client_flags_are_added_then_removed_keeping_others() {
        let dir = std::env::temp_dir().join(format!("queenbee-lowram-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ClientAppSettings.json"), r#"{"Mine": "1"}"#).unwrap();

        assert!(set_client_flags(&dir, true));
        assert!(!set_client_flags(&dir, true)); // nothing more to change
        let text = std::fs::read_to_string(dir.join("ClientAppSettings.json")).unwrap();
        assert!(text.contains("DFIntTextureQualityOverride") && text.contains("Mine"));

        assert!(set_client_flags(&dir, false));
        let text = std::fs::read_to_string(dir.join("ClientAppSettings.json")).unwrap();
        assert!(!text.contains("DFIntTextureQualityOverride") && text.contains("Mine"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
