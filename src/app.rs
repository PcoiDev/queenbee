//! Queenbee user interface (egui).
//!
//! Layout:
//! - header: title + toolbar (Refresh, Edit config, Open folder);
//! - yellow bar when RDPWrapKit is missing;
//! - "Bees" list + buttons acting on the selected bee;
//! - status line at the bottom.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use eframe::egui::{self, Align, Key, Layout, Margin, RichText};
use zeroize::Zeroizing;

use crate::config::{self, Bee, Config};
use crate::list_view::{self, Cell, Column, Tone};
use crate::rdpwrapkit::{self, InstallEvent};
use crate::theme;
use crate::{credentials, rdp, shell};

/// Whole application state.
pub struct QueenbeeApp {
    /// Path of the TOML file (`None` if APPDATA could not be found).
    config_path: Option<PathBuf>,
    /// Folder where `.rdp` files are generated.
    rdp_dir: Option<PathBuf>,
    /// Last successfully loaded config. Kept even if a reload fails,
    /// so a typo in the file doesn't make every bee disappear.
    config: Config,
    /// Error from the last load.
    config_error: Option<String>,
    /// Is a password saved for each address? (`Err` = could not check)
    credential_state: HashMap<Ipv4Addr, Result<bool, String>>,
    /// Result of the last RDPWrapKit check.
    rdpwrapkit: rdpwrapkit::Status,
    /// Where we are in the RDPWrapKit installation.
    install: Install,
    /// mstsc windows opened by Queenbee, by address.
    mstsc_windows: HashMap<Ipv4Addr, Child>,
    /// Bee selected in the list (by address, so it survives a reload).
    selected: Option<Ipv4Addr>,
    /// Password entry dialog, when open.
    password_dialog: Option<PasswordDialog>,
    /// Message shown in the status line.
    status: Option<StatusMessage>,
}

/// RDPWrapKit installation steps.
enum Install {
    /// Nothing in progress.
    Idle,
    /// The confirmation dialog is open.
    Confirming,
    /// A background thread is downloading / running the installer.
    Running {
        events: Receiver<InstallEvent>,
        step: String,
    },
}

/// Content of the "password" dialog.
struct PasswordDialog {
    host: Ipv4Addr,
    user: String,
    /// Wiped from memory when the dialog closes.
    /// (Note: egui may keep a copy in its undo history while the dialog is
    /// open; it disappears with the text field.)
    password: Zeroizing<String>,
}

struct StatusMessage {
    text: String,
    is_error: bool,
}

/// Everything the user can ask for. Clicks are turned into an `Action`
/// while drawing and handled afterwards, which avoids modifying `self`
/// while the interface is still borrowing it.
enum Action {
    EditConfig,
    Refresh,
    OpenAppFolder,
    InstallRdpWrapKit,
    Connect(Ipv4Addr),
    EditPassword(Ipv4Addr),
    ForgetPassword(Ipv4Addr),
}

impl QueenbeeApp {
    pub fn new() -> Self {
        let mut app = Self {
            config_path: config::config_path().ok(),
            rdp_dir: config::app_dir().ok().map(|dir| dir.join("rdp")),
            config: Config::default(),
            config_error: None,
            credential_state: HashMap::new(),
            rdpwrapkit: rdpwrapkit::check(),
            install: Install::Idle,
            mstsc_windows: HashMap::new(),
            selected: None,
            password_dialog: None,
            status: None,
        };
        app.reload_config();
        app
    }

