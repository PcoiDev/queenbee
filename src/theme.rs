//! Queenbee look: deep navy panels, soft rounded cards, one bright blue for
//! what's active, and white toggles. Dark or light, following Windows.
//!
//! Colors live in two `Colors` tables (LIGHT and DARK); `colors(ui)` returns
//! the one matching the theme currently shown. eframe switches between the
//! two by itself when the Windows theme changes.
//!
//! The animated controls (tabs, toggles…) are in `widgets.rs`.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontData, FontFamily, FontId, Frame, Layout, Margin,
    Response, RichText, Shadow, Stroke, TextStyle, Theme, ThemePreference, Ui, Visuals,
    epaint::text::FontInsert, epaint::text::FontPriority, epaint::text::InsertFontFamily, vec2,
};

/// Font family for titles (Segoe UI Semibold).
pub const STRONG_FAMILY: &str = "segoe-strong";
/// Font family for icons (Segoe Fluent Icons / Segoe MDL2 Assets).
pub const ICON_FAMILY: &str = "segoe-icons";

/// Corner radius of buttons, text boxes and cards.
pub const CONTROL_RADIUS: u8 = 6;
/// Corner radius of panels.
pub const BOX_RADIUS: u8 = 8;
/// Corner radius of dialogs.
const DIALOG_RADIUS: u8 = 10;

/// Minimum size of a button.
const BUTTON_SIZE: egui::Vec2 = egui::vec2(80.0, 30.0);

/// Every color used by the interface, for one theme.
pub struct Colors {
    /// Window background (tab bar, sidebar, bottom bar).
    pub background: Color32,
    /// The page area in the middle.
    pub surface: Color32,
    /// Rows and tiles inside a page.
    pub card: Color32,
    pub card_hover: Color32,
    pub border: Color32,
    pub divider: Color32,
    pub text: Color32,
    pub text_secondary: Color32,
    pub error: Color32,
    pub link: Color32,
    /// "Running", "OK".
    pub success: Color32,
    /// Needs attention.
    pub warning: Color32,
    /// Empty part of bars, toggles and gauges.
    pub track: Color32,

    // Normal (gray) buttons.
    pub button: Color32,
    pub button_border: Color32,
    pub button_hover: Color32,
    pub button_pressed: Color32,
    /// Focused text box border.
    pub focus: Color32,

    // The blue of everything active.
    pub primary: Color32,
    pub primary_hover: Color32,
    pub primary_pressed: Color32,
    pub on_primary: Color32,

    // Yellow notification bar.
    pub info_bg: Color32,
    pub info_border: Color32,
    pub info_icon: Color32,

