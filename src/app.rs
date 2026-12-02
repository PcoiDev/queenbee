//! Queenbee user interface (egui, Windows 10 style).
//!
//! Phase 1: list of the bees read from the TOML file, saving their Windows
//! password in the Credential Manager, opening their session with mstsc,
//! and checking / installing RDPWrapKit.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use eframe::egui::{self, Align, FontFamily, FontId, Layout, Margin, RichText, Stroke, StrokeKind};
use zeroize::Zeroizing;

use crate::config::{self, Bee, Config};
use crate::rdpwrapkit::{self, InstallEvent};
use crate::theme::{Colors, Palette, STRONG_FAMILY, icon};
use crate::{credentials, rdp, shell};

/// Whole application state.
pub struct QueenbeeApp {
    /// Extra Fluent colors (cards, InfoBar…) for both themes.
    palette: Palette,
    /// Path of the TOML file (`None` if APPDATA could not be found).
    config_path: Option<PathBuf>,
    /// Folder where `.rdp` files are generated.
    rdp_dir: Option<PathBuf>,
    /// Last successfully loaded config. Kept even if a reload fails,
    /// so a typo in the file doesn't make every bee disappear.
    config: Config,
    /// Error from the last load, shown in red.
    config_error: Option<String>,
    /// Is a password saved for each address? (`Err` = could not check)
    credential_state: HashMap<Ipv4Addr, Result<bool, String>>,
    /// Result of the last RDPWrapKit check.
    rdpwrapkit: rdpwrapkit::Status,
    /// Where we are in the RDPWrapKit installation.
    install: Install,
    /// mstsc windows opened by Queenbee, by address.
    mstsc_windows: HashMap<Ipv4Addr, Child>,
    /// Password entry dialog, when open.
    password_dialog: Option<PasswordDialog>,
    /// Message shown at the bottom of the window.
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

/// Content of the "save password" dialog.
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

/// Severity of an InfoBar, as in WinUI.
#[derive(Clone, Copy)]
enum Severity {
    Info,
    Caution,
    Critical,
}

impl QueenbeeApp {
    pub fn new(palette: Palette) -> Self {
        let mut app = Self {
            palette,
            config_path: config::config_path().ok(),
            rdp_dir: config::app_dir().ok().map(|dir| dir.join("rdp")),
            config: Config::default(),
            config_error: None,
            credential_state: HashMap::new(),
            rdpwrapkit: rdpwrapkit::check(),
            install: Install::Idle,
            mstsc_windows: HashMap::new(),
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

    /// Opens the bee's session in an mstsc window.
    fn connect(&mut self, bee: &Bee) {
        let Some(rdp_dir) = &self.rdp_dir else { return };
        match rdp::launch(bee, self.rdpwrapkit.rdp_port, &self.config.general, rdp_dir) {
            Ok(child) => {
                self.mstsc_windows.insert(bee.host, child);
                self.set_status(
                    format!("Connexion à {} ({})…", bee.windows_user, bee.host),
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

    fn colors(&self, ui: &egui::Ui) -> Colors {
        *self.palette.of(ui)
    }

    // ----- Drawing -----

    fn header(&mut self, ui: &mut egui::Ui) {
        let colors = self.colors(ui);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.heading("Queenbee");
                ui.label(RichText::new("Sessions des abeilles").color(colors.text_secondary));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(path) = self.config_path.clone()
                    && ui
                        .button(format!("{}  Modifier la config", icon::EDIT))
                        .on_hover_text(path.display().to_string())
                        .clicked()
                {
                    // Opens the file in Notepad; click "Actualiser" after saving it.
                    if let Err(e) = Command::new("notepad.exe").arg(&path).spawn() {
                        self.set_status(format!("impossible d'ouvrir le Bloc-notes : {e}"), true);
                    }
                }
                if ui
                    .button(format!("{}  Actualiser", icon::REFRESH))
                    .clicked()
                {
                    self.reload_config();
                    self.rdpwrapkit = rdpwrapkit::check();
                    if self.config_error.is_none() {
                        self.set_status("Configuration et état système actualisés.", false);
                    }
                }
                // Small RDPWrapKit indicator when everything is fine.
                if self.rdpwrapkit.is_ready() {
                    ui.label(
                        RichText::new(format!("{}  RDPWrapKit actif", icon::SUCCESS))
                            .color(colors.success),
                    )
                    .on_hover_text(self.rdpwrapkit.details());
                }
            });
        });
    }

    /// InfoBar explaining what is wrong with RDPWrapKit, with an action button.
    fn rdpwrapkit_bar(&mut self, ui: &mut egui::Ui) {
        let colors = self.colors(ui);

        if let Install::Running { step, .. } = &self.install {
            let step = step.clone();
            info_bar(
                ui,
                &colors,
                Severity::Info,
                "Installation de RDPWrapKit",
                &step,
                |ui| {
                    ui.spinner();
                },
            );
            ui.add_space(12.0);
            return;
        }
        if self.rdpwrapkit.is_ready() {
            return;
        }

        let (severity, title, message) = if !self.rdpwrapkit.is_installed() {
            (
                Severity::Caution,
                "RDPWrapKit n'est pas installé",
                "Sans lui, Windows Famille n'autorise pas plusieurs sessions en même temps : les abeilles ne peuvent pas se connecter.",
            )
        } else {
            (
                Severity::Critical,
                "Le service Bureau à distance est arrêté",
                "RDPWrapKit est installé mais TermService ne tourne pas. Redémarre le PC ou relance l'installeur pour le réparer.",
            )
        };
        let details = self.rdpwrapkit.details();
        let button = if self.rdpwrapkit.is_installed() {
            "Réparer"
        } else {
            "Installer RDPWrapKit"
        };
        let mut clicked = false;
        info_bar(ui, &colors, severity, title, message, |ui| {
            clicked =
                accent_button(ui, &colors, &format!("{}  {button}", icon::DOWNLOAD)).clicked();
            ui.label(RichText::new(icon::INFO).color(colors.text_secondary))
                .on_hover_text(details);
        });
        if clicked {
            self.install = Install::Confirming;
        }
        ui.add_space(12.0);
    }

    fn bees_list(&mut self, ui: &mut egui::Ui) {
        let colors = self.colors(ui);

        if let Some(error) = self.config_error.clone() {
            info_bar(
                ui,
                &colors,
                Severity::Critical,
                "Configuration invalide",
                &error,
                |_| {},
            );
            ui.add_space(12.0);
        }
        if self.config.bees.is_empty() {
            card(ui, &colors, |ui| {
                ui.label(title_text("Aucune abeille", 16.0));
                ui.label(
                    RichText::new("Clique sur « Modifier la config », ajoute un bloc [[bees]] puis « Actualiser ».")
                        .color(colors.text_secondary),
                );
            });
            return;
        }

        // Clicks are collected during drawing and handled afterwards: we
        // can't modify `self` while iterating over `self.config.bees`.
        let mut to_connect = None;
        let mut to_forget = None;
        let mut to_edit_password = None;
        let can_connect = self.rdpwrapkit.is_installed();

        for bee in &self.config.bees {
            let password = self.credential_state.get(&bee.host);
            let window_open = self.mstsc_windows.contains_key(&bee.host);

            card(ui, &colors, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::DESKTOP).size(22.0).color(colors.accent_fill));
                    ui.add_space(4.0);

                    // Right: actions (drawn right to left), then the details
                    // take whatever width is left, so they wrap instead of
                    // running under the buttons.
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let connect = if window_open {
                            ui.add_enabled(false, egui::Button::new("Fenêtre ouverte"))
                        } else {
                            ui.add_enabled_ui(can_connect, |ui| {
                                accent_button(ui, &colors, &format!("{}  Connecter", icon::PLAY))
                            })
                            .inner
                        };
                        let hint = if can_connect {
                            "Ouvre la session dans mstsc. Fermer la fenêtre déconnecte la session sans la fermer : les macros continuent."
                        } else {
                            "Installe d'abord RDPWrapKit."
                        };
                        if connect.on_hover_text(hint).on_disabled_hover_text(hint).clicked() {
                            to_connect = Some(bee.clone());
                        }
                        if ui.button(format!("{}  Mot de passe", icon::KEY)).clicked() {
                            to_edit_password = Some((bee.host, bee.windows_user.clone()));
                        }
                        if password == Some(&Ok(true))
                            && ui
                                .button(icon::DELETE)
                                .on_hover_text("Oublier le mot de passe")
                                .clicked()
                        {
                            to_forget = Some(bee.host);
                        }

                    // Left: account name and details.
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.label(title_text(&bee.windows_user, 15.0));
                        let roblox = if bee.roblox.username.is_empty() { "—" } else { &bee.roblox.username };
                        let details = ui.label(
                            RichText::new(format!(
                                "{}  ·  Roblox : {}  ·  {}  ·  {}x{}",
                                bee.host,
                                roblox,
                                bee.roblox.macro_kind.label(),
                                bee.width,
                                bee.height
                            ))
                            .color(colors.text_secondary),
                        );
                        if !bee.roblox.notes.is_empty() {
                            details.on_hover_text(&bee.roblox.notes);
                        }
                        let (text, color) = match password {
                            Some(Ok(true)) => (format!("{}  Mot de passe enregistré", icon::SUCCESS), colors.success),
                            Some(Ok(false)) => (format!("{}  Mot de passe manquant", icon::WARNING), colors.caution),
                            Some(Err(e)) => (format!("{}  Gestionnaire d'identifiants : {e}", icon::ERROR), colors.critical),
                            None => (String::new(), colors.text_secondary),
                        };
                        ui.label(RichText::new(text).color(color).size(12.0));
                    });
                    });
                });
            });
            ui.add_space(2.0);
        }

        if let Some(bee) = to_connect {
            self.connect(&bee);
        }
        if let Some((host, user)) = to_edit_password {
            self.password_dialog = Some(PasswordDialog {
                host,
                user,
                password: Zeroizing::new(String::new()),
            });
        }
        if let Some(host) = to_forget {
            match credentials::delete(host) {
                Ok(()) => self.set_status(format!("Mot de passe de {host} supprimé."), false),
                Err(e) => {
                    self.set_status(format!("suppression impossible : {}", e.message()), true)
                }
            }
            self.refresh_credentials();
        }
    }

    fn password_modal(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.password_dialog else {
            return;
        };
        let colors = *self.palette.for_ctx(ctx);

        let mut save = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("password_dialog")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(title_text(
                &format!("Mot de passe de {}", dialog.user),
                20.0,
            ));
            ui.label(
                RichText::new(format!(
                    "Stocké chiffré dans le Gestionnaire d'identifiants Windows ({}).",
                    credentials::target_name(dialog.host)
                ))
                .color(colors.text_secondary),
            );
            ui.add_space(8.0);
            let field = ui.add(
                egui::TextEdit::singleline(&mut *dialog.password)
                    .password(true)
                    .hint_text("Mot de passe Windows")
                    .desired_width(f32::INFINITY)
                    .margin(Margin::symmetric(10, 6)),
            );
            field.request_focus();
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                cancel = ui.button("Annuler").clicked();
                save = accent_button(ui, &colors, "Enregistrer").clicked() || enter;
            });
        });
        // Escape or click outside the dialog = cancel.
        cancel |= modal.should_close();

        if save && !dialog.password.is_empty() {
            let result = credentials::save(dialog.host, &dialog.user, &dialog.password);
            let user = dialog.user.clone();
            // Dropping the dialog wipes the password (thanks to `Zeroizing`).
            self.password_dialog = None;
            match result {
                Ok(()) => self.set_status(format!("Mot de passe de {user} enregistré."), false),
                Err(e) => {
                    self.set_status(format!("enregistrement impossible : {}", e.message()), true)
                }
            }
            self.refresh_credentials();
        } else if cancel {
            self.password_dialog = None;
        }
    }

    fn install_confirm_modal(&mut self, ctx: &egui::Context) {
        if !matches!(self.install, Install::Confirming) {
            return;
        }
        let colors = *self.palette.for_ctx(ctx);

        let mut confirm = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("install_dialog")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.label(title_text("Installer RDPWrapKit", 20.0));
            ui.add_space(4.0);
            let secondary = |text: &str| RichText::new(text.to_owned()).color(colors.text_secondary);
            ui.label("Queenbee va :");
            ui.label(secondary("1. télécharger la dernière version depuis GitHub (projet cpdx4/RDPWrapKit) ;"));
            ui.label(secondary("2. vérifier son empreinte SHA-256 publiée par GitHub ;"));
            ui.label(secondary("3. lancer l'installeur en administrateur (Windows va te le demander)."));
            ui.add_space(6.0);
            ui.label("Dans l'installeur, choisis « Typical Setup ». Tu n'as pas besoin d'y créer d'utilisateurs.");
            ui.label(
                RichText::new(format!(
                    "{}  L'installation redémarre le service Bureau à distance : les sessions RDP ouvertes seront déconnectées.",
                    icon::WARNING
                ))
                .color(colors.caution),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button(format!("{}  Voir le projet", icon::LINK)).clicked() {
                    shell::open_url(rdpwrapkit::PROJECT_URL);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    cancel = ui.button("Annuler").clicked();
                    confirm = accent_button(ui, &colors, "Télécharger et installer").clicked();
                });
            });
        });
        cancel |= modal.should_close();

        if confirm {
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
        let background = ui.visuals().panel_fill;
        let page = |top: i8, bottom: i8| {
            egui::Frame::new().fill(background).inner_margin(Margin {
                left: 24,
                right: 24,
                top,
                bottom,
            })
        };

        egui::Panel::top("header")
            .frame(page(20, 12))
            .show_separator_line(false)
            .show(ui, |ui| {
                self.header(ui);
            });
        egui::Panel::bottom("status_bar")
            .frame(page(6, 8))
            .show_separator_line(false)
            .show(ui, |ui| {
                let colors = self.colors(ui);
                match &self.status {
                    Some(StatusMessage {
                        text,
                        is_error: true,
                    }) => ui.label(RichText::new(text).color(colors.critical)),
                    Some(StatusMessage {
                        text,
                        is_error: false,
                    }) => ui.label(RichText::new(text).color(colors.text_secondary)),
                    None => ui.label(""),
                };
            });
        egui::CentralPanel::default()
            .frame(page(0, 0))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    self.rdpwrapkit_bar(ui);
                    self.bees_list(ui);
                });
            });

        let ctx = ui.ctx().clone();
        self.password_modal(&ctx);
        self.install_confirm_modal(&ctx);
    }
}