    /// (Re)reads the TOML file and refreshes the password states.
    fn reload_config(&mut self) {
        let Some(path) = &self.config_path else {
            self.config_error = Some("%APPDATA% folder not found".into());
            return;
        };
        match Config::load_or_create(path) {
            Ok(config) => {
                self.config = config;
                self.config_error = None;
            }
            // `{:#}` displays the whole chain of errors ("invalid config: …: …").
            Err(e) => self.config_error = Some(format!("{e:#}")),
        }
        self.refresh_credentials();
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

    fn set_status(&mut self, text: impl Into<String>, is_error: bool) {
        self.status = Some(StatusMessage {
            text: text.into(),
            is_error,
        });
    }

    fn bee(&self, host: Ipv4Addr) -> Option<&Bee> {
        self.config.bees.iter().find(|bee| bee.host == host)
    }

    /// Carries out what the user asked for.
    fn handle(&mut self, action: Action) {
        match action {
            Action::EditConfig => {
                if let Some(path) = &self.config_path {
                    // Opens the file in Notepad; press F5 after saving it.
                    if let Err(e) = Command::new("notepad.exe").arg(path).spawn() {
                        self.set_status(format!("Cannot open Notepad: {e}"), true);
                    }
                }
            }
            Action::Refresh => {
                self.reload_config();
                self.rdpwrapkit = rdpwrapkit::check();
                if self.config_error.is_none() {
                    self.set_status("Refreshed.", false);
                }
            }
            Action::OpenAppFolder => {
                if let Ok(dir) = config::app_dir() {
                    let _ = Command::new("explorer.exe").arg(dir).spawn();
                }
            }
            Action::InstallRdpWrapKit => {
                if matches!(self.install, Install::Idle) {
                    self.install = Install::Confirming;
                }
            }
            Action::Connect(host) => self.connect(host),
            Action::EditPassword(host) => {
                if let Some(bee) = self.bee(host) {
                    self.password_dialog = Some(PasswordDialog {
                        host,
                        user: bee.windows_user.clone(),
                        password: Zeroizing::new(String::new()),
                    });
                }
            }
            Action::ForgetPassword(host) => {
                match credentials::delete(host) {
                    Ok(()) => self.set_status(format!("Password for {host} removed."), false),
                    Err(e) => self.set_status(format!("Cannot remove it: {}", e.message()), true),
                }
                self.refresh_credentials();
            }
        }
    }

    /// Opens the bee's session in an mstsc window.
    fn connect(&mut self, host: Ipv4Addr) {
        if !self.rdpwrapkit.is_installed() {
            self.set_status("Install RDPWrapKit first.", true);
            return;
        }
        if self.mstsc_windows.contains_key(&host) {
            self.set_status("This session window is already open.", false);
            return;
        }
        let (Some(bee), Some(rdp_dir)) = (self.bee(host).cloned(), self.rdp_dir.clone()) else {
            return;
        };
        match rdp::launch(
            &bee,
            self.rdpwrapkit.rdp_port,
            &self.config.general,
            &rdp_dir,
        ) {
            Ok(child) => {
                self.mstsc_windows.insert(host, child);
                self.set_status(
                    format!("Connecting to {} ({host})…", bee.windows_user),
                    false,
                );
            }
            Err(e) => self.set_status(format!("{e:#}"), true),
        }
    }

    /// Starts the RDPWrapKit installation in a background thread, so the
    /// window stays responsive during the download and the installer.
    fn start_install(&mut self, ctx: &egui::Context) {
        let (sender, events) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            rdpwrapkit::download_and_install(|event| {
                let _ = sender.send(event);
                // Wake the interface up so it shows the new step.
                ctx.request_repaint();
            });
        });
        self.install = Install::Running {
            events,
            step: "Preparing…".into(),
        };
    }

    /// Reads the messages sent by the installation thread.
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

    // ----- Drawing -----

    fn header(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let c = theme::colors(ui);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.heading("Queenbee");
                ui.label(RichText::new("Your bee sessions").color(c.text_secondary));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::button(ui, "Open folder").clicked() {
                    actions.push(Action::OpenAppFolder);
                }
                if theme::button(ui, "Edit config").clicked() {
                    actions.push(Action::EditConfig);
                }
                if theme::button(ui, "Refresh").on_hover_text("F5").clicked() {
                    actions.push(Action::Refresh);
                }
            });
        });
    }

    /// Yellow bar shown when RDPWrapKit is missing or being installed.
    fn rdpwrapkit_bar(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        if let Install::Running { step, .. } = &self.install {
            theme::info_bar(ui, &format!("Installing RDPWrapKit: {step}"), |ui| {
                ui.spinner();
            });
            ui.add_space(4.0);
            return;
        }
        if self.rdpwrapkit.is_ready() {
            return;
        }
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

    fn bees(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let c = theme::colors(ui);
        if let Some(error) = &self.config_error {
            ui.label(RichText::new(format!("Invalid configuration: {error}")).color(c.error));
        }

        let columns = [
            Column {
                title: "Windows account",
                weight: 1.3,
            },
            Column {
                title: "Address",
                weight: 1.0,
            },
            Column {
                title: "Roblox account",
                weight: 1.4,
            },
            Column {
                title: "Macro",
                weight: 1.3,
            },
            Column {
                title: "Resolution",
                weight: 0.9,
            },
            Column {
                title: "Password",
                weight: 0.9,
            },
            Column {
                title: "Window",
                weight: 0.8,
            },
            Column {
                title: "Notes",
                weight: 1.5,
            },
        ];
        let rows: Vec<Vec<Cell>> = self
            .config
            .bees
            .iter()
            .map(|bee| {
                let password = match self.credential_state.get(&bee.host) {
                    Some(Ok(true)) => Cell::new("Saved"),
                    Some(Ok(false)) => Cell::toned("Missing", Tone::Error),
                    Some(Err(_)) => Cell::toned("Error", Tone::Error),
                    None => Cell::new(""),
                };
                let window = if self.mstsc_windows.contains_key(&bee.host) {
                    Cell::new("Open")
                } else {
                    Cell::toned("—", Tone::Secondary)
                };
                vec![
                    Cell::new(&bee.windows_user),
                    Cell::toned(bee.host.to_string(), Tone::Secondary),
                    Cell::new(&bee.roblox.username),
                    Cell::new(bee.roblox.macro_kind.label()),
                    Cell::toned(format!("{}x{}", bee.width, bee.height), Tone::Secondary),
                    password,
                    window,
                    Cell::toned(&bee.roblox.notes, Tone::Secondary),
                ]
            })
            .collect();

        let hosts: Vec<Ipv4Addr> = self.config.bees.iter().map(|bee| bee.host).collect();
        let selected_index = self
            .selected
            .and_then(|host| hosts.iter().position(|&h| h == host));

        theme::section_title(ui, "Bees", &hosts.len().to_string());
        let list = list_view::show(
            ui,
            "bees",
            &columns,
            &rows,
            selected_index,
            5,
            "No bees yet. Click \"Edit config\" to add one.",
        );
        if let Some(index) = list.clicked {
            self.selected = Some(hosts[index]);
        }
        if let Some(index) = list.double_clicked {
            actions.push(Action::Connect(hosts[index]));
        }

        // Buttons acting on the selected bee.
        let selected = self.selected.filter(|host| hosts.contains(host));
        let has_password =
            selected.is_some_and(|host| self.credential_state.get(&host) == Some(&Ok(true)));
        ui.horizontal(|ui| {
            ui.add_enabled_ui(selected.is_some(), |ui| {
                if theme::primary_button(ui, "Connect").clicked() {
                    actions.extend(selected.map(Action::Connect));
                }
                if theme::button(ui, "Password…").clicked() {
                    actions.extend(selected.map(Action::EditPassword));
                }
            });
            ui.add_enabled_ui(has_password, |ui| {
                if theme::button(ui, "Forget password").clicked() {
                    actions.extend(selected.map(Action::ForgetPassword));
                }
            });
        });
        ui.label(
            RichText::new(
                "Tip: double-click a bee to open its session. Closing the window only \
                 disconnects it: the macros keep running.",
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
                    egui::TextEdit::singleline(&mut *dialog.password)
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
        // Escape or click outside the dialog = cancel.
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
            self.start_install(ctx);
        } else if cancel {
            self.install = Install::Idle;
        }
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
        // Without user input egui doesn't redraw: ask for a refresh every
        // second so the window states stay up to date.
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
                    self.rdpwrapkit_bar(ui, &mut actions);
                    self.bees(ui, &mut actions);
                });
            });

        let ctx = ui.ctx().clone();
        self.password_dialog(&ctx);
        self.install_dialog(&ctx);

        for action in actions {
            self.handle(action);
        }
    }
}
