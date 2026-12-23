//! revolution.rs reads Revolution Macro's settings and copies them between
//! your PC, the bees and saved exports, and prepares each bee's own copy of
//! RevolutionMacro.exe.
//!
//! Where Revolution Macro keeps its settings:
//! ```text
//! <folder of RevolutionMacro.exe>\settings\
//!   settings.yaml   presets (fields, AI, hive color…) and app settings
//!                   (hotkeys, Discord, graphics…)
//!   state.yaml      default preset, each account's state (hotbar…),
//!                   window position
//!   accounts.yaml   accounts and private servers
//!   planters.yaml   planters
//! %APPDATA%\RevolutionMacro\profiles\*.movement.json
//!                   movement / AI profiles: a preset points to one by its
//!                   full path, so that path is rewritten on each copy
//! ```
//! (Revolution's sign-in, `%APPDATA%\RevolutionMacro\.auth`, is never read
//! nor copied.)
//!
//! Each bee runs its own copy of RevolutionMacro.exe, in
//! `ProgramData\Queenbee\bees\<user>\Revolution\`, so it has its own
//! `settings` folder, which Queenbee can read and write. Its profiles are in
//! its own `%APPDATA%`, which only the bee can reach: its agent mirrors
//! them into `Revolution\profiles`, and applies what Queenbee sends.
//!
//! Sending settings to a bee: Queenbee writes a *package* in the bee's
//! `Revolution\incoming\` folder (the settings files, the profiles, and
//! `parts.toml`, which says what to apply). The agent applies it with
//! Revolution closed (otherwise Revolution would write its own settings
//! back over them), right away if the session is open, or when it opens.
//! `parts.toml` is written last, so a package without it is unfinished and
//! is never applied.
//!
//! A copy merges instead of replacing, so a bee keeps what you did not tick:
//! presets are matched by name, the other parts of the YAML are replaced
//! key by key, and a target that has no settings yet starts from the
//! source's. Each preset's movement profile is a full path into one
//! account's `%APPDATA%`, which means nothing on another account, so every
//! copy rewrites those paths to the same file names in the target's
//! profiles folder.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Value};

use crate::shared;

/// Revolution's program name, used to find it running on your PC and to
/// name each bee's own copy.
pub const EXE_NAME: &str = "RevolutionMacro.exe";
// Names of Revolution's settings files inside a `settings` folder; the
// layout above says what each one holds.
const SETTINGS: &str = "settings.yaml";
const STATE: &str = "state.yaml";
const ACCOUNTS: &str = "accounts.yaml";
const PLANTERS: &str = "planters.yaml";
/// Settings files that are copied (not analytics nor statistics).
const FILES: [&str; 4] = [SETTINGS, STATE, ACCOUNTS, PLANTERS];
/// The file of a package that says which `Parts` to apply; its presence
/// marks the package as complete.
const PARTS_FILE: &str = "parts.toml";

// ---------------------------------------------------------------------------
// Where settings are
// ---------------------------------------------------------------------------

/// Location is one set of Revolution settings: its settings folder and its
/// profiles folder, which for a real Revolution live in different places.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// Folder with the `.yaml` files.
    pub settings: PathBuf,
    /// Folder with the `.movement.json` profiles.
    pub profiles: PathBuf,
}

impl Location {
    /// Returns the two folders inside `dir`, as in a package, a saved
    /// export or a bee's Revolution folder.
    fn inside(dir: &Path) -> Self {
        Self {
            settings: dir.join("settings"),
            profiles: dir.join("profiles"),
        }
    }

    /// Reports whether the location holds settings to copy: a
    /// settings.yaml, the one file every set of settings has.
    pub fn exists(&self) -> bool {
        self.settings.join(SETTINGS).is_file()
    }
}

/// Returns the folder of a bee's own Revolution Macro.
pub fn bee_folder(user: &str) -> PathBuf {
    shared::bee_dir(user).join("Revolution")
}

/// Returns the path of the bee's own RevolutionMacro.exe.
pub fn bee_exe(user: &str) -> PathBuf {
    bee_folder(user).join(EXE_NAME)
}

/// Returns a bee's settings as Queenbee can reach them; the profiles are
/// the agent's mirror, up to a minute old, not the bee's real folder.
pub fn bee_location(user: &str) -> Location {
    Location::inside(&bee_folder(user))
}

