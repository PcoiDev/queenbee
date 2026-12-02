//! Queenbee user interface (egui).
//!
//! Layout (a fixed-size window):
//! ```text
//! ┌ Hive · Bee · Macro · System ───────────────────── (+) ┐
//! │ page of the selected tab                              │
//! │   Bee and Macro pages: sections on the left,          │
//! │   bee picker on the right                             │
//! ├───────────────────────────────────────────────────────┤
//! │ ▶ Start all F1  ⏸ Pause all F2  ■ Stop all F3   2 of 3 │
//! └───────────────────────────────────────────────────────┘
//! ```
//! - Hive: every bee at a glance, with an on/off switch each; click one to
//!   open its settings;
//! - Bee: the selected bee's settings, saved as you change them;
//! - Macro: the selected bee's Natro settings, applied live;
//! - System: macro locations, RDPWrapKit, folders.
//!
//! Opening or closing a session freezes the PC for about a second (Windows
//! adds or removes a virtual screen). So bees are meant to be started once,
//! before you play, and left on; their windows open minimized. Queenbee
//! warns first if your own Roblox or Discord runs.
//!
//! Dialogs: New bee, delete confirmation, freeze warning, Windows password,
//! RDPWrapKit.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, FontId, Id, Key, Layout, Margin, Modifiers, Rect,
    RichText, Sense, TextEdit, emath::easing, pos2, scroll_area::ScrollBarVisibility, vec2,
};
use zeroize::Zeroizing;

use crate::config::{self, Bee, Config, MacroKind, RESOLUTIONS, ThemeChoice};
use crate::ini::Setting;
use crate::natro::OwnerCheck;
use crate::rdpwrapkit::{self, InstallEvent};
use crate::sessions::{self, Session, SessionState};
use crate::shared::{self, AgentCommand, AgentStatus};
use crate::theme::{self, Colors, mix};
use crate::widgets::{self, icon};
use crate::{admin, credentials, jobs, natro, rdp, shell};

const NATRO_DOWNLOAD_URL: &str = "https://github.com/NatroTeam/NatroMacro/releases";
/// How often session and macro states are read again.
const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Bee settings are saved this long after the last change.
const SAVE_DELAY: Duration = Duration::from_millis(600);
/// Length of the page fade-in, in seconds.
const PAGE_FADE: f32 = 0.22;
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
    Bee,
    Macro,
    System,
}

impl Page {
    const ALL: [Page; 4] = [Page::Hive, Page::Bee, Page::Macro, Page::System];

    /// Position in `ALL` (and in `QueenbeeApp::sub_page`).
    fn index(self) -> usize {
        self as usize
    }

