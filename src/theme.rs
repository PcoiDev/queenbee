//! Classic Windows look: the native Win32 controls you get in tkinter,
//! Notepad or the Control Panel (gray #F0F0F0 background, flat gray buttons
//! that turn light blue on hover, white lists and text boxes, Segoe UI 9 pt).
//!
//! Like those native controls, this look is light only.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontData, FontFamily, FontId, Frame, Layout,
    Margin, Response, Shadow, Stroke, StrokeKind, TextStyle, Theme, ThemePreference, Ui, Visuals,
    epaint::text::FontInsert, epaint::text::FontPriority, epaint::text::InsertFontFamily, pos2,
    vec2,
};

/// Colors of the Windows common controls (Windows 10 visual style).
pub mod color {
    use eframe::egui::Color32;

    /// Window / dialog background (COLOR_BTNFACE).
    pub const FACE: Color32 = Color32::from_rgb(0xF0, 0xF0, 0xF0);
    /// Lists and text boxes.
    pub const WINDOW: Color32 = Color32::WHITE;
    pub const TEXT: Color32 = Color32::BLACK;
    /// Disabled or secondary text (COLOR_GRAYTEXT).
    pub const GRAY_TEXT: Color32 = Color32::from_rgb(0x6D, 0x6D, 0x6D);
    pub const ERROR_TEXT: Color32 = Color32::from_rgb(0xC4, 0x00, 0x00);
    pub const LINK: Color32 = Color32::from_rgb(0x00, 0x66, 0xCC);
    /// Big blue sentence at the top of Windows dialogs ("main instruction").
    pub const MAIN_INSTRUCTION: Color32 = Color32::from_rgb(0x00, 0x33, 0x99);

    // Push buttons.
    pub const BUTTON: Color32 = Color32::from_rgb(0xE1, 0xE1, 0xE1);
    pub const BUTTON_BORDER: Color32 = Color32::from_rgb(0xAD, 0xAD, 0xAD);
    pub const HOT: Color32 = Color32::from_rgb(0xE5, 0xF1, 0xFB);
    pub const HOT_BORDER: Color32 = Color32::from_rgb(0x00, 0x78, 0xD7);
    pub const PRESSED: Color32 = Color32::from_rgb(0xCC, 0xE4, 0xF7);
    pub const PRESSED_BORDER: Color32 = Color32::from_rgb(0x00, 0x54, 0x99);

    // Text boxes, lists, group boxes.
    pub const EDIT_BORDER: Color32 = Color32::from_rgb(0x7A, 0x7A, 0x7A);
    pub const LIST_BORDER: Color32 = Color32::from_rgb(0x82, 0x87, 0x90);
    pub const HEADER_TEXT: Color32 = Color32::from_rgb(0x4C, 0x60, 0x7A);
    pub const HEADER_DIVIDER: Color32 = Color32::from_rgb(0xE5, 0xE5, 0xE5);
    pub const ROW_HOT: Color32 = Color32::from_rgb(0xE5, 0xF3, 0xFF);
    pub const ROW_SELECTED: Color32 = Color32::from_rgb(0xCC, 0xE8, 0xFF);
    pub const ROW_SELECTED_BORDER: Color32 = Color32::from_rgb(0x99, 0xD1, 0xFF);
    pub const GROUP_BORDER: Color32 = Color32::from_rgb(0xDC, 0xDC, 0xDC);
    pub const STATUS_DIVIDER: Color32 = Color32::from_rgb(0xD7, 0xD7, 0xD7);

    /// Yellow notification bar (same color as classic tooltips).
    pub const INFO_BG: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xE1);
    pub const INFO_BORDER: Color32 = Color32::from_rgb(0xC8, 0xC8, 0xA0);
}

use color::*;

/// Standard size of a Windows push button (75 x 23 pixels).
const BUTTON_SIZE: egui::Vec2 = egui::vec2(75.0, 23.0);

