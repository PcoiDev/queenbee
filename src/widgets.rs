//! Controls in the style of the interface: flat top tabs, round buttons in
//! the side bar, outlined pills, 40 px setting rows with a "?" help mark,
//! tinted badges, switches, and the bottom bar's chips and big buttons.
//!
//! Every animation is a value going smoothly from 0 to 1 (`animate_bool…`)
//! or to a new position (`animate_value…`): egui remembers it between
//! frames and redraws until it arrives.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Layout, Pos2, Rect,
    Response, Sense, Stroke, StrokeKind, Ui, UiBuilder, emath::easing, pos2, vec2,
};

use crate::theme::{self, CONTROL_RADIUS, mix};

/// Length of hover / selection fades, in seconds.
const FADE: f32 = 0.12;
/// Length of moving highlights and switches, in seconds.
const SLIDE: f32 = 0.22;
/// Height of a setting row.
pub const ROW_HEIGHT: f32 = 40.0;
/// Size of the small round buttons and of the bottom bar's controls.
pub const SMALL: f32 = 26.0;
/// Size of the side bar's round buttons.
const SIDE: f32 = 40.0;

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
    pub const WINDOW: &str = "\u{E8A7}"; // OpenInNewWindow
    pub const REFRESH: &str = "\u{E72C}";
    pub const UP: &str = "\u{E70E}";
    pub const DOWN: &str = "\u{E70D}";
}

/// Draws `icon` centered at `center`.
pub fn paint_icon(painter: &egui::Painter, center: Pos2, icon: &str, size: f32, color: Color32) {
    painter.text(center, Align2::CENTER_CENTER, icon, theme::icon_font(size), color);
}

fn hover_fade(ui: &Ui, response: &Response) -> f32 {
    ui.ctx()
        .animate_bool_with_time(response.id.with("hover"), response.hovered(), FADE)
}

/// Hand cursor on things you can click.
fn hand(response: Response, enabled: bool) -> Response {
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

// ---------------------------------------------------------------------------
// Top tabs and side bar
// ---------------------------------------------------------------------------

/// Top tab: icon + label, as tall as the tab bar. The selected one is a
/// lighter block that looks attached to the page below.
pub fn tab(ui: &mut Ui, icon: &str, label: &str, selected: bool) -> Response {
    let c = theme::colors(ui);
    let font = FontId::proportional(15.0);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, c.text);
    let size = vec2(galley.size().x + 50.0, ui.available_height());
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());

    let on = ui
        .ctx()
        .animate_bool_with_time(response.id.with("on"), selected, FADE);
    let hover = hover_fade(ui, &response);
    let painter = ui.painter();
    let fill = mix(
        mix(c.background, c.tab_selected, hover * 0.6),
        c.tab_selected,
        on,
    );
    let top_corners = CornerRadius {
        nw: CONTROL_RADIUS,
        ne: CONTROL_RADIUS,
        sw: 0,
        se: 0,
    };
    painter.rect_filled(rect, top_corners, fill);
    let color = mix(c.text, c.text_strong, on.max(hover));
    paint_icon(painter, pos2(rect.left() + 19.0, rect.center().y), icon, 15.0, color);
    painter.galley(
        pos2(rect.left() + 35.0, rect.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
    hand(response, true)
}

/// Round button of the side bar, showing an icon or a short text.
/// `selected` lightens it, `accent` makes it blue, `dot` adds a small
/// colored dot in its corner (the bee's state).
pub fn side_button(
    ui: &mut Ui,
    content: &str,
    is_icon: bool,
    selected: bool,
    accent: bool,
    dot: Option<Color32>,
) -> Response {
    let c = theme::colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(SIDE, SIDE), Sense::click());
    let hover = hover_fade(ui, &response);
    let on = ui
        .ctx()
        .animate_bool_with_time(response.id.with("on"), selected, FADE);
    let painter = ui.painter();
    let center = rect.center();
    let (fill, stroke, color) = if accent {
        (
            mix(c.primary, c.primary_hover, hover),
            Stroke::NONE,
            c.on_primary,
        )
    } else {
        (
            mix(mix(c.button, c.button_hover, hover), c.track, on),
            Stroke::new(1.0, mix(c.divider, c.primary, on * 0.8)),
            mix(c.text, c.text_strong, on),
        )
    };
    painter.circle(center, SIDE / 2.0 - 0.5, fill, stroke);
    if is_icon {
        paint_icon(painter, center, content, 16.0, color);
    } else {
        painter.text(
            center,
            Align2::CENTER_CENTER,
            content,
            FontId::new(14.0, theme::strong_family()),
            color,
        );
    }
    if let Some(dot) = dot {
        painter.circle(
            center + vec2(13.5, 13.5),
            4.5,
            dot,
            Stroke::new(2.0, c.background),
        );
    }
    hand(response, true)
}