    fn icon(self) -> &'static str {
        match self {
            Page::Hive => icon::HIVE,
            Page::Bee => icon::BEE,
            Page::Macro => icon::MACRO,
            Page::System => icon::SYSTEM,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Page::Hive => "Hive",
            Page::Bee => "Bee",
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

    fn color(self, c: &Colors) -> Color32 {
        match self {
            BeeState::Off => c.text_secondary,
            BeeState::Opening | BeeState::Starting | BeeState::Idle => c.primary_hover,
            BeeState::NoWindow => c.warning,
            BeeState::Running => c.success,
        }
    }

    /// The session exists (or is being opened): the switch is "on".
    fn is_on(self) -> bool {
        self != BeeState::Off
    }
}

/// Whole application state.
pub struct QueenbeeApp {
    /// Used to wake the window up when a background task ends.
    ctx: egui::Context,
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
    /// Selected section (pill) of each page.
    sub_page: [usize; 4],
    /// What was shown last frame, and since when (for the fade-in).
    shown: (Page, usize, Option<String>),
    shown_at: Instant,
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
    /// Theme the title bar was last painted for.
    title_bar: Option<bool>,
    frames: u32,
    /// The close was confirmed (or needs no confirmation): let it happen.
    quitting: bool,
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
    Quit { stop: bool, dont_ask: bool },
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
    AddBee(Box<Bee>),
    RemoveBee(String),
}

struct StatusMessage {
    text: String,
    is_error: bool,
    at: Instant,
}

/// Everything the user can ask for. Clicks are turned into an `Action`
/// while drawing and handled afterwards, which avoids modifying `self`
/// while the interface is still borrowing it.
#[derive(Clone)]
enum Action {
    Refresh,
    InstallRdpWrapKit,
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
    Delete(String),
    Password(String),
    OpenFolder(PathBuf),
    /// Revolution Macro settings: bee -> Drop folder.
    RevolutionExport(String),
    /// Revolution Macro settings: Drop folder -> bee.
    RevolutionImport(String),
    /// Revolution Macro settings: this PC -> Drop folder -> bee.
    RevolutionFromPc(String),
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
    /// Close the window (asks first if bees are on).
    Quit,
}

impl QueenbeeApp {
    pub fn new(ctx: &egui::Context) -> Self {
        let mut app = Self {
            ctx: ctx.clone(),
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
            sub_page: [0; 4],
            shown: (Page::Hive, 0, None),
            shown_at: Instant::now(),
            bee_edit: None,
            natro: None,
            natro_checks: HashMap::new(),
            dialog: None,
            password_dialog: None,
            task: None,
            status: None,
            title_bar: None,
            frames: 0,
            quitting: false,
        };
        app.reload_config();
        theme::set_theme(ctx, app.config.general.theme);
        app.selected = app.config.bees.first().map(|bee| key(&bee.windows_user));
        // Debug builds: `QUEENBEE_PAGE=macro` opens on that tab (`bee:2` on
        // its third section), `new` on the New bee dialog (for previews).
        #[cfg(debug_assertions)]
        if let Ok(value) = std::env::var("QUEENBEE_PAGE") {
            let (name, section) = value.split_once(':').unwrap_or((&value, "0"));
            app.page = Page::ALL
                .into_iter()
                .find(|page| page.label().eq_ignore_ascii_case(name))
                .unwrap_or(Page::Hive);
            app.sub_page[app.page.index()] = section.parse().unwrap_or(0);
            app.shown = (
                app.page,
                app.sub_page[app.page.index()],
                app.selected.clone(),
            );
            if name == "new" {
                app.open_new_bee();
            }
            if name == "warn" {
                app.dialog = Some(Dialog::SessionWarning {
                    action: Action::StartAll,
                    apps: vec!["Roblox".into(), "Discord".into()],
                    dont_ask: false,
                });
            }
        }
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
        self.sessions = sessions::list();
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
            None if self.mstsc_windows.contains_key(&user) => BeeState::Opening,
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
    fn activity(&self, bee: &Bee, c: &Colors) -> (String, Color32) {
        let user = key(&bee.windows_user);
        if !self.sessions.contains_key(&user) {
            return if self.mstsc_windows.contains_key(&user) {
                ("Opening the session…".into(), c.text_secondary)
            } else {
                ("Off".into(), c.text_secondary)
            };
        }
        match (
            self.agent_status(&bee.windows_user),
            self.statuses.get(&user),
        ) {
            // The default message adds nothing to the badge: say more.
            (Some(status), _) if status.macro_running && status.message == "Macro running." => {
                if status.roblox_running {
                    ("In Bee Swarm Simulator".into(), c.text)
                } else {
                    (
                        "Macro running, Roblox not open yet".into(),
                        c.text_secondary,
                    )
                }
            }
            (Some(status), _) if status.macro_running => (status.message.clone(), c.text),
            (Some(status), _) => (status.message.clone(), c.text_secondary),
            (None, Some(_)) => ("The agent doesn't answer".into(), c.error),
            (None, None) => (
                "Signing in (the first time takes 1-2 minutes)…".into(),
                c.text_secondary,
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
            Action::OpenWindow(user) => self.bee(user).is_some_and(|bee| {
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
            return;
        }
        self.perform(action);
    }

    fn perform(&mut self, action: Action) {
        match action {
            Action::Refresh => {
                self.reload_config();
                self.rdpwrapkit = rdpwrapkit::check();
                self.last_poll = None;
                self.natro = None;
                if self.config_error.is_none() {
                    self.set_status("Refreshed.", false);
                }
            }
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
            Action::Start(user) => self.start(&user),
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
                for user in &users {
                    self.start(user);
                }
                if users.len() > 1 && !self.status.as_ref().is_some_and(|s| s.is_error) {
                    self.set_status(format!("Starting {} bees…", users.len()), false);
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
            Action::OpenWindow(user) => {
                if let Some(bee) = self.bee(&user).cloned() {
                    let pid = self.mstsc_windows.get(&key(&user)).map(Child::id);
                    if !rdp::show(pid, bee.host) {
                        self.open_window(&bee, false);
                    }
                }
            }
            Action::Delete(user) => {
                if let Some(bee) = self.bee(&user) {
                    self.dialog = Some(Dialog::Delete {
                        user: bee.windows_user.clone(),
                        delete_account: bee.managed,
                    });
                }
            }
            Action::Password(user) => {
                if let Some(bee) = self.bee(&user) {
                    self.password_dialog = Some(PasswordDialog {
                        host: bee.host,
                        user: bee.windows_user.clone(),
                        password: Zeroizing::new(String::new()),
                    });
                }
            }
            Action::OpenFolder(dir) => {
                let _ = std::fs::create_dir_all(&dir);
                let _ = Command::new("explorer.exe").arg(dir).spawn();
            }
            Action::RevolutionExport(user) => self.revolution_order(&user, AgentCommand::ExportSettings),
            Action::RevolutionImport(user) => self.revolution_order(&user, AgentCommand::ImportSettings),
            Action::RevolutionFromPc(user) => {
                let appdata = std::env::var_os("APPDATA").unwrap_or_default();
                match shared::revolution_export(std::path::Path::new(&appdata)) {
                    Ok(()) => self.revolution_order(&user, AgentCommand::ImportSettings),
                    Err(e) => self.set_status(format!("Cannot read this PC's settings: {e:#}"), true),
                }
            }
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
                self.config.general.theme = choice;
                theme::set_theme(&self.ctx, choice);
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
            Action::Quit => self.ctx.send_viewport_cmd(egui::ViewportCommand::Close),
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
    }

    /// Turns a bee on: prepares its macro, opens its session and asks its
    /// agent to start the macro.
    fn start(&mut self, user: &str) {
        self.flush_bee_edit();
        let Some(bee) = self.bee(user).cloned() else {
            return;
        };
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
        if let Err(e) = shared::prepare_bee(&bee, &self.config.general) {
            self.set_status(format!("Cannot start {}: {e:#}", bee.windows_user), true);
            return;
        }
        // Picked up by the agent within 2 seconds, or right after logon.
        if let Err(e) = shared::send_command(&bee.windows_user, AgentCommand::StartMacro) {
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
        if connected || self.open_window(&bee, true) {
            self.set_status(format!("Starting {}…", bee.windows_user), false);
        }
        self.last_poll = None;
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

    /// Opens the bee's session in an mstsc window, minimized without taking
    /// the focus if `minimized`. Returns `false` on error.
    fn open_window(&mut self, bee: &Bee, minimized: bool) -> bool {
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
                if minimized {
                    rdp::keep_minimized(child.id(), bee.host);
                } else {
                    // The .rdp file opens it minimized: bring it up.
                    let (pid, host) = (child.id(), bee.host);
                    std::thread::spawn(move || {
                        for _ in 0..50 {
                            std::thread::sleep(Duration::from_millis(200));
                            if rdp::show(Some(pid), host) {
                                break;
                            }
                        }
                    });
                }
                self.mstsc_windows.insert(user, child);
                self.set_status(format!("Opening {}…", bee.windows_user), false);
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
        let (sender, result) = mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(job());
            ctx.request_repaint();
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
        // Rewrites the plan: the agent applies a new memory limit at once.
        if let Err(e) = shared::prepare_bee(&bee, &self.config.general) {
            self.set_status(format!("{name}: saved, but {e:#}"), true);
            return;
        }
        if macro_changed {
            self.natro = None;
            if self.agent_status(&name).is_some() {
                let _ = shared::send_command(&name, AgentCommand::RestartMacro);
                self.set_status(format!("{name}: saved, switching macro…"), false);
                return;
            }
        }
        self.set_status(format!("{name}: saved."), false);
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

    /// Asks a running bee to export or import its Revolution Macro settings.
    fn revolution_order(&mut self, user: &str, command: AgentCommand) {
        if self.agent_status(user).is_none() {
            self.set_status(format!("Start {user} first: its session must be open."), true);
            return;
        }
        match shared::send_command(user, command) {
            Ok(()) => self.set_status("Done in a few seconds (see the Drop folder).", false),
            Err(e) => self.set_status(format!("{e:#}"), true),
        }
    }

    // ----- Closing Queenbee -----

    fn any_bee_on(&self) -> bool {
        self.config.bees.iter().any(|bee| self.state(bee).is_on())
    }

    /// Asks before closing while bees are on (unless told not to), and
    /// stops them on the way out if that is what Settings says.
    fn watch_close(&mut self, ctx: &egui::Context) {
        if self.quitting || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        if self.any_bee_on() && !self.config.general.skip_close_confirm {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.dialog.is_none() {
                self.dialog = Some(Dialog::Quit {
                    stop: self.config.general.stop_bees_on_close,
                    dont_ask: false,
                });
            }
        } else {
            self.quitting = true;
            self.stop_bees_if_asked();
        }
    }

    fn stop_bees_if_asked(&self) {
        if !self.config.general.stop_bees_on_close {
            return;
        }
        for bee in self.config.bees.iter().filter(|bee| self.state(bee).is_on()) {
            let _ = shared::send_command(&bee.windows_user, AgentCommand::SignOut);
        }
    }

    fn quit_dialog(&mut self, ctx: &egui::Context, stop: &mut bool, dont_ask: &mut bool) -> bool {
        let running = self
            .config
            .bees
            .iter()
            .filter(|bee| self.state(bee).is_on())
            .count();
        let (mut go, mut cancel) = (false, false);
        let response = theme::dialog(
            ctx,
            "quit",
            420.0,
            |ui| {
                let c = theme::colors(ui);
                theme::dialog_title(ui, "Close Queenbee?");
                ui.label(format!(
                    "{running} bee(s) are on. They keep running without Queenbee, but \
                     you can't control them until you open it again."
                ));
                ui.label(
                    RichText::new("Closing a session freezes this PC for about a second.")
                        .color(c.text_secondary),
                );
                ui.horizontal(|ui| {
                    widgets::toggle(ui, stop);
                    ui.label("Also stop the bees (close their sessions)");
                });
                ui.horizontal(|ui| {
                    widgets::toggle(ui, dont_ask);
                    ui.label("Don't ask again");
                });
            },
            |ui| {
                cancel = theme::button(ui, "Cancel").clicked();
                go = theme::primary_button(ui, "Close").clicked();
            },
        );
        if go {
            self.config.general.stop_bees_on_close = *stop;
            self.config.general.skip_close_confirm = *dont_ask;
            self.save_config();
            self.quitting = true;
            self.stop_bees_if_asked();
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return false;
        }
        !(cancel || response.should_close())
    }

    // ----- RDPWrapKit -----

    /// Starts the RDPWrapKit installation in a background thread.
    fn start_install(&mut self) {
        let (sender, events) = mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            rdpwrapkit::download_and_install(|event| {
                let _ = sender.send(event);
                ctx.request_repaint();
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
    // Drawing: frame
    // =====================================================================

    /// Top bar: the four tabs, and "+" (new bee) on the right.
    fn tab_bar(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for page in Page::ALL {
                if widgets::tab(ui, page.icon(), page.label(), self.page == page).clicked() {
                    actions.push(Action::Show(page));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::round_button(ui, icon::ADD, true, true)
                    .on_hover_text("New bee (Ctrl+N)")
                    .clicked()
                {
                    actions.push(Action::NewBee);
                }
            });
        });
    }

    /// Bottom bar: Start / Pause / Stop for every bee at once, and how many
    /// run. (Each bee also has its own switch, on the Hive page.)
    fn bottom_bar(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let c = theme::colors(ui);
        let bees = &self.config.bees;
        let states: Vec<BeeState> = bees.iter().map(|bee| self.state(bee)).collect();
        let running = states.iter().filter(|s| **s == BeeState::Running).count();
        let any = !bees.is_empty();
        let can_start = any && states.iter().any(|s| *s != BeeState::Running);
        let can_stop = states.iter().any(|s| s.is_on());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let width = 122.0;
            if widgets::action_button(ui, width, icon::PLAY, "Start all", "F1", can_start)
                .on_hover_text("Open every bee's session and start its macro")
                .clicked()
            {
                actions.push(Action::StartAll);
            }
            if widgets::action_button(ui, width, icon::PAUSE, "Pause all", "F2", running > 0)
                .on_hover_text("Stop the macros, keep the sessions open")
                .clicked()
            {
                actions.push(Action::PauseAll);
            }
            if widgets::action_button(ui, width, icon::STOP, "Stop all", "F3", can_stop)
                .on_hover_text("Stop the macros and close the sessions")
                .clicked()
            {
                actions.push(Action::StopAll);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let used: u64 = bees
                    .iter()
                    .filter_map(|bee| self.agent_status(&bee.windows_user))
                    .map(|status| status.memory_used_mb)
                    .sum();
                let text = match bees.len() {
                    0 => "No bees yet".to_owned(),
                    count if used > 0 => {
                        format!("{running} of {count} running · {}", gigabytes(used))
                    }
                    count => format!("{running} of {count} running"),
                };
                ui.label(RichText::new(text).color(c.text_secondary));
            });
        });
    }

    /// Yellow bars: running task, RDPWrapKit, macros not set up.
    fn info_bars(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        if let Some(task) = &self.task {
            theme::info_bar(
                ui,
                &format!("{}… Accept the Windows prompt if one appears.", task.label),
                |ui| {
                    ui.spinner();
                },
            );
        }
        if let Install::Running { step, .. } = &self.install {
            theme::info_bar(ui, &format!("Installing RDPWrapKit: {step}"), |ui| {
                ui.spinner();
            });
        } else if !self.rdpwrapkit.is_ready() {
            let (message, label) = if !self.rdpwrapkit.is_installed() {
                ("RDPWrapKit is needed to open several sessions.", "Install")
            } else {
                ("The Remote Desktop service is stopped.", "Repair")
            };
            theme::info_bar(ui, message, |ui| {
                if theme::primary_button(ui, label).clicked() {
                    actions.push(Action::InstallRdpWrapKit);
                }
            });
        }
        let general = &self.config.general;
        if general.natro_folder.is_none() && general.revolution_exe.is_none() {
            theme::info_bar(ui, "Tell Queenbee where your macro is.", |ui| {
                if theme::primary_button(ui, "Choose").clicked() {
                    actions.push(Action::Show(Page::System));
                }
            });
        }
        if let Some(error) = &self.config_error {
            let c = theme::colors(ui);
            ui.label(RichText::new(format!("Invalid configuration: {error}")).color(c.error));
        }
    }

    /// Message in the bottom-right corner: slides in, stays a few seconds,
    /// fades out.
    fn toast(&self, ctx: &egui::Context) {
        let Some(status) = &self.status else { return };
        let stay = if status.is_error { 8.0 } else { 3.5 };
        let age = status.at.elapsed().as_secs_f32();
        if age > stay + 0.4 {
            return;
        }
        let appear = easing::cubic_out((age / 0.25).min(1.0));
        let fade = 1.0 - ((age - stay) / 0.4).clamp(0.0, 1.0);
        ctx.request_repaint();

        let c = theme::colors_of(ctx);
        egui::Area::new(Id::unique("toast"))
            .order(egui::Order::Foreground)
            .anchor(
                Align2::RIGHT_BOTTOM,
                vec2(-10.0 + (1.0 - appear) * 40.0, -50.0),
            )
            .interactable(false)
            .show(ctx, |ui| {
                ui.multiply_opacity(appear.min(fade));
                egui::Frame::new()
                    .fill(c.field)
                    .stroke(egui::Stroke::new(1.0, c.border))
                    .corner_radius(theme::BOX_RADIUS)
                    .inner_margin(Margin::symmetric(12, 8))
                    .shadow(ui.visuals().popup_shadow)
                    .show(ui, |ui| {
                        ui.set_max_width(330.0);
                        ui.horizontal(|ui| {
                            let (glyph, color) = if status.is_error {
                                ("\u{E783}", c.error)
                            } else {
                                ("\u{E73E}", c.success)
                            };
                            ui.label(
                                RichText::new(glyph)
                                    .font(theme::icon_font(14.0))
                                    .color(color),
                            );
                            ui.add(
                                egui::Label::new(RichText::new(&status.text).color(c.text)).wrap(),
                            );
                        });
                    });
            });
    }

    // =====================================================================
    // Drawing: pages
    // =====================================================================

    fn page(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        // Fade + small slide up when the page, its section or the bee changes.
        let shown = (
            self.page,
            self.sub_page[self.page.index()],
            self.selected.clone(),
        );
        if shown != self.shown {
            self.shown = shown;
            self.shown_at = Instant::now();
        }
        let t = (self.shown_at.elapsed().as_secs_f32() / PAGE_FADE).min(1.0);
        if t < 1.0 {
            ui.ctx().request_repaint();
        }
        let t = easing::cubic_out(t);
        ui.multiply_opacity(t);
        ui.add_space((1.0 - t) * 10.0);

        self.info_bars(ui, actions);
        match self.page {
            Page::Hive => self.hive_page(ui, actions),
            Page::Bee => self.bee_page(ui, actions),
            Page::Macro => self.macro_page(ui, actions),
            Page::System => self.system_page(ui, actions),
        }
    }

    /// Shown when a page needs a bee and there is none.
    fn no_bee(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let c = theme::colors(ui);
        ui.add_space(36.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(icon::BEE)
                    .font(theme::icon_font(30.0))
                    .color(c.text_secondary),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("No bees yet")
                    .font(FontId::new(17.0, theme::strong_family()))
                    .color(c.text_strong),
            );
            ui.label(
                RichText::new(
                    "A bee is a Windows account that plays Bee Swarm Simulator\n\
                     with its own macro, in its own session.",
                )
                .color(c.text_secondary),
            );
            ui.add_space(8.0);
            if theme::primary_button(ui, "New bee").clicked() {
                actions.push(Action::NewBee);
            }
        });
    }

    /// Names of the bees, and which one is selected (for the bee picker).
    fn bee_names(&self) -> (Vec<String>, Option<usize>) {
        let names: Vec<String> = self
            .config
            .bees
            .iter()
            .map(|bee| bee.windows_user.clone())
            .collect();
        let selected = self
            .selected
            .as_ref()
            .and_then(|user| names.iter().position(|name| &key(name) == user));
        (names, selected)
    }

    // ----- Hive -----

    fn hive_page(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        if self.config.bees.is_empty() {
            self.no_bee(ui, actions);
            return;
        }
        let some_off = self.config.bees.iter().any(|bee| !self.state(bee).is_on());
        rows(ui, |ui| {
            for bee in &self.config.bees {
                self.bee_row(ui, bee, actions);
            }
            self.memory_row(ui);
            if some_off {
                ui.add_space(2.0);
                tip(
                    ui,
                    "Start your bees before you play, and leave them on: opening or \
                     closing a session freezes this PC for about a second.",
                );
            }
        });
    }

    /// One bee: state dot, name, what it does, memory, state badge, and an
    /// on/off switch. Clicking the row opens its settings.
    fn bee_row(&self, ui: &mut egui::Ui, bee: &Bee, actions: &mut Vec<Action>) {
        let c = theme::colors(ui);
        let user = key(&bee.windows_user);
        let selected = self.selected.as_deref() == Some(user.as_str());
        let state = self.state(bee);

        let (rect, response) = ui
            .push_id(&user, |ui| widgets::row(ui, Sense::click(), selected))
            .inner;
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        let painter = ui.painter();
        let dot = if state.is_on() {
            state.color(c)
        } else {
            c.track
        };
        painter.circle_filled(pos2(rect.left() + 14.0, rect.center().y), 4.0, dot);
        let name = painter.text(
            pos2(rect.left() + 26.0, rect.center().y),
            Align2::LEFT_CENTER,
            &bee.windows_user,
            FontId::new(14.0, theme::strong_family()),
            c.text_strong,
        );
        // Off: which account and macro. On: what it is doing right now.
        let (detail, detail_color) = if state.is_on() {
            self.activity(bee, c)
        } else if bee.roblox.username.is_empty() {
            (bee.roblox.macro_kind.label().to_owned(), c.text_secondary)
        } else {
            (
                format!(
                    "{} · {}",
                    bee.roblox.username,
                    bee.roblox.macro_kind.label()
                ),
                c.text_secondary,
            )
        };
        // Controls take the right part of the row; the detail stops before.
        let controls_left = rect.right() - 230.0;
        let clip = Rect::from_x_y_ranges(rect.left()..=controls_left - 8.0, rect.y_range());
        painter.with_clip_rect(clip).text(
            pos2(name.right() + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            detail,
            FontId::proportional(13.0),
            detail_color,
        );

        let mut area = rect;
        area.min.x = controls_left;
        let mut right = widgets::row_controls(ui, area);
        let ui = &mut right;
        let mut on = state.is_on();
        if widgets::toggle(ui, &mut on)
            .on_hover_text(if on {
                "Stop this bee"
            } else {
                "Start this bee"
            })
            .changed()
        {
            actions.push(if on {
                Action::Start(bee.windows_user.clone())
            } else {
                Action::Stop(bee.windows_user.clone())
            });
        }
        // Fixed-width slots so the columns line up from row to row.
        ui.allocate_ui_with_layout(
            vec2(82.0, 20.0),
            Layout::right_to_left(Align::Center),
            |ui| widgets::badge(ui, state.label(), state.color(c)),
        );
        let (memory, color) = match self.agent_status(&bee.windows_user) {
            Some(status) if status.memory_limit_mb > 0 => {
                let fraction = status.memory_used_mb as f32 / status.memory_limit_mb as f32;
                let color = if fraction < 0.8 {
                    c.text
                } else if fraction < 0.95 {
                    c.warning
                } else {
                    c.error
                };
                (
                    format!(
                        "{} / {}",
                        gigabytes(status.memory_used_mb),
                        gigabytes(u64::from(status.memory_limit_mb))
                    ),
                    color,
                )
            }
            Some(status) => (gigabytes(status.memory_used_mb), c.text),
            None => (String::new(), c.text_secondary),
        };
        ui.allocate_ui_with_layout(
            vec2(84.0, 20.0),
            Layout::right_to_left(Align::Center),
            |ui| ui.label(RichText::new(memory).color(color)),
        );

        if response.clicked() {
            actions.push(Action::Select(bee.windows_user.clone()));
            actions.push(Action::Show(Page::Bee));
        }
        response.context_menu(|ui| self.bee_menu(ui, bee, state, actions));
    }

    /// Right-click menu of a bee.
    fn bee_menu(&self, ui: &mut egui::Ui, bee: &Bee, state: BeeState, actions: &mut Vec<Action>) {
        let user = bee.windows_user.clone();
        ui.set_min_width(210.0);
        if state.is_on() {
            menu_item(ui, actions, "Show session window", true, Action::OpenWindow(user.clone()));
            menu_item(
                ui,
                actions,
                "Pause the macro",
                state == BeeState::Running,
                Action::Pause(user.clone()),
            );
            menu_item(ui, actions, "Stop (close the session)", true, Action::Stop(user.clone()));
        } else {
            menu_item(ui, actions, "Start", true, Action::Start(user.clone()));
        }
        ui.separator();
        menu_item(ui, actions, "Bee settings…", true, Action::OpenPage(user.clone(), Page::Bee));
        menu_item(ui, actions, "Macro settings…", true, Action::OpenPage(user.clone(), Page::Macro));
        ui.separator();
        match bee.roblox.macro_kind {
            MacroKind::Revolution => {
                let on = self.agent_status(&user).is_some();
                menu_item(ui, actions, "Export settings to Drop", on, Action::RevolutionExport(user.clone()));
                menu_item(ui, actions, "Import settings from Drop", on, Action::RevolutionImport(user.clone()));
                menu_item(ui, actions, "Import settings from my PC", on, Action::RevolutionFromPc(user.clone()));
            }
            MacroKind::Natro => {
                menu_item(ui, actions, "Update Natro copy", true, Action::UpdateNatro(user.clone()));
                menu_item(
                    ui,
                    actions,
                    "Open Natro folder",
                    true,
                    Action::OpenFolder(shared::natro_dir(&user)),
                );
            }
        }
        menu_item(ui, actions, "Open Drop folder", true, Action::OpenFolder(shared::drop_dir()));
        menu_item(ui, actions, "Change Windows password…", true, Action::Password(user.clone()));
        ui.separator();
        menu_item(ui, actions, "Delete bee…", true, Action::Delete(user));
    }

    /// Right-click menu of the empty part of a page.
    fn page_menu(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let states: Vec<BeeState> = self.config.bees.iter().map(|bee| self.state(bee)).collect();
        ui.set_min_width(210.0);
        menu_item(ui, actions, "New bee…", true, Action::NewBee);
        ui.separator();
        menu_item(
            ui,
            actions,
            "Start all",
            states.iter().any(|s| *s != BeeState::Running),
            Action::StartAll,
        );
        menu_item(ui, actions, "Pause all", states.contains(&BeeState::Running), Action::PauseAll);
        menu_item(ui, actions, "Stop all", states.iter().any(|s| s.is_on()), Action::StopAll);
        ui.separator();
        menu_item(ui, actions, "Refresh", true, Action::Refresh);
        menu_item(ui, actions, "Open Drop folder", true, Action::OpenFolder(shared::drop_dir()));
        menu_item(ui, actions, "Settings", true, Action::Show(Page::System));
        ui.separator();
        menu_item(ui, actions, "Close Queenbee", true, Action::Quit);
    }

    /// Memory of all the bees together, against this PC's memory.
    fn memory_row(&self, ui: &mut egui::Ui) {
        let c = theme::colors(ui);
        let bees = &self.config.bees;
        let used_mb: u64 = bees
            .iter()
            .filter_map(|bee| self.agent_status(&bee.windows_user))
            .map(|status| status.memory_used_mb)
            .sum();
        let allowed_mb: u64 = bees.iter().map(|bee| u64::from(bee.memory_limit_mb)).sum();
        let total = self.total_ram_mb.max(1) as f32;
        // The bar glides to its new value.
        let used =
            ui.ctx()
                .animate_value_with_time(Id::unique("used_ram"), used_mb as f32 / total, 0.5);
        let allowed_color = if allowed_mb as f32 > total * 0.9 {
            c.warning
        } else {
            mix(c.track, c.primary, 0.35)
        };
        widgets::card_row(
            ui,
            "Memory",
            "Blue: what the bees use now. Light part: what their limits allow. \
             The whole bar is this PC's memory.",
            |ui| {
                ui.label(
                    RichText::new(format!(
                        "{} of {}",
                        gigabytes(used_mb),
                        gigabytes(self.total_ram_mb)
                    ))
                    .color(c.text),
                );
                widgets::gauge(
                    ui,
                    150.0,
                    &[
                        (allowed_mb as f32 / total, allowed_color),
                        (used, c.primary),
                    ],
                );
            },
        );
    }

    // ----- Bee -----

    fn bee_page(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let Some(bee) = self.selected_bee().cloned() else {
            self.no_bee(ui, actions);
            return;
        };
        let index = Page::Bee.index();
        let (names, selected) = self.bee_names();
        header(
            ui,
            "bee_sections",
            &["Account", "Macro", "Session"],
            &mut self.sub_page[index],
            |ui| bee_picker(ui, &names, selected, actions),
        );
        let section = self.sub_page[index];
        // Edit a copy of the selected bee.
        if self
            .bee_edit
            .as_ref()
            .is_none_or(|edit| edit.user != key(&bee.windows_user))
        {
            self.bee_edit = Some(BeeEdit {
                user: key(&bee.windows_user),
                bee: bee.clone(),
                dirty_since: None,
            });
        }
        let c = theme::colors(ui);
        let state = self.state(&bee);
        let has_password = self.has_password(&bee);
        let total_ram = self.total_ram_mb;
        let natro_check = self.natro_check(&bee.windows_user);
        let Some(edit) = &mut self.bee_edit else {
            return;
        };
        let before = edit.bee.clone();
        let b = &mut edit.bee;
        let user = b.windows_user.clone();

        rows(ui, |ui| match section {
            0 => {
                widgets::card_row(
                    ui,
                    "Windows account",
                    &format!("Queenbee connects to it at {}", b.host),
                    |ui| {
                        ui.label(RichText::new(&b.windows_user).color(c.text_strong));
                        let origin = if b.managed {
                            "Made by Queenbee"
                        } else {
                            "Existing"
                        };
                        widgets::badge(ui, origin, c.text_secondary);
                    },
                );
                widgets::card_row(
                    ui,
                    "Windows password",
                    "Saved encrypted in the Windows Credential Manager",
                    |ui| {
                        if theme::light_button(ui, "Change…", c.link).clicked() {
                            actions.push(Action::Password(user.clone()));
                        }
                        if has_password {
                            widgets::badge(ui, "Saved", c.success);
                        } else {
                            widgets::badge(ui, "Missing", c.error);
                        }
                    },
                );
                widgets::card_row(
                    ui,
                    "Roblox account",
                    "Just a reminder: Queenbee never logs into Roblox",
                    |ui| {
                        theme::text_box(
                            ui,
                            TextEdit::singleline(&mut b.roblox.username)
                                .hint_text("Username")
                                .desired_width(170.0),
                        );
                    },
                );
                widgets::card_row(ui, "Notes", "", |ui| {
                    theme::text_box(
                        ui,
                        TextEdit::singleline(&mut b.roblox.notes)
                            .hint_text("Anything to remember")
                            .desired_width(250.0),
                    );
                });
                widgets::card_row(
                    ui,
                    "Delete this bee",
                    "Asks for administrator rights",
                    |ui| {
                        if theme::light_button(ui, "Delete…", c.error).clicked() {
                            actions.push(Action::Delete(user.clone()));
                        }
                    },
                );
            }
            1 => {
                widgets::card_row(ui, "Macro", "Changing it restarts the macro", |ui| {
                    let mut index = MacroKind::ALL
                        .iter()
                        .position(|kind| *kind == b.roblox.macro_kind)
                        .unwrap_or(0);
                    egui::ComboBox::from_id_salt("bee_macro")
                        .width(150.0)
                        .selected_text(b.roblox.macro_kind.label())
                        .show_ui(ui, |ui| {
                            for (i, kind) in MacroKind::ALL.iter().enumerate() {
                                ui.selectable_value(&mut index, i, kind.label());
                            }
                        });
                    b.roblox.macro_kind = MacroKind::ALL[index];
                });
                widgets::card_row(
                    ui,
                    "Start with the session",
                    "Starts the macro as soon as the session opens",
                    |ui| {
                        widgets::toggle(ui, &mut b.start_macro);
                    },
                );
                widgets::card_row(
                    ui,
                    "Open Bee Swarm",
                    "Also opens the game, for macros that don't do it themselves",
                    |ui| {
                        widgets::toggle(ui, &mut b.open_roblox);
                    },
                );
                if b.roblox.macro_kind == MacroKind::Natro {
                    natro_folder_row(ui, &user, natro_check, actions);
                }
            }
            _ => {
                widgets::card_row(
                    ui,
                    "Session",
                    "Opening or closing it freezes this PC for about a second",
                    |ui| {
                        let mut on = state.is_on();
                        if widgets::toggle(ui, &mut on).changed() {
                            actions.push(if on {
                                Action::Start(user.clone())
                            } else {
                                Action::Stop(user.clone())
                            });
                        }
                        widgets::badge(ui, state.label(), state.color(c));
                        if state.is_on() && theme::subtle_button(ui, "Show").clicked() {
                            actions.push(Action::OpenWindow(user.clone()));
                        }
                        if state == BeeState::Running
                            && theme::subtle_button(ui, "Pause")
                                .on_hover_text("Stop the macro, keep the session open")
                                .clicked()
                        {
                            actions.push(Action::Pause(user.clone()));
                        }
                    },
                );
                widgets::card_row(
                    ui,
                    "Resolution",
                    "Applies the next time the session opens",
                    |ui| {
                        egui::ComboBox::from_id_salt("bee_resolution")
                            .width(120.0)
                            .selected_text(format!("{} x {}", b.width, b.height))
                            .show_ui(ui, |ui| {
                                for (w, h) in RESOLUTIONS {
                                    let current = b.width == w && b.height == h;
                                    if ui.selectable_label(current, format!("{w} x {h}")).clicked()
                                    {
                                        (b.width, b.height) = (w, h);
                                    }
                                }
                            });
                    },
                );
                widgets::card_row(
                    ui,
                    "Memory limit",
                    "Hard cap for the macro and Roblox together, applied live",
                    |ui| memory_field(ui, &mut b.memory_limit_mb, total_ram),
                );
                widgets::card_row(
                    ui,
                    "Light session",
                    "Only Roblox and the macro run: no OneDrive, Edge, Teams, tips or \
                     background apps. Only for accounts Queenbee made.",
                    |ui| {
                        if b.managed {
                            widgets::badge(ui, "On", c.success);
                        } else {
                            widgets::badge(ui, "Off: existing account", c.text_secondary);
                        }
                    },
                );
            }
        });

        if edit.bee != before {
            edit.dirty_since = Some(Instant::now());
        }
    }

    // ----- Macro -----

    fn macro_page(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let Some(bee) = self.selected_bee().cloned() else {
            self.no_bee(ui, actions);
            return;
        };
        let c = theme::colors(ui);
        let (names, selected) = self.bee_names();
        let user = bee.windows_user.clone();
        if bee.roblox.macro_kind == MacroKind::Revolution {
            header(
                ui,
                "macro_revolution",
                &["Revolution Macro"],
                &mut 0,
                |ui| bee_picker(ui, &names, selected, actions),
            );
            let state = self.state(&bee);
            rows(ui, |ui| {
                widgets::card_row(
                    ui,
                    "Revolution Macro",
                    "Its settings are in its own window, inside the bee's session",
                    |ui| {
                        if state.is_on() {
                            if theme::primary_button(ui, "Show window").clicked() {
                                actions.push(Action::OpenWindow(user.clone()));
                            }
                        } else if theme::primary_button(ui, "Start").clicked() {
                            actions.push(Action::Start(user.clone()));
                        }
                        if state == BeeState::Running {
                            widgets::badge(ui, "Running", c.success);
                        } else {
                            widgets::badge(ui, state.label(), c.text_secondary);
                        }
                    },
                );
                let session_on = self.agent_status(&user).is_some();
                widgets::card_row(
                    ui,
                    "Settings and presets",
                    "Export copies this bee's Revolution Macro settings and presets to the \
                     Drop folder; Import applies them to this bee (the macro restarts). \
                     From my PC uses the ones of your own Revolution Macro. The bee must \
                     be on.",
                    |ui| {
                        ui.add_enabled_ui(session_on, |ui| {
                            if theme::button(ui, "Export").clicked() {
                                actions.push(Action::RevolutionExport(user.clone()));
                            }
                            if theme::button(ui, "Import").clicked() {
                                actions.push(Action::RevolutionImport(user.clone()));
                            }
                            if theme::button(ui, "From my PC").clicked() {
                                actions.push(Action::RevolutionFromPc(user.clone()));
                            }
                        });
                    },
                );
                widgets::card_row(ui, "Drop folder", "Where exported settings are kept", |ui| {
                    if theme::button(ui, "Open").clicked() {
                        actions.push(Action::OpenFolder(shared::revolution_export_dir()));
                    }
                });
            });
            return;
        }

        let natro_check = self.natro_check(&user);
        if self
            .natro
            .as_ref()
            .is_none_or(|editor| editor.user != key(&user))
        {
            self.load_natro(&user);
        }
        let Some(editor) = &mut self.natro else {
            return;
        };
        let labels: Vec<&str> = editor.sections.iter().map(String::as_str).collect();
        let labels = if labels.is_empty() {
            vec!["Natro Macro"]
        } else {
            labels
        };
        header(ui, "natro_sections", &labels, &mut editor.section, |ui| {
            bee_picker(ui, &names, selected, actions)
        });

        let settings = match &mut editor.rows {
            Ok(rows) => rows,
            Err(error) => {
                rows(ui, |ui| {
                    natro_folder_row(ui, &user, natro_check, actions);
                    widgets::card_row(
                        ui,
                        "No Natro settings yet",
                        "Natro creates them the first time it runs",
                        |ui| {
                            widgets::badge(ui, "Start this bee once", c.text_secondary);
                        },
                    );
                    // Any other problem (unreadable file…) is worth showing.
                    if !error.contains("doesn't exist yet") {
                        ui.label(RichText::new(error.as_str()).color(c.error));
                    }
                });
                return;
            }
        };

        let changed = settings
            .iter()
            .filter(|row| row.setting.value != row.original)
            .count();
        let filter = editor.search.trim().to_lowercase();
        let section = editor
            .sections
            .get(editor.section)
            .cloned()
            .unwrap_or_default();
        let visible: Vec<usize> = settings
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
        let searching = !filter.is_empty();
        let search = &mut editor.search;

        rows(ui, |ui| {
            // Settings file: search, changes, apply.
            let row_rect = widgets::row(ui, Sense::hover(), false).0;
            let mut row_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(row_rect.shrink2(vec2(8.0, 0.0)))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            row_ui.spacing_mut().item_spacing.x = 8.0;
            theme::text_box(
                &mut row_ui,
                TextEdit::singleline(search)
                    .hint_text("Search every section")
                    .desired_width(190.0),
            );
            row_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if changed > 0 {
                    if theme::primary_button(ui, "Apply").clicked() {
                        actions.push(Action::ApplyNatro);
                    }
                    if theme::subtle_button(ui, "Undo").clicked() {
                        actions.push(Action::UndoNatro);
                    }
                    widgets::badge(ui, &format!("{changed} changed"), c.warning)
                        .on_hover_text("Applying saves them (with a backup) and restarts Natro");
                } else {
                    widgets::badge(ui, "Saved", c.success);
                }
                if theme::subtle_button(ui, "Backups").clicked() {
                    actions.push(Action::OpenFolder(shared::backups_dir(&user)));
                }
            });

            for &index in &visible {
                let row = &mut settings[index];
                ui.push_id(index, |ui| natro_setting(ui, row, searching));
            }
            if visible.is_empty() {
                tip(ui, "No setting matches.");
            }
        });
    }

    // ----- System -----

    fn system_page(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let index = Page::System.index();
        header(
            ui,
            "system_sections",
            &["General", "Macros", "Remote Desktop", "Folders"],
            &mut self.sub_page[index],
            |_| {},
        );
        let section = self.sub_page[index];
        let c = theme::colors(ui);
        let path_label = |ui: &mut egui::Ui, path: &Option<PathBuf>| match path {
            Some(path) => {
                // Only the last part fits; the whole path is in the tooltip.
                let short = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                ui.label(RichText::new(short).color(c.text_secondary))
                    .on_hover_text(path.display().to_string());
            }
            None => {
                widgets::badge(ui, "Not set", c.warning);
            }
        };

        // Each Natro bee's own copy (Folders section).
        let natro_users: Vec<String> = self
            .config
            .bees
            .iter()
            .filter(|bee| bee.roblox.macro_kind == MacroKind::Natro)
            .map(|bee| bee.windows_user.clone())
            .collect();
        let natro_copies: Vec<(String, OwnerCheck)> = natro_users
            .into_iter()
            .map(|user| {
                let check = self.natro_check(&user);
                (user, check)
            })
            .collect();

        rows(ui, |ui| match section {
            0 => {
                widgets::card_row(ui, "Theme", "Light, dark, or the same as Windows", |ui| {
                    let mut choice = match self.config.general.theme {
                        ThemeChoice::System => 0,
                        ThemeChoice::Light => 1,
                        ThemeChoice::Dark => 2,
                    };
                    if widgets::segmented(
                        ui,
                        ui.scope_id().with("theme_choice"),
                        &["System", "Light", "Dark"],
                        &mut choice,
                    ) {
                        actions.push(Action::SetTheme(
                            [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark][choice],
                        ));
                    }
                });
                widgets::card_row(
                    ui,
                    "Ask before closing",
                    "Asks first when you close Queenbee while bees are on",
                    |ui| {
                        let mut ask = !self.config.general.skip_close_confirm;
                        if widgets::toggle(ui, &mut ask).changed() {
                            actions.push(Action::SetConfirmClose(ask));
                        }
                    },
                );
                widgets::card_row(
                    ui,
                    "Stop the bees when closing",
                    "Closes the bees' sessions when Queenbee closes. Off: they keep running.",
                    |ui| {
                        let mut stop = self.config.general.stop_bees_on_close;
                        if widgets::toggle(ui, &mut stop).changed() {
                            actions.push(Action::SetStopOnClose(stop));
                        }
                    },
                );
                widgets::card_row(ui, "Close Queenbee", "", |ui| {
                    if theme::button(ui, "Close").clicked() {
                        actions.push(Action::Quit);
                    }
                });
            }
            1 => {
                widgets::card_row(
                    ui,
                    "Natro Macro",
                    "The folder you extracted from Natro's zip (it contains START.bat). \
                     Each bee gets its own copy.",
                    |ui| {
                        if theme::light_button(ui, "Browse…", c.link).clicked() {
                            actions.push(Action::BrowseNatro);
                        }
                        if theme::subtle_button(ui, "Download").clicked() {
                            shell::open_url(NATRO_DOWNLOAD_URL);
                        }
                        path_label(ui, &self.config.general.natro_folder);
                    },
                );
                widgets::card_row(ui, "Revolution Macro", "RevolutionMacro.exe", |ui| {
                    if theme::light_button(ui, "Browse…", c.link).clicked() {
                        actions.push(Action::BrowseRevolution);
                    }
                    path_label(ui, &self.config.general.revolution_exe);
                });
                widgets::card_row(
                    ui,
                    "Warn before a freeze",
                    "Asks first when opening or closing a session while your Roblox or \
                     Discord runs",
                    |ui| {
                        let mut warn = !self.config.general.skip_session_warning;
                        if widgets::toggle(ui, &mut warn).changed() {
                            actions.push(Action::SetSessionWarning(warn));
                        }
                    },
                );
            }
            2 => {
                widgets::card_row(
                    ui,
                    "RDPWrapKit",
                    "Lets Windows Home open several sessions at once",
                    |ui| {
                        if !self.rdpwrapkit.is_ready() {
                            let label = if self.rdpwrapkit.is_installed() {
                                "Repair"
                            } else {
                                "Install"
                            };
                            if theme::primary_button(ui, label).clicked() {
                                actions.push(Action::InstallRdpWrapKit);
                            }
                        }
                        let (text, color) = if self.rdpwrapkit.is_ready() {
                            ("Active", c.success)
                        } else if self.rdpwrapkit.is_installed() {
                            ("Service stopped", c.warning)
                        } else {
                            ("Not installed", c.error)
                        };
                        widgets::badge(ui, text, color).on_hover_text(self.rdpwrapkit.details());
                    },
                );
                widgets::card_row(ui, "Remote Desktop port", "", |ui| {
                    ui.label(
                        RichText::new(self.rdpwrapkit.rdp_port.to_string()).color(c.text_secondary),
                    );
                });
                widgets::card_row(
                    ui,
                    "Windows open minimized",
                    "They never take the focus from your game, and keep drawing so the \
                     macros still see",
                    |ui| {
                        widgets::badge(ui, "On", c.success);
                    },
                );
                widgets::card_row(
                    ui,
                    "Nothing shared with the sessions",
                    "No printers, drives, sound or devices: only copy and paste",
                    |ui| {
                        widgets::badge(ui, "On", c.success);
                    },
                );
            }
            _ => {
                for (user, check) in &natro_copies {
                    ui.push_id(user, |ui| natro_folder_row(ui, user, *check, actions));
                }
                let shared_dir = shared::root();
                widgets::card_row(
                    ui,
                    "Shared with the bees",
                    "Agent, macro copies, plans and backups",
                    |ui| {
                        if theme::light_button(ui, "Open", c.link).clicked() {
                            actions.push(Action::OpenFolder(shared_dir.clone()));
                        }
                    },
                );
                widgets::card_row(
                    ui,
                    "Drop folder",
                    "Files shared with every bee (shortcut on their desktop)",
                    |ui| {
                        if theme::light_button(ui, "Open", c.link).clicked() {
                            actions.push(Action::OpenFolder(shared::drop_dir()));
                        }
                    },
                );
                if let Ok(dir) = config::app_dir() {
                    widgets::card_row(ui, "Queenbee settings", "Your bees and .rdp files", |ui| {
                        if theme::light_button(ui, "Open", c.link).clicked() {
                            actions.push(Action::OpenFolder(dir.clone()));
                        }
                    });
                }
            }
        });
    }

    // =====================================================================
    // Dialogs
    // =====================================================================

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let keep_open = match &mut dialog {
            Dialog::NewBee(form) => self.new_bee_dialog(ctx, form),
            Dialog::Delete {
                user,
                delete_account,
            } => self.delete_dialog(ctx, user, delete_account),
            Dialog::SessionWarning {
                action,
                apps,
                dont_ask,
            } => self.session_warning_dialog(ctx, action, apps, dont_ask),
            Dialog::Quit { stop, dont_ask } => self.quit_dialog(ctx, stop, dont_ask),
        };
        if keep_open && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
    }

    /// "Your game may freeze": asked before opening or closing sessions
    /// while your own Roblox or Discord runs.
    fn session_warning_dialog(
        &mut self,
        ctx: &egui::Context,
        action: &Action,
        apps: &[String],
        dont_ask: &mut bool,
    ) -> bool {
        let (mut go, mut cancel) = (false, false);
        let response = theme::dialog(
            ctx,
            "session_warning",
            430.0,
            |ui| {
                let c = theme::colors(ui);
                theme::dialog_title(ui, "Your PC will freeze for a second");
                ui.label(format!(
                    "{} {} open. When a bee session opens or closes, Windows adds or \
                     removes a virtual screen: for about a second the PC freezes, Roblox \
                     may close and voice chat may cut.",
                    apps.join(" and "),
                    if apps.len() > 1 { "are" } else { "is" }
                ));
                ui.label(
                    RichText::new("Best: start your bees before you play, and leave them on.")
                        .color(c.text_secondary),
                );
                ui.horizontal(|ui| {
                    widgets::toggle(ui, dont_ask);
                    ui.label("Don't warn me again");
                });
            },
            |ui| {
                cancel = theme::button(ui, "Cancel").clicked();
                go = theme::primary_button(ui, "Continue").clicked();
            },
        );
        if go {
            if *dont_ask {
                self.config.general.skip_session_warning = true;
                self.save_config();
            }
            self.perform(action.clone());
            return false;
        }
        !(cancel || response.should_close())
    }

    fn new_bee_dialog(&mut self, ctx: &egui::Context, form: &mut NewBeeForm) -> bool {
        let total_ram = self.total_ram_mb;
        let (mut create, mut cancel) = (false, false);
        let response = theme::dialog(
            ctx,
            "new_bee",
            470.0,
            |ui| {
                let c = theme::colors(ui);
                theme::dialog_title(ui, "New bee");
                let mut mode = usize::from(form.existing);
                widgets::segmented(
                    ui,
                    Id::unique("new_bee_mode"),
                    &["New Windows account", "Existing account"],
                    &mut mode,
                );
                form.existing = mode == 1;
                ui.add_space(2.0);
                egui::Grid::new("new_bee_grid")
                    .num_columns(2)
                    .spacing([16.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Windows account");
                        theme::text_box(
                            ui,
                            TextEdit::singleline(&mut form.user).desired_width(250.0),
                        );
                        ui.end_row();
                        if form.existing {
                            ui.label("Its password");
                            theme::text_box(
                                ui,
                                TextEdit::singleline(&mut *form.password)
                                    .password(true)
                                    .desired_width(250.0),
                            );
                            ui.end_row();
                        }
                        ui.label("Roblox account");
                        theme::text_box(
                            ui,
                            TextEdit::singleline(&mut form.roblox)
                                .hint_text("Username (optional)")
                                .desired_width(250.0),
                        );
                        ui.end_row();
                        ui.label("Macro");
                        let mut index = MacroKind::ALL
                            .iter()
                            .position(|kind| *kind == form.macro_kind)
                            .unwrap_or(0);
                        let labels: Vec<&str> =
                            MacroKind::ALL.iter().map(|kind| kind.label()).collect();
                        if widgets::segmented(ui, Id::unique("new_bee_macro"), &labels, &mut index)
                        {
                            form.macro_kind = MacroKind::ALL[index];
                        }
                        ui.end_row();
                        ui.label("Resolution");
                        let mut index = RESOLUTIONS
                            .iter()
                            .position(|&(w, h)| w == form.width && h == form.height)
                            .unwrap_or(0);
                        let labels: Vec<String> = RESOLUTIONS
                            .iter()
                            .map(|(w, h)| format!("{w}x{h}"))
                            .collect();
                        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
                        if widgets::segmented(
                            ui,
                            Id::unique("new_bee_res"),
                            &labels[..3],
                            &mut index,
                        ) {
                            (form.width, form.height) = RESOLUTIONS[index];
                        }
                        ui.end_row();
                        ui.label("Memory limit");
                        ui.horizontal(|ui| {
                            memory_field_ltr(ui, &mut form.memory_limit_mb, total_ram);
                        });
                        ui.end_row();
                    });
                let explanation = if form.existing {
                    "Windows asks for administrator rights once. The password is kept \
                     encrypted in the Windows Credential Manager."
                } else {
                    "Windows asks for administrator rights once. The account gets a random \
                     password kept in the Credential Manager, is hidden from the login \
                     screen and only runs Roblox and its macro."
                };
                ui.label(
                    RichText::new(explanation)
                        .size(12.5)
                        .color(c.text_secondary),
                );
                if let Some(error) = &form.error {
                    ui.label(RichText::new(error).color(c.error));
                }
            },
            |ui| {
                cancel = theme::button(ui, "Cancel").clicked();
                create = theme::primary_button(ui, "Create").clicked();
            },
        );
        if create {
            return !self.create_bee(form);
        }
        !(cancel || response.should_close())
    }

    fn delete_dialog(
        &mut self,
        ctx: &egui::Context,
        user: &str,
        delete_account: &mut bool,
    ) -> bool {
        let managed = self.bee(user).is_some_and(|bee| bee.managed);
        let (mut delete, mut cancel) = (false, false);
        let response = theme::dialog(
            ctx,
            "delete_bee",
            460.0,
            |ui| {
                let c = theme::colors(ui);
                theme::dialog_title(ui, &format!("Delete {user}?"));
                ui.label(
                    "Queenbee forgets this bee, its saved password, its macro copy and its \
                     settings backups.",
                );
                ui.horizontal(|ui| {
                    widgets::toggle(ui, delete_account);
                    ui.label("Also delete the Windows account and its files");
                });
                if !managed {
                    ui.label(
                        RichText::new("This account existed before Queenbee.")
                            .color(c.text_secondary),
                    );
                }
                ui.label(
                    RichText::new("Windows will ask for administrator rights.")
                        .color(c.text_secondary),
                );
            },
            |ui| {
                cancel = theme::button(ui, "Cancel").clicked();
                delete = theme::primary_button(ui, "Delete").clicked();
            },
        );
        if delete {
            self.delete_bee(user.to_owned(), *delete_account);
            return false;
        }
        !(cancel || response.should_close())
    }

    fn password_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.password_dialog else {
            return;
        };

        let mut save = false;
        let mut enter = false;
        let mut cancel = false;
        let response = theme::dialog(
            ctx,
            "password_dialog",
            420.0,
            |ui| {
                let c = theme::colors(ui);
                theme::dialog_title(ui, &format!("Windows password for {}", dialog.user));
                ui.label(
                    RichText::new(format!(
                        "Stored encrypted in the Windows Credential Manager ({}).",
                        credentials::target_name(dialog.host)
                    ))
                    .color(c.text_secondary),
                );
                let field = theme::text_box(
                    ui,
                    TextEdit::singleline(&mut *dialog.password)
                        .password(true)
                        .hint_text("Password")
                        .desired_width(f32::INFINITY),
                );
                field.request_focus();
                enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            },
            |ui| {
                cancel = theme::button(ui, "Cancel").clicked();
                save = theme::primary_button(ui, "Save").clicked();
            },
        );
        cancel |= response.should_close();

        if (save || enter) && !dialog.password.is_empty() {
            let result = credentials::save(dialog.host, &dialog.user, &dialog.password);
            let user = dialog.user.clone();
            // Dropping the dialog wipes the password (thanks to `Zeroizing`).
            self.password_dialog = None;
            match result {
                Ok(()) => self.set_status(format!("Password for {user} saved."), false),
                Err(e) => self.set_status(format!("Cannot save it: {}", e.message()), true),
            }
            self.refresh_credentials();
        } else if cancel {
            self.password_dialog = None;
        }
    }

    fn install_dialog(&mut self, ctx: &egui::Context) {
        if !matches!(self.install, Install::Confirming) {
            return;
        }
        let mut install = false;
        let mut cancel = false;
        let response = theme::dialog(
            ctx,
            "install_dialog",
            480.0,
            |ui| {
                let c = theme::colors(ui);
                theme::dialog_title(ui, "Install RDPWrapKit?");
                ui.label("Queenbee will:");
                for step in [
                    "1. download the latest version from GitHub (cpdx4/RDPWrapKit),",
                    "2. check its SHA-256 fingerprint published by GitHub,",
                    "3. run its installer as administrator (Windows will ask you).",
                ] {
                    ui.label(RichText::new(step).color(c.text_secondary));
                }
                ui.label("In the installer, pick \"Typical Setup\".");
                ui.label(
                    RichText::new(
                        "The install restarts the Remote Desktop service: \
                         open RDP sessions will be disconnected.",
                    )
                    .color(c.warning),
                );
                if ui.link("View the project on GitHub").clicked() {
                    shell::open_url(rdpwrapkit::PROJECT_URL);
                }
            },
            |ui| {
                cancel = theme::button(ui, "Cancel").clicked();
                install = theme::primary_button(ui, "Install").clicked();
            },
        );
        cancel |= response.should_close();

        if install {
            self.start_install();
        } else if cancel {
            self.install = Install::Idle;
        }
    }

    /// F1 / F2 / F3: start, pause, stop every bee. F5: refresh. Ctrl+N: new bee.
    fn shortcuts(&self, ui: &egui::Ui, actions: &mut Vec<Action>) {
        if self.dialog.is_some() || self.password_dialog.is_some() {
            return;
        }
        let pressed = |key| ui.input(|i| i.key_pressed(key));
        if pressed(Key::F5) {
            actions.push(Action::Refresh);
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::N)) {
            actions.push(Action::NewBee);
        }
        let states: Vec<BeeState> = self.config.bees.iter().map(|bee| self.state(bee)).collect();
        if pressed(Key::F1) && states.iter().any(|s| *s != BeeState::Running) {
            actions.push(Action::StartAll);
        }
        if pressed(Key::F2) && states.contains(&BeeState::Running) {
            actions.push(Action::PauseAll);
        }
        if pressed(Key::F3) && states.iter().any(|s| s.is_on()) {
            actions.push(Action::StopAll);
        }
    }
}

// ----- Small helpers -----

/// One entry of a right-click menu: closes the menu and does `action`.
fn menu_item(
    ui: &mut egui::Ui,
    actions: &mut Vec<Action>,
    text: &str,
    enabled: bool,
    action: Action,
) {
    if ui
        .add_enabled(enabled, egui::Button::new(text).frame(false))
        .clicked()
    {
        actions.push(action);
        ui.close();
    }
}

/// Top of a page: section pills on the left (with ‹ › when there are many),
/// `right` (the bee picker) on the right.
fn header(
    ui: &mut egui::Ui,
    id: &str,
    labels: &[&str],
    selected: &mut usize,
    right: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let arrows = labels.len() > 3;
        let reserved = 150.0
            + if arrows {
                2.0 * widgets::SMALL + 12.0
            } else {
                0.0
            };
        let pills = (ui.available_width() - reserved).max(0.0);
        ui.allocate_ui_with_layout(
            vec2(pills, 28.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt(id)
                    .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        widgets::segmented(ui, Id::unique(id), labels, selected);
                    });
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            right(ui);
            if arrows {
                let count = labels.len();
                if widgets::round_button(ui, icon::RIGHT, false, *selected + 1 < count).clicked() {
                    *selected += 1;
                }
                if widgets::round_button(ui, icon::LEFT, false, *selected > 0).clicked() {
                    *selected -= 1;
                }
            }
        });
    });
    ui.add_space(2.0);
}

