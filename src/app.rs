//! Queenbee user interface: the logic behind the window drawn by Slint
//! (`ui/app.slint`, Windows 11 Fluent style).
//!
//! `QueenbeeApp` holds the whole state and does everything; the window only
//! shows what `sync` pushes into the `App` global and sends clicks back
//! through its callbacks (`act`, `bee-changed`, `natro-set`, `dialog-ok`…).
//! A 250 ms timer reads the sessions, tasks and installs and syncs again.
//!
//! Layout (a fixed-size window):
//! ```text
//! ┌ Hive · Macro · System ────────────────────────── New bee ┐
//! │ page of the selected tab                              │
//! │   Macro page: sections on the left, bee picker right  │
//! ├───────────────────────────────────────────────────────┤
//! │ ▶ Start all F1  ⏸ Pause all F2  ■ Stop all F3   2 of 3 │
//! └───────────────────────────────────────────────────────┘
//! ```
//! - Hive: running bees and memory at a glance, then every bee with an
//!   on/off switch; click one to open its settings right under it (saved
//!   as you change them);
//! - Macro: the selected bee's Natro settings (applied live), or its
//!   Revolution presets and the copy window;
//! - System: macro locations, RDPWrapKit, folders.
//!
//! Opening or closing a session freezes the PC for about a second (Windows
//! adds or removes a virtual screen). So bees are meant to be started once,
//! before you play, and left on; their windows open minimized. Queenbee
//! warns first if your own Roblox or Discord runs.
//!
//! Dialogs: New bee, delete confirmation, freeze warning, Windows password,
//! RDPWrapKit, close confirmation, copy Revolution settings. Right-click menus on the bees and on the
//! empty part of a page.

use std::cell::RefCell;
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime};

use slint::{CloseRequestResponse, ComponentHandle, Model, ModelRc, SharedString, VecModel};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use zeroize::Zeroizing;

use crate::config::{self, Bee, Config, MacroKind, RESOLUTIONS, ThemeChoice};
use crate::ini::Setting;
use crate::natro::OwnerCheck;
use crate::rdpwrapkit::{self, InstallEvent};
use crate::revolution::{self, Location, Parts, Summary};
use crate::sessions::{self, Session, SessionState};
use crate::shared::{self, AgentCommand, AgentStatus};
use crate::rdp::Show;
use crate::{admin, credentials, jobs, live, natro, rdp, registry, shell};

/// The window, compiled from `ui/app.slint` by `build.rs`.
mod ui {
    slint::include_modules!();
}
use ui::{App, AppWindow, BeeRow, CopyTarget, NatroCopy, PresetRow, Tone};

const NATRO_DOWNLOAD_URL: &str = "https://github.com/NatroTeam/NatroMacro/releases";
/// How often session and macro states are read again.
const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Bee settings are saved this long after the last change.
const SAVE_DELAY: Duration = Duration::from_millis(600);
/// How often the window is brought up to date.
const TICK: Duration = Duration::from_millis(250);
/// Your programs that suffer when a session opens or closes, and their names.
const SENSITIVE_APPS: [(&str, &str); 2] =
    [(jobs::ROBLOX_PLAYER, "Roblox"), ("Discord.exe", "Discord")];

/// Bees are identified by their Windows account name in lowercase
/// (Windows names are case-insensitive).
fn key(user: &str) -> String {
    user.to_lowercase()
}

/// Tabs at the top.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Hive,
    Macro,
    System,
}

impl Page {
    const ALL: [Page; 3] = [Page::Hive, Page::Macro, Page::System];

    /// Position in `ALL` (and of its tab).
    fn index(self) -> usize {
        self as usize
    }

    /// Its name (`QUEENBEE_PAGE` previews only).
    #[cfg(debug_assertions)]
    fn label(self) -> &'static str {
        match self {
            Page::Hive => "Hive",
            Page::Macro => "Macro",
            Page::System => "System",
        }
    }
}

/// What a bee is doing, as shown by badges and dots.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BeeState {
    Off,
    Opening,
    /// Session open but no window shows it: the macro can't see the game.
    NoWindow,
    /// Session open, waiting for the agent.
    Starting,
    /// Session open, macro stopped.
    Idle,
    Running,
}

impl BeeState {
    fn label(self) -> &'static str {
        match self {
            BeeState::Off => "Off",
            BeeState::Opening => "Opening",
            BeeState::NoWindow => "No window",
            BeeState::Starting => "Starting",
            BeeState::Idle => "Idle",
            BeeState::Running => "Running",
        }
    }

    fn tone(self) -> Tone {
        match self {
            BeeState::Off => Tone::Secondary,
            BeeState::Opening | BeeState::Starting | BeeState::Idle => Tone::Accent,
            BeeState::NoWindow => Tone::Warning,
            BeeState::Running => Tone::Success,
        }
    }

    /// The session exists (or is being opened): the switch is "on".
    fn is_on(self) -> bool {
        self != BeeState::Off
    }
}

/// Whole application state.
pub struct QueenbeeApp {
    /// Path of the TOML file (`None` if APPDATA could not be found).
    config_path: Option<PathBuf>,
    /// Folder where `.rdp` files are generated.
    rdp_dir: Option<PathBuf>,
    config: Config,
    /// Error from the last load.
    config_error: Option<String>,
    /// Is a password saved for each address? (`Err` = could not check)
    credential_state: HashMap<Ipv4Addr, Result<bool, String>>,
    /// Result of the last RDPWrapKit check.
    rdpwrapkit: rdpwrapkit::Status,
    /// Where we are in the RDPWrapKit installation.
    install: Install,
    /// mstsc windows opened by Queenbee, by bee.
    mstsc_windows: HashMap<String, Child>,
    /// Open Windows sessions, by bee.
    sessions: HashMap<String, Session>,
    /// Last status written by each bee's agent.
    statuses: HashMap<String, AgentStatus>,
    last_poll: Option<Instant>,
    /// Physical memory of this PC, in MB.
    total_ram_mb: u64,
    /// Selected bee.
    selected: Option<String>,
    page: Page,
    /// The selected bee's settings being edited (saved automatically).
    bee_edit: Option<BeeEdit>,
    /// The selected bee's Natro settings.
    natro: Option<NatroEditor>,
    /// Is each bee's Natro copy fixed to close only its own Roblox? (read
    /// again on refresh and after a change: the scripts are big)
    natro_checks: HashMap<String, OwnerCheck>,
    /// The open dialog, if any.
    dialog: Option<Dialog>,
    /// Password dialog (can open on top of another one).
    password_dialog: Option<PasswordDialog>,
    /// Admin task running in the background (account creation…).
    task: Option<Task>,
    /// Message shown in the corner for a few seconds.
    status: Option<StatusMessage>,
    /// Windows apps are dark (read again every 2 seconds).
    system_dark: bool,
    /// Theme the window and its title bar were last painted for.
    dark: Option<bool>,
    ticks: u32,
    /// The close was confirmed (or needs no confirmation): let it happen.
    quitting: bool,
    /// Close the window now (asked from the window, not its title bar).
    close_now: bool,
    /// A dialog just opened: its fields must be filled in the window.
    form_changed: bool,
    /// Natro settings shown (indexes in `natro.rows`), and "show them
    /// again from scratch" (text boxes typed in keep their own text).
    natro_visible: Vec<usize>,
    natro_reset: bool,
    /// The selected bee's Revolution settings, read again every few seconds.
    revolution_view: Option<RevolutionView>,
    /// Bees whose macro is being prepared (copied…) before their session
    /// opens, in the background so the window never freezes.
    preparing: HashMap<String, Preparing>,
    /// The bee shown in the Live tab.
    live: Option<LiveView>,
    /// This PC opens the bees' .rdp files without the April 2026 warning
    /// (see `rdp::rdp_files_allowed`).
    rdp_files_allowed: bool,
    /// Macro switches being prepared in the background.
    saves: Vec<Receiver<Result<String, String>>>,
}

/// A bee being prepared in a background thread.
struct Preparing {
    /// Start its macro too (Start all can open the sessions only).
    with_macro: bool,
    done: Receiver<Result<(), String>>,
}

/// The Live tab: which bee, and its last picture.
struct LiveView {
    user: String,
    /// When the picture shown was taken.
    taken: Option<SystemTime>,
    /// When we last asked the agent for pictures.
    asked: Option<Instant>,
}

/// What a Revolution bee's settings hold, as last read.
struct RevolutionView {
    user: String,
    read_at: Instant,
    summary: Option<Summary>,
    /// Settings sent while the bee was off.
    pending: bool,
}

/// A place Revolution settings can be copied from or to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Spot {
    /// Your own Revolution Macro.
    Pc,
    Bee(String),
    /// A saved export, by name.
    Export(String),
    /// A new saved export, named in the window (only as a target).
    NewExport,
}

/// The copy window.
struct CopyForm {
    sources: Vec<Spot>,
    source: usize,
    /// Where it can go, ticked or not, with a word about each.
    targets: Vec<CopyChoice>,
    /// What the source holds, or why it can't be read.
    summary: Result<Summary, String>,
    parts: Parts,
    export_name: String,
    error: Option<String>,
}

struct CopyChoice {
    spot: Spot,
    on: bool,
    note: String,
}

/// RDPWrapKit installation steps.
enum Install {
    Idle,
    Confirming,
    Running {
        events: Receiver<InstallEvent>,
        step: String,
    },
}

enum Dialog {
    NewBee(NewBeeForm),
    Delete {
        user: String,
        delete_account: bool,
    },
    /// Your Roblox / Discord runs and `action` opens or closes sessions.
    SessionWarning {
        action: Action,
        apps: Vec<String>,
        dont_ask: bool,
    },
    /// Closing Queenbee while bees are on.
    Quit {
        stop: bool,
        dont_ask: bool,
    },
    /// Copy Revolution Macro settings.
    Copy(Box<CopyForm>),
    /// Rename a bee and its Windows account.
    Rename {
        user: String,
        error: Option<String>,
    },
}

struct NewBeeForm {
    /// `true` = use an account that already exists.
    existing: bool,
    user: String,
    /// Only for an existing account (a new one gets a random password).
    password: Zeroizing<String>,
    roblox: String,
    macro_kind: MacroKind,
    width: u32,
    height: u32,
    memory_limit_mb: u32,
    error: Option<String>,
}

struct BeeEdit {
    user: String,
    bee: Bee,
    /// Changed and not saved yet, since…
    dirty_since: Option<Instant>,
}

struct NatroEditor {
    user: String,
    rows: Result<Vec<NatroRow>, String>,
    /// Sections of the file, in order.
    sections: Vec<String>,
    section: usize,
    /// Search text (empty = show the selected section).
    search: String,
}

/// A Natro setting being edited, and its value in the file.
struct NatroRow {
    setting: Setting,
    original: String,
    /// An on/off setting (shown as a switch).
    switch: bool,
}

struct PasswordDialog {
    host: Ipv4Addr,
    user: String,
    /// Wiped from memory when the dialog closes.
    password: Zeroizing<String>,
}

/// A blocking job (usually an admin task with its UAC prompt) running in
/// a background thread so the window stays responsive.
struct Task {
    label: String,
    result: Receiver<TaskResult>,
}

struct TaskResult {
    effect: Effect,
    message: String,
    is_error: bool,
}

/// What to change in the configuration once a task is done.
enum Effect {
    None,
    /// The Remote Desktop warning no longer stops the bees.
    RdpFilesAllowed,
    AddBee(Box<Bee>),
    RemoveBee(String),
    /// The bee `old` is now `new`; ask its password again if `ask_password`.
    RenameBee {
        old: String,
        new: String,
        ask_password: bool,
    },
}

struct StatusMessage {
    text: String,
    is_error: bool,
    at: Instant,
}

/// Everything the user can ask for (the window's `act` callback is turned
/// into one, see `QueenbeeApp::act`).
#[derive(Clone)]
enum Action {
    Refresh,
    InstallRdpWrapKit,
    /// Bring back the Remote Desktop warning of before (admin rights).
    AllowRdpFiles,
    NewBee,
    BrowseNatro,
    BrowseRevolution,
    Select(String),
    Show(Page),
    /// Select a bee and show one of its pages.
    OpenPage(String, Page),
    /// Open the session and start the macro.
    Start(String),
    /// Stop the macro, keep the session.
    Pause(String),
    /// Stop the macro and sign the session out.
    Stop(String),
    StartAll,
    PauseAll,
    StopAll,
    /// Show the session window (open the session if needed).
    OpenWindow(String),
    /// Same, maximized: to use the bee with the mouse and keyboard.
    FullScreen(String),
    Delete(String),
    Password(String),
    OpenFolder(PathBuf),
    /// Open the copy window for Revolution settings: from this bee
    /// (`from`), or to this bee (`to`).
    CopyRevolution {
        from: Option<String>,
        to: Option<String>,
    },
    ApplyNatro,
    UndoNatro,
    /// Copy your Natro folder again into the bee's own copy.
    UpdateNatro(String),
    /// Fix the bee's Natro copy so it only closes its own Roblox.
    FixNatro(String),
    SetSessionWarning(bool),
    SetTheme(ThemeChoice),
    SetConfirmClose(bool),
    SetStopOnClose(bool),
    /// Start all also starts the macros (otherwise: the sessions only).
    SetStartAllMacros(bool),
    /// Low RAM mode for every bee.
    LowRamAll,
    /// Minimized session windows stay in the taskbar (`true`) or leave it.
    SetWindowsInTaskbar(bool),
    /// Close the window (asks first if bees are on).
    Quit,
}

