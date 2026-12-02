//! Queenbee look: the classic Windows dialog (winver, Properties, Run…):
//! flat gray window, 1 px borders, small corners, square-ish buttons with a
//! blue border under the mouse, Segoe UI. Light or dark, as chosen in
//! Settings (default: like Windows).
//!
//! Colors live in two `Colors` tables (LIGHT and DARK); `colors(ui)` returns
//! the one matching the theme currently shown.
//!
//! The other controls (tabs, switches…) are in `widgets.rs`.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontData, FontFamily, FontId, Frame, Layout, Margin,
    Response, RichText, Shadow, Stroke, TextStyle, Theme, ThemePreference, Ui, Visuals,
    epaint::text::FontInsert, epaint::text::FontPriority, epaint::text::InsertFontFamily, vec2,
};

use crate::config::ThemeChoice;

/// Font family for titles (Segoe UI Semibold).
pub const STRONG_FAMILY: &str = "segoe-strong";
/// Font family for icons (Segoe Fluent Icons / Segoe MDL2 Assets).
pub const ICON_FAMILY: &str = "segoe-icons";

/// Corner radius of buttons, text boxes and rows: slightly rounded.
pub const CONTROL_RADIUS: u8 = 3;
/// Corner radius of popups and toasts.
pub const BOX_RADIUS: u8 = 3;
/// Corner radius of dialogs.
const DIALOG_RADIUS: u8 = 4;

/// Minimum size of a button.
const BUTTON_SIZE: egui::Vec2 = egui::vec2(72.0, 26.0);

/// Every color used by the interface, for one theme.
pub struct Colors {
    /// The window: tab bar, page, bottom bar.
    pub background: Color32,
    /// The selected top tab.
    pub tab_selected: Color32,
    pub title: Color32,
    /// Setting rows inside a page (same as the window: rows are told apart
    /// by thin separators) and the row under the mouse.
    pub card: Color32,
    pub card_hover: Color32,
    pub text: Color32,
    /// Selected and important text.
    pub text_strong: Color32,
    pub text_secondary: Color32,
    pub error: Color32,
    pub link: Color32,
    /// "Running", "Saved".
    pub success: Color32,
    /// Needs attention.
    pub warning: Color32,
    /// Empty part of bars and switches.
    pub track: Color32,

    /// Text boxes and drop-downs.
    pub field: Color32,
    /// Thin borders: buttons, separators, panels.
    pub border: Color32,
    pub separator: Color32,
    pub border_field: Color32,

    // Buttons.
    pub button: Color32,
    pub button_hover: Color32,
    pub button_pressed: Color32,
    pub border_hover: Color32,
    pub border_pressed: Color32,

    // The blue of everything active.
    pub primary: Color32,
    pub primary_hover: Color32,
    pub primary_pressed: Color32,

    // Yellow notification bar.
    pub info_bg: Color32,
    pub info_icon: Color32,

