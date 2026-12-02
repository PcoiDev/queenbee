//! Queenbee look: the simple gray Windows buttons (like tkinter), with
//! rounded corners, in light or dark depending on the Windows setting.
//!
//! Colors live in two `Colors` tables (LIGHT and DARK); `colors(ui)` returns
//! the one matching the theme currently shown. eframe switches between the
//! two by itself when the Windows theme changes.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontData, FontFamily, FontId, Frame, Layout, Margin,
    Response, RichText, Shadow, Stroke, TextStyle, Theme, ThemePreference, Ui, Visuals,
    epaint::text::FontInsert, epaint::text::FontPriority, epaint::text::InsertFontFamily, vec2,
};

/// Font family for titles (Segoe UI Bold).
pub const STRONG_FAMILY: &str = "segoe-strong";

/// Corner radius of buttons and text boxes.
const CONTROL_RADIUS: u8 = 5;
/// Corner radius of boxes (list, notification bar).
pub const BOX_RADIUS: u8 = 8;
/// Corner radius of dialogs.
const DIALOG_RADIUS: u8 = 10;

/// Minimum size of a button.
const BUTTON_SIZE: egui::Vec2 = egui::vec2(80.0, 28.0);

/// Every color used by the interface, for one theme.
pub struct Colors {
    /// Window background.
    pub background: Color32,
    /// Lists, text boxes, dialogs.
    pub surface: Color32,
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
    /// Empty part of bars and gauges.
    pub track: Color32,

    // Normal (gray) buttons.
    pub button: Color32,
    pub button_border: Color32,
    pub button_hover: Color32,
    pub button_pressed: Color32,
    /// Border on hover, and focus color of text boxes.
    pub focus: Color32,

    // Main (blue) button.
    pub primary: Color32,
    pub primary_hover: Color32,
    pub primary_pressed: Color32,
    pub on_primary: Color32,

    // List rows.
    pub row_hover: Color32,
    pub row_selected: Color32,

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

pub const LIGHT: Colors = Colors {
    background: rgb(0xF3, 0xF3, 0xF3),
    surface: rgb(0xFF, 0xFF, 0xFF),
    border: rgb(0xDD, 0xDD, 0xDD),
    divider: rgb(0xEB, 0xEB, 0xEB),
    text: rgb(0x1A, 0x1A, 0x1A),
    text_secondary: rgb(0x6B, 0x6B, 0x6B),
    error: rgb(0xC4, 0x2B, 0x1C),
    link: rgb(0x00, 0x66, 0xCC),
    success: rgb(0x10, 0x7C, 0x10),
    warning: rgb(0xB0, 0x6A, 0x00),
    track: rgb(0xE6, 0xE6, 0xE6),
    button: rgb(0xE5, 0xE5, 0xE5),
    button_border: rgb(0xCC, 0xCC, 0xCC),
    button_hover: rgb(0xE5, 0xF1, 0xFB),
    button_pressed: rgb(0xCC, 0xE4, 0xF7),
    focus: rgb(0x00, 0x78, 0xD7),
    primary: rgb(0x00, 0x78, 0xD4),
    primary_hover: rgb(0x1A, 0x86, 0xD9),
    primary_pressed: rgb(0x00, 0x6C, 0xBE),
    on_primary: Color32::WHITE,
    row_hover: rgb(0xF0, 0xF6, 0xFC),
    row_selected: rgb(0xCC, 0xE4, 0xF7),
    info_bg: rgb(0xFF, 0xF4, 0xCE),
    info_border: rgb(0xF0, 0xE0, 0xA8),
    info_icon: rgb(0x9D, 0x5D, 0x00),
    dialog_footer: rgb(0xF3, 0xF3, 0xF3),
};

pub const DARK: Colors = Colors {
    background: rgb(0x20, 0x20, 0x20),
    surface: rgb(0x2B, 0x2B, 0x2B),
    border: rgb(0x3D, 0x3D, 0x3D),
    divider: rgb(0x36, 0x36, 0x36),
    text: rgb(0xF0, 0xF0, 0xF0),
    text_secondary: rgb(0xA0, 0xA0, 0xA0),
    error: rgb(0xFF, 0x99, 0xA4),
    link: rgb(0x6C, 0xB8, 0xF6),
    success: rgb(0x6C, 0xCB, 0x5F),
    warning: rgb(0xF2, 0xB8, 0x4B),
    track: rgb(0x3C, 0x3C, 0x3C),
    button: rgb(0x37, 0x37, 0x37),
    button_border: rgb(0x4A, 0x4A, 0x4A),
    button_hover: rgb(0x2D, 0x3E, 0x50),
    button_pressed: rgb(0x23, 0x38, 0x4C),
    focus: rgb(0x4C, 0xA0, 0xE0),
    primary: rgb(0x2B, 0x88, 0xD8),
    primary_hover: rgb(0x3B, 0x95, 0xE0),
    primary_pressed: rgb(0x22, 0x77, 0xC0),
    on_primary: Color32::WHITE,
    row_hover: rgb(0x33, 0x38, 0x3E),
    row_selected: rgb(0x2F, 0x4A, 0x63),
    info_bg: rgb(0x43, 0x35, 0x19),
    info_border: rgb(0x5C, 0x4A, 0x1F),
    info_icon: rgb(0xFC, 0xE1, 0x00),
    dialog_footer: rgb(0x25, 0x25, 0x25),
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
            (TextStyle::Body, FontId::proportional(13.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
            (
                TextStyle::Heading,
                FontId::new(20.0, FontFamily::Name(STRONG_FAMILY.into())),
            ),
        ]
        .into();
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(12.0, 4.0);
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
    v.window_fill = c.surface;
    v.window_stroke = Stroke::new(1.0, c.border);
    v.window_corner_radius = CornerRadius::same(DIALOG_RADIUS);
    v.menu_corner_radius = CornerRadius::same(BOX_RADIUS);
    let soft_shadow = Shadow {
        offset: [0, 2],
        blur: 8,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 90 } else { 30 }),
    };
    v.window_shadow = soft_shadow;
    v.popup_shadow = soft_shadow;
    v.faint_bg_color = c.row_hover;
    v.extreme_bg_color = c.surface;
    v.text_edit_bg_color = Some(c.surface);
    v.hyperlink_color = c.link;
    v.selection.bg_fill = c.row_selected;
    v.selection.stroke = Stroke::new(1.0, c.focus); // focused text box border
    v.warn_fg_color = c.info_icon;
    v.error_fg_color = c.error;