impl QueenbeeApp {
    fn new() -> Self {
        let mut app = Self {
            config_path: config::config_path().ok(),
            rdp_dir: config::app_dir().ok().map(|dir| dir.join("rdp")),
            config: Config::default(),
            config_error: None,
            credential_state: HashMap::new(),
            rdpwrapkit: rdpwrapkit::check(),
            install: Install::Idle,
            mstsc_windows: HashMap::new(),
            sessions: HashMap::new(),
            statuses: HashMap::new(),
            last_poll: None,
            total_ram_mb: total_ram_mb(),
            selected: None,
            page: Page::Hive,
            bee_edit: None,
            natro: None,
            natro_checks: HashMap::new(),
            dialog: None,
            password_dialog: None,
            task: None,
            status: None,
            system_dark: system_dark(),
            dark: None,
            ticks: 0,
            quitting: false,
            close_now: false,
            form_changed: false,
            natro_visible: Vec::new(),
            natro_reset: false,
            revolution_view: None,
            preparing: HashMap::new(),
            live: None,
            rdp_files_allowed: rdp::rdp_files_allowed(),
            saves: Vec::new(),
        };
        app.reload_config();
        app.selected = app.config.bees.first().map(|bee| key(&bee.windows_user));
        app
    }

    // ----- Configuration -----

    fn reload_config(&mut self) {
        let Some(path) = &self.config_path else {
            self.config_error = Some("%APPDATA% folder not found".into());
            return;
        };
        match Config::load(path) {
            Ok(config) => {
                self.config = config;
                self.config_error = None;
            }
            // `{:#}` displays the whole chain of errors ("invalid config: …: …").
            Err(e) => self.config_error = Some(format!("{e:#}")),
        }
        self.bee_edit = None;
        self.refresh_credentials();
        self.natro_checks.clear();
    }

    fn save_config(&mut self) -> bool {
        let Some(path) = &self.config_path else {
            return false;
        };
        match self.config.save(path) {
            Ok(()) => true,
            Err(e) => {
                self.set_status(format!("Cannot save the settings: {e:#}"), true);
                false
            }
        }
    }

    fn refresh_credentials(&mut self) {
        self.credential_state = self
            .config
            .bees
            .iter()
            .map(|bee| {
                (
                    bee.host,
                    credentials::exists(bee.host).map_err(|e| e.message()),
                )
            })
            .collect();
    }

    fn has_password(&self, bee: &Bee) -> bool {
        self.credential_state.get(&bee.host) == Some(&Ok(true))
    }

    fn set_status(&mut self, text: impl Into<String>, is_error: bool) {
        self.status = Some(StatusMessage {
            text: text.into(),
            is_error,
            at: Instant::now(),
        });
    }

    fn bee(&self, user: &str) -> Option<&Bee> {
        self.config.bee(user)
    }

    fn selected_bee(&self) -> Option<&Bee> {
        self.selected.as_deref().and_then(|user| self.bee(user))
    }

    // ----- Live state -----

    /// Reads the sessions and the agents' statuses (every 2 seconds).
    fn poll_states(&mut self) {
        if self
            .last_poll
            .is_some_and(|at| at.elapsed() < POLL_INTERVAL)
        {
            return;
        }
        self.last_poll = Some(Instant::now());
        self.system_dark = system_dark();
        self.sessions = sessions::list();
        // Minimized session windows stay out of the taskbar.
        if !self.config.general.session_windows_in_taskbar {
            for bee in &self.config.bees {
                if self.sessions.contains_key(&key(&bee.windows_user)) {
                    let pid = self.mstsc_windows.get(&key(&bee.windows_user)).map(Child::id);
                    rdp::taskbar_buttons(pid, bee.host, true);
                }
            }
        }
        self.statuses = self
            .config
            .bees
            .iter()
            .filter_map(|bee| {
                shared::read_status(&bee.windows_user)
                    .map(|status| (key(&bee.windows_user), status))
            })
            .collect();
        #[cfg(debug_assertions)]
        if std::env::var_os("QUEENBEE_DEMO").is_some() {
            self.fake_states();
        }
    }

    /// Debug builds only, with `QUEENBEE_DEMO` set: pretend the bees are in
    /// various states, to see what the interface looks like.
    #[cfg(debug_assertions)]
    fn fake_states(&mut self) {
        let states = [
            (SessionState::Connected, true, 2900, "Macro running."),
            (SessionState::Connected, true, 3850, "Macro running."),
            (SessionState::Disconnected, true, 1700, "Macro running."),
        ];
        for (bee, (state, running, used, message)) in self.config.bees.iter().zip(states) {
            let user = key(&bee.windows_user);
            self.sessions
                .insert(user.clone(), Session { id: 99, state });
            self.statuses.insert(
                user,
                AgentStatus {
                    updated: shared::now_seconds(),
                    macro_running: running,
                    roblox_running: running,
                    memory_used_mb: used,
                    memory_limit_mb: bee.memory_limit_mb,
                    message: message.into(),
                },
            );
        }
    }

    /// The bee's agent answered in the last seconds (its session is open).
    fn agent_status(&self, user: &str) -> Option<&AgentStatus> {
        let user = key(user);
        self.sessions.contains_key(&user).then_some(())?;
        self.statuses.get(&user).filter(|status| status.is_fresh())
    }

    fn state(&self, bee: &Bee) -> BeeState {
        let user = key(&bee.windows_user);
        match self.sessions.get(&user).map(|session| session.state) {
            None if self.mstsc_windows.contains_key(&user) || self.preparing.contains_key(&user) => {
                BeeState::Opening
            }
            None => BeeState::Off,
            Some(SessionState::Disconnected) => BeeState::NoWindow,
            Some(SessionState::Connected) => match self.agent_status(&bee.windows_user) {
                Some(status) if status.macro_running => BeeState::Running,
                Some(_) => BeeState::Idle,
                None => BeeState::Starting,
            },
        }
    }

    /// One line about what the bee is doing, and its color.
    fn activity(&self, bee: &Bee) -> (String, Tone) {
        let user = key(&bee.windows_user);
        if !self.sessions.contains_key(&user) {
            return if self.preparing.contains_key(&user) {
                ("Preparing its macro…".into(), Tone::Secondary)
            } else if self.mstsc_windows.contains_key(&user) {
                ("Opening the session…".into(), Tone::Secondary)
            } else {
                ("Off".into(), Tone::Secondary)
            };
        }
        match (
            self.agent_status(&bee.windows_user),
            self.statuses.get(&user),
        ) {
            // The default message adds nothing to the badge: say more.
            (Some(status), _) if status.macro_running && status.message == "Macro running." => {
                if status.roblox_running {
                    ("In Bee Swarm Simulator".into(), Tone::Normal)
                } else {
                    ("Macro running, Roblox not open yet".into(), Tone::Secondary)
                }
            }
            (Some(status), _) if status.macro_running => (status.message.clone(), Tone::Normal),
            (Some(status), _) => (status.message.clone(), Tone::Secondary),
            (None, Some(_)) => ("The agent doesn't answer".into(), Tone::Error),
            (None, None) => (
                "Signing in (the first time takes 1-2 minutes)…".into(),
                Tone::Secondary,
            ),
        }
    }

    // ----- Actions -----

    /// Does `action` open or close a session while your Roblox or Discord
    /// runs? Then it returns their names, to warn you first.
    fn freeze_risk(&self, action: &Action) -> Option<Vec<String>> {
        if self.config.general.skip_session_warning {
            return None;
        }
        // Would opening this bee connect a session (instead of showing one)?
        let connects = |bee: &Bee| matches!(self.state(bee), BeeState::Off | BeeState::NoWindow);
        let bees = &self.config.bees;
        let risky = match action {
            Action::Start(user) => self.bee(user).is_some_and(connects),
            Action::StartAll => bees.iter().any(connects),
            Action::Stop(user) => self.bee(user).is_some_and(|bee| self.state(bee).is_on()),
            Action::StopAll => bees.iter().any(|bee| self.state(bee).is_on()),
            Action::OpenWindow(user) | Action::FullScreen(user) => self.bee(user).is_some_and(|bee| {
                let pid = self.mstsc_windows.get(&key(user)).map(Child::id);
                !rdp::has_window(pid, bee.host)
            }),
            _ => false,
        };
        if !risky {
            return None;
        }
        let names: Vec<&str> = SENSITIVE_APPS.iter().map(|(exe, _)| *exe).collect();
        let running = jobs::running_here(&names);
        let apps: Vec<String> = SENSITIVE_APPS
            .iter()
            .filter(|(exe, _)| running.iter().any(|r| r == exe))
            .map(|(_, name)| (*name).to_owned())
            .collect();
        (!apps.is_empty()).then_some(apps)
    }

    /// Handles a click, after a warning if it would freeze your game.
    fn handle(&mut self, action: Action) {
        if let Some(apps) = self.freeze_risk(&action) {
            self.dialog = Some(Dialog::SessionWarning {
                action,
                apps,
                dont_ask: false,
            });
            self.form_changed = true;
            return;
        }
        self.perform(action);
    }

    fn perform(&mut self, action: Action) {
        match action {
            Action::Refresh => {
                self.rdp_files_allowed = rdp::rdp_files_allowed();
                self.reload_config();
                self.rdpwrapkit = rdpwrapkit::check();
                self.last_poll = None;
                self.natro = None;
                if self.config_error.is_none() {
                    self.set_status("Refreshed.", false);
                }
            }
            Action::AllowRdpFiles => self.run_task(
                "Changing the Remote Desktop warning".into(),
                || match admin::allow_rdp_files() {
                    Ok(()) => TaskResult {
                        effect: Effect::RdpFilesAllowed,
                        message: "Done: the bees' sessions open without a click.".into(),
                        is_error: false,
                    },
                    Err(e) => TaskResult {
                        effect: Effect::None,
                        message: format!("Cannot change the Remote Desktop warning: {e:#}"),
                        is_error: true,
                    },
                },
            ),
            Action::InstallRdpWrapKit => {
                if matches!(self.install, Install::Idle) {
                    self.install = Install::Confirming;
                }
            }
            Action::NewBee => self.open_new_bee(),
            Action::BrowseNatro => {
                // The Windows folder picker (blocks until it closes).
                let picked = rfd::FileDialog::new()
                    .set_title("Natro Macro folder (the one containing START.bat)")
                    .pick_folder();
                if let Some(folder) = picked {
                    if folder.join("START.bat").exists() {
                        self.config.general.natro_folder = Some(folder);
                        if self.save_config() {
                            self.set_status("Natro Macro folder saved.", false);
                        }
                    } else {
                        self.set_status(
                            "This folder has no START.bat. Pick the folder you extracted from Natro's zip.",
                            true,
                        );
                    }
                }
            }
            Action::BrowseRevolution => {
                let picked = rfd::FileDialog::new()
                    .set_title("Revolution Macro")
                    .add_filter("Program", &["exe"])
                    .pick_file();
                if let Some(file) = picked {
                    self.config.general.revolution_exe = Some(file);
                    if self.save_config() {
                        self.set_status("Revolution Macro saved.", false);
                    }
                }
            }
            Action::Select(user) => {
                self.flush_bee_edit();
                self.selected = Some(key(&user));
            }
            Action::Show(page) => {
                self.flush_bee_edit();
                self.page = page;
            }
            Action::Start(user) => self.start(&user, true),
            Action::Pause(user) => {
                if self.agent_status(&user).is_some() {
                    match shared::send_command(&user, AgentCommand::StopMacro) {
                        Ok(()) => self.set_status(
                            format!("Pausing {user}: the macro stops, the session stays open."),
                            false,
                        ),
                        Err(e) => self.set_status(format!("{e:#}"), true),
                    }
                    self.last_poll = None;
                }
            }
            Action::Stop(user) => self.stop(&user),
            Action::StartAll => {
                let users: Vec<String> = self
                    .config
                    .bees
                    .iter()
                    .filter(|bee| self.state(bee) != BeeState::Running)
                    .map(|bee| bee.windows_user.clone())
                    .collect();
                let with_macro = !self.config.general.start_all_without_macros;
                for user in &users {
                    self.start(user, with_macro);
                }
                if users.len() > 1 && !self.status.as_ref().is_some_and(|s| s.is_error) {
                    let what = if with_macro { "" } else { " (sessions only)" };
                    self.set_status(format!("Starting {} bees{what}…", users.len()), false);
                }
            }
            Action::PauseAll => {
                let users: Vec<String> = self
                    .config
                    .bees
                    .iter()
                    .filter(|bee| self.state(bee) == BeeState::Running)
                    .map(|bee| bee.windows_user.clone())
                    .collect();
                for user in users {
                    let _ = shared::send_command(&user, AgentCommand::StopMacro);
                }
                self.set_status("Pausing: the macros stop, the sessions stay open.", false);
                self.last_poll = None;
            }
            Action::StopAll => {
                let users: Vec<String> = self
                    .config
                    .bees
                    .iter()
                    .filter(|bee| self.state(bee).is_on())
                    .map(|bee| bee.windows_user.clone())
                    .collect();
                for user in &users {
                    self.stop(user);
                }
            }
            Action::OpenWindow(user) => self.show_window(&user, Show::Normal),
            Action::FullScreen(user) => self.show_window(&user, Show::Maximized),
            Action::Delete(user) => {
                if let Some(bee) = self.bee(&user) {
                    self.dialog = Some(Dialog::Delete {
                        user: bee.windows_user.clone(),
                        delete_account: bee.managed,
                    });
                    self.form_changed = true;
                }
            }
            Action::Password(user) => {
                if let Some(bee) = self.bee(&user) {
                    self.password_dialog = Some(PasswordDialog {
                        host: bee.host,
                        user: bee.windows_user.clone(),
                        password: Zeroizing::new(String::new()),
                    });
                    self.form_changed = true;
                }
            }
            Action::OpenFolder(dir) => {
                let _ = std::fs::create_dir_all(&dir);
                let _ = Command::new("explorer.exe").arg(dir).spawn();
            }
            Action::CopyRevolution { from, to } => self.open_copy(from, to),
            Action::OpenPage(user, page) => {
                self.perform(Action::Select(user));
                self.perform(Action::Show(page));
            }
            Action::ApplyNatro => self.apply_natro(),
            Action::UndoNatro => {
                if let Some(NatroEditor { rows: Ok(rows), .. }) = &mut self.natro {
                    for row in rows {
                        row.setting.value = row.original.clone();
                    }
                }
                self.natro_reset = true;
            }
            Action::UpdateNatro(user) => {
                match shared::recopy_natro(&user, &self.config.general) {
                    Ok(()) => {
                        let mut message = format!("{user}'s Natro copy updated.");
                        if self.agent_status(&user).is_some() {
                            let _ = shared::send_command(&user, AgentCommand::RestartMacro);
                            message.push_str(" Restarting the macro…");
                        }
                        self.set_status(message, false);
                    }
                    Err(e) => self.set_status(format!("Cannot update {user}'s Natro: {e:#}"), true),
                }
                self.natro_checks.remove(&key(&user));
            }
            Action::FixNatro(user) => {
                match natro::patch_owner_check(&shared::natro_dir(&user)) {
                    Ok(_) => self.set_status(
                        format!("{user}'s Natro now only closes {user}'s Roblox."),
                        false,
                    ),
                    Err(e) => self.set_status(format!("{e:#}"), true),
                }
                self.natro_checks.remove(&key(&user));
            }
            Action::SetSessionWarning(warn) => {
                self.config.general.skip_session_warning = !warn;
                self.save_config();
            }
            Action::SetTheme(choice) => {
                // The window follows in `sync`.
                self.config.general.theme = choice;
                self.save_config();
            }
            Action::SetConfirmClose(ask) => {
                self.config.general.skip_close_confirm = !ask;
                self.save_config();
            }
            Action::SetStopOnClose(stop) => {
                self.config.general.stop_bees_on_close = stop;
                self.save_config();
            }
            Action::SetWindowsInTaskbar(on) => {
                self.config.general.session_windows_in_taskbar = on;
                self.save_config();
                if on {
                    for bee in &self.config.bees {
                        let pid = self.mstsc_windows.get(&key(&bee.windows_user)).map(Child::id);
                        rdp::taskbar_buttons(pid, bee.host, false);
                    }
                }
            }
            Action::LowRamAll => {
                // The open form would save its own copy over this: save it
                // first, and start it again from the new settings.
                self.flush_bee_edit();
                self.bee_edit = None;
                for bee in &mut self.config.bees {
                    bee.low_ram = true;
                }
                if self.save_config() {
                    self.set_status(
                        "Low RAM mode on for every bee (graphics: next time each session opens).",
                        false,
                    );
                }
            }
            Action::SetStartAllMacros(on) => {
                self.config.general.start_all_without_macros = !on;
                self.save_config();
            }
            Action::Quit => self.close_now = self.close_requested(),
        }
    }