    /// Bottom band of dialogs, behind the buttons.
    pub dialog_footer: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub const DARK: Colors = Colors {
    background: rgb(0x20, 0x20, 0x20),
    tab_selected: rgb(0x20, 0x20, 0x20),
    title: rgb(0x20, 0x20, 0x20),
    card: rgb(0x20, 0x20, 0x20),
    card_hover: rgb(0x2D, 0x2D, 0x2D),
    text: rgb(0xE6, 0xE6, 0xE6),
    text_strong: rgb(0xFF, 0xFF, 0xFF),
    text_secondary: rgb(0x9D, 0x9D, 0x9D),
    error: rgb(0xFF, 0x99, 0xA4),
    link: rgb(0x60, 0xCD, 0xFF),
    success: rgb(0x6C, 0xCB, 0x5F),
    warning: rgb(0xFC, 0xE1, 0x00),
    track: rgb(0x3A, 0x3A, 0x3A),
    field: rgb(0x1C, 0x1C, 0x1C),
    border: rgb(0x6B, 0x6B, 0x6B),
    separator: rgb(0x3A, 0x3A, 0x3A),
    border_field: rgb(0x8A, 0x8A, 0x8A),
    button: rgb(0x33, 0x33, 0x33),
    button_hover: rgb(0x3E, 0x3E, 0x3E),
    button_pressed: rgb(0x2A, 0x2A, 0x2A),
    border_hover: rgb(0x60, 0xCD, 0xFF),
    border_pressed: rgb(0x3A, 0x9E, 0xD4),
    primary: rgb(0x00, 0x78, 0xD4),
    primary_hover: rgb(0x1A, 0x86, 0xD9),
    primary_pressed: rgb(0x00, 0x66, 0xB5),
    info_bg: rgb(0x43, 0x3B, 0x19),
    info_icon: rgb(0xFC, 0xE1, 0x00),
    dialog_footer: rgb(0x20, 0x20, 0x20),
};

pub const LIGHT: Colors = Colors {
    background: rgb(0xF0, 0xF0, 0xF0),
    tab_selected: rgb(0xFF, 0xFF, 0xFF),
    title: rgb(0xF0, 0xF0, 0xF0),
    card: rgb(0xF0, 0xF0, 0xF0),
    card_hover: rgb(0xE5, 0xF3, 0xFF),
    text: rgb(0x1A, 0x1A, 0x1A),
    text_strong: rgb(0x00, 0x00, 0x00),
    text_secondary: rgb(0x6D, 0x6D, 0x6D),
    error: rgb(0xC4, 0x2B, 0x1C),
    link: rgb(0x00, 0x66, 0xCC),
    success: rgb(0x0F, 0x7B, 0x0F),
    warning: rgb(0x9D, 0x5D, 0x00),
    track: rgb(0xE6, 0xE6, 0xE6),
    field: rgb(0xFF, 0xFF, 0xFF),
    border: rgb(0xAD, 0xAD, 0xAD),
    separator: rgb(0xD9, 0xD9, 0xD9),
    border_field: rgb(0x7A, 0x7A, 0x7A),
    button: rgb(0xE1, 0xE1, 0xE1),
    button_hover: rgb(0xE5, 0xF1, 0xFB),
    button_pressed: rgb(0xCC, 0xE4, 0xF7),
    border_hover: rgb(0x00, 0x78, 0xD7),
    border_pressed: rgb(0x00, 0x54, 0x99),
    primary: rgb(0x00, 0x78, 0xD7),
    primary_hover: rgb(0x1A, 0x86, 0xDB),
    primary_pressed: rgb(0x00, 0x54, 0x99),
    info_bg: rgb(0xFF, 0xF4, 0xCE),
    info_icon: rgb(0x9D, 0x5D, 0x00),
    dialog_footer: rgb(0xF0, 0xF0, 0xF0),
};

/// Tinted background for a colored text (selected rows).
pub fn light(c: &Colors, color: Color32) -> Color32 {
    mix(c.field, color, 0.2)
}

/// Colors of the theme currently shown by `ui`.
pub fn colors(ui: &Ui) -> &'static Colors {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

/// Same, when we only have the context.
pub fn colors_of(ctx: &egui::Context) -> &'static Colors {
    if ctx.theme() == Theme::Dark {
        &DARK
    } else {
        &LIGHT
    }
}

/// Applies the look. Call it once at startup.
pub fn install(ctx: &egui::Context, choice: ThemeChoice) {
    install_fonts(ctx);

    set_theme(ctx, choice);
    ctx.set_visuals_of(Theme::Light, visuals(&LIGHT, false));
    ctx.set_visuals_of(Theme::Dark, visuals(&DARK, true));

    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Body, FontId::proportional(13.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
            (TextStyle::Heading, FontId::new(18.0, strong_family())),
        ]
        .into();
        style.spacing.item_spacing = vec2(8.0, 6.0);
        style.spacing.button_padding = vec2(12.0, 3.0);
        style.spacing.interact_size = vec2(40.0, BUTTON_SIZE.y);
        style.spacing.window_margin = Margin::same(12);
        style.spacing.menu_margin = Margin::same(2);
    });
}

/// Light, dark, or like Windows (and its changes while running).
pub fn set_theme(ctx: &egui::Context, choice: ThemeChoice) {
    ctx.set_theme(match choice {
        ThemeChoice::System => ThemePreference::System,
        ThemeChoice::Light => ThemePreference::Light,
        ThemeChoice::Dark => ThemePreference::Dark,
    });
}

