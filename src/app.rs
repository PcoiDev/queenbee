//! Queenbee user interface (egui).
//!
//! Layout:
//! - header: title + "New bee", "Settings", "Refresh";
//! - yellow bars when something needs attention (RDPWrapKit, admin task…);
//! - "Bees" list + Start / Stop / Settings / Delete for the selected bee;
//! - status line at the bottom.
//!
//! Dialogs: New bee, bee settings (with the live Natro editor), Queenbee
//! settings, delete confirmation, Windows password, RDPWrapKit install.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Key, Layout, Margin, RichText, TextEdit};
use zeroize::Zeroizing;

use crate::config::{self, Bee, Config, MacroKind, RESOLUTIONS};
use crate::ini::Setting;
use crate::list_view::{self, Cell, Column, Tone};
use crate::rdpwrapkit::{self, InstallEvent};
use crate::sessions::{self, Session, SessionState};
use crate::shared::{self, AgentCommand, AgentStatus};
use crate::{admin, credentials, natro, rdp, shell, theme};

const NATRO_DOWNLOAD_URL: &str = "https://github.com/NatroTeam/NatroMacro/releases";
/// How often session and macro states are read again.
const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Bees are identified by their Windows account name in lowercase
/// (Windows names are case-insensitive).
fn key(user: &str) -> String {
    user.to_lowercase()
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
    /// The open dialog, if any.
    dialog: Option<Dialog>,
    /// Password dialog (can open on top of the bee settings).
    password_dialog: Option<PasswordDialog>,
    /// Admin task running in the background (account creation…).
    task: Option<Task>,
    /// Message shown in the status line.
    status: Option<StatusMessage>,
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
    BeeSettings(Box<BeeSettingsForm>),
    Settings(SettingsForm),
    Delete { user: String, delete_account: bool },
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Macro,
}

struct BeeSettingsForm {
    /// Edited copy of the bee (saved on "Save").
    bee: Bee,
    tab: SettingsTab,
    /// Natro settings, loaded when the "Macro" tab is first opened.
    natro: Option<Result<Vec<NatroRow>, String>>,
    natro_filter: String,
    error: Option<String>,
}

/// A Natro setting being edited, and its value in the file.
struct NatroRow {
    setting: Setting,
    original: String,
}

struct SettingsForm {
    natro_folder: Option<PathBuf>,
    revolution_exe: Option<PathBuf>,
    error: Option<String>,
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
}