    /// Is the bee's Natro copy fixed? (cached: the scripts are big)
    fn natro_check(&mut self, user: &str) -> OwnerCheck {
        *self
            .natro_checks
            .entry(key(user))
            .or_insert_with(|| natro::owner_check(&shared::natro_dir(user)))
    }

    fn open_new_bee(&mut self) {
        let general = &self.config.general;
        // Suggest the macro that is set up.
        let macro_kind = if general.natro_folder.is_none() && general.revolution_exe.is_some() {
            MacroKind::Revolution
        } else {
            MacroKind::Natro
        };
        self.dialog = Some(Dialog::NewBee(NewBeeForm {
            existing: false,
            user: self.config.next_free_user(),
            password: Zeroizing::new(String::new()),
            roblox: String::new(),
            macro_kind,
            width: RESOLUTIONS[0].0,
            height: RESOLUTIONS[0].1,
            memory_limit_mb: config::DEFAULT_MEMORY_LIMIT_MB,
            error: None,
        }));
        self.form_changed = true;
    }

    /// Turns a bee on: prepares its macro (in the background: copying a
    /// macro takes a moment), then opens its session and, if `with_macro`,
    /// asks its agent to start the macro (see `finish_start`).
    fn start(&mut self, user: &str, with_macro: bool) {
        self.flush_bee_edit();
        let Some(mut bee) = self.bee(user).cloned() else {
            return;
        };
        if self.preparing.contains_key(&key(user)) {
            return; // already on its way
        }
        if !self.has_password(&bee) {
            self.set_status(
                format!(
                    "No saved password for {}: enter it first.",
                    bee.windows_user
                ),
                true,
            );
            self.handle(Action::Password(bee.windows_user));
            return;
        }
        if !with_macro {
            // Its plan must not start the macro at logon either.
            bee.start_macro = false;
        }
        let general = self.config.general.clone();
        let (sender, done) = mpsc::channel();
        std::thread::spawn(move || {
            let result = shared::prepare_bee(&bee, &general).map_err(|e| format!("{e:#}"));
            let _ = sender.send(result);
        });
        self.preparing
            .insert(key(user), Preparing { with_macro, done });
        self.last_poll = None;
    }

    /// Bees whose preparation finished: open their session.
    fn poll_preparing(&mut self) {
        let finished: Vec<(String, bool, Result<(), String>)> = self
            .preparing
            .iter()
            .filter_map(|(user, preparing)| match preparing.done.try_recv() {
                Ok(result) => Some((user.clone(), preparing.with_macro, result)),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some((
                    user.clone(),
                    preparing.with_macro,
                    Err("the preparation stopped unexpectedly".into()),
                )),
            })
            .collect();
        for (user, with_macro, result) in finished {
            self.preparing.remove(&user);
            match result {
                Ok(()) => self.finish_start(&user, with_macro),
                Err(e) => self.set_status(format!("Cannot start {user}: {e}"), true),
            }
        }
    }

    /// Second half of `start`, once the bee's macro is ready.
    fn finish_start(&mut self, user: &str, with_macro: bool) {
        let Some(bee) = self.bee(user).cloned() else {
            return;
        };
        // Picked up by the agent within 2 seconds, or right after logon.
        if with_macro
            && let Err(e) = shared::send_command(&bee.windows_user, AgentCommand::StartMacro)
        {
            self.set_status(format!("{e:#}"), true);
            return;
        }
        self.natro_checks.remove(&key(user));
        // A connected session just gets the order: opening a window again
        // would reconnect it, and freeze the PC for nothing.
        let connected = matches!(
            self.state(&bee),
            BeeState::Starting | BeeState::Idle | BeeState::Running
        );
        if connected || self.open_window(&bee, Show::Minimized) {
            self.set_status(format!("Starting {}…", bee.windows_user), false);
        }
        self.last_poll = None;
    }

    /// Shows the bee's session window (opens the session if it has none).
    fn show_window(&mut self, user: &str, how: Show) {
        if let Some(bee) = self.bee(user).cloned() {
            let pid = self.mstsc_windows.get(&key(user)).map(Child::id);
            if !rdp::show(pid, bee.host, how) {
                self.open_window(&bee, how);
            }
        }
    }

    /// Turns a bee off: the agent stops the macro and signs the session out.
    fn stop(&mut self, user: &str) {
        let Some(bee) = self.bee(user).cloned() else {
            return;
        };
        let name = bee.windows_user.clone();
        let Some(session) = self.sessions.get(&key(&name)).copied() else {
            // Not open yet: just close the window being opened.
            if let Some(mut child) = self.mstsc_windows.remove(&key(&name)) {
                let _ = child.kill();
            }
            return;
        };
        if self.agent_status(&name).is_some() {
            match shared::send_command(&name, AgentCommand::SignOut) {
                Ok(()) => self.set_status(format!("Stopping {name}…"), false),
                Err(e) => self.set_status(format!("{e:#}"), true),
            }
        } else {
            // No agent to ask: sign the session out with admin rights.
            self.run_task(
                format!("Signing {name} out"),
                move || match admin::sign_out(session.id) {
                    Ok(()) => TaskResult {
                        effect: Effect::None,
                        message: format!("{name} is off."),
                        is_error: false,
                    },
                    Err(e) => TaskResult {
                        effect: Effect::None,
                        message: format!("Cannot sign {name} out: {e:#}"),
                        is_error: true,
                    },
                },
            );
        }
        self.last_poll = None;
    }

    /// Opens the bee's session in an mstsc window, shown `how` (minimized:
    /// without taking the focus). Returns `false` on error.
    fn open_window(&mut self, bee: &Bee, how: Show) -> bool {
        if !self.rdpwrapkit.is_installed() {
            self.set_status("Install RDPWrapKit first (System tab).", true);
            return false;
        }
        if !self.has_password(bee) {
            self.handle(Action::Password(bee.windows_user.clone()));
            return false;
        }
        let user = key(&bee.windows_user);
        if self.mstsc_windows.contains_key(&user) {
            return true; // already open
        }
        let Some(rdp_dir) = self.rdp_dir.clone() else {
            return false;
        };
        match rdp::launch(
            bee,
            self.rdpwrapkit.rdp_port,
            &self.config.general,
            &rdp_dir,
        ) {
            Ok(child) => {
                if how == Show::Minimized {
                    rdp::keep_minimized(child.id(), bee.host);
                } else {
                    // The .rdp file opens it minimized: bring it up.
                    let (pid, host) = (child.id(), bee.host);
                    std::thread::spawn(move || {
                        for _ in 0..50 {
                            std::thread::sleep(Duration::from_millis(200));
                            if rdp::show(Some(pid), host, how) {
                                break;
                            }
                        }
                    });
                }
                self.mstsc_windows.insert(user, child);
                if self.rdp_files_allowed {
                    self.set_status(format!("Opening {}…", bee.windows_user), false);
                } else {
                    self.set_status(
                        format!(
                            "Opening {}… If Windows asks \"Unknown remote connection\", \
                             see System > Remote Desktop.",
                            bee.windows_user
                        ),
                        true,
                    );
                }
                true
            }
            Err(e) => {
                self.set_status(format!("{e:#}"), true);
                false
            }
        }
    }

    // ----- Background tasks -----