/// Drop-down list of the bees, to switch bee without leaving the page.
fn bee_picker(
    ui: &mut egui::Ui,
    names: &[String],
    selected: Option<usize>,
    actions: &mut Vec<Action>,
) {
    let current = selected
        .and_then(|i| names.get(i))
        .cloned()
        .unwrap_or_default();
    egui::ComboBox::from_id_salt("bee_picker")
        .width(130.0)
        .selected_text(current)
        .show_ui(ui, |ui| {
            for (i, name) in names.iter().enumerate() {
                if ui.selectable_label(selected == Some(i), name).clicked() {
                    actions.push(Action::Select(name.clone()));
                }
            }
        });
}

/// Small gray hint with an "i" icon.
fn tip(ui: &mut egui::Ui, text: &str) {
    let c = theme::colors(ui);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(
            RichText::new("\u{E946}")
                .font(theme::icon_font(12.0))
                .color(c.text_secondary),
        );
        ui.add(egui::Label::new(RichText::new(text).size(12.5).color(c.text_secondary)).wrap());
    });
}

/// The bee's own Natro copy: fixed or not, open it, update it.
fn natro_folder_row(ui: &mut egui::Ui, user: &str, check: OwnerCheck, actions: &mut Vec<Action>) {
    let c = theme::colors(ui);
    widgets::card_row(
        ui,
        &format!("{user}'s Natro"),
        "Each bee runs its own copy of Natro, changed so it only closes its own \
         Roblox (never the other bees' or yours). Update copies your Natro folder \
         again, keeping this bee's settings.",
        |ui| {
            if check != OwnerCheck::Missing {
                if theme::subtle_button(ui, "Update").clicked() {
                    actions.push(Action::UpdateNatro(user.to_owned()));
                }
                if theme::subtle_button(ui, "Open").clicked() {
                    actions.push(Action::OpenFolder(shared::natro_dir(user)));
                }
            }
            match check {
                OwnerCheck::Patched => {
                    widgets::badge(ui, "Own copy · fixed", c.success);
                }
                OwnerCheck::Unpatched => {
                    if theme::light_button(ui, "Fix", c.link).clicked() {
                        actions.push(Action::FixNatro(user.to_owned()));
                    }
                    widgets::badge(ui, "Closes every Roblox", c.warning);
                }
                OwnerCheck::Unknown => {
                    widgets::badge(ui, "Unknown version", c.warning)
                        .on_hover_text("Queenbee didn't find Natro's Roblox-closing code to fix");
                }
                OwnerCheck::Missing => {
                    widgets::badge(ui, "Copied at first start", c.text_secondary);
                }
            }
        },
    );
}