/// Returns your own Revolution Macro's settings: the `settings` folder next
/// to the exe you chose in Settings, and the profiles of your account. A
/// missing `APPDATA` gives a relative profiles path.
pub fn pc_location(exe: &Path) -> Location {
    let appdata = std::env::var_os("APPDATA").unwrap_or_default();
    Location {
        settings: exe.parent().unwrap_or(Path::new(".")).join("settings"),
        profiles: appdata_profiles(Path::new(&appdata)),
    }
}

/// Returns `%APPDATA%\RevolutionMacro\profiles` of the account whose
/// `%APPDATA%` is `appdata`.
pub fn appdata_profiles(appdata: &Path) -> PathBuf {
    appdata.join(r"RevolutionMacro\profiles")
}

/// Returns the folder of saved exports, `Drop\Revolution settings`, one
/// folder per export, in the Drop folder so the bees can reach them too.
pub fn exports_dir() -> PathBuf {
    shared::drop_dir().join("Revolution settings")
}

/// Returns the location of the saved export `name`, which may not exist.
pub fn export_location(name: &str) -> Location {
    Location::inside(&exports_dir().join(name))
}

/// Returns the names of the saved exports, sorted without regard to case.
/// Folders without a settings.yaml (an unfinished export) are left out, and
/// a missing exports folder gives an empty list.
pub fn saved_exports() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(exports_dir())
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| Location::inside(&entry.path()).exists())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort_by_key(|name| name.to_lowercase());
    names
}

/// Turns a typed export name into one usable as a folder: letters, digits,
/// spaces, `-` and `_` only, trimmed and cut to 40 characters. Removing `\`
/// and `.` also keeps the export inside the exports folder; the result may
/// be empty, which `save_export` refuses.
pub fn clean_export_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .collect();
    // Names are cut at 40 characters: two names that only differ after
    // that are the same export, and saving one replaces the other.
    cleaned.trim().chars().take(40).collect()
}

/// Returns the folder where a package for the bee waits to be applied.
fn incoming_dir(user: &str) -> PathBuf {
    bee_folder(user).join("incoming")
}

/// start_hotkey returns the key that starts the bee's Revolution
/// (see `start_key`, "F1" by default). A missing or unreadable file, or an
/// empty key, gives the default.
pub fn start_hotkey(user: &str) -> String {
    read_yaml(&bee_location(user).settings.join(SETTINGS))
        .ok()
        .flatten()
        .and_then(|settings| start_key(&settings))
        .unwrap_or_else(|| "F1".to_owned())
}

/// start_key reads the Start key from Revolution's settings: Revolution
/// writes `hotkeys.hotkeys` as a list of `{name: Start, sequence: F1}`;
/// older files had `hotkeys.start`. None when there is no non-empty key.
fn start_key(settings: &Value) -> Option<String> {
    let hotkeys = settings.get("hotkeys")?;
    let listed = hotkeys
        .get("hotkeys")
        .and_then(Value::as_sequence)
        .and_then(|list| {
            list.iter()
                .find(|entry| entry.get("name").and_then(Value::as_str) == Some("Start"))?
                .get("sequence")?
                .as_str()
        });
    let key = listed.or_else(|| hotkeys.get("start")?.as_str())?.trim();
    (!key.is_empty()).then(|| key.to_owned())
}

/// set_roblox_fps sets Revolution's own Roblox frame rate
/// (`graphics.robloxFPS` in the bee's settings.yaml) to `fps`, so Revolution
/// does not raise Roblox above the bee's FPS cap. Revolution must be closed,
/// or it writes its settings back. A bee without settings yet is left
/// alone; it returns whether the file was changed, and fails only when the
/// file can't be read or written.
pub fn set_roblox_fps(user: &str, fps: u32) -> anyhow::Result<bool> {
    let path = bee_location(user).settings.join(SETTINGS);
    let Some(mut settings) = read_yaml(&path)? else {
        return Ok(false);
    };
    let current = settings
        .get("graphics")
        .and_then(|graphics| graphics.get("robloxFPS"))
        .and_then(Value::as_u64);
    if current == Some(u64::from(fps)) {
        return Ok(false);
    }
    set(
        child(&mut settings, "graphics"),
        "robloxFPS",
        Value::from(fps),
    );
    write_yaml(&path, &settings)?;
    Ok(true)
}