    fn run_task(&mut self, label: String, job: impl FnOnce() -> TaskResult + Send + 'static) {
        if self.task.is_some() {
            self.set_status("Wait for the current task to finish.", true);
            return;
        }
        // The result is picked up by `poll_task` (every tick).
        let (sender, result) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(job());
        });
        self.task = Some(Task { label, result });
    }

    fn poll_task(&mut self) {
        let Some(task) = &self.task else { return };
        let result = match task.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => TaskResult {
                effect: Effect::None,
                message: "The task stopped unexpectedly.".into(),
                is_error: true,
            },
        };
        self.task = None;
        match result.effect {
            Effect::None => {}
            Effect::AddBee(bee) => {
                self.selected = Some(key(&bee.windows_user));
                self.config.bees.push(*bee);
                self.save_config();
            }
            Effect::RenameBee {
                old,
                new,
                ask_password,
            } => {
                if let Some(bee) = self
                    .config
                    .bees
                    .iter_mut()
                    .find(|bee| key(&bee.windows_user) == key(&old))
                {
                    bee.windows_user = new.clone();
                }
                self.save_config();
                if let Some(dir) = &self.rdp_dir {
                    let _ = std::fs::remove_file(dir.join(format!("{old}.rdp")));
                }
                self.selected = Some(key(&new));
                self.bee_edit = None;
                self.natro = None;
                self.revolution_view = None;
                self.live = None;
                self.natro_checks.clear();
                if ask_password {
                    self.perform(Action::Password(new));
                }
            }
            Effect::RdpFilesAllowed => self.rdp_files_allowed = true,
            Effect::RemoveBee(user) => {
                self.config
                    .bees
                    .retain(|bee| key(&bee.windows_user) != key(&user));
                self.save_config();
                self.bee_edit = None;
                self.natro = None;
                self.selected = self.config.bees.first().map(|bee| key(&bee.windows_user));
            }
        }
        self.refresh_credentials();
        self.last_poll = None;
        self.set_status(result.message, result.is_error);
    }

    /// Checks the "New bee" form and starts the admin task.
    fn create_bee(&mut self, form: &mut NewBeeForm) -> bool {
        let user = form.user.trim().to_owned();
        let error = if let Err(e) = config::validate_user_name(&user) {
            Some(format!("{e}"))
        } else if self.bee(&user).is_some() {
            Some(format!("{user} is already a bee."))
        } else if form.existing && form.password.is_empty() {
            Some("Enter the account's Windows password.".into())
        } else {
            self.missing_macro(form.macro_kind)
        };
        if error.is_some() {
            form.error = error;
            return false;
        }

        let host = self.config.next_free_host();
        let mut bee = Bee::new(user.clone(), host);
        bee.roblox.username = form.roblox.trim().to_owned();
        bee.roblox.macro_kind = form.macro_kind;
        bee.width = form.width;
        bee.height = form.height;
        bee.memory_limit_mb = form.memory_limit_mb;
        bee.managed = !form.existing;

        let existing = form.existing;
        if existing {
            // Your own Credential Manager: no admin rights needed.
            if let Err(e) = credentials::save(host, &user, &form.password) {
                form.error = Some(format!("Cannot save the password: {}", e.message()));
                return false;
            }
        }
        let general = self.config.general.clone();
        self.run_task(format!("Setting up {user}"), move || {
            let account = if existing {
                admin::adopt_account(&user)
            } else {
                admin::create_account(&user, host)
            };
            if let Err(e) = account {
                if existing {
                    let _ = credentials::delete(host);
                }
                return TaskResult {
                    effect: Effect::None,
                    message: format!("Cannot set up {user}: {e:#}"),
                    is_error: true,
                };
            }
            // Copy its macro and write its plan.
            let (message, is_error) = match shared::prepare_bee(&bee, &general) {
                Ok(()) => (format!("{user} is ready: press Start."), false),
                Err(e) => (format!("{user} was created, but: {e:#}"), true),
            };
            TaskResult {
                effect: Effect::AddBee(Box::new(bee)),
                message,
                is_error,
            }
        });
        true
    }

    /// Error to show if the chosen macro isn't set up yet.
    fn missing_macro(&self, kind: MacroKind) -> Option<String> {
        let general = &self.config.general;
        match kind {
            MacroKind::Natro if general.natro_folder.is_none() => {
                Some("Choose your Natro Macro folder in the System tab first.".into())
            }
            MacroKind::Revolution if general.revolution_exe.is_none() => {
                Some("Choose RevolutionMacro.exe in the System tab first.".into())
            }
            _ => None,
        }
    }

    fn delete_bee(&mut self, user: String, delete_account: bool) {
        let Some(bee) = self.bee(&user).cloned() else {
            return;
        };
        // The session ends: forget its window.
        if let Some(mut child) = self.mstsc_windows.remove(&key(&user)) {
            let _ = child.kill();
        }
        self.run_task(format!("Deleting {user}"), move || {
            let result = if delete_account {
                admin::delete_account(&user)
            } else {
                admin::release_account(&user)
            };
            if let Err(e) = result {
                return TaskResult {
                    effect: Effect::None,
                    message: format!("Cannot delete {user}: {e:#}"),
                    is_error: true,
                };
            }
            let _ = credentials::delete(bee.host);
            let (message, is_error) = match shared::remove_bee(&user) {
                Ok(()) => (format!("{user} deleted."), false),
                Err(e) => (
                    format!("{user} deleted, but some files remain: {e:#}"),
                    true,
                ),
            };
            TaskResult {
                effect: Effect::RemoveBee(user),
                message,
                is_error,
            }
        });
    }

    /// Opens the Rename dialog (the bee must be off).
    fn open_rename(&mut self, user: &str) {
        let Some(bee) = self.bee(user).cloned() else {
            return;
        };
        if self.state(&bee).is_on() {
            self.set_status(format!("Stop {} first: it can't be renamed while on.", bee.windows_user), true);
            return;
        }
        self.dialog = Some(Dialog::Rename {
            user: bee.windows_user,
            error: None,
        });
        self.form_changed = true;
    }

    /// Checks the new name and starts the admin task. `Err` = what's wrong
    /// (the dialog stays open).
    fn rename_bee(&mut self, user: &str, new: &str) -> Result<(), String> {
        let new = new.trim().to_owned();
        config::validate_user_name(&new).map_err(|e| format!("{e}"))?;
        let Some(bee) = self.bee(user).cloned() else {
            return Err("This bee doesn't exist anymore.".into());
        };
        if new == bee.windows_user {
            return Err("That's already its name.".into());
        }
        if key(&new) != key(user) && self.bee(&new).is_some() {
            return Err(format!("{new} is already a bee."));
        }
        if self.state(&bee).is_on() {
            return Err("Stop this bee first.".into());
        }
        self.flush_bee_edit();
        if let Some(mut child) = self.mstsc_windows.remove(&key(user)) {
            let _ = child.kill();
        }
        let old = bee.windows_user.clone();
        let managed = bee.managed;
        self.run_task(format!("Renaming {old} to {new}"), move || {
            if let Err(e) = admin::rename_account(&old, &new, bee.host, managed) {
                return TaskResult {
                    effect: Effect::None,
                    message: format!("Cannot rename {old}: {e:#}"),
                    is_error: true,
                };
            }
            let (message, is_error) = match shared::rename_bee(&old, &new) {
                Ok(()) if managed => (format!("{old} is now {new}."), false),
                Ok(()) => (
                    format!("{old} is now {new}: enter its Windows password again."),
                    false,
                ),
                Err(e) => (format!("{old} is now {new}, but {e:#}"), true),
            };
            TaskResult {
                effect: Effect::RenameBee {
                    old,
                    new,
                    ask_password: !managed,
                },
                message,
                is_error,
            }
        });
        Ok(())
    }

    // ----- Bee settings, saved automatically -----

    /// Saves the edited bee if it changed and the delay has passed.
    fn autosave_bee_edit(&mut self) {
        if self
            .bee_edit
            .as_ref()
            .and_then(|edit| edit.dirty_since)
            .is_some_and(|since| since.elapsed() >= SAVE_DELAY)
        {
            self.flush_bee_edit();
        }
    }

    /// Saves the edited bee now if it changed.
    fn flush_bee_edit(&mut self) {
        let Some(edit) = &mut self.bee_edit else {
            return;
        };
        if edit.dirty_since.take().is_none() {
            return;
        }
        let bee = edit.bee.clone();
        let name = bee.windows_user.clone();
        let Some(index) = self
            .config
            .bees
            .iter()
            .position(|b| key(&b.windows_user) == key(&name))
        else {
            return;
        };
        if self.config.bees[index] == bee {
            return;
        }
        let macro_changed = bee.roblox.macro_kind != self.config.bees[index].roblox.macro_kind;
        if macro_changed && let Some(error) = self.missing_macro(bee.roblox.macro_kind) {
            // Put the old macro back in the form.
            if let Some(edit) = &mut self.bee_edit {
                edit.bee.roblox.macro_kind = self.config.bees[index].roblox.macro_kind;
            }
            self.set_status(error, true);
            return;
        }
        let previous = std::mem::replace(&mut self.config.bees[index], bee.clone());
        if !self.save_config() {
            self.config.bees[index] = previous;
            return;
        }
        if macro_changed {
            // The new macro must be copied first: in the background, the
            // window stays responsive (see `poll_saves`).
            self.natro = None;
            let restart = self.agent_status(&name).is_some();
            let general = self.config.general.clone();
            let (sender, done) = mpsc::channel();
            let user = name.clone();
            std::thread::spawn(move || {
                let name = user;
                let result = shared::prepare_bee(&bee, &general)
                    .and_then(|()| {
                        if restart {
                            shared::send_command(&name, AgentCommand::RestartMacro)?;
                        }
                        Ok(format!("{name}: macro switched."))
                    })
                    .map_err(|e| format!("{name}: saved, but {e:#}"));
                let _ = sender.send(result);
            });
            self.saves.push(done);
            self.set_status(format!("{name}: saved, switching macro…"), false);
            return;
        }
        // Only the plan: the agent applies a new memory limit at once.
        match shared::write_plan(&bee) {
            Ok(()) => self.set_status(format!("{name}: saved."), false),
            Err(e) => self.set_status(format!("{name}: saved, but {e:#}"), true),
        }
    }

    /// Macro switches finished in the background: say how it went.
    fn poll_saves(&mut self) {
        let mut results = Vec::new();
        self.saves.retain(|done| match done.try_recv() {
            Ok(result) => {
                results.push(result);
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
        });
        for result in results {
            match result {
                Ok(text) => self.set_status(text, false),
                Err(text) => self.set_status(text, true),
            }
        }
    }

    // ----- Natro settings -----

    fn load_natro(&mut self, user: &str) {
        let rows: Result<Vec<NatroRow>, String> = natro::load(user)
            .map(|ini| {
                ini.settings()
                    .into_iter()
                    .map(|setting| NatroRow {
                        switch: looks_like_switch(&setting),
                        original: setting.value.clone(),
                        setting,
                    })
                    .collect()
            })
            .map_err(|e| format!("{e:#}"));
        let mut sections: Vec<String> = Vec::new();
        if let Ok(rows) = &rows {
            for row in rows {
                if !sections.contains(&row.setting.section) {
                    sections.push(row.setting.section.clone());
                }
            }
        }
        let (section, search) = match self.natro.take() {
            Some(old) if old.user == key(user) => (old.section, old.search),
            _ => (0, String::new()),
        };
        self.natro = Some(NatroEditor {
            user: key(user),
            rows,
            section: section.min(sections.len().saturating_sub(1)),
            sections,
            search,
        });
        self.natro_reset = true;
    }

    fn apply_natro(&mut self) {
        let Some(editor) = &self.natro else { return };
        let Ok(rows) = &editor.rows else { return };
        let user = editor.user.clone();
        let changes: Vec<Setting> = rows
            .iter()
            .filter(|row| row.setting.value != row.original)
            .map(|row| row.setting.clone())
            .collect();
        match natro::save(&user, &changes) {
            Ok(count) => {
                let mut message = format!("{count} Natro setting(s) saved (backup kept).");
                if self.agent_status(&user).is_some() {
                    let _ = shared::send_command(&user, AgentCommand::RestartMacro);
                    message.push_str(" Restarting the macro…");
                }
                self.set_status(message, false);
                self.load_natro(&user);
            }
            Err(e) => self.set_status(format!("Cannot save the Natro settings: {e:#}"), true),
        }
    }

    // ----- Revolution Macro settings -----

    fn spot_label(spot: &Spot) -> String {
        match spot {
            Spot::Pc => "Your PC".into(),
            Spot::Bee(user) => user.clone(),
            Spot::Export(name) => format!("Saved: {name}"),
            Spot::NewExport => "New saved export".into(),
        }
    }

    /// Where a place keeps its settings (`None`: your Revolution isn't set,
    /// or a new export).
    fn spot_location(&self, spot: &Spot) -> Option<Location> {
        match spot {
            Spot::Pc => self
                .config
                .general
                .revolution_exe
                .as_deref()
                .map(revolution::pc_location),
            Spot::Bee(user) => Some(revolution::bee_location(user)),
            Spot::Export(name) => Some(revolution::export_location(name)),
            Spot::NewExport => None,
        }
    }

    fn revolution_bees(&self) -> Vec<String> {
        self.config
            .bees
            .iter()
            .filter(|bee| bee.roblox.macro_kind == MacroKind::Revolution)
            .map(|bee| bee.windows_user.clone())
            .collect()
    }

    /// Opens the copy window: from `from` (a bee) or your PC, to `to`.
    fn open_copy(&mut self, from: Option<String>, to: Option<String>) {
        let mut sources = Vec::new();
        if self.config.general.revolution_exe.is_some() {
            sources.push(Spot::Pc);
        }
        sources.extend(self.revolution_bees().into_iter().map(Spot::Bee));
        sources.extend(revolution::saved_exports().into_iter().map(Spot::Export));
        if sources.is_empty() {
            self.set_status("Choose RevolutionMacro.exe in the System tab first.", true);
            return;
        }
        let wanted = from.map(Spot::Bee);
        let source = wanted
            .and_then(|spot| sources.iter().position(|s| *s == spot))
            .unwrap_or(0);
        let ticked: Vec<Spot> = to.map(Spot::Bee).into_iter().collect();
        let mut form = CopyForm {
            targets: self.copy_targets(&sources[source], &ticked),
            summary: Err(String::new()),
            parts: Parts::default(),
            export_name: revolution::clean_export_name(
                &Self::spot_label(&sources[source]).replace("Saved: ", ""),
            ),
            error: None,
            sources,
            source,
        };
        form.summary = self.copy_summary(&form);
        self.dialog = Some(Dialog::Copy(Box::new(form)));
        self.form_changed = true;
    }

    /// Where settings from `source` can go: the other Revolution bees, your
    /// PC, a new export. `ticked` stay ticked.
    fn copy_targets(&self, source: &Spot, ticked: &[Spot]) -> Vec<CopyChoice> {
        let mut spots: Vec<Spot> = self.revolution_bees().into_iter().map(Spot::Bee).collect();
        if self.config.general.revolution_exe.is_some() {
            spots.push(Spot::Pc);
        }
        spots.push(Spot::NewExport);
        spots
            .into_iter()
            .filter(|spot| spot != source)
            .map(|spot| {
                let note = match &spot {
                    Spot::Bee(user) if revolution::pending(user) => {
                        "settings already waiting".into()
                    }
                    Spot::Bee(user) if self.agent_status(user).is_some() => {
                        "on: applied now, its macro restarts".into()
                    }
                    Spot::Bee(_) => "off: applied when it starts".into(),
                    Spot::Pc if !jobs::running_here(&[revolution::EXE_NAME]).is_empty() => {
                        "close your Revolution first".into()
                    }
                    Spot::Pc => "your own Revolution Macro".into(),
                    _ => "in the Drop folder".into(),
                };
                CopyChoice {
                    on: ticked.contains(&spot),
                    spot,
                    note,
                }
            })
            .collect()
    }

    fn copy_summary(&self, form: &CopyForm) -> Result<Summary, String> {
        let spot = &form.sources[form.source];
        let location = self
            .spot_location(spot)
            .ok_or_else(|| "Choose RevolutionMacro.exe in the System tab first.".to_owned())?;
        revolution::summary(&location).map_err(|_| match spot {
            Spot::Bee(user) => {
                format!("{user} has no Revolution settings yet: they appear after its first start.")
            }
            _ => "No Revolution settings here yet: start Revolution once.".to_owned(),
        })
    }

    /// Another source was picked in the copy window.
    fn copy_source_changed(&mut self, index: usize) {
        let Some(Dialog::Copy(mut form)) = self.dialog.take() else {
            return;
        };
        if index < form.sources.len() && index != form.source {
            form.source = index;
            let ticked: Vec<Spot> = form
                .targets
                .iter()
                .filter(|choice| choice.on)
                .map(|choice| choice.spot.clone())
                .collect();
            form.targets = self.copy_targets(&form.sources[index], &ticked);
            form.summary = self.copy_summary(&form);
            form.error = None;
        }
        self.dialog = Some(Dialog::Copy(form));
    }

    /// Does the copy. `false` = something failed: the window stays open
    /// and says what.
    fn copy_revolution(&mut self, form: &mut CopyForm) -> bool {
        let Some(from) = self.spot_location(&form.sources[form.source]) else {
            form.error = Some("Choose RevolutionMacro.exe in the System tab first.".into());
            return false;
        };
        let chosen: Vec<Spot> = form
            .targets
            .iter()
            .filter(|choice| choice.on)
            .map(|choice| choice.spot.clone())
            .collect();
        if chosen.iter().any(|spot| *spot != Spot::NewExport) && !form.parts.any() {
            form.error = Some("Tick at least one thing to copy.".into());
            return false;
        }
        let (mut done, mut errors) = (Vec::new(), Vec::new());
        for spot in chosen {
            let result = match &spot {
                Spot::Bee(user) => self
                    .send_revolution(&from, user, form.parts)
                    .map(|now| format!("{user} ({})", if now { "now" } else { "when it starts" })),
                Spot::Pc if !jobs::running_here(&[revolution::EXE_NAME]).is_empty() => {
                    Err(anyhow::anyhow!("close your Revolution Macro first"))
                }
                Spot::Pc => match self.spot_location(&Spot::Pc) {
                    Some(to) => {
                        revolution::apply(&from, &to, form.parts).map(|()| "your PC".to_owned())
                    }
                    None => continue,
                },
                Spot::NewExport => {
                    let name = revolution::clean_export_name(&form.export_name);
                    revolution::save_export(&from, &name).map(|()| format!("export \"{name}\""))
                }
                Spot::Export(_) => continue,
            };
            match result {
                Ok(text) => done.push(text),
                Err(e) => errors.push(format!("{}: {e:#}", Self::spot_label(&spot))),
            }
        }
        if !done.is_empty() {
            self.set_status(
                format!("Revolution settings copied to {}.", done.join(", ")),
                false,
            );
        }
        if errors.is_empty() {
            self.revolution_view = None; // read again
            true
        } else {
            form.error = Some(errors.join("\n"));
            false
        }
    }

    /// Sends settings to a bee; `Ok(true)` if it applies them now (on).
    fn send_revolution(&self, from: &Location, user: &str, parts: Parts) -> anyhow::Result<bool> {
        if !shared::bee_dir(user).exists() {
            anyhow::bail!("start it once first");
        }
        revolution::send_to_bee(from, user, parts)?;
        if self.agent_status(user).is_some() {
            shared::send_command(user, AgentCommand::ImportSettings)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// The Live tab: while it shows a bee that is on, asks its agent for
    /// pictures of its screen and shows the newest one.
    fn sync_live(&mut self, ui: &AppWindow, selected: Option<&Bee>) {
        let g = ui.global::<App>();
        let shown = self.page == Page::Hive && g.get_hive_open() && g.get_bee_section() == 3;
        let Some(bee) = selected.filter(|_| shown) else {
            if self.live.take().is_some() {
                g.set_live_frame(slint::Image::default());
                g.set_live_has_frame(false);
            }
            return;
        };
        let user = key(&bee.windows_user);
        if self.live.as_ref().is_none_or(|live| live.user != user) {
            self.live = Some(LiveView {
                user: user.clone(),
                taken: None,
                asked: None,
            });
            g.set_live_frame(slint::Image::default());
            g.set_live_has_frame(false);
        }
        let agent = self.agent_status(&bee.windows_user).is_some();
        let on = self.state(bee).is_on();
        let Some(live) = self.live.as_mut() else {
            return;
        };
        if agent && live.asked.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
            live::request(&user);
            live.asked = Some(Instant::now());
        }
        if let Some(frame) = live::read_frame(&user, live.taken) {
            let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                &frame.pixels,
                frame.width,
                frame.height,
            );
            g.set_live_frame(slint::Image::from_rgba8(buffer));
            g.set_live_has_frame(true);
            live.taken = Some(frame.taken);
        }
        let age = live
            .taken
            .and_then(|taken| taken.elapsed().ok())
            .map(|age| age.as_secs());
        g.set_live_text(
            match (on, agent, age) {
                (false, _, _) => "Start this bee to see it live.".to_owned(),
                (true, false, _) => "Waiting for the session to be ready…".to_owned(),
                (true, true, Some(age)) if age < 3 => "Live".to_owned(),
                (true, true, Some(age)) => format!("Last picture {age} s ago"),
                (true, true, None) => "Waiting for the first picture…".to_owned(),
            }
            .into(),
        );
    }

    /// Reads the selected Revolution bee's settings again if they are a few
    /// seconds old (the bee may have changed them).
    fn refresh_revolution_view(&mut self) {
        let Some(bee) = self.selected_bee() else {
            self.revolution_view = None;
            return;
        };
        if bee.roblox.macro_kind != MacroKind::Revolution {
            self.revolution_view = None;
            return;
        }
        let user = key(&bee.windows_user);
        let fresh = self.revolution_view.as_ref().is_some_and(|view| {
            view.user == user && view.read_at.elapsed() < Duration::from_secs(3)
        });
        if !fresh {
            // Settings from the time every bee shared one copy: now its own.
            let _ = revolution::adopt_shared_settings(&user);
            self.revolution_view = Some(RevolutionView {
                summary: revolution::summary(&revolution::bee_location(&user)).ok(),
                pending: revolution::pending(&user),
                user,
                read_at: Instant::now(),
            });
        }
    }

    // ----- Closing Queenbee -----

    fn any_bee_on(&self) -> bool {
        self.config.bees.iter().any(|bee| self.state(bee).is_on())
    }

    /// The window is asked to close (title bar or "Close Queenbee"): asks
    /// first while bees are on (unless told not to), and stops them on the
    /// way out if that is what Settings says. `true` = close now.
    fn close_requested(&mut self) -> bool {
        if self.quitting {
            return true;
        }
        if self.any_bee_on() && !self.config.general.skip_close_confirm {
            if self.dialog.is_none() {
                self.dialog = Some(Dialog::Quit {
                    stop: self.config.general.stop_bees_on_close,
                    dont_ask: false,
                });
                self.form_changed = true;
            }
            false
        } else {
            self.quitting = true;
            self.stop_bees_if_asked();
            true
        }
    }

    fn stop_bees_if_asked(&self) {
        if !self.config.general.stop_bees_on_close {
            return;
        }
        for bee in self
            .config
            .bees
            .iter()
            .filter(|bee| self.state(bee).is_on())
        {
            let _ = shared::send_command(&bee.windows_user, AgentCommand::SignOut);
        }
    }

    // ----- RDPWrapKit -----

    /// Starts the RDPWrapKit installation in a background thread.
    fn start_install(&mut self) {
        let (sender, events) = mpsc::channel();
        std::thread::spawn(move || {
            rdpwrapkit::download_and_install(|event| {
                let _ = sender.send(event);
            });
        });
        self.install = Install::Running {
            events,
            step: "Preparing…".into(),
        };
    }

    fn poll_install(&mut self) {
        let Install::Running { events, step } = &mut self.install else {
            return;
        };
        loop {
            match events.try_recv() {
                Ok(InstallEvent::Step(text)) => *step = text,
                Ok(InstallEvent::Finished(result)) => {
                    self.install = Install::Idle;
                    self.rdpwrapkit = rdpwrapkit::check();
                    match result {
                        Ok(text) => self.set_status(text, false),
                        Err(text) => {
                            self.set_status(format!("RDPWrapKit installation: {text}"), true)
                        }
                    }
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.install = Install::Idle;
                    return;
                }
            }
        }
    }

    // =====================================================================
    // The window: what it asks for
    // =====================================================================

    /// Every tick: background work and live states.
    fn tick(&mut self) {
        // Forget mstsc windows that were closed
        // (`try_wait` returns `Ok(None)` while the process is still running).
        self.mstsc_windows
            .retain(|_, child| matches!(child.try_wait(), Ok(None)));
        self.poll_install();
        self.poll_preparing();
        self.poll_saves();
        self.poll_task();
        self.poll_states();
        self.autosave_bee_edit();
        self.ticks = self.ticks.saturating_add(1);
    }

    /// A click in the window: `kind` says what, `arg` is usually a bee.
    fn act(&mut self, kind: &str, arg: &str, ui: &AppWindow) {
        let user = arg.to_owned();
        let number = arg.parse::<usize>().unwrap_or(0);
        let action = match kind {
            "refresh" => Action::Refresh,
            "install-rdp" => Action::InstallRdpWrapKit,
            "allow-rdp-files" => Action::AllowRdpFiles,
            "new-bee" => Action::NewBee,
            "browse-natro" => Action::BrowseNatro,
            "browse-revolution" => Action::BrowseRevolution,
            "choose-macro" => {
                ui.global::<App>().set_system_section(1);
                Action::Show(Page::System)
            }
            "select" => Action::Select(user),
            "show" => Action::Show(Page::ALL.get(number).copied().unwrap_or(Page::Hive)),
            "bee-settings" => {
                // Its settings open under its row in the Hive.
                ui.global::<App>().set_hive_open(true);
                Action::OpenPage(user, Page::Hive)
            }
            "macro-settings" => Action::OpenPage(user, Page::Macro),
            "start" => Action::Start(user),
            "pause" => Action::Pause(user),
            "stop" => Action::Stop(user),
            "start-all" => Action::StartAll,
            "pause-all" => Action::PauseAll,
            "stop-all" => Action::StopAll,
            "open-window" => Action::OpenWindow(user),
            "fullscreen" => Action::FullScreen(user),
            "delete" => Action::Delete(user),
            "password" => Action::Password(user),
            "rename" => return self.open_rename(&user),
            "open-natro" => Action::OpenFolder(shared::natro_dir(&user)),
            "open-backups" => Action::OpenFolder(shared::backups_dir(&user)),
            "open-drop" => Action::OpenFolder(shared::drop_dir()),
            "open-rev-exports" => Action::OpenFolder(revolution::exports_dir()),
            "open-shared" => Action::OpenFolder(shared::root()),
            "open-app-dir" => match config::app_dir() {
                Ok(dir) => Action::OpenFolder(dir),
                Err(_) => return,
            },
            "rev-copy-to" => Action::CopyRevolution {
                from: None,
                to: Some(user),
            },
            "rev-copy-from" => Action::CopyRevolution {
                from: Some(user),
                to: None,
            },
            "rc-source" => return self.copy_source_changed(number),
            "rc-target" => {
                if let Some(Dialog::Copy(form)) = &mut self.dialog
                    && let Some(choice) = form.targets.get_mut(number)
                {
                    choice.on = !choice.on;
                    form.error = None;
                }
                return;
            }
            "update-natro" => Action::UpdateNatro(user),
            "fix-natro" => Action::FixNatro(user),
            "apply-natro" => Action::ApplyNatro,
            "undo-natro" => Action::UndoNatro,
            "natro-section" => {
                if let Some(editor) = &mut self.natro {
                    editor.section = number.min(editor.sections.len().saturating_sub(1));
                }
                return;
            }
            "natro-search" => {
                if let Some(editor) = &mut self.natro {
                    editor.search = user;
                }
                return;
            }
            "natro-download" => return shell::open_url(NATRO_DOWNLOAD_URL),
            "rdp-project" => return shell::open_url(rdpwrapkit::PROJECT_URL),
            "theme" => Action::SetTheme(
                [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark]
                    .get(number)
                    .copied()
                    .unwrap_or_default(),
            ),
            "ask-close" => Action::SetConfirmClose(arg == "1"),
            "stop-on-close" => Action::SetStopOnClose(arg == "1"),
            "start-all-macros" => Action::SetStartAllMacros(arg == "1"),
            "low-ram-all" => Action::LowRamAll,
            "windows-in-taskbar" => Action::SetWindowsInTaskbar(arg == "1"),
            "warn-freeze" => Action::SetSessionWarning(arg == "1"),
            "quit" => Action::Quit,
            _ => return,
        };
        self.handle(action);
    }

    /// The selected bee's settings follow it; the Natro settings are read
    /// when the Macro page shows them.
    fn ensure_editors(&mut self) {
        let Some(bee) = self.selected_bee().cloned() else {
            self.bee_edit = None;
            return;
        };
        let user = key(&bee.windows_user);
        if self.bee_edit.as_ref().is_none_or(|edit| edit.user != user) {
            self.bee_edit = Some(BeeEdit {
                user: user.clone(),
                bee: bee.clone(),
                dirty_since: None,
            });
        }
        if self.page == Page::Macro
            && bee.roblox.macro_kind == MacroKind::Natro
            && self.natro.as_ref().is_none_or(|editor| editor.user != user)
        {
            self.load_natro(&bee.windows_user);
        }
    }

    /// A setting of the selected bee changed (saved a moment later).
    fn bee_changed(&mut self, field: &str, value: &str) {
        self.ensure_editors();
        let Some(edit) = &mut self.bee_edit else {
            return;
        };
        let b = &mut edit.bee;
        let before = b.clone();
        let number = value.parse::<i64>().unwrap_or(-1);
        let index = usize::try_from(number).ok();
        match field {
            "roblox" => b.roblox.username = value.to_owned(),
            "macro" => {
                if let Some(kind) = index.and_then(|i| MacroKind::ALL.get(i)) {
                    b.roblox.macro_kind = *kind;
                }
            }
            "start-macro" => b.start_macro = value == "1",
            "open-roblox" => b.open_roblox = value == "1",
            "resolution" => {
                if let Some(&(w, h)) = index.and_then(|i| RESOLUTIONS.get(i)) {
                    (b.width, b.height) = (w, h);
                }
            }
            "memory" => b.memory_limit_mb = u32::try_from(number).unwrap_or(0),
            "low-ram" => b.low_ram = value == "1",
            _ => {}
        }
        if *b != before {
            edit.dirty_since = Some(Instant::now());
        }
    }

    fn natro_set(&mut self, index: usize, value: &str) {
        if let Some(NatroEditor { rows: Ok(rows), .. }) = &mut self.natro
            && let Some(row) = rows.get_mut(index)
        {
            row.setting.value = value.to_owned();
        }
    }

    /// The main button of a dialog.
    fn dialog_ok(&mut self, name: &str, ui: &AppWindow) {
        let g = ui.global::<App>();
        match (name, self.dialog.take()) {
            ("new", Some(Dialog::NewBee(mut form))) => {
                form.existing = g.get_nb_existing();
                form.user = g.get_nb_user().into();
                form.password = Zeroizing::new(g.get_nb_password().into());
                form.roblox = g.get_nb_roblox().into();
                let index = |i: i32| usize::try_from(i).unwrap_or(0);
                form.macro_kind = MacroKind::ALL[index(g.get_nb_macro()).min(1)];
                (form.width, form.height) =
                    RESOLUTIONS[index(g.get_nb_res()).min(RESOLUTIONS.len() - 1)];
                form.memory_limit_mb = u32::try_from(g.get_nb_memory()).unwrap_or(0);
                if self.create_bee(&mut form) {
                    g.set_nb_password(SharedString::new());
                } else {
                    self.dialog = Some(Dialog::NewBee(form));
                }
            }
            ("delete", Some(Dialog::Delete { user, .. })) => {
                self.delete_bee(user, g.get_del_account());
            }
            ("warn", Some(Dialog::SessionWarning { action, .. })) => {
                if g.get_warn_dont_ask() {
                    self.config.general.skip_session_warning = true;
                    self.save_config();
                }
                self.perform(action);
            }
            ("copy", Some(Dialog::Copy(mut form))) => {
                form.parts = Parts {
                    presets: g.get_rc_p_presets(),
                    app: g.get_rc_p_app(),
                    hotbar: g.get_rc_p_hotbar(),
                    accounts: g.get_rc_p_accounts(),
                    profiles: g.get_rc_p_profiles(),
                };
                form.export_name = g.get_rc_export_name().into();
                if !self.copy_revolution(&mut form) {
                    self.dialog = Some(Dialog::Copy(form));
                }
            }
            ("rename", Some(Dialog::Rename { user, .. })) => {
                let new: String = g.get_rn_name().into();
                if let Err(error) = self.rename_bee(&user, &new) {
                    self.dialog = Some(Dialog::Rename {
                        user,
                        error: Some(error),
                    });
                }
            }
            ("quit", Some(Dialog::Quit { .. })) => {
                self.config.general.stop_bees_on_close = g.get_quit_stop();
                self.config.general.skip_close_confirm = g.get_quit_dont_ask();
                self.save_config();
                self.quitting = true;
                self.stop_bees_if_asked();
                self.close_now = true;
            }
            (_, dialog) => {
                self.dialog = dialog;
                match name {
                    "password" => self.save_password(ui),
                    "install" if matches!(self.install, Install::Confirming) => {
                        self.start_install();
                    }
                    _ => {}
                }
            }
        }
    }

    fn save_password(&mut self, ui: &AppWindow) {
        let g = ui.global::<App>();
        let Some(mut dialog) = self.password_dialog.take() else {
            return;
        };
        // shortcut: the window's own copy of the text can't be wiped, only
        // emptied; ours is (`Zeroizing`).
        dialog.password = Zeroizing::new(g.get_pw_text().into());
        g.set_pw_text(SharedString::new());
        if dialog.password.is_empty() {
            self.password_dialog = Some(dialog);
            return;
        }
        let result = credentials::save(dialog.host, &dialog.user, &dialog.password);
        let user = dialog.user.clone();
        // Dropping the dialog wipes the password (thanks to `Zeroizing`).
        drop(dialog);
        match result {
            Ok(()) => self.set_status(format!("Password for {user} saved."), false),
            Err(e) => self.set_status(format!("Cannot save it: {}", e.message()), true),
        }
        self.refresh_credentials();
    }

    /// Cancel (or Escape) in a dialog.
    fn dialog_cancel(&mut self, name: &str, ui: &AppWindow) {
        let g = ui.global::<App>();
        match name {
            "password" => {
                self.password_dialog = None;
                g.set_pw_text(SharedString::new());
            }
            "install" => {
                if matches!(self.install, Install::Confirming) {
                    self.install = Install::Idle;
                }
            }
            _ => {
                self.dialog = None;
                g.set_nb_password(SharedString::new());
            }
        }
    }

    // =====================================================================
    // The window: what it shows
    // =====================================================================

    /// A bee as the Hive list and the selected bee's pages show it.
    fn bee_row(&self, bee: &Bee) -> BeeRow {
        let state = self.state(bee);
        let agent = self.agent_status(&bee.windows_user);
        // Off: which account and macro. On: what it is doing right now.
        let (detail, detail_tone) = if state.is_on() {
            self.activity(bee)
        } else if bee.roblox.username.is_empty() {
            (bee.roblox.macro_kind.label().to_owned(), Tone::Secondary)
        } else {
            (
                format!(
                    "{} · {}",
                    bee.roblox.username,
                    bee.roblox.macro_kind.label()
                ),
                Tone::Secondary,
            )
        };
        let (memory, memory_tone) = match agent {
            Some(status) if status.memory_limit_mb > 0 => {
                let fraction = status.memory_used_mb as f32 / status.memory_limit_mb as f32;
                let tone = if fraction < 0.8 {
                    Tone::Normal
                } else if fraction < 0.95 {
                    Tone::Warning
                } else {
                    Tone::Error
                };
                (
                    format!(
                        "{} / {}",
                        gigabytes(status.memory_used_mb),
                        gigabytes(u64::from(status.memory_limit_mb))
                    ),
                    tone,
                )
            }
            Some(status) => (gigabytes(status.memory_used_mb), Tone::Normal),
            None => (String::new(), Tone::Secondary),
        };
        BeeRow {
            user: bee.windows_user.as_str().into(),
            on: state.is_on(),
            running: state == BeeState::Running,
            state: state.label().into(),
            state_tone: state.tone(),
            detail: detail.into(),
            detail_tone,
            memory: memory.into(),
            memory_tone,
            revolution: bee.roblox.macro_kind == MacroKind::Revolution,
            agent: agent.is_some(),
        }
    }

    /// Pushes the whole state into the window (unchanged values cost
    /// nothing: Slint ignores them).
    fn sync(&mut self, ui: &AppWindow, models: &Models) {
        self.ensure_editors();
        let g = ui.global::<App>();
        let s = |text: &str| SharedString::from(text);

        // ----- Frame -----
        let bees = self.config.bees.clone();
        let states: Vec<BeeState> = bees.iter().map(|bee| self.state(bee)).collect();
        let running = states.iter().filter(|s| **s == BeeState::Running).count();
        let used_mb: u64 = bees
            .iter()
            .filter_map(|bee| self.agent_status(&bee.windows_user))
            .map(|status| status.memory_used_mb)
            .sum();
        g.set_page(self.page.index() as i32);
        update_model(
            &models.bees,
            bees.iter().map(|bee| self.bee_row(bee)).collect(),
        );
        update_model(
            &models.names,
            bees.iter().map(|bee| s(&bee.windows_user)).collect(),
        );
        let selected = self.selected_bee().cloned();
        let selected_index = self
            .selected
            .as_ref()
            .and_then(|user| bees.iter().position(|bee| &key(&bee.windows_user) == user));
        g.set_selected_index(selected_index.map_or(-1, |i| i as i32));
        g.set_selected_user(
            selected
                .as_ref()
                .map_or_else(SharedString::new, |bee| s(&bee.windows_user)),
        );
        g.set_running_text(
            match bees.len() {
                0 => "No bees yet".to_owned(),
                count if used_mb > 0 => {
                    format!("{running} of {count} running · {}", gigabytes(used_mb))
                }
                count => format!("{running} of {count} running"),
            }
            .into(),
        );
        g.set_can_start(states.iter().any(|s| *s != BeeState::Running));
        g.set_start_macros(!self.config.general.start_all_without_macros);
        g.set_can_pause(running > 0);
        g.set_can_stop(states.iter().any(|s| s.is_on()));

        // Info bars.
        g.set_task_text(self.task.as_ref().map_or_else(SharedString::new, |task| {
            format!("{}… Accept the Windows prompt if one appears.", task.label).into()
        }));
        let installing = match &self.install {
            Install::Running { step, .. } => step.clone(),
            _ => String::new(),
        };
        g.set_install_step(installing.into());
        let (message, button) = if self.rdpwrapkit.is_ready() {
            ("", "")
        } else if !self.rdpwrapkit.is_installed() {
            ("RDPWrapKit is needed to open several sessions.", "Install")
        } else {
            ("The Remote Desktop service is stopped.", "Repair")
        };
        g.set_rdp_message(message.into());
        g.set_rdp_button(button.into());
        let general = self.config.general.clone();
        g.set_macro_missing(general.natro_folder.is_none() && general.revolution_exe.is_none());
        g.set_config_error(self.config_error.clone().unwrap_or_default().into());

        // Toast: slides in, stays a few seconds, fades out.
        if let Some(status) = &self.status {
            let stay = if status.is_error { 8.0 } else { 3.5 };
            g.set_toast_text(s(&status.text));
            g.set_toast_error(status.is_error);
            g.set_toast_shown(status.at.elapsed().as_secs_f32() < stay);
        }

        // Memory limits.
        let max_mb = (self.total_ram_mb / 1024).clamp(2, 32) as i32 * 1024;
        g.set_mem_min(config::MIN_MEMORY_LIMIT_MB as i32);
        g.set_mem_max(max_mb);
        g.set_mem_default(config::DEFAULT_MEMORY_LIMIT_MB as i32);

        // ----- Hive: memory of all the bees, against this PC's -----
        let allowed_mb: u64 = bees.iter().map(|bee| u64::from(bee.memory_limit_mb)).sum();
        let total = self.total_ram_mb.max(1) as f32;
        g.set_stat_running(format!("{running} of {}", bees.len()).into());
        g.set_stat_used(gigabytes(used_mb).into());
        g.set_stat_total(format!("of {}", gigabytes(self.total_ram_mb)).into());
        g.set_stat_allowed(if allowed_mb == 0 {
            "No limits".into()
        } else {
            gigabytes(allowed_mb).into()
        });
        g.set_mem_used(used_mb as f32 / total);
        g.set_mem_allowed(allowed_mb as f32 / total);
        g.set_mem_warning(allowed_mb as f32 > total * 0.9);
        g.set_some_off(states.iter().any(|s| !s.is_on()));

        // ----- Selected bee -----
        if let Some(bee) = &selected {
            g.set_sel(self.bee_row(bee));
            g.set_b_host(bee.host.to_string().into());
            g.set_b_managed(bee.managed);
            g.set_b_has_password(self.has_password(bee));
            let check = match self.natro_check(&bee.windows_user) {
                OwnerCheck::Patched => 0,
                OwnerCheck::Unpatched => 1,
                OwnerCheck::Unknown => 2,
                OwnerCheck::Missing => 3,
            };
            g.set_b_natro_check(check);
        } else {
            g.set_sel(BeeRow::default());
        }
        if let Some(edit) = &self.bee_edit {
            let b = &edit.bee;
            g.set_b_roblox(s(&b.roblox.username));
            g.set_b_macro(
                MacroKind::ALL
                    .iter()
                    .position(|k| *k == b.roblox.macro_kind)
                    .unwrap_or(0) as i32,
            );
            g.set_b_start_macro(b.start_macro);
            g.set_b_open_roblox(b.open_roblox);
            let res = RESOLUTIONS
                .iter()
                .position(|&(w, h)| w == b.width && h == b.height);
            g.set_b_res(res.map_or(-1, |i| i as i32));
            g.set_b_memory(b.memory_limit_mb as i32);
            g.set_b_low_ram(b.low_ram);
        }

        // ----- Live view of the selected bee -----
        self.sync_live(ui, selected.as_ref());

        // ----- Revolution settings of the selected bee -----
        self.refresh_revolution_view();
        let view = self.revolution_view.as_ref();
        let summary = view.and_then(|view| view.summary.as_ref());
        g.set_r_pending(view.is_some_and(|view| view.pending));
        g.set_r_has_settings(summary.is_some());
        update_model(
            &models.presets,
            summary.map(preset_rows).unwrap_or_default(),
        );
        g.set_r_line(s(&match summary {
            Some(summary) if !summary.presets.is_empty() => {
                let names: Vec<&str> = summary.presets.iter().map(|p| p.name.as_str()).collect();
                format!("{} preset(s): {}", names.len(), names.join(", "))
            }
            Some(_) => "No presets yet".to_owned(),
            None => "No settings yet: Revolution creates them at its first start".to_owned(),
        }));
        g.set_r_profiles(s(&summary
            .map(|s| s.profiles.join(", "))
            .unwrap_or_default()));

        // ----- Natro settings (Macro page) -----
        let natro_shown = self.page == Page::Macro
            && selected
                .as_ref()
                .is_some_and(|bee| bee.roblox.macro_kind == MacroKind::Natro);
        if natro_shown && let Some(editor) = &self.natro {
            update_model(
                &models.sections,
                editor.sections.iter().map(|name| s(name)).collect(),
            );
            g.set_n_section(editor.section as i32);
            g.set_n_search(s(&editor.search));
            match &editor.rows {
                Ok(rows) => {
                    let filter = editor.search.trim().to_lowercase();
                    let section = editor
                        .sections
                        .get(editor.section)
                        .cloned()
                        .unwrap_or_default();
                    let visible: Vec<usize> = rows
                        .iter()
                        .enumerate()
                        .filter(|(_, row)| {
                            if filter.is_empty() {
                                row.setting.section == section
                            } else {
                                row.setting.key.to_lowercase().contains(&filter)
                            }
                        })
                        .map(|(index, _)| index)
                        .collect();
                    let data: Vec<ui::NatroRow> = visible
                        .iter()
                        .map(|&index| {
                            let row = &rows[index];
                            ui::NatroRow {
                                index: index as i32,
                                key: s(&row.setting.key),
                                value: if row.switch {
                                    s(row.setting.value.trim())
                                } else {
                                    s(&row.setting.value)
                                },
                                changed: row.setting.value != row.original,
                                switch: row.switch,
                                section: s(&row.setting.section),
                            }
                        })
                        .collect();
                    g.set_n_loaded(true);
                    g.set_n_error(SharedString::new());
                    g.set_n_changed(
                        rows.iter()
                            .filter(|row| row.setting.value != row.original)
                            .count() as i32,
                    );
                    if self.natro_reset || visible != self.natro_visible {
                        // New text boxes: the old ones may hold typed text.
                        models.natro.set_vec(data);
                        self.natro_visible = visible;
                        self.natro_reset = false;
                    } else {
                        update_model(&models.natro, data);
                    }
                }
                Err(error) => {
                    g.set_n_loaded(false);
                    // Any other problem (unreadable file…) is worth showing.
                    let shown = if error.contains("doesn't exist yet") {
                        ""
                    } else {
                        error
                    };
                    g.set_n_error(s(shown));
                    g.set_n_changed(0);
                    models.natro.set_vec(Vec::new());
                    self.natro_visible.clear();
                }
            }
        }

        // ----- System -----
        g.set_theme_choice(match general.theme {
            ThemeChoice::System => 0,
            ThemeChoice::Light => 1,
            ThemeChoice::Dark => 2,
        });
        g.set_ask_close(!general.skip_close_confirm);
        g.set_stop_on_close(general.stop_bees_on_close);
        g.set_windows_in_taskbar(general.session_windows_in_taskbar);
        g.set_warn_freeze(!general.skip_session_warning);
        // Only the last part fits; the whole path is in the tooltip.
        let path_texts = |path: &Option<PathBuf>| match path {
            Some(path) => (
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string()),
                path.display().to_string(),
            ),
            None => (String::new(), String::new()),
        };
        let (short, full) = path_texts(&general.natro_folder);
        g.set_natro_path(short.into());
        g.set_natro_path_full(full.into());
        let (short, full) = path_texts(&general.revolution_exe);
        g.set_rev_path(short.into());
        g.set_rev_path_full(full.into());
        g.set_rdp_ready(self.rdpwrapkit.is_ready());
        g.set_rdp_installed(self.rdpwrapkit.is_installed());
        g.set_rdp_details(self.rdpwrapkit.details().into());
        g.set_rdp_port(self.rdpwrapkit.rdp_port.to_string().into());
        g.set_rdp_files_allowed(self.rdp_files_allowed);
        g.set_has_app_dir(config::app_dir().is_ok());
        if self.page == Page::System {
            // Each Natro bee's own copy (Folders section).
            let copies: Vec<NatroCopy> = bees
                .iter()
                .filter(|bee| bee.roblox.macro_kind == MacroKind::Natro)
                .map(|bee| NatroCopy {
                    user: s(&bee.windows_user),
                    check: match self.natro_check(&bee.windows_user) {
                        OwnerCheck::Patched => 0,
                        OwnerCheck::Unpatched => 1,
                        OwnerCheck::Unknown => 2,
                        OwnerCheck::Missing => 3,
                    },
                })
                .collect();
            update_model(&models.copies, copies);
        }

        // ----- Dialogs -----
        g.set_dialog(s(match &self.dialog {
            None => "",
            Some(Dialog::NewBee(_)) => "new",
            Some(Dialog::Delete { .. }) => "delete",
            Some(Dialog::SessionWarning { .. }) => "warn",
            Some(Dialog::Quit { .. }) => "quit",
            Some(Dialog::Copy(_)) => "copy",
            Some(Dialog::Rename { .. }) => "rename",
        }));
        g.set_password_open(self.password_dialog.is_some());
        g.set_install_open(matches!(self.install, Install::Confirming));
        if std::mem::take(&mut self.form_changed) {
            // The window owns the fields while the dialog is open.
            match &self.dialog {
                Some(Dialog::NewBee(form)) => {
                    g.set_nb_existing(form.existing);
                    g.set_nb_user(s(&form.user));
                    g.set_nb_password(SharedString::new());
                    g.set_nb_roblox(s(&form.roblox));
                    g.set_nb_macro(
                        MacroKind::ALL
                            .iter()
                            .position(|k| *k == form.macro_kind)
                            .unwrap_or(0) as i32,
                    );
                    g.set_nb_res(
                        RESOLUTIONS
                            .iter()
                            .position(|&(w, h)| w == form.width && h == form.height)
                            .unwrap_or(0) as i32,
                    );
                    g.set_nb_memory(form.memory_limit_mb as i32);
                }
                Some(Dialog::Delete { delete_account, .. }) => g.set_del_account(*delete_account),
                Some(Dialog::SessionWarning { dont_ask, .. }) => g.set_warn_dont_ask(*dont_ask),
                Some(Dialog::Quit { stop, dont_ask }) => {
                    g.set_quit_stop(*stop);
                    g.set_quit_dont_ask(*dont_ask);
                }
                Some(Dialog::Rename { user, .. }) => g.set_rn_name(s(user)),
                Some(Dialog::Copy(form)) => {
                    g.set_rc_source(form.source as i32);
                    g.set_rc_export_name(s(&form.export_name));
                    g.set_rc_p_presets(form.parts.presets);
                    g.set_rc_p_app(form.parts.app);
                    g.set_rc_p_hotbar(form.parts.hotbar);
                    g.set_rc_p_accounts(form.parts.accounts);
                    g.set_rc_p_profiles(form.parts.profiles);
                }
                None => {}
            }
            if self.password_dialog.is_some() {
                g.set_pw_text(SharedString::new());
            }
        }
        match &self.dialog {
            Some(Dialog::NewBee(form)) => g.set_nb_error(s(form.error.as_deref().unwrap_or(""))),
            Some(Dialog::Delete { user, .. }) => {
                g.set_del_user(s(user));
                g.set_del_managed(self.bee(user).is_some_and(|bee| bee.managed));
            }
            Some(Dialog::SessionWarning { apps, .. }) => g.set_warn_text(
                format!(
                    "{} {} open. When a bee session opens or closes, Windows adds or \
                     removes a virtual screen: for about a second the PC freezes, Roblox \
                     may close and voice chat may cut.",
                    apps.join(" and "),
                    if apps.len() > 1 { "are" } else { "is" }
                )
                .into(),
            ),
            Some(Dialog::Rename { user, error }) => {
                g.set_rn_user(s(user));
                g.set_rn_managed(self.bee(user).is_some_and(|bee| bee.managed));
                g.set_rn_error(s(error.as_deref().unwrap_or("")));
            }
            Some(Dialog::Copy(form)) => {
                update_model(
                    &models.sources,
                    form.sources
                        .iter()
                        .map(|spot| s(&Self::spot_label(spot)))
                        .collect(),
                );
                g.set_rc_source(form.source as i32);
                let (presets, extra, error) = match &form.summary {
                    Ok(summary) => {
                        let mut extra = Vec::new();
                        if !summary.profiles.is_empty() {
                            extra.push(format!(
                                "Movement profiles: {}",
                                summary.profiles.join(", ")
                            ));
                        }
                        if summary.accounts + summary.servers > 0 {
                            extra.push(format!(
                                "{} account(s), {} private server(s)",
                                summary.accounts, summary.servers
                            ));
                        }
                        (preset_rows(summary), extra.join("\n"), String::new())
                    }
                    Err(error) => (Vec::new(), String::new(), error.clone()),
                };
                update_model(&models.copy_presets, presets);
                g.set_rc_extra(extra.into());
                g.set_rc_error(error.into());
                update_model(
                    &models.targets,
                    form.targets
                        .iter()
                        .map(|choice| CopyTarget {
                            label: s(&Self::spot_label(&choice.spot)),
                            note: s(&choice.note),
                            on: choice.on,
                        })
                        .collect(),
                );
                g.set_rc_export_on(
                    form.targets
                        .iter()
                        .any(|c| c.on && c.spot == Spot::NewExport),
                );
                g.set_rc_can_copy(form.summary.is_ok() && form.targets.iter().any(|c| c.on));
                g.set_rc_message(s(form.error.as_deref().unwrap_or("")));
            }
            Some(Dialog::Quit { .. }) => g.set_quit_text(
                format!(
                    "{} bee(s) are on. They keep running without Queenbee, but you can't \
                     control them until you open it again.",
                    states.iter().filter(|s| s.is_on()).count()
                )
                .into(),
            ),
            None => {}
        }
        if let Some(dialog) = &self.password_dialog {
            g.set_pw_user(s(&dialog.user));
            g.set_pw_target(credentials::target_name(dialog.host).into());
        }

        // ----- Theme, and the title bar in the same colors -----
        let dark = match general.theme {
            ThemeChoice::System => self.system_dark,
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
        };
        if self.dark != Some(dark) {
            ui.invoke_set_dark(dark);
            self.dark = Some(dark);
            color_title_bar(dark);
        } else if self.ticks < 8 {
            // The first ticks too: the window may not be shown yet.
            color_title_bar(dark);
        }
    }
}

