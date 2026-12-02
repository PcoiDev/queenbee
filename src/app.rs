//! Queenbee user interface (egui, classic Windows look).
//!
//! Layout, like a classic Windows tool:
//! - menu bar (Fichier / Outils / Aide);
//! - yellow bar when RDPWrapKit is missing;
//! - "Abeilles" group box: list of the bees + action buttons;
//! - status bar at the bottom.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use eframe::egui::{self, Align, Key, Layout, Margin, RichText, Stroke};
use zeroize::Zeroizing;

use crate::config::{self, Bee, Config};
use crate::list_view::{self, Cell, Column};
use crate::rdpwrapkit::{self, InstallEvent};
use crate::theme::{self, color};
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
    /// Message shown in the status bar.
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
    OpenRdpWrapKitPage,
    Connect(Ipv4Addr),
    EditPassword(Ipv4Addr),
    ForgetPassword(Ipv4Addr),
    Quit,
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
            self.config_error = Some("dossier %APPDATA% introuvable".into());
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
    fn handle(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::EditConfig => {
                if let Some(path) = &self.config_path {
                    // Opens the file in Notepad; press F5 after saving it.
                    if let Err(e) = Command::new("notepad.exe").arg(path).spawn() {
                        self.set_status(format!("Impossible d'ouvrir le Bloc-notes : {e}"), true);
                    }
                }
            }
            Action::Refresh => {
                self.reload_config();
                self.rdpwrapkit = rdpwrapkit::check();
                if self.config_error.is_none() {
                    self.set_status("Actualisé.", false);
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
            Action::OpenRdpWrapKitPage => shell::open_url(rdpwrapkit::PROJECT_URL),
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
                    Ok(()) => self.set_status(format!("Mot de passe de {host} supprimé."), false),
                    Err(e) => {
                        self.set_status(format!("Suppression impossible : {}", e.message()), true)
                    }
                }
                self.refresh_credentials();
            }
            Action::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    /// Opens the bee's session in an mstsc window.
    fn connect(&mut self, host: Ipv4Addr) {
        if !self.rdpwrapkit.is_installed() {
            self.set_status("Installez d'abord RDPWrapKit (menu Outils).", true);
            return;
        }
        if self.mstsc_windows.contains_key(&host) {
            self.set_status("Cette session est déjà ouverte.", false);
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
                self.set_status(format!("Connexion à {} ({host})…", bee.windows_user), false);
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
            step: "Préparation…".into(),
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
                            self.set_status(format!("Installation de RDPWrapKit : {text}"), true)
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

    fn menu_bar(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("Fichier", |ui| {
                if ui.button("Modifier la configuration…").clicked() {
                    actions.push(Action::EditConfig);
                }
                if ui
                    .add(egui::Button::new("Actualiser").shortcut_text("F5"))
                    .clicked()
                {
                    actions.push(Action::Refresh);
                }
                ui.separator();
                if ui.button("Quitter").clicked() {
                    actions.push(Action::Quit);
                }
            });
            ui.menu_button("Outils", |ui| {
                let installing = !matches!(self.install, Install::Idle);
                if ui
                    .add_enabled(!installing, egui::Button::new("Installer RDPWrapKit…"))
                    .clicked()
                {
                    actions.push(Action::InstallRdpWrapKit);
                }
                if ui.button("Ouvrir le dossier de Queenbee").clicked() {
                    actions.push(Action::OpenAppFolder);
                }
            });
            ui.menu_button("Aide", |ui| {
                if ui.button("Page de RDPWrapKit sur GitHub").clicked() {
                    actions.push(Action::OpenRdpWrapKitPage);
                }
            });
        });
    }

    /// Yellow bar shown when RDPWrapKit is missing or being installed.
    fn rdpwrapkit_bar(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        if let Install::Running { step, .. } = &self.install {
            theme::info_bar(ui, &format!("Installation de RDPWrapKit : {step}"), |ui| {
                ui.spinner();
            });
            ui.add_space(6.0);
            return;
        }
        if self.rdpwrapkit.is_ready() {
            return;
        }
        let message = if !self.rdpwrapkit.is_installed() {
            "RDPWrapKit n'est pas installé. Sans lui, Windows Famille n'autorise pas plusieurs sessions en même temps."
        } else {
            "Le service Bureau à distance (TermService) est arrêté. Redémarrez le PC ou réparez RDPWrapKit."
        };
        theme::info_bar(ui, message, |ui| {
            let label = if self.rdpwrapkit.is_installed() {
                "Réparer…"
            } else {
                "Installer…"
            };
            if theme::button(ui, label).clicked() {
                actions.push(Action::InstallRdpWrapKit);
            }
        });
        ui.add_space(6.0);
    }

    fn bees_group(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        if let Some(error) = &self.config_error {
            ui.label(
                RichText::new(format!("Configuration invalide : {error}")).color(color::ERROR_TEXT),
            );
        }

        let columns = [
            Column {
                title: "Compte Windows",
                weight: 1.3,
            },
            Column {
                title: "Adresse",
                weight: 1.0,
            },
            Column {
                title: "Compte Roblox",
                weight: 1.4,
            },
            Column {
                title: "Macro",
                weight: 1.3,
            },
            Column {
                title: "Résolution",
                weight: 0.9,
            },
            Column {
                title: "Mot de passe",
                weight: 1.0,
            },
            Column {
                title: "Session",
                weight: 1.0,
            },
            Column {
                title: "Notes",
                weight: 1.6,
            },
        ];
        let rows: Vec<Vec<Cell>> = self
            .config
            .bees
            .iter()
            .map(|bee| {
                let password = match self.credential_state.get(&bee.host) {
                    Some(Ok(true)) => Cell::new("Enregistré"),
                    Some(Ok(false)) => Cell::colored("Manquant", color::ERROR_TEXT),
                    Some(Err(_)) => Cell::colored("Erreur", color::ERROR_TEXT),
                    None => Cell::new(""),
                };
                let session = if self.mstsc_windows.contains_key(&bee.host) {
                    "Fenêtre ouverte"
                } else {
                    ""
                };
                vec![
                    Cell::new(&bee.windows_user),
                    Cell::new(bee.host.to_string()),
                    Cell::new(&bee.roblox.username),
                    Cell::new(bee.roblox.macro_kind.label()),
                    Cell::new(format!("{}x{}", bee.width, bee.height)),
                    password,
                    Cell::new(session),
                    Cell::colored(&bee.roblox.notes, color::GRAY_TEXT),
                ]
            })
            .collect();

        let hosts: Vec<Ipv4Addr> = self.config.bees.iter().map(|bee| bee.host).collect();
        let selected_index = self
            .selected
            .and_then(|host| hosts.iter().position(|&h| h == host));

        theme::group_box(ui, "Abeilles", |ui| {
            let list = list_view::show(
                ui,
                "bees",
                &columns,
                &rows,
                selected_index,
                6,
                "Aucune abeille. Utilisez Fichier > Modifier la configuration pour en ajouter.",
            );
            if let Some(index) = list.clicked {
                self.selected = Some(hosts[index]);
            }
            if let Some(index) = list.double_clicked {
                actions.push(Action::Connect(hosts[index]));
            }

            ui.add_space(4.0);
            // Buttons acting on the selected bee.
            let selected = self.selected.filter(|host| hosts.contains(host));
            let has_password =
                selected.is_some_and(|host| self.credential_state.get(&host) == Some(&Ok(true)));
            ui.horizontal(|ui| {
                ui.add_enabled_ui(selected.is_some(), |ui| {
                    if theme::button(ui, "Connecter").clicked() {
                        actions.extend(selected.map(Action::Connect));
                    }
                    if theme::button(ui, "Mot de passe…").clicked() {
                        actions.extend(selected.map(Action::EditPassword));
                    }
                });
                ui.add_enabled_ui(has_password, |ui| {
                    if theme::button(ui, "Oublier le mot de passe").clicked() {
                        actions.extend(selected.map(Action::ForgetPassword));
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::button(ui, "Actualiser").clicked() {
                        actions.push(Action::Refresh);
                    }
                });
            });
        });
        ui.label(
            RichText::new(
                "Double-cliquez sur une abeille pour ouvrir sa session. Fermer la fenêtre \
                 déconnecte la session sans la fermer : les macros continuent.",
            )
            .color(color::GRAY_TEXT),
        );
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            match &self.status {
                Some(StatusMessage { text, is_error }) => {
                    let text_color = if *is_error {
                        color::ERROR_TEXT
                    } else {
                        color::TEXT
                    };
                    ui.label(RichText::new(text).color(text_color));
                }
                None => {
                    ui.label("Prêt");
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let state = if self.rdpwrapkit.is_ready() {
                    "actif"
                } else if self.rdpwrapkit.is_installed() {
                    "service arrêté"
                } else {
                    "non installé"
                };
                ui.label(format!("Port RDP : {}", self.rdpwrapkit.rdp_port));
                ui.separator();
                ui.label(format!("RDPWrapKit : {state}"))
                    .on_hover_text(self.rdpwrapkit.details());
                ui.separator();
            });
        });
    }

    fn password_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.password_dialog else {
            return;
        };

        let mut ok = false;
        let mut enter = false;
        let mut cancel = false;
        let response = theme::dialog(
            ctx,
            "password_dialog",
            380.0,
            |ui| {
                theme::main_instruction(ui, &format!("Mot de passe Windows de {}", dialog.user));
                ui.label(format!(
                    "Il sera stocké chiffré dans le Gestionnaire d'identifiants Windows ({}).",
                    credentials::target_name(dialog.host)
                ));
                ui.add_space(4.0);
                ui.label("Mot de passe :");
                let field = theme::text_box(
                    ui,
                    egui::TextEdit::singleline(&mut *dialog.password)
                        .password(true)
                        .desired_width(f32::INFINITY),
                );
                field.request_focus();
                enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            },
            |ui| {
                cancel = theme::button(ui, "Annuler").clicked();
                ok |= theme::default_button(ui, "OK").clicked();
            },
        );
        // Escape or click outside the dialog = cancel.
        cancel |= response.should_close();

        if (ok || enter) && !dialog.password.is_empty() {
            let result = credentials::save(dialog.host, &dialog.user, &dialog.password);
            let user = dialog.user.clone();
            // Dropping the dialog wipes the password (thanks to `Zeroizing`).
            self.password_dialog = None;
            match result {
                Ok(()) => self.set_status(format!("Mot de passe de {user} enregistré."), false),
                Err(e) => {
                    self.set_status(format!("Enregistrement impossible : {}", e.message()), true)
                }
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
                theme::main_instruction(ui, "Installer RDPWrapKit ?");
                ui.label("Queenbee va :");
                ui.label("  1. télécharger la dernière version depuis GitHub (projet cpdx4/RDPWrapKit) ;");
                ui.label("  2. vérifier son empreinte SHA-256 publiée par GitHub ;");
                ui.label(
                    "  3. lancer l'installeur en administrateur (Windows va vous le demander).",
                );
                ui.label("Dans l'installeur, choisissez « Typical Setup ».");
                ui.label(
                    RichText::new(
                        "L'installation redémarre le service Bureau à distance : \
                         les sessions RDP ouvertes seront déconnectées.",
                    )
                    .color(color::ERROR_TEXT),
                );
                if ui.link("Voir le projet sur GitHub").clicked() {
                    shell::open_url(rdpwrapkit::PROJECT_URL);
                }
            },
            |ui| {
                cancel = theme::button(ui, "Annuler").clicked();
                install = theme::default_button(ui, "Installer").clicked();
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
        // second so the session states stay up to date.
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut actions = Vec::new();
        if ui.input(|i| i.key_pressed(Key::F5)) {
            actions.push(Action::Refresh);
        }

        // Menu bar: white, like Notepad's.
        egui::Panel::top("menu")
            .frame(
                egui::Frame::new()
                    .fill(color::WINDOW)
                    .inner_margin(Margin::symmetric(2, 1)),
            )
            .show_separator_line(false)
            .show(ui, |ui| self.menu_bar(ui, &mut actions));

        // Status bar with a thin line on top.
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(color::FACE)
                    .inner_margin(Margin::symmetric(6, 2)),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                let top = ui.max_rect().top() - 2.0;
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    top,
                    Stroke::new(1.0, color::STATUS_DIVIDER),
                );
                self.status_bar(ui);
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(color::FACE)
                    .inner_margin(Margin::same(10)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    self.rdpwrapkit_bar(ui, &mut actions);
                    self.bees_group(ui, &mut actions);
                });
            });

        let ctx = ui.ctx().clone();
        self.password_dialog(&ctx);
        self.install_dialog(&ctx);

        for action in actions {
            self.handle(action, &ctx);
        }
    }
}