/// latest_log_path returns the newest log the bee's Revolution
/// started after `since`. Revolution starts a new log file each time it
/// starts, in `logs` next to its exe, so a log created after `since`
/// belongs to the run opened then. A missing folder or file gives `None`.
///
/// Logs are told apart by their creation date, not their last change: the
/// previous run, closed just before a restart, may still write its last
/// lines (and the date Windows lists for an open file lags behind), so
/// "changed after `since`" could pick the old log and its "Starting Macro".
/// Only `.log` files count: Revolution also keeps a `debug` folder there.
pub fn latest_log_path(user: &str, since: std::time::SystemTime) -> Option<PathBuf> {
    std::fs::read_dir(bee_folder(user).join("logs"))
        .ok()?
        .flatten()
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_file())
                && entry.path().extension().is_some_and(|ext| ext.eq_ignore_ascii_case("log"))
        })
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            let born = meta.created().or_else(|_| meta.modified()).ok()?;
            (born >= since).then(|| (born, entry.path()))
        })
        .max_by_key(|(born, _)| *born)
        .map(|(_, path)| path)
}

/// latest_log returns the text of the log `latest_log_path` finds.
/// Unreadable bytes are replaced.
pub fn latest_log(user: &str, since: std::time::SystemTime) -> Option<String> {
    let bytes = std::fs::read(latest_log_path(user, since)?).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Reports whether a complete package waits for the bee: settings were
/// sent while it was off, or its agent could not apply them yet.
pub fn pending(user: &str) -> bool {
    incoming_dir(user).join(PARTS_FILE).is_file()
}

// ---------------------------------------------------------------------------
// What to copy
// ---------------------------------------------------------------------------

/// Parts says which parts of the settings a copy takes, as ticked in the
/// copy window; a package stores it in `parts.toml`. Parts missing from that
/// file take the value of `Parts::default`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Parts {
    /// Presets: fields, AI and hive color, quests, planters… (and which
    /// preset is the default one).
    pub presets: bool,
    /// The rest of settings.yaml: hotkeys, Discord, graphics, theme…
    pub app: bool,
    /// Each account's state (hotbar…) and the planters file.
    pub hotbar: bool,
    /// Accounts and private servers.
    pub accounts: bool,
    /// Movement / AI profiles.
    pub profiles: bool,
}

impl Default for Parts {
    /// Returns every part but the accounts, which hold your Roblox accounts
    /// and private servers and so are copied only when ticked.
    fn default() -> Self {
        Self {
            presets: true,
            app: true,
            hotbar: true,
            accounts: false,
            profiles: true,
        }
    }
}

impl Parts {
    /// Reports whether at least one part is ticked; a copy needs one.
    pub fn any(self) -> bool {
        self.presets || self.app || self.hotbar || self.accounts || self.profiles
    }
}

// ---------------------------------------------------------------------------
// Reading: what a set of settings holds
// ---------------------------------------------------------------------------

/// PresetInfo is one preset as the window lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PresetInfo {
    pub name: String, // as Revolution shows it
    /// "AI · blue hive · movement: FiveAiGatherPineTree".
    pub details: String,
}

/// Summary is what a set of settings holds, as the Macro page and the copy
/// window describe it. Parts whose file is missing or unreadable show as
/// empty or zero.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub presets: Vec<PresetInfo>, // in the file's order
    pub default_preset: String,   // name; empty when unknown
    /// Profile names (file names without `.movement.json`).
    pub profiles: Vec<String>,
    pub accounts: usize, // Roblox accounts in accounts.yaml
    pub servers: usize,  // private servers in accounts.yaml
}

/// Reads what `location` holds. It fails when settings.yaml is missing,
/// unreadable or not valid YAML. A bad state.yaml or accounts.yaml only
/// leaves the default preset unknown or the counts at zero, so one damaged
/// file never hides the presets.
pub fn summary(location: &Location) -> anyhow::Result<Summary> {
    let settings = read_yaml(&location.settings.join(SETTINGS))?
        .with_context(|| format!("no Revolution settings in {}", location.settings.display()))?;
    let presets = settings
        .get("presets")
        .and_then(Value::as_sequence)
        .map(|list| list.iter().map(preset_info).collect())
        .unwrap_or_default();
    let state = read_yaml(&location.settings.join(STATE)).ok().flatten();
    let default_preset = state
        .as_ref()
        .and_then(|state| state.get("config")?.get("defaultPreset")?.as_str())
        .unwrap_or_default()
        .to_owned();
    let accounts = read_yaml(&location.settings.join(ACCOUNTS)).ok().flatten();
    let count = |key: &str| {
        accounts
            .as_ref()
            .and_then(|file| file.get(key)?.as_sequence().map(Vec::len))
            .unwrap_or(0)
    };
    Ok(Summary {
        presets,
        default_preset,
        profiles: profile_files(&location.profiles)
            .iter()
            .filter_map(|path| profile_name(path))
            .collect(),
        accounts: count("accounts"),
        servers: count("servers"),
    })
}