// ----- Small helpers -----

/// The lists the window shows, kept so rows are updated in place.
struct Models {
    bees: Rc<VecModel<BeeRow>>,
    names: Rc<VecModel<SharedString>>,
    sections: Rc<VecModel<SharedString>>,
    natro: Rc<VecModel<ui::NatroRow>>,
    copies: Rc<VecModel<NatroCopy>>,
    /// The selected Revolution bee's presets.
    presets: Rc<VecModel<PresetRow>>,
    /// Copy window: sources, what the source holds, targets.
    sources: Rc<VecModel<SharedString>>,
    copy_presets: Rc<VecModel<PresetRow>>,
    targets: Rc<VecModel<CopyTarget>>,
}

impl Models {
    fn new(ui: &AppWindow) -> Self {
        let models = Self {
            bees: Rc::new(VecModel::default()),
            names: Rc::new(VecModel::default()),
            sections: Rc::new(VecModel::default()),
            natro: Rc::new(VecModel::default()),
            copies: Rc::new(VecModel::default()),
            presets: Rc::new(VecModel::default()),
            sources: Rc::new(VecModel::default()),
            copy_presets: Rc::new(VecModel::default()),
            targets: Rc::new(VecModel::default()),
        };
        let g = ui.global::<App>();
        g.set_bees(ModelRc::from(models.bees.clone()));
        g.set_bee_names(ModelRc::from(models.names.clone()));
        g.set_n_sections(ModelRc::from(models.sections.clone()));
        g.set_n_rows(ModelRc::from(models.natro.clone()));
        g.set_natro_copies(ModelRc::from(models.copies.clone()));
        g.set_r_presets(ModelRc::from(models.presets.clone()));
        g.set_rc_sources(ModelRc::from(models.sources.clone()));
        g.set_rc_presets(ModelRc::from(models.copy_presets.clone()));
        g.set_rc_targets(ModelRc::from(models.targets.clone()));
        let resolutions: Vec<SharedString> = RESOLUTIONS
            .iter()
            .map(|(w, h)| format!("{w} x {h}").into())
            .collect();
        g.set_resolutions(ModelRc::new(VecModel::from(resolutions)));
        models
    }
}

