//! Queenbee look: a neutral gray frame around a navy gradient, compact rows,
//! small corners, one blue for what's active. Dark or light, following
//! Windows.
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

/// Corner radius of buttons, text boxes and rows.
pub const CONTROL_RADIUS: u8 = 4;
/// Corner radius of popups and toasts.
pub const BOX_RADIUS: u8 = 6;
/// Corner radius of dialogs.
const DIALOG_RADIUS: u8 = 8;

/// Minimum size of a button.
const BUTTON_SIZE: egui::Vec2 = egui::vec2(64.0, 30.0);

/// Every color used by the interface, for one theme.
pub struct Colors {
    /// Frame of the window: tab bar, side bar, bottom bar.
    pub background: Color32,
    /// The selected top tab.
    pub tab_selected: Color32,
    /// The page area is a gradient from left to right.
    pub page_left: Color32,
    pub page_right: Color32,
    /// Windows title bar.
    pub title: Color32,
    /// Behind scroll bars and other sunken things.
    pub surface: Color32,
    /// Setting rows inside a page.
    pub card: Color32,
    pub card_hover: Color32,
    pub border: Color32,
    /// Border of the pills.
    pub outline: Color32,
    pub divider: Color32,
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

    // Gray controls (buttons, text boxes, chips, round buttons).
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
    background: rgb(0x24, 0x24, 0x24),
    tab_selected: rgb(0x2C, 0x2C, 0x2C),
    page_left: rgb(0x1E, 0x20, 0x24),
    page_right: rgb(0x1A, 0x20, 0x33),
    title: rgb(0x1B, 0x21, 0x2B),
    surface: rgb(0x1F, 0x1F, 0x1F),
    card: rgb(0x24, 0x24, 0x24),
    card_hover: rgb(0x29, 0x29, 0x29),
    border: rgb(0x42, 0x42, 0x42),
    outline: rgb(0x49, 0x50, 0x57),
    divider: rgb(0x37, 0x37, 0x37),
    text: rgb(0xC9, 0xC9, 0xC9),
    text_strong: rgb(0xF1, 0xF3, 0xF5),
    text_secondary: rgb(0x82, 0x82, 0x82),
    error: rgb(0xFF, 0x87, 0x87),
    link: rgb(0x4D, 0xAB, 0xF7),
    success: rgb(0x69, 0xDB, 0x7C),
    warning: rgb(0xFF, 0xD4, 0x3B),
    track: rgb(0x3B, 0x3B, 0x3B),
    button: rgb(0x2E, 0x2E, 0x2E),
    button_border: rgb(0x42, 0x42, 0x42),
    button_hover: rgb(0x36, 0x36, 0x36),
    button_pressed: rgb(0x2A, 0x2A, 0x2A),
    focus: rgb(0x19, 0x71, 0xC2),
    primary: rgb(0x19, 0x71, 0xC2),
    primary_hover: rgb(0x1C, 0x7E, 0xD6),
    primary_pressed: rgb(0x18, 0x64, 0xAB),
    on_primary: Color32::WHITE,
    info_bg: rgb(0x36, 0x32, 0x22),
    info_border: rgb(0x36, 0x32, 0x22),
    info_icon: rgb(0xFF, 0xD4, 0x3B),
    dialog_footer: rgb(0x1F, 0x1F, 0x1F),
};