/// Describes one preset from settings.yaml for the window: its AI hive
/// color, its movement profile when enabled, and its AI modes, joined with
/// " · ". A preset without AI settings gets empty details.
fn preset_info(preset: &Value) -> PresetInfo {
    let text = |value: Option<&Value>| value.and_then(Value::as_str).unwrap_or_default().to_owned();
    let ai = preset.get("gather").and_then(|gather| gather.get("ai"));
    let mut details = Vec::new();
    if let Some(ai) = ai {
        let color = text(ai.get("hiveColor"));
        details.push(if color.is_empty() {
            "AI".to_owned()
        } else {
            format!("AI · {color} hive")
        });
        let movement = ai.get("movementProfile");
        let on = movement
            .and_then(|m| m.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let path = text(movement.and_then(|m| m.get("path")));
        if on && let Some(name) = profile_name(Path::new(&path)) {
            details.push(format!("movement: {name}"));
        }
        for (key, label) in [
            ("ultraMode", "ultra"),
            ("lootMode", "loot"),
            ("ecoMode", "eco"),
        ] {
            if ai.get(key).and_then(Value::as_bool) == Some(true) {
                details.push(format!("{label} mode"));
            }
        }
    }
    PresetInfo {
        name: text(preset.get("name")),
        details: details.join(" · "),
    }
}

/// Returns a profile's name from its path, "FiveAiGatherPineTree" for
/// `…\FiveAiGatherPineTree.movement.json`, or `None` for another file.
fn profile_name(path: &Path) -> Option<String> {
    let name = file_name(&path.to_string_lossy())?;
    let name = name.strip_suffix(".movement.json")?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// Returns the last part of a Windows or Unix path written as text. The
/// paths come from another account's YAML, which may use either separator,
/// so `Path` (which follows this PC's rules) is not used.
fn file_name(path: &str) -> Option<String> {
    let name = path.rsplit(['\\', '/']).next()?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// Returns the `.movement.json` files of a profiles folder, sorted; a
/// missing or unreadable folder gives none.
fn profile_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.is_file()
                        && path
                            .file_name()
                            .is_some_and(|name| name.to_string_lossy().ends_with(".movement.json"))
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

// ---------------------------------------------------------------------------
// Copying
// ---------------------------------------------------------------------------

/// Copies the chosen `parts` of `from` into `to`. `to.profiles` is also
/// where the presets will look for their movement profiles, so it must be
/// the profiles folder of the account that runs `to`'s Revolution.
///
/// Settings are merged: presets with the same name are replaced and the
/// target's other presets kept, the app settings are replaced key by key,
/// and the hotbar replaces each account's state. A target with no
/// settings.yaml or state.yaml starts from the source's, whatever is ticked.
/// The movement paths are rewritten even when the profiles are not copied,
/// so they point where the target's own profiles are.
///
/// Revolution Macro must be closed for `to`, or it writes its own settings
/// back over the copy. The files are written one after the other, so a
/// failure midway leaves the ones already written; running the copy again
/// gives the same result, since every step replaces what it writes.
pub fn apply(from: &Location, to: &Location, parts: Parts) -> anyhow::Result<()> {
    let source = read_yaml(&from.settings.join(SETTINGS))?
        .with_context(|| format!("no Revolution settings in {}", from.settings.display()))?;
    std::fs::create_dir_all(&to.settings)
        .with_context(|| format!("cannot create {}", to.settings.display()))?;

    // settings.yaml. A new bee has none yet: it gets all of it (Revolution
    // may not fill what is missing).
    let target_path = to.settings.join(SETTINGS);
    let mut target = match read_yaml(&target_path)? {
        Some(target) => target,
        None => source.clone(),
    };
    if parts.app {
        copy_app_settings(&source, &mut target);
    }
    if parts.presets {
        merge_presets(&source, &mut target);
    }
    point_profiles_to(&mut target, &to.profiles);
    write_yaml(&target_path, &target)?;

    // state.yaml: the default preset and the accounts' state (hotbar…).
    let source_state = read_yaml(&from.settings.join(STATE))?;
    if let Some(source_state) = source_state
        && (parts.presets || parts.hotbar)
    {
        let state_path = to.settings.join(STATE);
        let mut state = match read_yaml(&state_path)? {
            Some(state) => state,
            None => without_window_position(source_state.clone()),
        };
        if parts.presets
            && let Some(name) = source_state
                .get("config")
                .and_then(|c| c.get("defaultPreset"))
        {
            set(child(&mut state, "config"), "defaultPreset", name.clone());
        }
        if parts.hotbar
            && let Some(macros) = source_state.get("macros")
        {
            set(&mut state, "macros", macros.clone());
        }
        write_yaml(&state_path, &state)?;
    }

    // Whole files.
    if parts.hotbar {
        copy_file(&from.settings.join(PLANTERS), &to.settings.join(PLANTERS))?;
    }
    if parts.accounts {
        copy_file(&from.settings.join(ACCOUNTS), &to.settings.join(ACCOUNTS))?;
    }
    if parts.profiles {
        for file in profile_files(&from.profiles) {
            if let Some(name) = file.file_name() {
                copy_file(&file, &to.profiles.join(name))?;
            }
        }
    }
    Ok(())
}

/// Copies every top-level key of settings.yaml except the presets from
/// `source` into `target`, replacing the target's value for each key. Keys
/// only the target has stay.
fn copy_app_settings(source: &Value, target: &mut Value) {
    let Some(source) = source.as_mapping() else {
        return;
    };
    for (key, value) in source {
        if key.as_str() != Some("presets") {
            set(target, key.as_str().unwrap_or_default(), value.clone());
        }
    }
}

/// Puts the source presets into the target: a preset with the same name
/// is replaced, a new name is added at the end, and the target's other
/// presets stay in place. A target whose `presets` is not a list gets an
/// empty one first.
fn merge_presets(source: &Value, target: &mut Value) {
    let Some(incoming) = source.get("presets").and_then(Value::as_sequence) else {
        return;
    };
    let name = |preset: &Value| preset.get("name").cloned();
    let list = child(target, "presets");
    if !list.is_sequence() {
        *list = Value::Sequence(Vec::new());
    }
    let Some(list) = list.as_sequence_mut() else {
        return;
    };
    for preset in incoming {
        match list.iter_mut().find(|p| name(p) == name(preset)) {
            Some(existing) => *existing = preset.clone(),
            None => list.push(preset.clone()),
        }
    }
}

/// Makes every preset's movement profile point into `profiles` with the
/// same file name: a full path into another account's `%APPDATA%` means
/// nothing here. Presets without a movement path are left as they are.
fn point_profiles_to(settings: &mut Value, profiles: &Path) {
    let Some(list) = settings.get_mut("presets").and_then(Value::as_sequence_mut) else {
        return;
    };
    for preset in list {
        let Some(movement) = preset
            .get_mut("gather")
            .and_then(|g| g.get_mut("ai"))
            .and_then(|ai| ai.get_mut("movementProfile"))
        else {
            continue;
        };
        let Some(name) = movement
            .get("path")
            .and_then(Value::as_str)
            .and_then(file_name)
        else {
            continue;
        };
        let path = profiles.join(name).to_string_lossy().into_owned();
        set(movement, "path", Value::String(path));
    }
}

/// Removes the window position from a state.yaml. Your PC's position is
/// for your screen and a bee's screen is smaller, so Revolution places the
/// window itself.
fn without_window_position(mut state: Value) -> Value {
    if let Some(map) = state.as_mapping_mut() {
        map.remove("positionX");
        map.remove("positionY");
    }
    state
}

// ----- To a bee, to an export -----

/// Sends settings to a bee by writing the package its agent applies: all
/// of `from`'s files and profiles, plus the `parts` to apply. A package
/// that was not applied yet is deleted first, so the newest one wins.
///
/// It fails when `from` holds no settings. The caller then tells the agent
/// to apply the package, or leaves it for the next time the session opens.
/// A failure midway leaves a package without `parts.toml`, which is never
/// applied and is replaced by the next send.
pub fn send_to_bee(from: &Location, user: &str, parts: Parts) -> anyhow::Result<()> {
    if !from.exists() {
        bail!("no Revolution settings in {}", from.settings.display());
    }
    let dir = incoming_dir(user);
    // A missing folder is the usual case; a folder that can't be deleted
    // shows up as a copy error just below.
    let _ = std::fs::remove_dir_all(&dir);
    copy_whole(from, &Location::inside(&dir))?;
    // Written last: its presence means the package is complete, so an
    // agent that looks while the files are still being copied finds no
    // package instead of applying half of one.
    std::fs::write(dir.join(PARTS_FILE), toml::to_string(&parts)?)
        .with_context(|| format!("cannot write the package for {user}"))?;
    Ok(())
}

/// Saves all of `from` as an export named `name`, replacing one with the
/// same name. What to apply is chosen when it is imported. `name` must
/// already be cleaned by `clean_export_name`; an empty one is refused.
///
/// Saving an export onto itself does nothing, since deleting the old export
/// first would delete the source. A failure midway can leave the export
/// unfinished; without its settings.yaml it is not listed.
pub fn save_export(from: &Location, name: &str) -> anyhow::Result<()> {
    if name.is_empty() {
        bail!("give the export a name");
    }
    let to = export_location(name);
    if from == &to {
        return Ok(());
    }
    if let Some(dir) = to.settings.parent() {
        // The old export goes first so no file of it survives in the new
        // one; a new name has nothing to delete, so the error is ignored.
        let _ = std::fs::remove_dir_all(dir);
    }
    copy_whole(from, &to)
}

/// Copies the settings files and the profiles as they are, without
/// merging or rewriting paths. Files `from` doesn't have are skipped, and
/// files `to` already has are overwritten.
fn copy_whole(from: &Location, to: &Location) -> anyhow::Result<()> {
    for name in FILES {
        copy_file(&from.settings.join(name), &to.settings.join(name))?;
    }
    for file in profile_files(&from.profiles) {
        if let Some(name) = file.file_name() {
            copy_file(&file, &to.profiles.join(name))?;
        }
    }
    Ok(())
}

// ----- Bee side (the agent) -----

/// Applies the package Queenbee sent, if there is one, on the agent's side.
/// `appdata` is the bee's `%APPDATA%`, where its profiles go. Revolution
/// must be closed. Returns `Ok(true)` when a package was applied and
/// `Ok(false)` when none waits.
///
/// The package is deleted only after it is applied. When applying fails, it
/// stays and is tried again at the next order or session start; applying
/// it twice gives the same result. An unreadable `parts.toml` applies the
/// default parts. The profiles are mirrored again at once, so Queenbee
/// shows the new ones without waiting for the next minute.
pub fn apply_incoming(user: &str, appdata: &Path) -> anyhow::Result<bool> {
    let dir = incoming_dir(user);
    let Ok(text) = std::fs::read_to_string(dir.join(PARTS_FILE)) else {
        return Ok(false);
    };
    let parts: Parts = toml::from_str(&text).unwrap_or_default();
    let to = Location {
        settings: bee_folder(user).join("settings"),
        profiles: appdata_profiles(appdata),
    };
    apply(&Location::inside(&dir), &to, parts)?;
    std::fs::remove_dir_all(&dir).context("cannot remove the applied package")?;
    mirror_profiles(user, appdata);
    Ok(true)
}

/// Copies the bee's profiles where Queenbee can read them
/// (`Revolution\profiles`), so they can be copied elsewhere; the agent
/// calls it about once a minute. The mirror follows the real folder:
/// profiles deleted there are deleted here too.
///
/// Errors are ignored. A file that fails stays as it was until the next
/// mirror, and Queenbee only shows a slightly older list meanwhile.
pub fn mirror_profiles(user: &str, appdata: &Path) {
    let (from, to) = (appdata_profiles(appdata), bee_location(user).profiles);
    let wanted = profile_files(&from);
    for old in profile_files(&to) {
        if !wanted
            .iter()
            .any(|file| file.file_name() == old.file_name())
        {
            let _ = std::fs::remove_file(old);
        }
    }
    for file in wanted {
        if let Some(name) = file.file_name() {
            let _ = shared::copy_if_changed(&file, &to.join(name));
        }
    }
}

// ----- Preparing a bee -----

/// Gives the bee its own RevolutionMacro.exe, copied again when yours is
/// newer; a copy that Revolution updated itself is kept. A bee set up when
/// every bee shared one copy in `bin\` also gets those shared settings
/// (see `adopt_shared_settings`). The bee's folder must already exist with
/// its rights (`shared::prepare_bee` makes it first).
pub fn prepare_bee(user: &str, source_exe: &Path) -> anyhow::Result<()> {
    shared::copy_if_newer(source_exe, &bee_exe(user))?;
    adopt_shared_settings(user)
}

/// Before each bee had its own copy, they all shared `bin\RevolutionMacro.exe`
/// and so `bin\settings`: a bee without settings of its own gets a copy of
/// those. A bee that has its own settings keeps them.
///
/// It does nothing until the bee's folder exists, because folders created
/// inside it inherit the rights that let the bee write its settings; a
/// `settings` folder made earlier would belong to you alone.
pub fn adopt_shared_settings(user: &str) -> anyhow::Result<()> {
    let old = shared::bin_dir().join("settings");
    let settings = bee_location(user).settings;
    if shared::bee_dir(user).exists()
        && !settings.join(SETTINGS).exists()
        && old.join(SETTINGS).exists()
    {
        for name in FILES {
            copy_file(&old.join(name), &settings.join(name))?;
        }
    }
    Ok(())
}

// ----- Files -----

/// Reads a YAML file, or `None` if it doesn't exist. Any other read error
/// and invalid YAML are errors naming the file.
fn read_yaml(path: &Path) -> anyhow::Result<Option<Value>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    let value = serde_yaml_ng::from_str(&text)
        .with_context(|| format!("{} is not valid YAML", path.display()))?;
    Ok(Some(value))
}

/// Writes `value` as YAML to `path`, replacing the file; the folder must
/// already exist.
fn write_yaml(path: &Path, value: &Value) -> anyhow::Result<()> {
    let text = serde_yaml_ng::to_string(value)?;
    std::fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))
}