/// Scrolling list of rows filling the rest of the page.
fn rows(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
            content(ui);
        });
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

/// One Natro setting: a switch for on/off values, a text box otherwise.
fn natro_setting(ui: &mut egui::Ui, row: &mut NatroRow, searching: bool) {
    let label = if row.setting.value != row.original {
        format!("{}  •", row.setting.key)
    } else {
        row.setting.key.clone()
    };
    let help = if searching {
        format!("In {}", row.setting.section)
    } else {
        String::new()
    };
    widgets::card_row(ui, &label, &help, |ui| {
        if row.switch {
            let mut on = row.setting.value.trim() == "1";
            if widgets::toggle(ui, &mut on).changed() {
                row.setting.value = if on { "1" } else { "0" }.into();
            }
        } else {
            theme::text_box(
                ui,
                TextEdit::singleline(&mut row.setting.value).desired_width(140.0),
            );
        }
    });
}

/// Memory limit editor in a right-to-left row: "[4 GB ⌃⌄] [switch]".
fn memory_field(ui: &mut egui::Ui, limit_mb: &mut u32, total_ram_mb: u64) {
    memory_switch(ui, limit_mb);
    memory_stepper(ui, limit_mb, total_ram_mb);
}

/// Same, left to right (in a dialog grid).
fn memory_field_ltr(ui: &mut egui::Ui, limit_mb: &mut u32, total_ram_mb: u64) {
    memory_stepper(ui, limit_mb, total_ram_mb);
    memory_switch(ui, limit_mb);
}