pub const LIGHT: Colors = Colors {
    background: rgb(0xF1, 0xF3, 0xF5),
    tab_selected: rgb(0xFF, 0xFF, 0xFF),
    page_left: rgb(0xE9, 0xEC, 0xEF),
    page_right: rgb(0xE1, 0xE9, 0xF5),
    title: rgb(0xF1, 0xF3, 0xF5),
    surface: rgb(0xF8, 0xF9, 0xFA),
    card: rgb(0xFF, 0xFF, 0xFF),
    card_hover: rgb(0xF8, 0xF9, 0xFA),
    border: rgb(0xDE, 0xE2, 0xE6),
    outline: rgb(0xCE, 0xD4, 0xDA),
    divider: rgb(0xDE, 0xE2, 0xE6),
    text: rgb(0x21, 0x25, 0x29),
    text_strong: rgb(0x00, 0x00, 0x00),
    text_secondary: rgb(0x86, 0x8E, 0x96),
    error: rgb(0xE0, 0x31, 0x31),
    link: rgb(0x19, 0x71, 0xC2),
    success: rgb(0x2F, 0x9E, 0x44),
    warning: rgb(0xE6, 0x77, 0x00),
    track: rgb(0xDE, 0xE2, 0xE6),
    button: rgb(0xFF, 0xFF, 0xFF),
    button_border: rgb(0xCE, 0xD4, 0xDA),
    button_hover: rgb(0xF1, 0xF3, 0xF5),
    button_pressed: rgb(0xE9, 0xEC, 0xEF),
    focus: rgb(0x19, 0x71, 0xC2),
    primary: rgb(0x19, 0x71, 0xC2),
    primary_hover: rgb(0x1C, 0x7E, 0xD6),
    primary_pressed: rgb(0x18, 0x64, 0xAB),
    on_primary: Color32::WHITE,
    info_bg: rgb(0xFF, 0xF3, 0xBF),
    info_border: rgb(0xFF, 0xE0, 0x66),
    info_icon: rgb(0xE6, 0x77, 0x00),
    dialog_footer: rgb(0xF8, 0xF9, 0xFA),
};

/// Tinted background for a colored text ("light" buttons and badges).
pub fn light(c: &Colors, color: Color32) -> Color32 {
    mix(c.card, color, 0.15)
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
pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);

    // Follow the Windows light/dark setting (and its changes while running).
    ctx.set_theme(ThemePreference::System);
    ctx.set_visuals_of(Theme::Light, visuals(&LIGHT, false));
    ctx.set_visuals_of(Theme::Dark, visuals(&DARK, true));

    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
            (TextStyle::Heading, FontId::new(20.0, strong_family())),
        ]
        .into();
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(14.0, 5.0);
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
    v.text_edit_bg_color = Some(c.button);
    v.hyperlink_color = c.link;
    v.selection.bg_fill = light(c, c.primary);
    v.selection.stroke = Stroke::new(1.0, c.focus); // focused text box border
    v.warn_fg_color = c.warning;
    v.error_fg_color = c.error;

    let w = &mut v.widgets;
    // Static things (labels, separators).
    w.noninteractive.bg_fill = c.card;
    w.noninteractive.weak_bg_fill = c.card;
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

/// Tinted button with colored text ("Import…", "Delete…").
pub fn light_button(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let c = colors(ui);
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for (state, strength) in [
            (&mut w.inactive, 0.15),
            (&mut w.hovered, 0.24),
            (&mut w.active, 0.32),
        ] {
            state.weak_bg_fill = mix(c.card, color, strength);
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.0, color);
        }
        button(ui, text)
    })
    .inner
}

/// Button that is only blue text until the mouse is on it ("Folder").
pub fn subtle_button(ui: &mut Ui, text: &str) -> Response {
    let c = colors(ui);
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for (state, strength) in [
            (&mut w.inactive, 0.0),
            (&mut w.hovered, 0.15),
            (&mut w.active, 0.24),
        ] {
            state.weak_bg_fill = mix(Color32::TRANSPARENT, c.link, strength);
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.0, c.link);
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
        w.hovered.weak_bg_fill = c.button;
        ui.add(edit.margin(Margin::symmetric(10, 6)))
    })
    .inner
}

/// Rounded yellow bar with a message and buttons on the right.
pub fn info_bar(ui: &mut Ui, message: &str, actions: impl FnOnce(&mut Ui)) {
    let c = colors(ui);
    Frame::new()
        .fill(c.info_bg)
        .stroke(Stroke::new(1.0, c.info_border))
        .corner_radius(CONTROL_RADIUS)
        .inner_margin(Margin::symmetric(10, 5))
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
                .fill(c.background)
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

/// Paints the page background: a gradient from `page_left` to `page_right`.
pub fn paint_page(painter: &egui::Painter, rect: egui::Rect) {
    let c = colors_of(painter.ctx());
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), c.page_left);
    mesh.colored_vertex(rect.right_top(), c.page_right);
    mesh.colored_vertex(rect.right_bottom(), c.page_right);
    mesh.colored_vertex(rect.left_bottom(), c.page_left);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);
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