/// An item of the side list.
pub struct SideItem {
    pub label: String,
    /// Small colored dot on the right (state of the bee).
    pub dot: Option<Color32>,
}

/// List of names; the selected one sits on a blue pill that glides to the
/// item you click. Returns the clicked item.
pub fn side_list(ui: &mut Ui, id: Id, items: &[SideItem], selected: Option<usize>) -> Option<usize> {
    let c = theme::colors(ui);
    let height = 28.0;
    let width = ui.available_width();
    let origin = ui.cursor().min;
    let mut clicked = None;

    if let Some(index) = selected {
        let y = ui
            .ctx()
            .animate_value_with_time(id.with("pill"), index as f32 * height, SLIDE);
        let pill = Rect::from_min_size(origin + vec2(0.0, y), vec2(width, height));
        ui.painter().rect_filled(pill, CONTROL_RADIUS, c.primary);
    }
    for (index, item) in items.iter().enumerate() {
        let rect = Rect::from_min_size(
            origin + vec2(0.0, index as f32 * height),
            vec2(width, height),
        );
        let response = hand(ui.interact(rect, id.with(index), Sense::click()), true);
        let is_selected = selected == Some(index);
        let on = ui
            .ctx()
            .animate_bool_with_time(id.with(("on", index)), is_selected, SLIDE);
        let hover = hover_fade(ui, &response);
        let painter = ui.painter();
        if !is_selected && hover > 0.0 {
            painter.rect_filled(rect, CONTROL_RADIUS, c.button.gamma_multiply(hover));
        }
        let color = mix(mix(c.text_secondary, c.text, hover), c.on_primary, on);
        let font = if is_selected {
            FontId::new(15.0, theme::strong_family())
        } else {
            FontId::proportional(15.0)
        };
        painter.text(rect.center(), Align2::CENTER_CENTER, &item.label, font, color);
        if let Some(dot) = item.dot {
            painter.circle(
                pos2(rect.right() - 12.0, rect.center().y),
                3.5,
                dot,
                Stroke::new(1.5, mix(c.background, c.primary, on)),
            );
        }
        if response.clicked() {
            clicked = Some(index);
        }
    }
    ui.allocate_exact_size(vec2(width, height * items.len() as f32), Sense::hover());
    clicked
}

// ---------------------------------------------------------------------------
// Pills
// ---------------------------------------------------------------------------

