//! Controls in the style of the interface (classic Windows dialog): property
//! sheet tabs, segmented buttons, setting rows with a thin separator and a
//! "?" help mark, bordered labels, switches, steppers and the bottom bar's
//! buttons. Flat, 1 px borders, no shadows.
//!
//! Hover and pressed states change fill and border at once, like native
//! controls; only the switch and the memory bar are animated, briefly.

use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, FontId, Id, Layout, Pos2, Rect, Response, Sense,
    Stroke, StrokeKind, Ui, UiBuilder, emath::easing, pos2, vec2,
};

use crate::theme::{self, CONTROL_RADIUS, mix};

/// Length of the switch's slide, in seconds.
const SLIDE: f32 = 0.12;
/// Height of a setting row.
pub const ROW_HEIGHT: f32 = 32.0;
/// Height of the bottom bar's buttons and of the small icon buttons.
pub const SMALL: f32 = 26.0;

/// Icons of the Windows icon font (Segoe Fluent Icons / MDL2 Assets).
pub mod icon {
    pub const HIVE: &str = "\u{E80F}"; // Home
    pub const BEE: &str = "\u{E77B}"; // Contact
    pub const MACRO: &str = "\u{E945}"; // LightningBolt
    pub const SYSTEM: &str = "\u{E713}"; // Settings (gear)
    pub const ADD: &str = "\u{E710}";
    pub const PLAY: &str = "\u{E768}";
    pub const PAUSE: &str = "\u{E769}";
    pub const STOP: &str = "\u{E71A}";
    pub const LEFT: &str = "\u{E76B}";
    pub const RIGHT: &str = "\u{E76C}";
    pub const UP: &str = "\u{E70E}";
    pub const DOWN: &str = "\u{E70D}";
}

/// Draws `icon` centered at `center`.
pub fn paint_icon(painter: &egui::Painter, center: Pos2, icon: &str, size: f32, color: Color32) {
    painter.text(
        center,
        Align2::CENTER_CENTER,
        icon,
        theme::icon_font(size),
        color,
    );
}

/// Hand cursor on things you can click.
fn hand(response: Response, enabled: bool) -> Response {
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

/// Fill and border of a button in its current state.
fn button_look(
    c: &theme::Colors,
    response: &Response,
    enabled: bool,
) -> (Color32, Color32) {
    if !enabled {
        return (c.track, c.separator);
    }
    if response.is_pointer_button_down_on() {
        (c.button_pressed, c.border_pressed)
    } else if response.hovered() {
        (c.button_hover, c.border_hover)
    } else {
        (c.button, c.border)
    }
}

// ---------------------------------------------------------------------------
// Top tabs
// ---------------------------------------------------------------------------

/// Property sheet tab: icon + label, as tall as the tab bar. The selected
/// one is raised and joins the page below (the caller draws the line the
/// tabs sit on; the selected tab covers it).
pub fn tab(ui: &mut Ui, icon: &str, label: &str, selected: bool) -> Response {
    let c = theme::colors(ui);
    let font = FontId::proportional(13.0);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, c.text);
    let size = vec2(galley.size().x + 40.0, ui.available_height());
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());

    let painter = ui.painter();
    let line = Stroke::new(1.0, c.border);
    let color = if selected { c.text_strong } else { c.text };
    if selected {
        // Raised: starts higher, and covers the line under it.
        let tab = Rect::from_min_max(rect.left_top(), rect.right_bottom() + vec2(0.0, 1.0));
        painter.rect_filled(tab, 0.0, c.tab_selected);
        painter.vline(tab.left(), tab.y_range(), line);
        painter.vline(tab.right(), tab.y_range(), line);
        painter.hline(tab.x_range(), tab.top(), Stroke::new(2.0, c.primary));
    } else {
        let tab = Rect::from_min_max(rect.left_top() + vec2(0.0, 3.0), rect.right_bottom());
        let fill = if response.hovered() {
            c.button_hover
        } else {
            c.track
        };
        painter.rect_filled(tab, 0.0, fill);
        painter.rect_stroke(tab, 0.0, line, StrokeKind::Inside);
    }
    let center_y = rect.center().y + if selected { 0.0 } else { 1.5 };
    paint_icon(painter, pos2(rect.left() + 16.0, center_y), icon, 13.0, color);
    painter.galley(
        pos2(rect.left() + 29.0, center_y - galley.size().y / 2.0),
        galley,
        color,
    );
    hand(response, true)
}

// ---------------------------------------------------------------------------
// Segmented buttons
// ---------------------------------------------------------------------------