/// Replaces the rows that changed (all of them if the count changed).
fn update_model<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    if model.row_count() != rows.len() {
        model.set_vec(rows);
        return;
    }
    for (index, row) in rows.into_iter().enumerate() {
        if model.row_data(index).as_ref() != Some(&row) {
            model.set_row_data(index, row);
        }
    }
}

/// Presets as the window lists them.
fn preset_rows(summary: &Summary) -> Vec<PresetRow> {
    summary
        .presets
        .iter()
        .map(|preset| PresetRow {
            name: preset.name.as_str().into(),
            details: if preset.details.is_empty() {
                "No AI settings".into()
            } else {
                preset.details.as_str().into()
            },
            is_default: preset.name == summary.default_preset,
        })
        .collect()
}

/// Natro on/off settings: value 0 or 1, and a name that reads like a check
/// box ("…Check", "Enable…", "Always…").
fn looks_like_switch(setting: &Setting) -> bool {
    let value = setting.value.trim();
    let key = setting.key.to_lowercase();
    (value == "0" || value == "1")
        && (key.ends_with("check")
            || key.starts_with("enable")
            || key.starts_with("always")
            || key.ends_with("enabled")
            || key.starts_with("auto"))
}

/// "1.5 GB", "4 GB".
fn gigabytes(mb: u64) -> String {
    let gb = mb as f64 / 1024.0;
    if (gb - gb.round()).abs() < 0.05 {
        format!("{} GB", gb.round())
    } else {
        format!("{gb:.1} GB")
    }
}