fn visuals(c: &Colors, dark: bool) -> Visuals {
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    v.panel_fill = c.background;
    // Tooltips, menus and popups: white (or dark) with a thin border.
    v.window_fill = c.field;
    v.window_stroke = Stroke::new(1.0, c.border);
    v.window_corner_radius = CornerRadius::same(DIALOG_RADIUS);
    v.menu_corner_radius = CornerRadius::same(BOX_RADIUS);
    // Hardly any shadow: a thin one under menus, like Windows.
    let shadow = Shadow {
        offset: [0, 2],
        blur: 6,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 90 } else { 40 }),
    };
    v.window_shadow = shadow;
    v.popup_shadow = shadow;
    v.faint_bg_color = c.card_hover;
    v.extreme_bg_color = c.field;
    v.text_edit_bg_color = Some(c.field);
    v.hyperlink_color = c.link;
    v.selection.bg_fill = light(c, c.primary);
    // Focused text boxes get a blue border.
    v.selection.stroke = Stroke::new(1.0, c.primary);
    v.warn_fg_color = c.warning;
    v.error_fg_color = c.error;

    let w = &mut v.widgets;
    // Static things: labels, separators (they use this stroke).
    w.noninteractive.bg_fill = c.card;
    w.noninteractive.weak_bg_fill = c.card;
    w.noninteractive.bg_stroke = Stroke::new(1.0, c.separator);
    w.noninteractive.fg_stroke = Stroke::new(1.0, c.text);
    // Controls at rest: buttons use `weak_bg_fill`, check boxes `bg_fill`.
    w.inactive.weak_bg_fill = c.button;
    w.inactive.bg_fill = c.field;
    w.inactive.bg_stroke = Stroke::new(1.0, c.border);
    w.inactive.fg_stroke = Stroke::new(1.0, c.text);
    w.hovered.weak_bg_fill = c.button_hover;
    w.hovered.bg_fill = c.button_hover;
    w.hovered.bg_stroke = Stroke::new(1.0, c.border_hover);
    w.hovered.fg_stroke = Stroke::new(1.0, c.text);
    w.active.weak_bg_fill = c.button_pressed;
    w.active.bg_fill = c.button_pressed;
    w.active.bg_stroke = Stroke::new(1.0, c.border_pressed);
    w.active.fg_stroke = Stroke::new(1.0, c.text);
    w.open = w.hovered;

    for widget in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        widget.corner_radius = CornerRadius::same(CONTROL_RADIUS);
        widget.expansion = 0.0;
    }
    v
}

/// Loads Segoe UI (regular and semibold) and the Windows icon font from
/// `C:\Windows\Fonts`. If a file is missing, egui keeps its built-in font.
fn install_fonts(ctx: &egui::Context) {
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let fonts = std::path::PathBuf::from(system_root).join("Fonts");
    let load = |file: &str| {
        std::fs::read(fonts.join(file))
            .ok()
            .map(FontData::from_owned)
    };
    let add = |name: &str, data: FontData, family: FontFamily| {
        ctx.add_font(FontInsert::new(
            name,
            data,
            vec![InsertFontFamily {
                family,
                priority: FontPriority::Highest,
            }],
        ));
    };

    if let Some(data) = load("segoeui.ttf") {
        add("segoe-ui", data, FontFamily::Proportional);
    }
    if let Some(data) = load("seguisb.ttf").or_else(|| load("segoeuib.ttf")) {
        add("segoe-ui-semibold", data, strong_family());
    }
    // Windows 11 icon font, or the Windows 10 one.
    if let Some(data) = load("SegoeIcons.ttf").or_else(|| load("segmdl2.ttf")) {
        add("segoe-icons", data, FontFamily::Name(ICON_FAMILY.into()));
    }
}

/// Bold font family (Segoe UI Semibold).
pub fn strong_family() -> FontFamily {
    FontFamily::Name(STRONG_FAMILY.into())
}

/// Icon font at `size` points.
pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(ICON_FAMILY.into()))
}

/// Mix of two colors: `t` = 0 gives `a`, 1 gives `b`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let channel = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
        channel(a.a(), b.a()),
    )
}

// ---------------------------------------------------------------------------
// Simple controls
// ---------------------------------------------------------------------------

/// Normal button: gray, thin border, blue border under the mouse.
pub fn button(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(text).min_size(BUTTON_SIZE))
}

/// Default button of a dialog (the action you most likely want): a thicker
/// blue border, as in Windows dialogs.
pub fn primary_button(ui: &mut Ui, text: &str) -> Response {
    let c = colors(ui);
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.bg_stroke = Stroke::new(2.0, c.primary);
        w.hovered.bg_stroke = Stroke::new(2.0, c.primary);
        w.active.bg_stroke = Stroke::new(2.0, c.primary_pressed);
        button(ui, text)
    })
    .inner
}

/// Normal button with colored text ("Delete…" in red).
pub fn light_button(ui: &mut Ui, text: &str, color: Color32) -> Response {
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for state in [&mut w.inactive, &mut w.hovered, &mut w.active] {
            state.fg_stroke = Stroke::new(1.0, color);
        }
        button(ui, text)
    })
    .inner
}