/// Row of buttons side by side (one choice among a few); the selected one
/// looks pressed, with a blue border. Returns `true` when it changed.
pub fn segmented(ui: &mut Ui, id: Id, options: &[&str], selected: &mut usize) -> bool {
    let c = theme::colors(ui);
    let font = FontId::proportional(13.0);
    let height = 26.0;
    let widths: Vec<f32> = options
        .iter()
        .map(|text| {
            ui.painter()
                .layout_no_wrap((*text).to_owned(), font.clone(), c.text)
                .size()
                .x
                + 24.0
        })
        .collect();
    let total = widths.iter().sum::<f32>();
    let (rect, _) = ui.allocate_exact_size(vec2(total, height), Sense::hover());

    let mut pills = Vec::with_capacity(options.len());
    let mut x = rect.left();
    for width in &widths {
        pills.push(Rect::from_min_size(pos2(x, rect.top()), vec2(*width, height)));
        x += width;
    }

    let mut changed = false;
    let index = (*selected).min(options.len().saturating_sub(1));
    for (i, pill) in pills.iter().enumerate() {
        let response = hand(ui.interact(*pill, id.with(i), Sense::click()), true);
        let on = i == index;
        let (mut fill, mut border) = button_look(c, &response, true);
        if on && !response.is_pointer_button_down_on() {
            fill = theme::light(c, c.primary);
            border = c.primary;
        }
        let painter = ui.painter();
        painter.rect_filled(*pill, 0.0, fill);
        painter.rect_stroke(*pill, 0.0, Stroke::new(1.0, border), StrokeKind::Inside);
        painter.text(
            pill.center(),
            Align2::CENTER_CENTER,
            options[i],
            font.clone(),
            if on { c.text_strong } else { c.text },
        );
        if response.clicked() && *selected != i {
            *selected = i;
            changed = true;
        }
    }

    // When the selection changes (arrows), bring the button into view.
    if let Some(pill) = pills.get(index) {
        let seen_id = id.with("seen");
        let seen: Option<usize> = ui.data(|d| d.get_temp(seen_id));
        if seen != Some(index) {
            ui.data_mut(|d| d.insert_temp(seen_id, index));
            if seen.is_some() {
                ui.scroll_to_rect(*pill, None);
            }
        }
    }
    changed
}

// ---------------------------------------------------------------------------
// Switch
// ---------------------------------------------------------------------------

/// On / off switch, Windows style: outlined when off, blue when on.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let c = theme::colors(ui);
    let (rect, mut response) = ui.allocate_exact_size(vec2(40.0, 20.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let t = ui.ctx().animate_bool_with_time_and_easing(
        response.id.with("knob"),
        *on,
        SLIDE,
        easing::cubic_out,
    );
    let hover = response.hovered();
    let painter = ui.painter();
    let radius = rect.height() / 2.0;
    let off_border = if hover { c.text } else { c.text_secondary };
    painter.rect_filled(rect, radius, mix(Color32::TRANSPARENT, c.primary, t));
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, mix(off_border, c.primary, t)),
        StrokeKind::Inside,
    );
    let knob_radius = 5.0 + t;
    let x = egui::lerp(
        (rect.left() + knob_radius + 4.0)..=(rect.right() - knob_radius - 4.0),
        t,
    );
    painter.circle_filled(
        pos2(x, rect.center().y),
        knob_radius,
        mix(off_border, Color32::WHITE, t),
    );
    hand(response, true)
}

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

/// Small square button with an icon (arrows, "+"…). `accent` = blue border,
/// like a default button.
pub fn round_button(ui: &mut Ui, icon: &str, accent: bool, enabled: bool) -> Response {
    let c = theme::colors(ui);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(SMALL, SMALL), sense);
    let (fill, mut border) = button_look(c, &response, enabled);
    if accent && enabled && !response.hovered() {
        border = c.primary;
    }
    let painter = ui.painter();
    painter.rect_filled(rect, CONTROL_RADIUS, fill);
    painter.rect_stroke(
        rect,
        CONTROL_RADIUS,
        Stroke::new(if accent { 2.0 } else { 1.0 }, border),
        StrokeKind::Inside,
    );
    let color = if enabled { c.text } else { c.text_secondary };
    paint_icon(painter, rect.center(), icon, 11.0, color);
    hand(response, enabled)
}

/// Bottom-bar button: "▶ Start all   F1". Dimmed when it can't be used.
pub fn action_button(
    ui: &mut Ui,
    width: f32,
    icon: &str,
    label: &str,
    key: &str,
    enabled: bool,
) -> Response {
    let c = theme::colors(ui);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, SMALL), sense);
    let (fill, border) = button_look(c, &response, enabled);
    let text = if enabled { c.text } else { c.text_secondary };
    let painter = ui.painter();
    painter.rect_filled(rect, CONTROL_RADIUS, fill);
    painter.rect_stroke(
        rect,
        CONTROL_RADIUS,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    paint_icon(
        painter,
        pos2(rect.left() + 14.0, rect.center().y),
        icon,
        11.0,
        text,
    );
    painter.text(
        pos2(rect.left() + 27.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        text,
    );
    painter.text(
        pos2(rect.right() - 8.0, rect.center().y),
        Align2::RIGHT_CENTER,
        key,
        FontId::proportional(12.0),
        c.text_secondary,
    );
    hand(response, enabled)
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/// Empty row (blue-tinted when `selected`, light under the mouse, a thin
/// separator under it). Returns its rectangle; the caller draws its content.
pub fn row(ui: &mut Ui, sense: Sense, selected: bool) -> (Rect, Response) {
    let c = theme::colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), sense);
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 0.0, theme::light(c, c.primary));
    } else if response.hovered() && sense != Sense::hover() {
        painter.rect_filled(rect, 0.0, c.card_hover);
    }
    painter.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, c.separator),
    );
    (rect, response)
}