/// Row of outlined pills; the selected one is filled blue, and the fill
/// slides from one pill to the next. Returns `true` when it changed.
pub fn segmented(ui: &mut Ui, id: Id, options: &[&str], selected: &mut usize) -> bool {
    let c = theme::colors(ui);
    let font = FontId::proportional(14.0);
    let height = 30.0;
    let gap = 6.0;
    let widths: Vec<f32> = options
        .iter()
        .map(|text| {
            ui.painter()
                .layout_no_wrap((*text).to_owned(), font.clone(), c.text)
                .size()
                .x
                + 26.0
        })
        .collect();
    let total = widths.iter().sum::<f32>() + gap * (options.len().saturating_sub(1)) as f32;
    let (rect, _) = ui.allocate_exact_size(vec2(total, height), Sense::hover());

    // Rectangle of each pill.
    let mut pills = Vec::with_capacity(options.len());
    let mut x = rect.left();
    for width in &widths {
        pills.push(Rect::from_min_size(pos2(x, rect.top()), vec2(*width, height)));
        x += width + gap;
    }

    let mut changed = false;
    for (index, pill) in pills.iter().enumerate() {
        let response = hand(ui.interact(*pill, id.with(index), Sense::click()), true);
        let hover = hover_fade(ui, &response);
        ui.painter().rect(
            *pill,
            height / 2.0,
            c.button.gamma_multiply(hover),
            Stroke::new(1.0, c.outline),
            StrokeKind::Inside,
        );
        if response.clicked() && *selected != index {
            *selected = index;
            changed = true;
        }
    }
    let Some(last) = options.len().checked_sub(1) else {
        return changed;
    };
    let index = (*selected).min(last);

    // When the selection changes (arrows), bring the pill into view.
    let seen_id = id.with("seen");
    let seen: Option<usize> = ui.data(|d| d.get_temp(seen_id));
    if seen != Some(index) {
        ui.data_mut(|d| d.insert_temp(seen_id, index));
        if seen.is_some() {
            ui.scroll_to_rect(pills[index], None);
        }
    }

    // The blue fill, gliding to the selected pill.
    let left = ui
        .ctx()
        .animate_value_with_time(id.with("x"), pills[index].left(), SLIDE);
    let width = ui
        .ctx()
        .animate_value_with_time(id.with("w"), pills[index].width(), SLIDE);
    let fill = Rect::from_min_size(pos2(left, rect.top()), vec2(width, height));
    ui.painter().rect_filled(fill, height / 2.0, c.primary);

    // Labels on top: white where the fill is.
    for (i, text) in options.iter().enumerate() {
        let on = ui
            .ctx()
            .animate_bool_with_time(id.with(("on", i)), i == index, SLIDE);
        ui.painter().text(
            pills[i].center(),
            Align2::CENTER_CENTER,
            *text,
            font.clone(),
            mix(c.text, c.on_primary, on),
        );
    }
    changed
}

// ---------------------------------------------------------------------------
// Switch
// ---------------------------------------------------------------------------

/// On / off switch: the knob slides and the track turns blue.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let c = theme::colors(ui);
    let (rect, mut response) = ui.allocate_exact_size(vec2(44.0, 24.0), Sense::click());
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
    let hover = hover_fade(ui, &response);
    let painter = ui.painter();
    let track = mix(c.track, c.primary, t);
    let track = mix(track, Color32::WHITE, hover * 0.06);
    painter.rect(
        rect,
        rect.height() / 2.0,
        track,
        Stroke::new(1.0, mix(c.border, c.primary, t)),
        StrokeKind::Inside,
    );
    let radius = 8.0;
    let x = egui::lerp(
        (rect.left() + radius + 4.0)..=(rect.right() - radius - 4.0),
        t,
    );
    let knob = pos2(x, rect.center().y);
    painter.circle_filled(knob, radius, Color32::WHITE);
    // A dot in the middle of the knob, in the track's color.
    painter.circle_filled(knob, 3.5, track);
    hand(response, true)
}

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

/// Small round button with an icon (arrows, refresh…). `accent` = blue.
pub fn round_button(ui: &mut Ui, icon: &str, accent: bool, enabled: bool) -> Response {
    let c = theme::colors(ui);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(SMALL, SMALL), sense);
    let hover = if enabled { hover_fade(ui, &response) } else { 0.0 };
    let painter = ui.painter();
    let (fill, stroke, color) = if accent {
        (
            mix(c.primary, c.primary_hover, hover),
            Stroke::NONE,
            c.on_primary,
        )
    } else {
        (
            mix(c.button, c.button_hover, hover),
            Stroke::new(1.0, c.button_border),
            c.text,
        )
    };
    let alpha = if enabled { 1.0 } else { 0.45 };
    painter.circle(
        rect.center(),
        SMALL / 2.0 - 0.5,
        fill.gamma_multiply(alpha),
        Stroke::new(stroke.width, stroke.color.gamma_multiply(alpha)),
    );
    paint_icon(painter, rect.center(), icon, 11.0, color.gamma_multiply(alpha));
    hand(response, enabled)
}