/// On: the default limit. Off: no limit.
fn memory_switch(ui: &mut egui::Ui, limit_mb: &mut u32) {
    let mut on = *limit_mb > 0;
    if widgets::toggle(ui, &mut on)
        .on_hover_text("Limit the memory of this bee")
        .changed()
    {
        *limit_mb = if on {
            config::DEFAULT_MEMORY_LIMIT_MB
        } else {
            0
        };
    }
}

/// "4 GB ⌃⌄", by steps of 512 MB, up to this PC's memory (2 to 32 GB).
fn memory_stepper(ui: &mut egui::Ui, limit_mb: &mut u32, total_ram_mb: u64) {
    const STEP: u32 = 512;
    let max = (total_ram_mb / 1024).clamp(2, 32) as u32 * 1024;
    let min = config::MIN_MEMORY_LIMIT_MB;
    let limited = *limit_mb > 0;
    let text = if limited {
        gigabytes(u64::from(*limit_mb))
    } else {
        "No limit".to_owned()
    };
    match widgets::stepper(
        ui,
        96.0,
        &text,
        limited && *limit_mb > min,
        limited && *limit_mb < max,
    ) {
        1 => *limit_mb = (*limit_mb + STEP).min(max),
        -1 => *limit_mb = limit_mb.saturating_sub(STEP).max(min),
        _ => {}
    }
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

impl eframe::App for QueenbeeApp {
    /// Logic called before each frame.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Forget mstsc windows that were closed
        // (`try_wait` returns `Ok(None)` while the process is still running).
        self.mstsc_windows
            .retain(|_, child| matches!(child.try_wait(), Ok(None)));
        self.poll_install();
        self.poll_task();
        self.poll_states();
        self.autosave_bee_edit();
        self.watch_close(ctx);

        // Title bar in the app's colors (again when the theme changes; the
        // first frames too, as the window may not be shown yet).
        let dark = ctx.theme() == egui::Theme::Dark;
        self.frames = self.frames.saturating_add(1);
        if self.title_bar != Some(dark) || self.frames < 4 {
            theme::color_title_bar(dark);
            self.title_bar = Some(dark);
        }
        // Without user input egui doesn't redraw: refresh every second so
        // the session and macro states stay up to date.
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut actions = Vec::new();
        self.shortcuts(ui, &mut actions);
        let c = theme::colors(ui);
        let frame = |margin: Margin| egui::Frame::new().fill(c.background).inner_margin(margin);

        egui::Panel::top("tabs")
            .frame(frame(Margin {
                left: 6,
                right: 8,
                top: 0,
                bottom: 0,
            }))
            .exact_size(36.0)
            .show_separator_line(false)
            .show(ui, |ui| {
                // The line the tabs sit on (the selected tab covers it).
                let rect = ui.max_rect();
                let x = ui.ctx().content_rect().x_range();
                let line = egui::Stroke::new(1.0, c.border);
                ui.painter().hline(x, rect.bottom() - 0.5, line);
                self.tab_bar(ui, &mut actions);
            });
        egui::Panel::bottom("bar")
            .frame(frame(Margin {
                left: 8,
                right: 10,
                top: 7,
                bottom: 7,
            }))
            .show_separator_line(false)
            .show(ui, |ui| {
                let x = ui.ctx().content_rect().x_range();
                let top = ui.max_rect().top() - 7.0;
                ui.painter()
                    .hline(x, top + 0.5, egui::Stroke::new(1.0, c.separator));
                self.bottom_bar(ui, &mut actions);
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(Margin::same(10)))
            .show(ui, |ui| {
                // The page sits on a navy gradient.
                let page = ui.max_rect().expand(10.0);
                theme::paint_page(ui.painter(), page);
                ui.spacing_mut().item_spacing.y = 5.0;
                // Right-click on the empty part of a page.
                let background =
                    ui.interact(ui.max_rect(), ui.scope_id().with("page_background"), Sense::click());
                background.context_menu(|ui| self.page_menu(ui, &mut actions));
                self.page(ui, &mut actions);
            });

        let ctx = ui.ctx().clone();
        self.dialogs(&ctx);
        self.password_dialog(&ctx);
        self.install_dialog(&ctx);
        self.toast(&ctx);

        for action in actions {
            self.handle(action);
        }
    }
}