/// Child area for the controls of a row, laid out right to left.
pub fn row_controls(ui: &mut Ui, rect: Rect) -> Ui {
    // A detached child: the row keeps its height whatever the controls are.
    let mut controls = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(vec2(6.0, 0.0)))
            .layout(Layout::right_to_left(Align::Center)),
    );
    controls.spacing_mut().item_spacing.x = 6.0;
    controls
}

/// Setting row: label (with a "?" showing `help` under the mouse) on the
/// left, controls on the right (`controls`, laid out right to left).
pub fn card_row(ui: &mut Ui, label: &str, help: &str, controls: impl FnOnce(&mut Ui)) {
    let c = theme::colors(ui);
    let (rect, _) = row(ui, Sense::hover(), false);
    let label_rect = ui.painter().text(
        pos2(rect.left() + 6.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        c.text,
    );
    if !help.is_empty() {
        help_mark(ui, pos2(label_rect.right() + 12.0, rect.center().y), help);
    }
    let mut right = row_controls(ui, rect);
    controls(&mut right);
}

/// Small "?" in a circle; shows `text` under the mouse.
fn help_mark(ui: &mut Ui, center: Pos2, text: &str) {
    let c = theme::colors(ui);
    let rect = Rect::from_center_size(center, vec2(16.0, 16.0));
    let response = ui.interact(rect, ui.scope_id().with(("help", text)), Sense::hover());
    let color = if response.hovered() {
        c.text
    } else {
        c.text_secondary
    };
    let painter = ui.painter();
    painter.circle_stroke(center, 7.0, Stroke::new(1.0, color));
    painter.text(
        center,
        Align2::CENTER_CENTER,
        "?",
        FontId::new(10.0, theme::strong_family()),
        color,
    );
    response.on_hover_text(text);
}

/// Small status label with a thin border and colored text: "Running",
/// "Not set"…
pub fn badge(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let c = theme::colors(ui);
    let font = FontId::proportional(12.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let (rect, response) =
        ui.allocate_exact_size(vec2(galley.size().x + 14.0, 20.0), Sense::hover());
    ui.painter().rect_stroke(
        rect,
        CONTROL_RADIUS,
        Stroke::new(1.0, mix(c.separator, color, 0.5)),
        StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    response
}

/// Progress bar (memory used…), 10 px high.
pub fn gauge(ui: &mut Ui, width: f32, segments: &[(f32, Color32)]) {
    let c = theme::colors(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 10.0), Sense::hover());
    theme::paint_bar(ui.painter(), rect, segments, c.track);
}

/// Number box with small up / down arrows on its right ("30 ⌃⌄").
/// Returns +1 or -1 when an arrow is clicked, 0 otherwise.
pub fn stepper(ui: &mut Ui, width: f32, text: &str, can_down: bool, can_up: bool) -> i32 {
    let c = theme::colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());
    ui.painter().rect_filled(rect, CONTROL_RADIUS, c.field);
    ui.painter().rect_stroke(
        rect,
        CONTROL_RADIUS,
        Stroke::new(1.0, c.border_field),
        StrokeKind::Inside,
    );
    ui.painter().text(
        pos2(rect.left() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(13.0),
        if can_down || can_up {
            c.text
        } else {
            c.text_secondary
        },
    );
    let arrows_x = rect.right() - 11.0;
    let mut step = 0;
    for (up, enabled) in [(true, can_up), (false, can_down)] {
        let center = pos2(arrows_x, rect.center().y + if up { -6.0 } else { 6.0 });
        let area = Rect::from_center_size(center, vec2(20.0, 12.0));
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let arrow = hand(ui.interact(area, response.id.with(up), sense), enabled);
        if enabled && arrow.hovered() {
            ui.painter().rect_filled(area, 2.0, c.button_hover);
        }
        let color = if enabled {
            c.text
        } else {
            c.text_secondary.gamma_multiply(0.5)
        };
        paint_icon(
            ui.painter(),
            center,
            if up { icon::UP } else { icon::DOWN },
            8.0,
            color,
        );
        if arrow.clicked() {
            step = if up { 1 } else { -1 };
        }
    }
    step
}