    let w = &mut v.widgets;
    // Static things (labels, separators).
    w.noninteractive.bg_fill = c.background;
    w.noninteractive.weak_bg_fill = c.background;
    w.noninteractive.bg_stroke = Stroke::new(1.0, c.divider);
    w.noninteractive.fg_stroke = Stroke::new(1.0, c.text);
    // Controls at rest: buttons use `weak_bg_fill`, check boxes `bg_fill`.
    w.inactive.weak_bg_fill = c.button;
    w.inactive.bg_fill = c.surface;
    w.inactive.bg_stroke = Stroke::new(1.0, c.button_border);
    w.inactive.fg_stroke = Stroke::new(1.0, c.text);
    // Mouse over: light blue with a blue border.
    w.hovered.weak_bg_fill = c.button_hover;
    w.hovered.bg_fill = c.button_hover;
    w.hovered.bg_stroke = Stroke::new(1.0, c.focus);
    w.hovered.fg_stroke = Stroke::new(1.0, c.text);
    // Pressed.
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

/// Loads Segoe UI (regular and bold) from `C:\Windows\Fonts`. If a file is
/// missing, egui keeps its built-in font.
fn install_fonts(ctx: &egui::Context) {
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let fonts = std::path::PathBuf::from(system_root).join("Fonts");
    let load = |file: &str| {
        std::fs::read(fonts.join(file))
            .ok()
            .map(FontData::from_owned)
    };

    if let Some(data) = load("segoeui.ttf") {
        ctx.add_font(FontInsert::new(
            "segoe-ui",
            data,
            vec![InsertFontFamily {
                family: FontFamily::Proportional,
                priority: FontPriority::Highest,
            }],
        ));
    }
    if let Some(data) = load("segoeuib.ttf").or_else(|| load("segoeui.ttf")) {
        ctx.add_font(FontInsert::new(
            "segoe-ui-bold",
            data,
            vec![InsertFontFamily {
                family: FontFamily::Name(STRONG_FAMILY.into()),
                priority: FontPriority::Highest,
            }],
        ));
    }
}

// ---------------------------------------------------------------------------
// Controls
// ---------------------------------------------------------------------------

/// Normal gray button.
pub fn button(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(text).min_size(BUTTON_SIZE))
}

/// Main blue button (one per screen or dialog: the action you most likely want).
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
        w.hovered.weak_bg_fill = c.surface;
        ui.add(edit.margin(Margin::symmetric(8, 5)))
    })
    .inner
}