    /// Bottom band of dialogs, behind the buttons.
    pub dialog_footer: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub const DARK: Colors = Colors {
    background: rgb(0x16, 0x1B, 0x26),
    surface: rgb(0x1B, 0x21, 0x2E),
    card: rgb(0x25, 0x2B, 0x38),
    card_hover: rgb(0x2C, 0x33, 0x42),
    border: rgb(0x2B, 0x32, 0x42),
    divider: rgb(0x29, 0x2F, 0x3D),
    text: rgb(0xE9, 0xEC, 0xF1),
    text_secondary: rgb(0x9C, 0xA5, 0xB5),
    error: rgb(0xFF, 0x7A, 0x7A),
    link: rgb(0x6E, 0xB2, 0xFF),
    success: rgb(0x4E, 0xCB, 0x8D),
    warning: rgb(0xF0, 0xB4, 0x4C),
    track: rgb(0x3A, 0x41, 0x50),
    button: rgb(0x2A, 0x30, 0x3E),
    button_border: rgb(0x34, 0x3B, 0x4B),
    button_hover: rgb(0x33, 0x3A, 0x4A),
    button_pressed: rgb(0x29, 0x2F, 0x3C),
    focus: rgb(0x3C, 0x8B, 0xE3),
    primary: rgb(0x2B, 0x7C, 0xD8),
    primary_hover: rgb(0x3C, 0x8B, 0xE3),
    primary_pressed: rgb(0x23, 0x69, 0xBB),
    on_primary: Color32::WHITE,
    info_bg: rgb(0x3A, 0x31, 0x1C),
    info_border: rgb(0x5A, 0x4A, 0x22),
    info_icon: rgb(0xF5, 0xC8, 0x4C),
    dialog_footer: rgb(0x1E, 0x24, 0x31),
};

pub const LIGHT: Colors = Colors {
    background: rgb(0xE8, 0xEC, 0xF3),
    surface: rgb(0xF3, 0xF5, 0xF9),
    card: rgb(0xFF, 0xFF, 0xFF),
    card_hover: rgb(0xEE, 0xF3, 0xFA),
    border: rgb(0xD5, 0xDC, 0xE7),
    divider: rgb(0xE1, 0xE6, 0xEE),
    text: rgb(0x18, 0x20, 0x2E),
    text_secondary: rgb(0x5B, 0x65, 0x76),
    error: rgb(0xD2, 0x3C, 0x3C),
    link: rgb(0x1F, 0x6F, 0xD0),
    success: rgb(0x1E, 0x9E, 0x5A),
    warning: rgb(0xB8, 0x73, 0x0A),
    track: rgb(0xCB, 0xD3, 0xDF),
    button: rgb(0xE2, 0xE7, 0xEF),
    button_border: rgb(0xCD, 0xD5, 0xE1),
    button_hover: rgb(0xD8, 0xE0, 0xEB),
    button_pressed: rgb(0xCC, 0xD5, 0xE2),
    focus: rgb(0x2B, 0x7C, 0xD8),
    primary: rgb(0x2B, 0x7C, 0xD8),
    primary_hover: rgb(0x3C, 0x8B, 0xE3),
    primary_pressed: rgb(0x23, 0x69, 0xBB),
    on_primary: Color32::WHITE,
    info_bg: rgb(0xFF, 0xF3, 0xD1),
    info_border: rgb(0xF0, 0xDD, 0xA0),
    info_icon: rgb(0x9D, 0x64, 0x00),
    dialog_footer: rgb(0xEC, 0xF0, 0xF6),
};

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
pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);

    // Follow the Windows light/dark setting (and its changes while running).
    ctx.set_theme(ThemePreference::System);
    ctx.set_visuals_of(Theme::Light, visuals(&LIGHT, false));
    ctx.set_visuals_of(Theme::Dark, visuals(&DARK, true));

    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(11.5)),
            (TextStyle::Body, FontId::proportional(13.5)),
            (TextStyle::Button, FontId::proportional(13.5)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
            (TextStyle::Heading, FontId::new(20.0, strong_family())),
        ]
        .into();
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(12.0, 5.0);
        style.spacing.interact_size = vec2(40.0, BUTTON_SIZE.y);
        style.spacing.window_margin = Margin::same(12);
        style.spacing.menu_margin = Margin::same(4);
    });
}

fn visuals(c: &Colors, dark: bool) -> Visuals {
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    v.panel_fill = c.background;
    // Tooltips and popups.
    v.window_fill = c.card;
    v.window_stroke = Stroke::new(1.0, c.border);
    v.window_corner_radius = CornerRadius::same(DIALOG_RADIUS);
    v.menu_corner_radius = CornerRadius::same(BOX_RADIUS);
    let soft_shadow = Shadow {
        offset: [0, 4],
        blur: 14,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 110 } else { 35 }),
    };
    v.window_shadow = soft_shadow;
    v.popup_shadow = soft_shadow;
    v.faint_bg_color = c.card_hover;
    v.extreme_bg_color = c.surface;
    v.text_edit_bg_color = Some(c.background);
    v.hyperlink_color = c.link;
    v.selection.bg_fill = c.primary.gamma_multiply(0.45);
    v.selection.stroke = Stroke::new(1.0, c.focus); // focused text box border
    v.warn_fg_color = c.warning;
    v.error_fg_color = c.error;

    let w = &mut v.widgets;
    // Static things (labels, separators).
    w.noninteractive.bg_fill = c.surface;
    w.noninteractive.weak_bg_fill = c.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0, c.divider);
    w.noninteractive.fg_stroke = Stroke::new(1.0, c.text);
    // Controls at rest: buttons use `weak_bg_fill`, check boxes `bg_fill`.
    w.inactive.weak_bg_fill = c.button;
    w.inactive.bg_fill = c.track;
    w.inactive.bg_stroke = Stroke::new(1.0, c.button_border);
    w.inactive.fg_stroke = Stroke::new(1.0, c.text);
    w.hovered.weak_bg_fill = c.button_hover;
    w.hovered.bg_fill = c.button_hover;
    w.hovered.bg_stroke = Stroke::new(1.0, c.button_border);
    w.hovered.fg_stroke = Stroke::new(1.0, c.text);
    w.active.weak_bg_fill = c.button_pressed;
    w.active.bg_fill = c.button_pressed;
    w.active.bg_stroke = Stroke::new(1.0, c.focus);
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