/// Flat button: only link-colored text until the mouse is on it.
pub fn subtle_button(ui: &mut Ui, text: &str) -> Response {
    let c = colors(ui);
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.weak_bg_fill = Color32::TRANSPARENT;
        w.inactive.bg_stroke = Stroke::NONE;
        for state in [&mut w.inactive, &mut w.hovered, &mut w.active] {
            state.fg_stroke = Stroke::new(1.0, c.link);
        }
        button(ui, text)
    })
    .inner
}

/// Text box: white field, gray border (blue when focused).
pub fn text_box(ui: &mut Ui, edit: egui::TextEdit<'_>) -> Response {
    ui.scope(|ui| {
        let c = colors(ui);
        ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::new(1.0, c.border_field);
        ui.add(edit.margin(Margin::symmetric(6, 4)))
    })
    .inner
}

/// Thin bar with a message and buttons on the right.
pub fn info_bar(ui: &mut Ui, message: &str, actions: impl FnOnce(&mut Ui)) {
    let c = colors(ui);
    Frame::new()
        .fill(c.info_bg)
        .stroke(Stroke::new(1.0, c.border))
        .corner_radius(CONTROL_RADIUS)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("\u{E7BA}")
                        .font(icon_font(14.0))
                        .color(c.info_icon),
                );
                // Buttons first (right to left), then the text fills what's left.
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    actions(ui);
                    ui.with_layout(
                        Layout::left_to_right(Align::Center).with_main_wrap(true),
                        |ui| {
                            ui.label(message);
                        },
                    );
                });
            });
        });
}

/// Dialog box, like a Windows one: message on a white area on top, buttons
/// in a gray band at the bottom (added right to left: add "Cancel" first,
/// then the main button).
pub fn dialog(
    ctx: &egui::Context,
    id: &str,
    width: f32,
    body: impl FnOnce(&mut Ui),
    buttons: impl FnOnce(&mut Ui),
) -> egui::ModalResponse<()> {
    let c = colors_of(ctx);
    egui::Modal::new(egui::Id::unique(id))
        .backdrop_color(Color32::from_black_alpha(70))
        .frame(
            Frame::new()
                .fill(c.field)
                .stroke(Stroke::new(1.0, c.border))
                .corner_radius(DIALOG_RADIUS)
                .shadow(Shadow {
                    offset: [0, 4],
                    blur: 12,
                    spread: 0,
                    color: Color32::from_black_alpha(70),
                }),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new().inner_margin(Margin::same(16)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                body(ui);
            });
            let radius = DIALOG_RADIUS;
            Frame::new()
                .fill(c.dialog_footer)
                .corner_radius(CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: radius,
                    se: radius,
                })
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    // Thin line between the white area and the gray band.
                    let top = ui.max_rect().top();
                    ui.painter().hline(
                        ui.max_rect().x_range(),
                        top - 10.0,
                        Stroke::new(1.0, c.separator),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), buttons);
                });
        })
}

/// Title at the top of a dialog.
pub fn dialog_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(FontId::new(15.0, strong_family())));
}

/// Progress bar: square, thin border, `track` inside, then each
/// `(fraction, color)` segment drawn from the left on top of the previous
/// ones (draw the longest first).
pub fn paint_bar(
    painter: &egui::Painter,
    rect: egui::Rect,
    segments: &[(f32, Color32)],
    track: Color32,
) {
    let c = colors_of(painter.ctx());
    painter.rect_filled(rect, 1.0, track);
    for &(fraction, color) in segments {
        let width = rect.width() * fraction.clamp(0.0, 1.0);
        if width > 0.5 {
            let filled = egui::Rect::from_min_size(rect.min, vec2(width, rect.height()));
            painter.rect_filled(filled, 1.0, color);
        }
    }
    painter.rect_stroke(
        rect,
        1.0,
        Stroke::new(1.0, c.border),
        egui::StrokeKind::Inside,
    );
}

/// Paints the page background: flat, the color of the window.
pub fn paint_page(painter: &egui::Painter, rect: egui::Rect) {
    let c = colors_of(painter.ctx());
    painter.rect_filled(rect, 0.0, c.background);
}

// ---------------------------------------------------------------------------
// Title bar
// ---------------------------------------------------------------------------

/// Paints the Windows title bar of our window in the app's title color
/// (Windows 11; ignored on Windows 10), so it blends with the rest.
pub fn color_title_bar(dark: bool) {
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

    let c = if dark { &DARK } else { &LIGHT };
    let to_ref = |color: Color32| {
        COLORREF(u32::from(color.r()) | u32::from(color.g()) << 8 | u32::from(color.b()) << 16)
    };
    let colors = [to_ref(c.title), to_ref(c.text_strong)];
    // SAFETY: the callback only reads `colors` during the call.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&colors as *const _ as isize));
    }
}