/// Section title, e.g. "Bees  2".
pub fn section_title(ui: &mut Ui, title: &str, detail: &str) {
    let c = colors(ui);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title).font(FontId::new(14.0, FontFamily::Name(STRONG_FAMILY.into()))),
        );
        ui.label(RichText::new(detail).color(c.text_secondary));
    });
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
                ui.label(RichText::new("⚠").color(c.info_icon));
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
        .frame(
            Frame::new()
                .fill(c.surface)
                .stroke(Stroke::new(1.0, c.border))
                .corner_radius(DIALOG_RADIUS)
                .shadow(Shadow {
                    offset: [0, 8],
                    blur: 24,
                    spread: 0,
                    color: Color32::from_black_alpha(80),
                }),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new().inner_margin(Margin::same(18)).show(ui, |ui| {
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
                .inner_margin(Margin::symmetric(18, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.with_layout(Layout::right_to_left(Align::Center), buttons);
                });
        })
}

/// Title at the top of a dialog.
pub fn dialog_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(FontId::new(17.0, FontFamily::Name(STRONG_FAMILY.into()))));
}

/// Bold font family (Segoe UI Bold).
pub fn strong_family() -> FontFamily {
    FontFamily::Name(STRONG_FAMILY.into())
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
            let filled =
                egui::Rect::from_min_size(rect.min, vec2(width.max(rect.height()), rect.height()));
            painter.rect_filled(filled, radius, color);
        }
    }
}

/// A summary tile: small title, big value, gray detail, optional bar.
pub fn stat_tile(
    ui: &mut Ui,
    width: f32,
    title: &str,
    value: &str,
    detail: &str,
    bar: Option<&[(f32, Color32)]>,
) -> Response {
    let c = colors(ui);
    Frame::new()
        .fill(c.surface)
        .stroke(Stroke::new(1.0, c.border))
        .corner_radius(BOX_RADIUS)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            // Frame margins (14 + 14) and border (1 + 1) are outside `width`.
            let inner = (width - 30.0).max(40.0);
            ui.set_width(inner);
            ui.vertical(|ui| {
                ui.set_width(inner);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    RichText::new(title.to_uppercase())
                        .size(11.0)
                        .color(c.text_secondary),
                );
                ui.label(RichText::new(value).font(FontId::new(19.0, strong_family())));
                ui.add(
                    egui::Label::new(RichText::new(detail).size(11.5).color(c.text_secondary))
                        .truncate(),
                );
                // Same height with or without a bar, so the tiles line up.
                ui.add_space(4.0);
                let (rect, _) = ui.allocate_exact_size(vec2(inner, 5.0), egui::Sense::hover());
                if let Some(segments) = bar {
                    paint_bar(ui.painter(), rect, segments, c.track);
                }
            });
        })
        .response
}

/// Slider: a rounded track filled in blue up to the value, and a round
/// knob. Click or drag anywhere on it. Returns `true` when the value changed.
pub fn slider(
    ui: &mut Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    step: f32,
    width: f32,
) -> bool {
    let c = colors(ui);
    let (min, max) = (*range.start(), *range.end());
    let (rect, response) = ui.allocate_exact_size(vec2(width, 24.0), egui::Sense::click_and_drag());
    // The knob's center can go from one end to the other, minus its radius.
    let knob_radius = 8.0;
    let left = rect.left() + knob_radius;
    let right = rect.right() - knob_radius;

    let mut changed = false;
    if let Some(pointer) = response.interact_pointer_pos() {
        let t = ((pointer.x - left) / (right - left)).clamp(0.0, 1.0);
        let new = (min + t * (max - min)) / step;
        let new = (new.round() * step).clamp(min, max);
        if new != *value {
            *value = new;
            changed = true;
        }
    }

    let t = if max > min {
        ((*value - min) / (max - min)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let track = egui::Rect::from_min_max(
        egui::pos2(left, rect.center().y - 3.0),
        egui::pos2(right, rect.center().y + 3.0),
    );
    let painter = ui.painter();
    paint_bar(painter, track, &[(t, c.primary)], c.track);
    let knob = egui::pos2(left + t * (right - left), rect.center().y);
    let grow = if response.hovered() || response.dragged() {
        1.0
    } else {
        0.0
    };
    painter.circle(
        knob,
        knob_radius + grow,
        Color32::WHITE,
        Stroke::new(2.0, c.primary),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    changed
}