/// Bottom-bar button: "▶ Start   F1". Blue when it can be used, gray with
/// dimmed text when it can't.
pub fn action_button(
    ui: &mut Ui,
    width: f32,
    icon: &str,
    label: &str,
    key: &str,
    enabled: bool,
) -> Response {
    let c = theme::colors(ui);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(width, SMALL), sense);
    let hover = if enabled { hover_fade(ui, &response) } else { 0.0 };
    let pressed = response.is_pointer_button_down_on();
    let on = ui
        .ctx()
        .animate_bool_with_time(response.id.with("enabled"), enabled, FADE);
    let blue = if pressed {
        c.primary_pressed
    } else {
        mix(c.primary, c.primary_hover, hover)
    };
    let fill = mix(c.button, blue, on);
    let text = mix(c.text_secondary, c.on_primary, on);
    let painter = ui.painter();
    painter.rect_filled(rect, CONTROL_RADIUS, fill);
    paint_icon(painter, pos2(rect.left() + 15.0, rect.center().y), icon, 11.0, text);
    painter.text(
        pos2(rect.left() + 28.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::new(15.0, theme::strong_family()),
        text,
    );
    painter.text(
        pos2(rect.right() - 10.0, rect.center().y),
        Align2::RIGHT_CENTER,
        key,
        FontId::proportional(14.5),
        text,
    );
    hand(response, enabled)
}

// ---------------------------------------------------------------------------
// Bottom bar
// ---------------------------------------------------------------------------

/// Bottom-bar field: bold label on the left, value on the right.
pub fn chip(ui: &mut Ui, width: f32, label: &str, value: &str, value_color: Color32) -> Response {
    let c = theme::colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(width, SMALL), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CONTROL_RADIUS, c.button);
    let label_rect = painter.text(
        pos2(rect.left() + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::new(14.0, theme::strong_family()),
        c.text,
    );
    // The value never runs over the label.
    let clip = Rect::from_x_y_ranges(label_rect.right() + 8.0..=rect.right() - 6.0, rect.y_range());
    painter.with_clip_rect(clip).text(
        pos2(rect.right() - 10.0, rect.center().y),
        Align2::RIGHT_CENTER,
        value,
        FontId::proportional(14.0),
        value_color,
    );
    response
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/// Empty 40 px row card (lighter under the mouse, blue edge when
/// `selected`). Returns its rectangle; the caller draws its content.
pub fn row(ui: &mut Ui, sense: Sense, selected: bool) -> (Rect, Response) {
    let c = theme::colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), sense);
    let hover = hover_fade(ui, &response);
    let on = ui
        .ctx()
        .animate_bool_with_time(response.id.with("selected"), selected, FADE);
    let fill = mix(mix(c.card, c.card_hover, hover), theme::light(c, c.primary), on * 0.6);
    ui.painter().rect(
        rect,
        CONTROL_RADIUS,
        fill,
        Stroke::new(1.0, mix(Color32::TRANSPARENT, c.primary, on)),
        StrokeKind::Inside,
    );
    (rect, response)
}

/// Child area for the controls of a row, laid out right to left.
pub fn row_controls(ui: &mut Ui, rect: Rect) -> Ui {
    // A detached child: the row keeps its height whatever the controls are.
    let mut controls = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(vec2(8.0, 0.0)))
            .layout(Layout::right_to_left(Align::Center)),
    );
    controls.spacing_mut().item_spacing.x = 8.0;
    controls
}