/// Copies a file if it exists, creating the target's folder if needed. A
/// missing source is not an error: a set of settings may lack a file.
fn copy_file(from: &Path, to: &Path) -> anyhow::Result<()> {
    if !from.is_file() {
        return Ok(());
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::copy(from, to).with_context(|| format!("cannot copy {}", from.display()))?;
    Ok(())
}

// ----- YAML helpers -----

/// Sets `value[key] = data`. A `value` that isn't a mapping is replaced by
/// an empty one first, losing what it held.
fn set(value: &mut Value, key: &str, data: Value) {
    if !value.is_mapping() {
        *value = Value::Mapping(Mapping::new());
    }
    if let Some(map) = value.as_mapping_mut() {
        map.insert(Value::String(key.to_owned()), data);
    }
}

/// Returns `value[key]` for writing, created as an empty mapping when
/// missing (and `value` made a mapping as `set` does).
fn child<'a>(value: &'a mut Value, key: &str) -> &'a mut Value {
    if value.get(key).is_none() {
        set(value, key, Value::Mapping(Mapping::new()));
    }
    // Just set above if it was missing.
    value.get_mut(key).expect("key set above")
}

#[cfg(test)]
mod tests {
    use super::*;

    // Two settings.yaml files sharing a preset name ("Default"), each with
    // a preset of its own and a different theme, so a test can tell which
    // side each value came from. SOURCE has a movement path into another
    // account's AppData.
    const SOURCE: &str = r#"
presets:
  - name: Default
    gather:
      ai:
        hiveColor: blue
        movementProfile:
          enabled: true
          path: C:\Users\me\AppData\Roaming\RevolutionMacro\profiles\Pine.movement.json
  - name: Mine
    gather:
      ai:
        hiveColor: red
        ultraMode: true
theme: dark
"#;