// ---------------------------------------------------------------------------
// Windows 10 style building blocks
// ---------------------------------------------------------------------------

/// Text in the "strong" font (Segoe UI Bold), for small titles.
fn title_text(text: &str, size: f32) -> RichText {
    RichText::new(text).font(FontId::new(size, FontFamily::Name(STRONG_FAMILY.into())))
}

/// A list item as in Windows 10 Settings: flat gray block, square corners.
fn card<R>(ui: &mut egui::Ui, colors: &Colors, content: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(colors.surface_fill)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        })
        .inner
}

/// Main button filled with the Windows accent color. Like every Windows 10
/// button, it shows a 2 px border when the mouse is over it.
fn accent_button(ui: &mut egui::Ui, colors: &Colors, text: &str) -> egui::Response {
    let mut fill = colors.accent_fill;
    if !ui.is_enabled() {
        fill = fill.gamma_multiply(0.4);
    }
    let response = ui.add(
        egui::Button::new(RichText::new(text).color(colors.on_accent))
            .fill(fill)
            .stroke(Stroke::NONE),
    );
    if response.hovered() && ui.is_enabled() {
        ui.painter().rect_stroke(
            response.rect,
            0.0,
            Stroke::new(2.0, colors.hover_border),
            StrokeKind::Inside,
        );
    }
    response
}

/// Message strip with icon, title, text and actions on the right.
fn info_bar(
    ui: &mut egui::Ui,
    colors: &Colors,
    severity: Severity,
    title: &str,
    message: &str,
    actions: impl FnOnce(&mut egui::Ui),
) {
    let (glyph, icon_color, background) = match severity {
        Severity::Info => (icon::INFO, colors.accent_fill, colors.surface_fill),
        Severity::Caution => (icon::WARNING, colors.caution, colors.caution_bg),
        Severity::Critical => (icon::ERROR, colors.critical, colors.critical_bg),
    };
    egui::Frame::new()
        .fill(background)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(glyph).size(16.0).color(icon_color));
                // Actions first (right to left), then the text fills the
                // remaining width and wraps instead of going under the buttons.
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    actions(ui);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.label(title_text(title, 15.0));
                        ui.label(message);
                    });
                });
            });
        });
}
