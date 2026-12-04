//! "Low RAM" mode of a bee: Roblox at its lowest graphics, so it keeps less
//! in memory. Applied by the agent (as the bee, in its session) when the
//! session opens, before Roblox starts: Roblox reads these files at start
//! and writes its own settings back when it closes.
//!
//! 1. `%LOCALAPPDATA%\Roblox\GlobalBasicSettings_*.xml`: the in-game
//!    "Graphics quality" set to 1 (the lowest), not automatic;
//! 2. `ClientSettings\ClientAppSettings.json` next to each installed
//!    RobloxPlayerBeta.exe: lowest textures, no anti-aliasing. Roblox only
//!    accepts a short list of such settings and ignores the others.
//!
//! The other half of the mode is in the agent: every minute, the bee's
//! programs give back the memory they don't use right now
//! (`jobs::BeeJob::trim_memory`).

use std::path::{Path, PathBuf};

/// Roblox client settings set in low RAM mode: name and value.
const CLIENT_FLAGS: [(&str, &str); 4] = [
    // Textures at their lowest resolution: the biggest part of the memory.
    ("DFFlagTextureQualityOverrideEnabled", "True"),
    ("DFIntTextureQualityOverride", "0"),
    // No anti-aliasing: smaller frame buffers.
    ("FIntDebugForceMSAASamples", "0"),
    // Lowest rendering quality level.
    ("DFIntDebugFRMQualityLevelOverride", "1"),
];

/// Turns low RAM mode on or off for this account. Roblox must be closed.
/// Never fails: returns a short summary for the agent's status.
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

fn roblox_dir() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(Path::new(&local).join("Roblox"))
}

/// The game's own settings files (`GlobalBasicSettings_13.xml`…; not
/// Roblox Studio's).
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

/// `ClientSettings` folders of the installed Roblox versions.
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

/// Sets "Graphics quality" to 1 in a GlobalBasicSettings file. Only values
/// that are already in the file are changed (Roblox writes them all).
/// Returns `true` if the file changed.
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

/// In `<int name="GraphicsQualityLevel">5</int>`, replaces `5` by `value`.
fn set_xml_value(text: &mut String, name: &str, value: &str) {
    let marker = format!("name=\"{name}\">");
    let Some(start) = text.find(&marker).map(|at| at + marker.len()) else {
        return;
    };
    if let Some(length) = text[start..].find('<') {
        text.replace_range(start..start + length, value);
    }
}

/// Adds (`on`) or removes our settings in `dir\ClientAppSettings.json`,
/// keeping any other setting it has. Returns `true` if the file changed.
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