/// Physical memory of this PC, in MB.
fn total_ram_mb() -> u64 {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `dwLength` is set as the function requires.
    match unsafe { GlobalMemoryStatusEx(&mut status) } {
        Ok(()) => status.ullTotalPhys / (1024 * 1024),
        Err(_) => 16 * 1024,
    }
}

/// Are Windows apps dark? (Settings > Personalization > Colors)
fn system_dark() -> bool {
    registry::read_dword(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "AppsUseLightTheme",
    ) == Some(0)
}

/// Paints the Windows title bar of our window in the window's color
/// (Windows 11; ignored on Windows 10), so it blends with the rest.
fn color_title_bar(dark: bool) {
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM};
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute,
    };
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId};
    use windows::core::BOOL;

    /// Called for every top-level window: colors the ones of this process.
    unsafe extern "system" fn each(window: HWND, colors: LPARAM) -> BOOL {
        // SAFETY: `colors` points to the array below, alive during EnumWindows.
        unsafe {
            let [caption, text] = *(colors.0 as *const [COLORREF; 2]);
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            if pid == GetCurrentProcessId() {
                let size = size_of::<COLORREF>() as u32;
                let _ = DwmSetWindowAttribute(
                    window,
                    DWMWA_CAPTION_COLOR,
                    (&caption as *const COLORREF).cast(),
                    size,
                );
                let _ = DwmSetWindowAttribute(
                    window,
                    DWMWA_TEXT_COLOR,
                    (&text as *const COLORREF).cast(),
                    size,
                );
            }
        }
        BOOL(1)
    }

    // `Theme.window` and `Theme.text` of `ui/controls.slint` (0x00BBGGRR).
    let colors = if dark {
        [COLORREF(0x0020_2020), COLORREF(0x00FF_FFFF)]
    } else {
        [COLORREF(0x00F3_F3F3), COLORREF(0x001B_1B1B)]
    };
    // SAFETY: the callback only reads `colors` during the call.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&colors as *const _ as isize));
    }
}