/// Setting row: label (with a "?" showing `help` under the mouse) on the
/// left, controls on the right (`controls`, laid out right to left).
pub fn card_row(ui: &mut Ui, label: &str, help: &str, controls: impl FnOnce(&mut Ui)) {
    let c = theme::colors(ui);
    let (rect, _) = row(ui, Sense::hover(), false);
    let label_rect = ui.painter().text(
        pos2(rect.left() + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.0),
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
    let hover = hover_fade(ui, &response);
    let color = mix(c.text_secondary, c.text, hover);
    let painter = ui.painter();
    painter.circle_filled(center, 7.0, c.button);
    painter.text(
        center,
        Align2::CENTER_CENTER,
        "?",
        FontId::new(10.5, theme::strong_family()),
        color,
    );
    response.on_hover_text(text);
}

/// Tinted uppercase badge: "SYNCED", "RUNNING", "OFF"…
pub fn badge(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let c = theme::colors(ui);
    let font = FontId::new(11.5, theme::strong_family());
    let galley = ui.painter().layout_no_wrap(text.to_uppercase(), font, color);
    let (rect, response) =
        ui.allocate_exact_size(vec2(galley.size().x + 18.0, 20.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, rect.height() / 2.0, theme::light(c, color));
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    response
}

/// Thin bar showing `fraction` (memory used…).
pub fn gauge(ui: &mut Ui, width: f32, segments: &[(f32, Color32)]) {
    let c = theme::colors(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 6.0), Sense::hover());
    theme::paint_bar(ui.painter(), rect, segments, c.track);
}

/// Number box with small up / down arrows on its right ("30 ⌃⌄").
/// Returns +1 or -1 when an arrow is clicked, 0 otherwise.
pub fn stepper(ui: &mut Ui, width: f32, text: &str, can_down: bool, can_up: bool) -> i32 {
    let c = theme::colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
    ui.painter().rect(
        rect,
        CONTROL_RADIUS,
        c.button,
        Stroke::new(1.0, c.button_border),
        StrokeKind::Inside,
    );
    ui.painter().text(
        pos2(rect.left() + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(14.0),
        if can_down || can_up { c.text } else { c.text_secondary },
    );
    let arrows_x = rect.right() - 11.0;
    ui.painter().vline(
        arrows_x - 11.0,
        (rect.top() + 6.0)..=(rect.bottom() - 6.0),
        Stroke::new(1.0, c.button_border),
    );
    let mut step = 0;
    for (up, enabled) in [(true, can_up), (false, can_down)] {
        let center = pos2(arrows_x, rect.center().y + if up { -7.0 } else { 7.0 });
        let area = Rect::from_center_size(center, vec2(22.0, 15.0));
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let arrow = hand(ui.interact(area, response.id.with(up), sense), enabled);
        let hover = if enabled { hover_fade(ui, &arrow) } else { 0.0 };
        let color = if enabled {
            mix(c.text_secondary, c.text_strong, hover)
        } else {
            c.text_secondary.gamma_multiply(0.35)
        };
        paint_icon(ui.painter(), center, if up { icon::UP } else { icon::DOWN }, 8.0, color);
        if arrow.clicked() {
            step = if up { 1 } else { -1 };
        }
    }
    step
}

/// Bordered table: a header row, then rows whose first cell names the row.
/// `weights` gives the relative width of each column.
pub fn table(ui: &mut Ui, weights: &[f32], header: &[&str], rows: &[Vec<(String, Color32)>]) {
    let c = theme::colors(ui);
    let header_height = 32.0;
    let row_height = 34.0;
    let height = header_height + row_height * rows.len() as f32;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter();
    let line = Stroke::new(1.0, c.divider);
    painter.rect(rect, CONTROL_RADIUS, c.card, line, StrokeKind::Inside);

    // Left edge of each column, and the right edge of the last one.
    let total: f32 = weights.iter().sum();
    let mut edges = vec![rect.left()];
    for weight in weights {
        let last = edges[edges.len() - 1];
        edges.push(last + rect.width() * weight / total);
    }
    for x in &edges[1..edges.len() - 1] {
        painter.vline(*x, rect.y_range(), line);
    }
    for i in 0..rows.len() {
        painter.hline(rect.x_range(), rect.top() + header_height + row_height * i as f32, line);
    }
    let cell = |column: usize, top: f32, height: f32, text: &str, font: FontId, color: Color32| {
        let clip = Rect::from_min_max(
            pos2(edges[column], top),
            pos2(edges[column + 1] - 6.0, top + height),
        );
        painter.with_clip_rect(clip).text(
            pos2(edges[column] + 12.0, top + height / 2.0),
            Align2::LEFT_CENTER,
            text,
            font,
            color,
        );
    };
    for (column, title) in header.iter().enumerate().take(weights.len()) {
        cell(
            column,
            rect.top(),
            header_height,
            title,
            FontId::new(12.5, theme::strong_family()),
            c.text_strong,
        );
    }
    for (i, row) in rows.iter().enumerate() {
        let top = rect.top() + header_height + row_height * i as f32;
        for (column, (text, color)) in row.iter().enumerate().take(weights.len()) {
            cell(column, top, row_height, text, FontId::proportional(13.5), *color);
        }
    }
}