/// Everything the user can ask for. Clicks are turned into an `Action`
/// while drawing and handled afterwards, which avoids modifying `self`
/// while the interface is still borrowing it.
enum Action {
    Refresh,
    InstallRdpWrapKit,
    NewBee,
    Settings,
    BrowseNatro,
    BrowseRevolution,
    /// Open the session and start the macro.
    Start(String),
    /// Stop the macro and sign the session out.
    Stop(String),
    /// Only open the session window.
    OpenWindow(String),
    BeeSettings(String),
    Delete(String),
    Password(String),
    OpenFolder(PathBuf),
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
            dialog: None,
            password_dialog: None,
            task: None,
            status: None,
        };
        app.reload_config();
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
        self.refresh_credentials();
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
        });
    }

    fn bee(&self, user: &str) -> Option<&Bee> {
        self.config.bee(user)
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

    // ----- Actions -----

    fn handle(&mut self, action: Action) {
        match action {
            Action::Refresh => {
                self.reload_config();
                self.rdpwrapkit = rdpwrapkit::check();
                self.last_poll = None;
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
            Action::Settings => {
                self.dialog = Some(Dialog::Settings(SettingsForm {
                    natro_folder: self.config.general.natro_folder.clone(),
                    revolution_exe: self.config.general.revolution_exe.clone(),
                    error: None,
                }));
            }
            Action::BrowseNatro => {
                // The Windows folder picker (blocks until it closes).
                let picked = rfd::FileDialog::new()
                    .set_title("Natro Macro folder (the one containing START.bat)")
                    .pick_folder();
                if let (Some(folder), Some(Dialog::Settings(form))) = (picked, &mut self.dialog) {
                    if folder.join("START.bat").exists() {
                        form.natro_folder = Some(folder);
                        form.error = None;
                    } else {
                        form.error = Some(
                            "This folder has no START.bat. Pick the folder you extracted from Natro's zip."
                                .into(),
                        );
                    }
                }
            }
            Action::BrowseRevolution => {
                let picked = rfd::FileDialog::new()
                    .set_title("Revolution Macro")
                    .add_filter("Program", &["exe"])
                    .pick_file();
                if let (Some(file), Some(Dialog::Settings(form))) = (picked, &mut self.dialog) {
                    form.revolution_exe = Some(file);
                    form.error = None;
                }
            }
            Action::Start(user) => self.start(&user),
            Action::Stop(user) => self.stop(&user),
            Action::OpenWindow(user) => {
                if let Some(bee) = self.bee(&user).cloned() {
                    self.open_window(&bee);
                }
            }
            Action::BeeSettings(user) => {
                if let Some(bee) = self.bee(&user).cloned() {
                    self.dialog = Some(Dialog::BeeSettings(Box::new(BeeSettingsForm {
                        bee,
                        tab: SettingsTab::General,
                        natro: None,
                        natro_filter: String::new(),
                        error: None,
                    })));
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
                let _ = Command::new("explorer.exe").arg(dir).spawn();
            }
        }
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
        if self.open_window(&bee) {
            self.set_status(format!("Starting {}…", bee.windows_user), false);
        }
    }

    /// Turns a bee off: the agent stops the macro and signs the session out.
    fn stop(&mut self, user: &str) {
        let Some(bee) = self.bee(user).cloned() else {
            return;
        };
        let name = bee.windows_user.clone();
        let Some(session) = self.sessions.get(&key(&name)).copied() else {
            self.set_status(format!("{name} is already off."), false);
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

    /// Opens the bee's session in an mstsc window. Returns `false` on error.
    fn open_window(&mut self, bee: &Bee) -> bool {
        if !self.rdpwrapkit.is_installed() {
            self.set_status("Install RDPWrapKit first.", true);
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
                self.selected = None;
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
                Ok(()) => (
                    format!("{user} is ready: select it and click Start."),
                    false,
                ),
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

    /// Error to show if the chosen macro isn't set up in Settings yet.
    fn missing_macro(&self, kind: MacroKind) -> Option<String> {
        let general = &self.config.general;
        match kind {
            MacroKind::Natro if general.natro_folder.is_none() => {
                Some("Choose your Natro Macro folder in Settings first.".into())
            }
            MacroKind::Revolution if general.revolution_exe.is_none() => {
                Some("Choose RevolutionMacro.exe in Settings first.".into())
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

    /// Saves the bee settings dialog. Returns `false` to keep it open.
    fn save_bee_settings(&mut self, form: &mut BeeSettingsForm) -> bool {
        let bee = form.bee.clone();
        let name = bee.windows_user.clone();
        let Some(index) = self
            .config
            .bees
            .iter()
            .position(|b| key(&b.windows_user) == key(&name))
        else {
            return true;
        };
        let macro_changed = bee.roblox.macro_kind != self.config.bees[index].roblox.macro_kind;
        if macro_changed && let Some(error) = self.missing_macro(bee.roblox.macro_kind) {
            form.error = Some(error);
            return false;
        }
        let previous = std::mem::replace(&mut self.config.bees[index], bee.clone());
        if !self.save_config() {
            self.config.bees[index] = previous;
            return false;
        }

        let mut restart = macro_changed;
        let mut message = format!("{name}: settings saved.");
        // Natro settings changed in the "Macro" tab.
        if let Some(Ok(rows)) = &form.natro {
            let changes: Vec<Setting> = rows
                .iter()
                .filter(|row| row.setting.value != row.original)
                .map(|row| row.setting.clone())
                .collect();
            if !changes.is_empty() {
                match natro::save(&name, &changes) {
                    Ok(count) => {
                        restart = true;
                        message = format!("{name}: {count} Natro setting(s) saved (backup kept).");
                    }
                    Err(e) => {
                        form.error = Some(format!("Cannot save the Natro settings: {e:#}"));
                        return false;
                    }
                }
            }
        }

        if let Err(e) = shared::prepare_bee(&bee, &self.config.general) {
            self.set_status(format!("{message} But: {e:#}"), true);
            return true;
        }
        // Apply now if the macro is running: the agent restarts it.
        if restart && self.agent_status(&name).is_some() {
            let _ = shared::send_command(&name, AgentCommand::RestartMacro);
            message.push_str(" Restarting the macro…");
        }
        self.set_status(message, false);
        true
    }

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

    // ----- Main window -----

    fn header(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let c = theme::colors(ui);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.heading("Queenbee");
                ui.label(RichText::new("Your Bee Swarm hive").color(c.text_secondary));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Right to left: the first button is the rightmost.
                ui.add_enabled_ui(self.task.is_none(), |ui| {
                    if theme::primary_button(ui, "+  New bee").clicked() {
                        actions.push(Action::NewBee);
                    }
                });
                if theme::button(ui, "Settings").clicked() {
                    actions.push(Action::Settings);
                }
                if theme::button(ui, "Refresh").on_hover_text("F5").clicked() {
                    actions.push(Action::Refresh);
                }
            });
        });
    }

    /// Three tiles: sessions, macros, memory.
    fn summary(&self, ui: &mut egui::Ui) {
        let c = theme::colors(ui);
        let bees = &self.config.bees;
        let open = bees
            .iter()
            .filter(|bee| self.sessions.contains_key(&key(&bee.windows_user)))
            .count();
        let no_window = bees
            .iter()
            .filter(|bee| {
                self.sessions
                    .get(&key(&bee.windows_user))
                    .is_some_and(|session| session.state == SessionState::Disconnected)
            })
            .count();
        let agents: Vec<&AgentStatus> = bees
            .iter()
            .filter_map(|bee| self.agent_status(&bee.windows_user))
            .collect();
        let running = agents.iter().filter(|status| status.macro_running).count();
        let in_game = agents.iter().filter(|status| status.roblox_running).count();
        let used_mb: u64 = agents.iter().map(|status| status.memory_used_mb).sum();
        let allowed_mb: u64 = bees.iter().map(|bee| u64::from(bee.memory_limit_mb)).sum();
        let unlimited = bees.iter().filter(|bee| bee.memory_limit_mb == 0).count();
        let total = self.total_ram_mb.max(1) as f32;

        let sessions_detail = if bees.is_empty() {
            "Create a bee to start".to_owned()
        } else if no_window > 0 {
            format!("{no_window} without a window: open it")
        } else {
            "Every open bee has its window".to_owned()
        };
        let mut memory_detail = format!(
            "{} allowed to bees · {} in this PC",
            gigabytes(allowed_mb),
            gigabytes(self.total_ram_mb)
        );
        if unlimited > 0 {
            memory_detail.push_str(&format!(" · {unlimited} unlimited"));
        }
        // Allowed memory in a lighter shade, used memory on top of it.
        let allowed_color = if allowed_mb as f32 > total * 0.9 {
            c.warning
        } else {
            c.primary.gamma_multiply(0.35)
        };
        let memory_bar = [
            (allowed_mb as f32 / total, allowed_color),
            (used_mb as f32 / total, c.primary),
        ];

        let spacing = 10.0;
        let width = (ui.available_width() - 2.0 * spacing) / 3.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = spacing;
            theme::stat_tile(
                ui,
                width,
                "Sessions",
                &format!("{open} of {} on", bees.len()),
                &sessions_detail,
                None,
            );
            theme::stat_tile(
                ui,
                width,
                "Macros",
                &format!("{running} running"),
                &format!("{in_game} in Bee Swarm Simulator"),
                None,
            );
            theme::stat_tile(
                ui,
                width,
                "Memory",
                &format!("{} used", gigabytes(used_mb)),
                &memory_detail,
                Some(&memory_bar),
            )
            .on_hover_text(
                "Light part: memory allowed to the bees (their limits added up).                  Dark part: memory they use now.",
            );
        });
        ui.add_space(6.0);
    }

    /// Yellow bars: RDPWrapKit, running task, macros not set up.
    fn info_bars(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        if let Some(task) = &self.task {
            theme::info_bar(
                ui,
                &format!("{}… Accept the Windows prompt if one appears.", task.label),
                |ui| {
                    ui.spinner();
                },
            );
            ui.add_space(4.0);
        }

        if let Install::Running { step, .. } = &self.install {
            theme::info_bar(ui, &format!("Installing RDPWrapKit: {step}"), |ui| {
                ui.spinner();
            });
            ui.add_space(4.0);
        } else if !self.rdpwrapkit.is_ready() {
            let (message, label) = if !self.rdpwrapkit.is_installed() {
                (
                    "RDPWrapKit is not installed. Without it, Windows Home doesn't allow several sessions at the same time.",
                    "Install",
                )
            } else {
                (
                    "The Remote Desktop service (TermService) is stopped. Restart the PC or repair RDPWrapKit.",
                    "Repair",
                )
            };
            theme::info_bar(ui, message, |ui| {
                if theme::primary_button(ui, label).clicked() {
                    actions.push(Action::InstallRdpWrapKit);
                }
            });
            ui.add_space(4.0);
        }

        let general = &self.config.general;
        if general.natro_folder.is_none() && general.revolution_exe.is_none() {
            theme::info_bar(
                ui,
                "Tell Queenbee where Natro Macro or Revolution Macro is before adding bees.",
                |ui| {
                    if theme::primary_button(ui, "Settings").clicked() {
                        actions.push(Action::Settings);
                    }
                },
            );
            ui.add_space(4.0);
        }
    }

    fn status_cell(&self, bee: &Bee) -> Cell {
        let user = key(&bee.windows_user);
        let agent = self.agent_status(&bee.windows_user);
        match self.sessions.get(&user).map(|session| session.state) {
            None if self.mstsc_windows.contains_key(&user) => Cell::badge("Opening", Tone::Accent),
            None => Cell::badge("Off", Tone::Secondary),
            // Open but without a window: the game isn't drawn.
            Some(SessionState::Disconnected) => Cell::badge("No window", Tone::Warning),
            Some(SessionState::Connected) => match agent {
                Some(status) if status.macro_running => Cell::badge("Running", Tone::Good),
                Some(_) => Cell::badge("Idle", Tone::Accent),
                None => Cell::badge("Starting", Tone::Accent),
            },
        }
    }

    fn memory_cell(&self, bee: &Bee) -> Cell {
        match self.agent_status(&bee.windows_user) {
            Some(status) if status.memory_limit_mb > 0 => {
                let used = status.memory_used_mb;
                let limit = u64::from(status.memory_limit_mb);
                let fraction = used as f32 / limit as f32;
                let tone = if fraction < 0.8 {
                    Tone::Accent
                } else if fraction < 0.95 {
                    Tone::Warning
                } else {
                    Tone::Error
                };
                Cell::gauge(
                    format!("{} / {}", gigabytes(used), gigabytes(limit)),
                    fraction,
                    tone,
                )
            }
            Some(status) => Cell::new(format!("{} · no limit", gigabytes(status.memory_used_mb))),
            None if bee.memory_limit_mb > 0 => Cell::toned(
                format!("{} max", gigabytes(u64::from(bee.memory_limit_mb))),
                Tone::Secondary,
            ),
            None => Cell::toned("No limit", Tone::Secondary),
        }
    }

    fn activity_cell(&self, bee: &Bee) -> Cell {
        let user = key(&bee.windows_user);
        if !self.sessions.contains_key(&user) {
            return Cell::toned(&bee.roblox.notes, Tone::Secondary);
        }
        match (
            self.agent_status(&bee.windows_user),
            self.statuses.get(&user),
        ) {
            // The default message adds nothing to the badge: say more.
            (Some(status), _) if status.macro_running && status.message == "Macro running." => {
                if status.roblox_running {
                    Cell::new("In Bee Swarm Simulator")
                } else {
                    Cell::toned("Macro running, Roblox not open yet", Tone::Secondary)
                }
            }
            (Some(status), _) if status.macro_running => Cell::new(&status.message),
            (Some(status), _) => Cell::toned(&status.message, Tone::Secondary),
            (None, Some(_)) => Cell::toned("The agent doesn't answer", Tone::Error),
            (None, None) => Cell::toned("Waiting for the agent…", Tone::Secondary),
        }
    }

    fn bees(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let c = theme::colors(ui);
        if let Some(error) = &self.config_error {
            ui.label(RichText::new(format!("Invalid configuration: {error}")).color(c.error));
        }

        let columns = [
            Column {
                title: "Bee",
                weight: 1.4,
            },
            Column {
                title: "Macro",
                weight: 1.2,
            },
            Column {
                title: "Status",
                weight: 1.0,
            },
            Column {
                title: "Memory",
                weight: 1.3,
            },
            Column {
                title: "Activity",
                weight: 2.2,
            },
        ];
        let rows: Vec<Vec<Cell>> = self
            .config
            .bees
            .iter()
            .map(|bee| {
                let roblox = if bee.roblox.username.is_empty() {
                    "No Roblox account set".to_owned()
                } else {
                    format!("Roblox: {}", bee.roblox.username)
                };
                vec![
                    Cell::new(&bee.windows_user).strong().with_detail(roblox),
                    Cell::new(bee.roblox.macro_kind.label())
                        .with_detail(format!("{} x {}", bee.width, bee.height)),
                    self.status_cell(bee),
                    self.memory_cell(bee),
                    self.activity_cell(bee),
                ]
            })
            .collect();

        let users: Vec<String> = self
            .config
            .bees
            .iter()
            .map(|bee| key(&bee.windows_user))
            .collect();
        let selected_index = self
            .selected
            .as_ref()
            .and_then(|user| users.iter().position(|u| u == user));

        theme::section_title(ui, "Bees", &users.len().to_string());
        let list = list_view::show(
            ui,
            "bees",
            &columns,
            &rows,
            selected_index,
            5,
            "No bees yet. Click \"New bee\" to create one.",
        );
        if let Some(index) = list.clicked {
            self.selected = Some(users[index].clone());
        }
        if let Some(index) = list.double_clicked {
            actions.push(Action::OpenWindow(users[index].clone()));
        }

        // Buttons acting on the selected bee.
        let selected = selected_index.map(|index| users[index].clone());
        let session_open = selected
            .as_ref()
            .is_some_and(|user| self.sessions.contains_key(user));
        let busy = self.task.is_some();
        ui.horizontal(|ui| {
            ui.add_enabled_ui(selected.is_some(), |ui| {
                if theme::primary_button(ui, "Start")
                    .on_hover_text("Open the session and start the macro")
                    .clicked()
                {
                    actions.extend(selected.clone().map(Action::Start));
                }
            });
            ui.add_enabled_ui(session_open, |ui| {
                if theme::button(ui, "Stop")
                    .on_hover_text("Stop the macro and sign the session out")
                    .clicked()
                {
                    actions.extend(selected.clone().map(Action::Stop));
                }
            });
            ui.add_enabled_ui(selected.is_some(), |ui| {
                if theme::button(ui, "Settings…").clicked() {
                    actions.extend(selected.clone().map(Action::BeeSettings));
                }
            });
            ui.add_enabled_ui(selected.is_some() && !busy, |ui| {
                if theme::button(ui, "Delete…").clicked() {
                    actions.extend(selected.clone().map(Action::Delete));
                }
            });
        });
        ui.label(
            RichText::new(
                "Keep each bee's window open (minimized is fine): a session without a \
                 window stops drawing, and the macro can't see the game.",
            )
            .color(c.text_secondary),
        );
    }

    fn status_line(&self, ui: &mut egui::Ui) {
        let c = theme::colors(ui);
        ui.horizontal(|ui| {
            match &self.status {
                Some(StatusMessage { text, is_error }) => {
                    let color = if *is_error { c.error } else { c.text_secondary };
                    ui.label(RichText::new(text).color(color));
                }
                None => {
                    ui.label(RichText::new("Ready").color(c.text_secondary));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let state = if self.rdpwrapkit.is_ready() {
                    "active"
                } else if self.rdpwrapkit.is_installed() {
                    "service stopped"
                } else {
                    "not installed"
                };
                ui.label(
                    RichText::new(format!(
                        "RDPWrapKit {state}  ·  RDP port {}",
                        self.rdpwrapkit.rdp_port
                    ))
                    .color(c.text_secondary),
                )
                .on_hover_text(self.rdpwrapkit.details());
            });
        });
    }

    // ----- Dialogs -----

    /// Draws the open dialog. It is taken out of `self` while drawn, so the
    /// dialog code can use the rest of the app freely.
    fn dialogs(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let keep_open = match &mut dialog {
            Dialog::NewBee(form) => self.new_bee_dialog(ctx, form),
            Dialog::BeeSettings(form) => self.bee_settings_dialog(ctx, form, actions),
            Dialog::Settings(form) => self.settings_dialog(ctx, form, actions),
            Dialog::Delete {
                user,
                delete_account,
            } => self.delete_dialog(ctx, user, delete_account),
        };
        // An action may have opened another dialog meanwhile: keep that one.
        if keep_open && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
    }

    fn new_bee_dialog(&mut self, ctx: &egui::Context, form: &mut NewBeeForm) -> bool {
        let total_ram = self.total_ram_mb;
        let (mut create, mut cancel) = (false, false);
        let response = theme::dialog(
            ctx,
            "new_bee",
            480.0,
            |ui| {
                let c = theme::colors(ui);
                theme::dialog_title(ui, "New bee");
                ui.radio_value(&mut form.existing, false, "Create a new Windows account");
                ui.radio_value(
                    &mut form.existing,
                    true,
                    "Use a Windows account that already exists",
                );
                ui.add_space(4.0);
                egui::Grid::new("new_bee_grid")
                    .num_columns(2)
                    .spacing([16.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("Windows account");
                        theme::text_box(
                            ui,
                            TextEdit::singleline(&mut form.user).desired_width(260.0),
                        );
                        ui.end_row();
                        if form.existing {
                            ui.label("Its password");
                            theme::text_box(
                                ui,
                                TextEdit::singleline(&mut *form.password)
                                    .password(true)
                                    .desired_width(260.0),
                            );
                            ui.end_row();
                        }
                        ui.label("Roblox account");
                        theme::text_box(
                            ui,
                            TextEdit::singleline(&mut form.roblox)
                                .hint_text("Username (optional)")
                                .desired_width(260.0),
                        );
                        ui.end_row();
                        ui.label("Macro");
                        macro_combo(ui, "new_bee_macro", &mut form.macro_kind);
                        ui.end_row();
                        ui.label("Resolution");
                        resolution_combo(
                            ui,
                            "new_bee_resolution",
                            &mut form.width,
                            &mut form.height,
                        );
                        ui.end_row();
                        ui.label("Memory limit");
                        memory_field(ui, &mut form.memory_limit_mb, total_ram);
                        ui.end_row();
                    });
                ui.add_space(4.0);
                let explanation = if form.existing {
                    "Windows will ask for administrator rights once, to allow Remote Desktop \
                     for this account and start the macro when it logs on. The password is \
                     saved encrypted in the Windows Credential Manager."
                } else {
                    "Windows will ask for administrator rights once. The account gets a long \
                     random password saved in the Credential Manager (you never need it), is \
                     hidden from the login screen, and only runs Roblox and its macro."
                };
                ui.label(RichText::new(explanation).color(c.text_secondary));
                ui.label(
                    RichText::new(
                        "For the very first bee, the Remote Desktop service also restarts once                          (open sessions are disconnected, their programs keep running).",
                    )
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

    fn bee_settings_dialog(
        &mut self,
        ctx: &egui::Context,
        form: &mut BeeSettingsForm,
        actions: &mut Vec<Action>,
    ) -> bool {
        // Load the Natro settings the first time the tab is shown.
        if form.tab == SettingsTab::Macro
            && form.bee.roblox.macro_kind == MacroKind::Natro
            && form.natro.is_none()
        {
            form.natro = Some(
                natro::load(&form.bee.windows_user)
                    .map(|ini| {
                        ini.settings()
                            .into_iter()
                            .map(|setting| NatroRow {
                                original: setting.value.clone(),
                                setting,
                            })
                            .collect()
                    })
                    .map_err(|e| format!("{e:#}")),
            );
        }
        let has_password = self.has_password(&form.bee);
        let total_ram = self.total_ram_mb;
        let session_open = self.sessions.contains_key(&key(&form.bee.windows_user));

        let (mut save, mut cancel) = (false, false);
        let response = theme::dialog(
            ctx,
            "bee_settings",
            580.0,
            |ui| {
                let c = theme::colors(ui);
                theme::dialog_title(ui, &format!("{} settings", form.bee.windows_user));
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut form.tab, SettingsTab::General, "General");
                    ui.selectable_value(&mut form.tab, SettingsTab::Macro, "Macro settings");
                });
                ui.separator();
                match form.tab {
                    SettingsTab::General => {
                        general_tab(ui, &mut form.bee, has_password, total_ram, actions);
                    }
                    SettingsTab::Macro => match form.bee.roblox.macro_kind {
                        MacroKind::Natro => {
                            natro_tab(ui, form, actions);
                        }
                        MacroKind::Revolution => {
                            ui.label(
                                "Revolution Macro keeps its settings inside its own window \
                                 (and your Revolution account), not in a file Queenbee could \
                                 edit. Open the session to change them there: the macro keeps \
                                 running while you do.",
                            );
                            ui.add_enabled_ui(session_open, |ui| {
                                if theme::button(ui, "Open the session").clicked() {
                                    actions.push(Action::OpenWindow(form.bee.windows_user.clone()));
                                }
                            });
                            if !session_open {
                                ui.label(
                                    RichText::new("The bee is off: click Start first.")
                                        .color(c.text_secondary),
                                );
                            }
                        }
                    },
                }
                if let Some(error) = &form.error {
                    ui.label(RichText::new(error).color(c.error));
                }
            },
            |ui| {
                cancel = theme::button(ui, "Cancel").clicked();
                save = theme::primary_button(ui, "Save").clicked();
            },
        );
        if save {
            return !self.save_bee_settings(form);
        }
        !(cancel || response.should_close())
    }

    fn settings_dialog(
        &mut self,
        ctx: &egui::Context,
        form: &mut SettingsForm,
        actions: &mut Vec<Action>,
    ) -> bool {
        let (mut save, mut cancel) = (false, false);
        let response = theme::dialog(
            ctx,
            "settings",
            560.0,
            |ui| {
                let c = theme::colors(ui);
                theme::dialog_title(ui, "Queenbee settings");

                ui.label(RichText::new("Natro Macro folder").strong());
                ui.horizontal(|ui| {
                    path_label(ui, form.natro_folder.as_ref());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::button(ui, "Browse…").clicked() {
                            actions.push(Action::BrowseNatro);
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(
                            "Each bee gets its own copy, so their settings stay separate.",
                        )
                        .color(c.text_secondary),
                    );
                    if ui.link("Download Natro").clicked() {
                        shell::open_url(NATRO_DOWNLOAD_URL);
                    }
                });
                ui.add_space(6.0);

                ui.label(RichText::new("Revolution Macro").strong());
                ui.horizontal(|ui| {
                    path_label(ui, form.revolution_exe.as_ref());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::button(ui, "Browse…").clicked() {
                            actions.push(Action::BrowseRevolution);
                        }
                    });
                });
                ui.label(
                    RichText::new("RevolutionMacro.exe. Each bee runs it with its own settings.")
                        .color(c.text_secondary),
                );
                if let Some(error) = &form.error {
                    ui.label(RichText::new(error).color(c.error));
                }
            },
            |ui| {
                cancel = theme::button(ui, "Cancel").clicked();
                save = theme::primary_button(ui, "Save").clicked();
            },
        );
        if save {
            self.config.general.natro_folder = form.natro_folder.clone();
            self.config.general.revolution_exe = form.revolution_exe.clone();
            if self.save_config() {
                self.set_status("Settings saved.", false);
            }
            return false;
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
            440.0,
            |ui| {
                let c = theme::colors(ui);
                theme::dialog_title(ui, &format!("Delete {user}?"));
                ui.label(
                    "Queenbee forgets this bee, its saved password, its macro copy and its \
                     settings backups.",
                );
                ui.checkbox(
                    delete_account,
                    "Also delete the Windows account and its files",
                );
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
            400.0,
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
            460.0,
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
                    .color(c.error),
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
}

// ----- Pieces of dialogs -----

/// "General" tab of the bee settings.
fn general_tab(
    ui: &mut egui::Ui,
    bee: &mut Bee,
    has_password: bool,
    total_ram_mb: u64,
    actions: &mut Vec<Action>,
) {
    let c = theme::colors(ui);
    egui::Grid::new("bee_general")
        .num_columns(2)
        .spacing([16.0, 8.0])
        .show(ui, |ui| {
            ui.label("Windows account");
            ui.label(
                RichText::new(format!("{}  ({})", bee.windows_user, bee.host))
                    .color(c.text_secondary),
            );
            ui.end_row();

            ui.label("Windows password");
            ui.horizontal(|ui| {
                if has_password {
                    ui.label(RichText::new("Saved").color(c.text_secondary));
                } else {
                    ui.label(RichText::new("Missing").color(c.error));
                }
                if theme::button(ui, "Change…").clicked() {
                    actions.push(Action::Password(bee.windows_user.clone()));
                }
            });
            ui.end_row();

            ui.label("Roblox account");
            theme::text_box(
                ui,
                TextEdit::singleline(&mut bee.roblox.username)
                    .hint_text("Username")
                    .desired_width(280.0),
            );
            ui.end_row();

            ui.label("Macro");
            macro_combo(ui, "bee_macro", &mut bee.roblox.macro_kind);
            ui.end_row();

            ui.label("Resolution");
            resolution_combo(ui, "bee_resolution", &mut bee.width, &mut bee.height);
            ui.end_row();

            ui.label("Memory limit");
            memory_field(ui, &mut bee.memory_limit_mb, total_ram_mb);
            ui.end_row();

            ui.label("When the session opens");
            ui.vertical(|ui| {
                ui.checkbox(&mut bee.start_macro, "Start the macro");
                ui.checkbox(&mut bee.open_roblox, "Also open Bee Swarm Simulator");
            });
            ui.end_row();

            ui.label("Notes");
            theme::text_box(
                ui,
                TextEdit::singleline(&mut bee.roblox.notes).desired_width(280.0),
            );
            ui.end_row();
        });
    ui.label(
        RichText::new(
            "The memory limit is a hard cap for the macro and Roblox together, applied \
             right away. If Roblox needs more, it closes and the macro reconnects. A new \
             resolution applies the next time the session opens.",
        )
        .color(c.text_secondary),
    );
}

/// "Macro settings" tab for Natro: every value of `nm_config.ini`.
fn natro_tab(ui: &mut egui::Ui, form: &mut BeeSettingsForm, actions: &mut Vec<Action>) {
    let c = theme::colors(ui);
    let user = form.bee.windows_user.clone();
    let rows = match &mut form.natro {
        Some(Ok(rows)) => rows,
        Some(Err(error)) => {
            ui.label(RichText::new(error.as_str()).color(c.text_secondary));
            return;
        }
        None => return,
    };
    let changed = rows
        .iter()
        .filter(|row| row.setting.value != row.original)
        .count();

    ui.horizontal(|ui| {
        theme::text_box(
            ui,
            TextEdit::singleline(&mut form.natro_filter)
                .hint_text("Search a setting")
                .desired_width(240.0),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::button(ui, "Backups").clicked() {
                actions.push(Action::OpenFolder(shared::backups_dir(&user)));
            }
            if changed > 0 && theme::button(ui, "Undo").clicked() {
                for row in rows.iter_mut() {
                    row.setting.value = row.original.clone();
                }
            }
        });
    });

    let filter = form.natro_filter.to_lowercase();
    egui::ScrollArea::vertical()
        // As tall as the window allows (the dialog must fit in it).
        .max_height((ui.ctx().content_rect().height() - 330.0).clamp(120.0, 360.0))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new("natro_settings")
                .num_columns(2)
                .spacing([16.0, 4.0])
                .striped(true)
                .show(ui, |ui| {
                    let mut section = None;
                    for row in rows.iter_mut() {
                        let setting = &mut row.setting;
                        if !filter.is_empty()
                            && !setting.key.to_lowercase().contains(&filter)
                            && !setting.section.to_lowercase().contains(&filter)
                        {
                            continue;
                        }
                        if section != Some(setting.section.clone()) {
                            section = Some(setting.section.clone());
                            ui.label(RichText::new(&setting.section).strong());
                            ui.end_row();
                        }
                        let label = if setting.value != row.original {
                            RichText::new(format!("{} •", setting.key))
                        } else {
                            RichText::new(&setting.key).color(c.text_secondary)
                        };
                        ui.label(label);
                        theme::text_box(
                            ui,
                            TextEdit::singleline(&mut setting.value).desired_width(300.0),
                        );
                        ui.end_row();
                    }
                });
        });
    ui.label(
        RichText::new(if changed > 0 {
            format!(
                "{changed} change(s). Save writes them (after a backup) and restarts the macro \
                 so Natro reads them."
            )
        } else {
            "Natro reads these when it starts: saving restarts the macro.".to_owned()
        })
        .color(c.text_secondary),
    );
}

/// Memory limit editor: "[x] Limit to  ━━━●━━━  4 GB".
fn memory_field(ui: &mut egui::Ui, limit_mb: &mut u32, total_ram_mb: u64) {
    ui.horizontal(|ui| {
        let mut limited = *limit_mb > 0;
        if ui.checkbox(&mut limited, "Limit to").changed() {
            *limit_mb = if limited {
                config::DEFAULT_MEMORY_LIMIT_MB
            } else {
                0
            };
        }
        if limited {
            // Up to the PC's memory (at least 2 GB, at most 32 GB).
            let max_gb = (total_ram_mb as f32 / 1024.0).floor().clamp(2.0, 32.0);
            let min_gb = config::MIN_MEMORY_LIMIT_MB as f32 / 1024.0;
            let mut gb = *limit_mb as f32 / 1024.0;
            if theme::slider(ui, &mut gb, min_gb..=max_gb, 0.5, 170.0) {
                *limit_mb = (gb * 1024.0).round() as u32;
            }
            ui.label(RichText::new(gigabytes(u64::from(*limit_mb))).strong());
        } else {
            let c = theme::colors(ui);
            ui.label(RichText::new("no limit").color(c.text_secondary));
        }
    });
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

fn macro_combo(ui: &mut egui::Ui, id: &str, value: &mut MacroKind) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(value.label())
        .width(260.0)
        .show_ui(ui, |ui| {
            for kind in MacroKind::ALL {
                ui.selectable_value(value, kind, kind.label());
            }
        });
}

fn resolution_combo(ui: &mut egui::Ui, id: &str, width: &mut u32, height: &mut u32) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(format!("{width} x {height}"))
        .width(260.0)
        .show_ui(ui, |ui| {
            for (w, h) in RESOLUTIONS {
                let current = *width == w && *height == h;
                if ui.selectable_label(current, format!("{w} x {h}")).clicked() {
                    *width = w;
                    *height = h;
                }
            }
        });
}

fn path_label(ui: &mut egui::Ui, path: Option<&PathBuf>) {
    let c = theme::colors(ui);
    match path {
        Some(path) => ui.label(path.display().to_string()),
        None => ui.label(RichText::new("Not set").color(c.text_secondary)),
    };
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
        // Without user input egui doesn't redraw: refresh every second so
        // the session and macro states stay up to date.
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut actions = Vec::new();
        if ui.input(|i| i.key_pressed(Key::F5)) {
            actions.push(Action::Refresh);
        }
        let background = theme::colors(ui).background;
        let page = |top: i8, bottom: i8| {
            egui::Frame::new().fill(background).inner_margin(Margin {
                left: 20,
                right: 20,
                top,
                bottom,
            })
        };

        egui::Panel::top("header")
            .frame(page(16, 8))
            .show_separator_line(false)
            .show(ui, |ui| self.header(ui, &mut actions));
        egui::Panel::bottom("status")
            .frame(page(6, 8))
            .show_separator_line(false)
            .show(ui, |ui| self.status_line(ui));
        egui::CentralPanel::default()
            .frame(page(4, 0))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    self.summary(ui);
                    self.info_bars(ui, &mut actions);
                    self.bees(ui, &mut actions);
                });
            });

        let ctx = ui.ctx().clone();
        self.dialogs(&ctx, &mut actions);
        self.password_dialog(&ctx);
        self.install_dialog(&ctx);

        for action in actions {
            self.handle(action);
        }
    }
}