// =====================================================================
// Running the window
// =====================================================================

/// Brings the window up to date, and closes it if that was decided.
fn refresh(app: &RefCell<QueenbeeApp>, models: &Models, ui: &AppWindow) {
    // Busy: a file picker opened from a click runs its own message loop,
    // and the timer can fire inside it. The next tick catches up.
    let Ok(mut app) = app.try_borrow_mut() else {
        return;
    };
    app.sync(ui, models);
    if std::mem::take(&mut app.close_now) {
        let _ = ui.hide();
        let _ = slint::quit_event_loop();
    }
}

/// Opens the window and runs until it closes.
pub fn run() -> Result<(), slint::PlatformError> {
    // Debug builds: `QUEENBEE_SNAPSHOT=C:\…\page.png` draws the window
    // off-screen (software renderer, no real window) into that file and
    // exits, for previews.
    #[cfg(debug_assertions)]
    let snapshot = std::env::var_os("QUEENBEE_SNAPSHOT").map(|path| (path, preview::install()));

    let ui = AppWindow::new()?;
    let app = Rc::new(RefCell::new(QueenbeeApp::new()));
    let models = Rc::new(Models::new(&ui));
    let g = ui.global::<App>();

    // Debug builds: `QUEENBEE_PAGE=macro` opens on that tab (`hive:2`: the
    // first bee's settings open on their third section), `new` on the New
    // bee dialog, `warn` on the freeze warning, `copy` on the copy window
    // (for previews).
    #[cfg(debug_assertions)]
    if let Ok(value) = std::env::var("QUEENBEE_PAGE") {
        let (name, section) = value.split_once(':').unwrap_or((&value, "0"));
        let section: i32 = section.parse().unwrap_or(0);
        let mut app = app.borrow_mut();
        app.page = Page::ALL
            .into_iter()
            .find(|page| page.label().eq_ignore_ascii_case(name))
            .unwrap_or(Page::Hive);
        match app.page {
            Page::Hive if value.contains(':') => {
                g.set_bee_section(section);
                g.set_hive_open(true);
            }
            Page::System => g.set_system_section(section),
            _ => {}
        }
        if name == "rename"
            && let Some(user) = app.config.bees.first().map(|bee| bee.windows_user.clone())
        {
            app.open_rename(&user);
        }
        if name == "copy" {
            let first = app.revolution_bees().into_iter().next();
            app.open_copy(None, first);
        }
        if name == "new" {
            app.open_new_bee();
        }
        if name == "warn" {
            app.dialog = Some(Dialog::SessionWarning {
                action: Action::StartAll,
                apps: vec!["Roblox".into(), "Discord".into()],
                dont_ask: false,
            });
            app.form_changed = true;
        }
        // Open off-screen, so a preview never covers what you're doing.
        ui.window()
            .set_position(slint::PhysicalPosition::new(-4000, -4000));
    }

    // Clicks.
    let weak = ui.as_weak();
    let callback = |f: fn(&mut QueenbeeApp, &AppWindow, SharedString, SharedString)| {
        let (app, models, weak) = (app.clone(), models.clone(), weak.clone());
        move |a: SharedString, b: SharedString| {
            let Some(ui) = weak.upgrade() else { return };
            if let Ok(mut app) = app.try_borrow_mut() {
                f(&mut app, &ui, a, b);
            }
            refresh(&app, &models, &ui);
        }
    };
    g.on_act(callback(|app, ui, kind, arg| app.act(&kind, &arg, ui)));
    g.on_bee_changed(callback(|app, _, field, value| {
        app.bee_changed(&field, &value)
    }));
    let natro_set =
        callback(|app, _, index, value| app.natro_set(index.parse().unwrap_or(usize::MAX), &value));
    g.on_natro_set(move |index, value| natro_set(index.to_string().into(), value));
    let dialog_ok = callback(|app, ui, name, _| app.dialog_ok(&name, ui));
    g.on_dialog_ok(move |name| dialog_ok(name, SharedString::new()));
    let dialog_cancel = callback(|app, ui, name, _| app.dialog_cancel(&name, ui));
    g.on_dialog_cancel(move |name| dialog_cancel(name, SharedString::new()));

    // The title bar's close button.
    {
        let (app, models, weak) = (app.clone(), models.clone(), weak.clone());
        ui.window().on_close_requested(move || {
            let close = app
                .try_borrow_mut()
                .is_ok_and(|mut app| app.close_requested());
            if let Some(ui) = weak.upgrade() {
                refresh(&app, &models, &ui);
            }
            if close {
                CloseRequestResponse::HideWindow
            } else {
                CloseRequestResponse::KeepWindowShown
            }
        });
    }

    // Live states, background tasks.
    let timer = slint::Timer::default();
    {
        let (app, models, weak) = (app.clone(), models.clone(), weak.clone());
        timer.start(slint::TimerMode::Repeated, TICK, move || {
            let Some(ui) = weak.upgrade() else { return };
            if let Ok(mut app) = app.try_borrow_mut() {
                app.tick();
            }
            refresh(&app, &models, &ui);
        });
    }
    app.borrow_mut().tick();
    refresh(&app, &models, &ui);

    #[cfg(debug_assertions)]
    if let Some((path, window)) = snapshot {
        return preview::save(&ui, &window, std::path::Path::new(&path));
    }
    ui.run()
}

/// Debug builds only: draws the window into a PNG file without showing
/// anything on screen (`QUEENBEE_SNAPSHOT`), for previews.
#[cfg(debug_assertions)]
mod preview {
    use std::path::Path;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use slint::Rgb8Pixel;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
    use slint::{ComponentHandle, LogicalPosition, PhysicalSize};

    use super::AppWindow;

    struct Headless {
        window: Rc<MinimalSoftwareWindow>,
        start: Instant,
    }

    impl Platform for Headless {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.window.clone())
        }

        fn duration_since_start(&self) -> Duration {
            self.start.elapsed()
        }
    }

    /// Replaces the real windows by an off-screen one (before any window).
    pub fn install() -> Rc<MinimalSoftwareWindow> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let platform = Headless {
            window: window.clone(),
            start: Instant::now(),
        };
        slint::platform::set_platform(Box::new(platform)).expect("no window yet");
        window
    }

    /// Lets timers and animations run for `time`.
    fn wait(time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            slint::platform::update_timers_and_animations();
            std::thread::sleep(Duration::from_millis(16));
        }
    }

    /// Shows the window, optionally clicks or types (`QUEENBEE_CLICK=r:300,120;l:40,70;k:F5`:
    /// right or left button in pixels, or keys, one after the other), and writes
    /// what it shows to `path`.
    pub fn save(
        ui: &AppWindow,
        window: &MinimalSoftwareWindow,
        path: &Path,
    ) -> Result<(), slint::PlatformError> {
        ui.show()?;
        ui.window().set_size(PhysicalSize::new(720, 520));
        wait(Duration::from_millis(1200));
        let clicks = std::env::var("QUEENBEE_CLICK").unwrap_or_default();
        for click in clicks.split(';').filter(|click| !click.is_empty()) {
            // `k:F5` or `k:text`: keys typed.
            if let Some(keys) = click.strip_prefix("k:") {
                let keys: Vec<slint::SharedString> = match keys {
                    "F5" => vec![slint::platform::Key::F5.into()],
                    text => text.chars().map(|c| c.to_string().into()).collect(),
                };
                for text in keys {
                    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
                    window.dispatch_event(WindowEvent::KeyReleased { text });
                }
                wait(Duration::from_millis(1500));
                continue;
            }
            let (button, at) = match click.split_once(':') {
                Some(("l", at)) => (PointerEventButton::Left, at),
                Some((_, at)) => (PointerEventButton::Right, at),
                None => (PointerEventButton::Right, click),
            };
            let Some((x, y)) = at.split_once(',') else {
                continue;
            };
            let number = |text: &str| text.trim().parse().unwrap_or(0.0);
            let position = LogicalPosition::new(number(x), number(y));
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerPressed { position, button });
            window.dispatch_event(WindowEvent::PointerReleased { position, button });
            wait(Duration::from_millis(600));
        }
        let (width, height) = (720usize, 520usize);
        let mut pixels = vec![Rgb8Pixel::default(); width * height];
        window.request_redraw();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, width);
        });
        let rgb: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
        std::fs::write(path, png(width as u32, height as u32, &rgb))
            .map_err(|e| slint::PlatformError::Other(e.to_string()))?;
        ui.hide()
    }

    /// A PNG file of RGB pixels (uncompressed deflate: debug previews only).
    fn png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
        let mut raw = Vec::with_capacity(rgb.len() + height as usize);
        for row in rgb.chunks(width as usize * 3) {
            raw.push(0); // no filter
            raw.extend_from_slice(row);
        }
        let mut zlib = vec![0x78, 0x01];
        let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
        for (i, block) in blocks.iter().enumerate() {
            zlib.push(u8::from(i + 1 == blocks.len()));
            let len = block.len() as u16;
            zlib.extend_from_slice(&len.to_le_bytes());
            zlib.extend_from_slice(&(!len).to_le_bytes());
            zlib.extend_from_slice(block);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for byte in &raw {
            a = (a + u32::from(*byte)) % 65521;
            b = (b + a) % 65521;
        }
        zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());

        let mut header = Vec::new();
        header.extend_from_slice(&width.to_be_bytes());
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
        let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
        for (kind, data) in [(b"IHDR", header), (b"IDAT", zlib), (b"IEND", Vec::new())] {
            file.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let start = file.len();
            file.extend_from_slice(kind);
            file.extend_from_slice(&data);
            let crc = crc32(&file[start..]);
            file.extend_from_slice(&crc.to_be_bytes());
        }
        file
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    #[test]
    fn crc32_of_iend() {
        // Every PNG ends with this chunk and checksum.
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
    }
}