/// Applies the classic look. Call it once at startup.
pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);

    // Native controls have no dark mode: always light, title bar included.
    ctx.set_theme(ThemePreference::Light);
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Light));
    ctx.set_visuals_of(Theme::Light, visuals());

    ctx.all_styles_mut(|style| {
        // Segoe UI 9 pt = 12 px, the default Windows UI font.
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(11.0)),
            (TextStyle::Body, FontId::proportional(12.0)),
            (TextStyle::Button, FontId::proportional(12.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
            (TextStyle::Heading, FontId::proportional(16.0)),
        ]
        .into();
        style.spacing.item_spacing = vec2(6.0, 6.0);
        style.spacing.button_padding = vec2(8.0, 3.0);
        style.spacing.interact_size = vec2(40.0, BUTTON_SIZE.y);
        style.spacing.window_margin = Margin::same(10);
        style.spacing.menu_margin = Margin::same(2);
        style.spacing.scroll = egui::style::ScrollStyle::solid();
    });
}

fn visuals() -> Visuals {
    let mut v = Visuals::light();
    v.panel_fill = FACE;
    // Menus and tooltips.
    v.window_fill = Color32::from_rgb(0xF2, 0xF2, 0xF2);
    v.window_stroke = Stroke::new(1.0, Color32::from_rgb(0xCC, 0xCC, 0xCC));
    v.window_corner_radius = CornerRadius::ZERO;
    v.menu_corner_radius = CornerRadius::ZERO;
    let small_shadow = Shadow {
        offset: [2, 2],
        blur: 4,
        spread: 0,
        color: Color32::from_black_alpha(50),
    };
    v.window_shadow = small_shadow;
    v.popup_shadow = small_shadow;
    v.faint_bg_color = Color32::from_rgb(0xF7, 0xF7, 0xF7);
    v.extreme_bg_color = WINDOW;
    v.text_edit_bg_color = Some(WINDOW);
    v.hyperlink_color = LINK;
    v.selection.bg_fill = ROW_SELECTED;
    v.selection.stroke = Stroke::new(1.0, HOT_BORDER); // focused text box border
    v.warn_fg_color = Color32::from_rgb(0x9D, 0x5D, 0x00);
    v.error_fg_color = ERROR_TEXT;

    let w = &mut v.widgets;
    // Static things (labels, separators, group boxes).
    w.noninteractive.bg_fill = FACE;
    w.noninteractive.weak_bg_fill = FACE;
    w.noninteractive.bg_stroke = Stroke::new(1.0, GROUP_BORDER);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    // Controls at rest: buttons use `weak_bg_fill`, check boxes `bg_fill`.
    w.inactive.weak_bg_fill = BUTTON;
    w.inactive.bg_fill = WINDOW;
    w.inactive.bg_stroke = Stroke::new(1.0, BUTTON_BORDER);
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    // Mouse over: light blue with a blue border.
    w.hovered.weak_bg_fill = HOT;
    w.hovered.bg_fill = HOT;
    w.hovered.bg_stroke = Stroke::new(1.0, HOT_BORDER);
    w.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    // Pressed.
    w.active.weak_bg_fill = PRESSED;
    w.active.bg_fill = PRESSED;
    w.active.bg_stroke = Stroke::new(1.0, PRESSED_BORDER);
    w.active.fg_stroke = Stroke::new(1.0, TEXT);
    w.open = w.hovered;

    for widget in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        widget.corner_radius = CornerRadius::ZERO;
        widget.expansion = 0.0;
    }
    v
}

/// Loads Segoe UI from `C:\Windows\Fonts`. If it is missing, egui keeps
/// its built-in font.
fn install_fonts(ctx: &egui::Context) {
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let path = std::path::PathBuf::from(system_root).join(r"Fonts\segoeui.ttf");
    if let Ok(bytes) = std::fs::read(path) {
        ctx.add_font(FontInsert::new(
            "segoe-ui",
            FontData::from_owned(bytes),
            vec![InsertFontFamily {
                family: FontFamily::Proportional,
                priority: FontPriority::Highest,
            }],
        ));
    }
}