    const TARGET: &str = r#"
presets:
  - name: Default
    gather: {}
  - name: Bee only
    gather: {}
theme: light
hotkeys:
  start: F1
"#;

    /// Parses YAML test text, panicking on invalid text.
    fn yaml(text: &str) -> Value {
        serde_yaml_ng::from_str(text).unwrap()
    }

    /// Returns the preset names of a settings.yaml, in order.
    fn names(settings: &Value) -> Vec<&str> {
        settings["presets"]
            .as_sequence()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect()
    }

    /// Merges the source presets into a target that shares one name. The
    /// shared preset must take the source's content, the target's own
    /// preset stay, the new one come last, and the app settings stay.
    #[test]
    fn presets_are_merged_by_name() {
        let mut target = yaml(TARGET);
        merge_presets(&yaml(SOURCE), &mut target);
        assert_eq!(names(&target), ["Default", "Bee only", "Mine"]);
        assert_eq!(
            target["presets"][0]["gather"]["ai"]["hiveColor"].as_str(),
            Some("blue")
        );
        // App settings untouched.
        assert_eq!(target["theme"].as_str(), Some("light"));
    }

    /// Copies the app settings only. The source's theme must replace the
    /// target's, a key only the target has must stay, and the target's
    /// presets must be untouched.
    #[test]
    fn reads_the_start_key_from_revolutions_list() {
        let listed = yaml("hotkeys:\n  hotkeys:\n    - name: Pause\n      sequence: F2\n    - name: Start\n      sequence: Ctrl+F5\n");
        assert_eq!(start_key(&listed).as_deref(), Some("Ctrl+F5"));
        assert_eq!(start_key(&yaml(TARGET)).as_deref(), Some("F1"));
        assert_eq!(start_key(&yaml("theme: dark")), None);
    }