/// Normal gray button.
pub fn button(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(text).min_size(BUTTON_SIZE))
}

/// Main blue button (the action you most likely want).
pub fn primary_button(ui: &mut Ui, text: &str) -> Response {
    let c = colors(ui);
    // Same button, with the blue colors swapped in for this widget only,
    // so hover and pressed states still work.
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for (state, fill) in [
            (&mut w.inactive, c.primary),
            (&mut w.hovered, c.primary_hover),
            (&mut w.active, c.primary_pressed),
        ] {
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.0, c.on_primary);
        }
        button(ui, text)
    })
    .inner
}

/// Text box with a thin border that turns blue when focused.
pub fn text_box(ui: &mut Ui, edit: egui::TextEdit<'_>) -> Response {
    let c = colors(ui);
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.bg_stroke = Stroke::new(1.0, c.border);
        w.hovered.bg_stroke = Stroke::new(1.0, c.button_border);
        w.hovered.weak_bg_fill = c.background;
        ui.add(edit.margin(Margin::symmetric(9, 6)))
    })
    .inner
}

/// Rounded yellow bar with a message and buttons on the right.
pub fn info_bar(ui: &mut Ui, message: &str, actions: impl FnOnce(&mut Ui)) {
    let c = colors(ui);
    Frame::new()
        .fill(c.info_bg)
        .stroke(Stroke::new(1.0, c.info_border))
        .corner_radius(BOX_RADIUS)
        .inner_margin(Margin::symmetric(12, 8))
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

/// Dialog box: message on top, buttons in a band at the bottom (added right
/// to left: add "Cancel" first, then the main button).
pub fn dialog(
    ctx: &egui::Context,
    id: &str,
    width: f32,
    body: impl FnOnce(&mut Ui),
    buttons: impl FnOnce(&mut Ui),
) -> egui::ModalResponse<()> {
    let c = colors_of(ctx);
    egui::Modal::new(egui::Id::unique(id))
        .backdrop_color(Color32::from_black_alpha(120))
        .frame(
            Frame::new()
                .fill(c.surface)
                .stroke(Stroke::new(1.0, c.border))
                .corner_radius(DIALOG_RADIUS)
                .shadow(Shadow {
                    offset: [0, 10],
                    blur: 30,
                    spread: 0,
                    color: Color32::from_black_alpha(110),
                }),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new().inner_margin(Margin::same(20)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 9.0;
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
                .inner_margin(Margin::symmetric(20, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.with_layout(Layout::right_to_left(Align::Center), buttons);
                });
        })
}

/// Title at the top of a dialog.
pub fn dialog_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(FontId::new(17.0, strong_family())));
}

/// Rounded bar: `track` color, then each `(fraction, color)` segment drawn
/// from the left on top of the previous ones (draw the longest first).
pub fn paint_bar(
    painter: &egui::Painter,
    rect: egui::Rect,
    segments: &[(f32, Color32)],
    track: Color32,
) {
    let radius = rect.height() / 2.0;
    painter.rect_filled(rect, radius, track);
    for &(fraction, color) in segments {
        let width = rect.width() * fraction.clamp(0.0, 1.0);
        if width > 0.5 {
            let filled = egui::Rect::from_min_size(
                rect.min,
                vec2(width.max(rect.height()), rect.height()),
            );
            painter.rect_filled(filled, radius, color);
        }
    }
}

// ---------------------------------------------------------------------------
// Title bar
// ---------------------------------------------------------------------------

/// Paints the Windows title bar of our window in the app's background color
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
    let colors = [to_ref(c.background), to_ref(c.text)];
    // SAFETY: the callback only reads `colors` during the call.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&colors as *const _ as isize));
    }
}