// ---------------------------------------------------------------------------
// Classic controls
// ---------------------------------------------------------------------------

/// Push button with the standard minimum size (75 x 23).
pub fn button(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(text).min_size(BUTTON_SIZE))
}

/// The "default" button of a dialog (the one Enter triggers): it has a blue
/// border even when the mouse is not over it.
pub fn default_button(ui: &mut Ui, text: &str) -> Response {
    let response = button(ui, text);
    if ui.is_enabled() && !response.hovered() {
        ui.painter().rect_stroke(
            response.rect,
            0.0,
            Stroke::new(1.0, HOT_BORDER),
            StrokeKind::Inside,
        );
    }
    response
}

/// Group box: a thin frame with its title written on the top border.
pub fn group_box<R>(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(6.0); // room for the title above the border
    let inner = Frame::new()
        .stroke(Stroke::new(1.0, GROUP_BORDER))
        .inner_margin(Margin {
            left: 10,
            right: 10,
            top: 14,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        });

    // Title painted over the border, with the background color behind it.
    let rect = inner.response.rect;
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(title.to_owned(), FontId::proportional(12.0), TEXT);
    let pos = pos2(rect.left() + 8.0, rect.top() - galley.size().y / 2.0);
    let background =
        egui::Rect::from_min_size(pos - vec2(3.0, 0.0), galley.size() + vec2(6.0, 0.0));
    painter.rect_filled(background, 0.0, FACE);
    painter.galley(pos, galley, TEXT);
    inner.inner
}

/// Yellow notification bar with a message and buttons on the right.
pub fn info_bar(ui: &mut Ui, message: &str, actions: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(INFO_BG)
        .stroke(Stroke::new(1.0, INFO_BORDER))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("⚠").color(Color32::from_rgb(0xD8, 0x9B, 0x00)));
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

/// Windows dialog box: white area with the message, gray band with the
/// buttons at the bottom (buttons are added right to left: Cancel first).
pub fn dialog(
    ctx: &egui::Context,
    id: &str,
    width: f32,
    body: impl FnOnce(&mut Ui),
    buttons: impl FnOnce(&mut Ui),
) -> egui::ModalResponse<()> {
    egui::Modal::new(egui::Id::unique(id))
        .frame(
            Frame::new()
                .fill(WINDOW)
                .stroke(Stroke::new(1.0, Color32::from_rgb(0x88, 0x88, 0x88)))
                .shadow(Shadow {
                    offset: [0, 4],
                    blur: 16,
                    spread: 0,
                    color: Color32::from_black_alpha(60),
                }),
        )
        .backdrop_color(Color32::from_black_alpha(25))
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new()
                .fill(WINDOW)
                .inner_margin(Margin {
                    left: 12,
                    right: 12,
                    top: 12,
                    bottom: 18,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 6.0;
                    body(ui);
                });
            Frame::new()
                .fill(FACE)
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.with_layout(Layout::right_to_left(Align::Center), buttons);
                });
        })
}

/// Blue "main instruction" sentence at the top of a dialog.
pub fn main_instruction(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(16.0).color(MAIN_INSTRUCTION));
}

/// Text box with the classic gray border (buttons share the same egui
/// setting, so we change it only around this widget).
pub fn text_box(ui: &mut Ui, edit: egui::TextEdit<'_>) -> Response {
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.inactive.bg_stroke = Stroke::new(1.0, EDIT_BORDER);
        widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x17, 0x17, 0x17));
        widgets.hovered.weak_bg_fill = WINDOW;
        ui.add(edit.margin(Margin::symmetric(4, 3)))
    })
    .inner
}

/// Text drawn left-aligned and vertically centered in `rect`, clipped to it.
pub fn cell_text(ui: &Ui, rect: egui::Rect, text: &str, color: Color32) {
    ui.painter().with_clip_rect(rect).text(
        pos2(rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(12.0),
        color,
    );
}