    #[test]
    fn app_settings_keep_the_target_presets() {
        let mut target = yaml(TARGET);
        copy_app_settings(&yaml(SOURCE), &mut target);
        assert_eq!(target["theme"].as_str(), Some("dark"));
        assert_eq!(target["hotkeys"]["start"].as_str(), Some("F1"));
        assert_eq!(names(&target), ["Default", "Bee only"]);
    }

    /// Rewrites a movement path from one account's AppData into a bee's
    /// profiles folder. The file name must stay and only the folder change,
    /// or the preset would lose its profile on the bee.
    #[test]
    fn movement_profiles_point_to_the_new_account() {
        let mut settings = yaml(SOURCE);
        point_profiles_to(
            &mut settings,
            Path::new(r"C:\Users\bot1\AppData\Roaming\RevolutionMacro\profiles"),
        );
        assert_eq!(
            settings["presets"][0]["gather"]["ai"]["movementProfile"]["path"].as_str(),
            Some(r"C:\Users\bot1\AppData\Roaming\RevolutionMacro\profiles\Pine.movement.json")
        );
    }

    /// Describes the two sample presets as the window lists them. It covers
    /// the hive color, an enabled movement profile and an AI mode, joined
    /// in that order.
    #[test]
    fn presets_are_described() {
        let settings = yaml(SOURCE);
        let list = settings["presets"].as_sequence().unwrap();
        assert_eq!(
            preset_info(&list[0]).details,
            "AI · blue hive · movement: Pine"
        );
        assert_eq!(preset_info(&list[1]).details, "AI · red hive · ultra mode");
    }

    /// Cleans a typed export name holding a path and a drive colon. The
    /// result must be one plain folder name, so an export can never land
    /// outside the exports folder.
    #[test]
    fn export_names_are_folder_safe() {
        assert_eq!(clean_export_name(r" My PC\..\x: 2 "), "My PCx 2");
    }

    /// Copies real files into an empty target with the default parts, then
    /// reads the target back. The default preset, the presets and the
    /// profile must arrive, and the window position must not.
    #[test]
    fn whole_copy_round_trip() {
        let root = std::env::temp_dir().join(format!("queenbee-rev-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let from = Location::inside(&root.join("from"));
        let to = Location::inside(&root.join("to"));
        std::fs::create_dir_all(&from.settings).unwrap();
        std::fs::create_dir_all(&from.profiles).unwrap();
        std::fs::write(from.settings.join(SETTINGS), SOURCE).unwrap();
        std::fs::write(
            from.settings.join(STATE),
            "config:\n  defaultPreset: Mine\npositionX: 900\n",
        )
        .unwrap();
        std::fs::write(from.profiles.join("Pine.movement.json"), "{}").unwrap();

        apply(&from, &to, Parts::default()).unwrap();
        let summary = summary(&to).unwrap();
        assert_eq!(summary.default_preset, "Mine");
        assert_eq!(summary.profiles, ["Pine"]);
        assert_eq!(summary.presets.len(), 2);
        let state = read_yaml(&to.settings.join(STATE)).unwrap().unwrap();
        assert!(state.get("positionX").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// Copies real settings (`QUEENBEE_REV_SAMPLE` = a folder holding
/// `settings\` and `profiles\`) into `QUEENBEE_REV_OUT`, to compare them by
/// hand: `cargo test real_settings -- --ignored`. It checks real
/// Revolution files that the samples above can't cover, and does nothing
/// when either variable is missing.
#[cfg(test)]
#[test]
#[ignore]
fn real_settings_copy() {
    let (Some(sample), Some(out)) = (
        std::env::var_os("QUEENBEE_REV_SAMPLE"),
        std::env::var_os("QUEENBEE_REV_OUT"),
    ) else {
        return;
    };
    let from = Location {
        settings: Path::new(&sample).join("settings"),
        profiles: Path::new(&sample).join("profiles"),
    };
    let to = Location::inside(Path::new(&out));
    let _ = std::fs::remove_dir_all(&out);
    apply(&from, &to, Parts::default()).unwrap();
    println!("{:#?}", summary(&to).unwrap());
}
