//! Animated controls: tabs, sidebar, segmented pills, toggles, round icon
//! buttons, cards, the big Start / Pause / Stop buttons…
//!
//! Every animation is a value going smoothly from 0 to 1 (`animate_bool…`)
//! or to a new position (`animate_value…`): egui remembers it between
//! frames and redraws until it arrives.

use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, FontId, Id, Layout, Rect, Response, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, emath::easing, pos2, vec2,
};

use crate::theme::{self, CONTROL_RADIUS, mix};

/// Length of hover / selection fades, in seconds.
const FADE: f32 = 0.12;
/// Length of moving highlights and toggles, in seconds.
const SLIDE: f32 = 0.22;

/// Icons of the Windows icon font (Segoe Fluent Icons / MDL2 Assets).
pub mod icon {
    pub const HIVE: &str = "\u{E80F}"; // Home
    pub const BEE: &str = "\u{E77B}"; // Contact
    pub const MACRO: &str = "\u{E945}"; // LightningBolt
    pub const SYSTEM: &str = "\u{E713}"; // Settings
    pub const ADD: &str = "\u{E710}";
    pub const PLAY: &str = "\u{E768}";
    pub const PAUSE: &str = "\u{E769}";
    pub const STOP: &str = "\u{E71A}";
    pub const LEFT: &str = "\u{E76B}";
    pub const RIGHT: &str = "\u{E76C}";
    pub const SEARCH: &str = "\u{E721}";
    pub const WINDOW: &str = "\u{E8A7}"; // OpenInNewWindow
    pub const FOLDER: &str = "\u{E8B7}";
    pub const REFRESH: &str = "\u{E72C}";
}

/// Draws `icon` centered at `center`.
pub fn paint_icon(painter: &egui::Painter, center: egui::Pos2, icon: &str, size: f32, color: Color32) {
    painter.text(center, Align2::CENTER_CENTER, icon, theme::icon_font(size), color);
}

fn hover_fade(ui: &Ui, response: &Response) -> f32 {
    ui.ctx()
        .animate_bool_with_time(response.id.with("hover"), response.hovered(), FADE)
}

// ---------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------

/// Top tab: icon + label. The selected one sits on a raised card.
pub fn tab(ui: &mut Ui, icon: &str, label: &str, selected: bool) -> Response {
    let c = theme::colors(ui);
    let font = FontId::proportional(14.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, c.text);
    let size = vec2(galley.size().x + 50.0, 36.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    let on = ui
        .ctx()
        .animate_bool_with_time(response.id.with("on"), selected, FADE);
    let hover = hover_fade(ui, &response);
    let painter = ui.painter();
    let fill = mix(
        mix(c.background, c.card_hover, hover * 0.6),
        c.card,
        on,
    );
    painter.rect(
        rect,
        CONTROL_RADIUS,
        fill,
        Stroke::new(1.0, mix(Color32::TRANSPARENT, c.border, on)),
        StrokeKind::Inside,
    );
    let color = mix(c.text_secondary, c.text, on.max(hover));
    paint_icon(painter, pos2(rect.left() + 20.0, rect.center().y), icon, 15.0, color);
    painter.galley(
        pos2(rect.left() + 36.0, rect.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
    response
}

// ---------------------------------------------------------------------------
// Sidebar
// ---------------------------------------------------------------------------

/// An item of the sidebar.
pub struct SideItem {
    pub label: String,
    /// Small colored dot on the right (state of the bee).
    pub dot: Option<Color32>,
}

/// Vertical list where the selected item is a blue pill that glides to the
/// item you click. Returns the clicked item.
pub fn sidebar(ui: &mut Ui, id: Id, items: &[SideItem], selected: Option<usize>) -> Option<usize> {
    let c = theme::colors(ui);
    let item_height = 32.0;
    let gap = 4.0;
    let width = ui.available_width();
    let top = ui.cursor().top();
    let mut clicked = None;

    // Where the pill is now, sliding towards the selected item.
    if let Some(index) = selected {
        let target = index as f32 * (item_height + gap);
        let y = ui
            .ctx()
            .animate_value_with_time(id.with("pill"), target, SLIDE);
        let pill = Rect::from_min_size(pos2(ui.cursor().left(), top + y), vec2(width, item_height));
        ui.painter().rect_filled(pill, CONTROL_RADIUS, c.primary);
    }

    for (index, item) in items.iter().enumerate() {
        let (rect, response) = ui.allocate_exact_size(vec2(width, item_height), Sense::click());
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        let is_selected = selected == Some(index);
        let on = ui
            .ctx()
            .animate_bool_with_time(response.id.with("on"), is_selected, SLIDE);
        let hover = hover_fade(ui, &response);
        let painter = ui.painter();
        if !is_selected && hover > 0.0 {
            painter.rect_filled(rect, CONTROL_RADIUS, c.card.gamma_multiply(hover));
        }
        let color = mix(mix(c.text_secondary, c.text, hover), c.on_primary, on);
        painter.text(
            pos2(rect.center().x, rect.center().y),
            Align2::CENTER_CENTER,
            &item.label,
            FontId::proportional(14.0),
            color,
        );
        if let Some(dot) = item.dot {
            painter.circle_filled(pos2(rect.right() - 14.0, rect.center().y), 3.5, dot);
        }
        if response.clicked() {
            clicked = Some(index);
        }
        ui.add_space(gap - ui.spacing().item_spacing.y);
    }
    clicked
}

// ---------------------------------------------------------------------------
// Segmented pills
// ---------------------------------------------------------------------------

/// Row of outlined pills; the selected one is filled blue, and the fill
/// slides from one pill to the next. Returns `true` when it changed.
pub fn segmented(ui: &mut Ui, id: Id, options: &[&str], selected: &mut usize) -> bool {
    let c = theme::colors(ui);
    let font = FontId::proportional(13.0);
    let height = 28.0;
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

    // Position of each pill.
    let mut lefts = Vec::with_capacity(options.len());
    let mut x = rect.left();
    for width in &widths {
        lefts.push(x);
        x += width + gap;
    }

    let mut changed = false;
    for index in 0..options.len() {
        let pill = Rect::from_min_size(pos2(lefts[index], rect.top()), vec2(widths[index], height));
        let response = ui
            .interact(pill, id.with(index), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let hover = hover_fade(ui, &response);
        ui.painter().rect(
            pill,
            height / 2.0,
            c.card_hover.gamma_multiply(hover),
            Stroke::new(1.0, c.border),
            StrokeKind::Inside,
        );
        if response.clicked() && *selected != index {
            *selected = index;
            changed = true;
        }
    }

    // The blue fill, gliding to the selected pill.
    let index = (*selected).min(options.len().saturating_sub(1));
    if !options.is_empty() {
        let left = ui
            .ctx()
            .animate_value_with_time(id.with("x"), lefts[index], SLIDE);
        let width = ui
            .ctx()
            .animate_value_with_time(id.with("w"), widths[index], SLIDE);
        let fill = Rect::from_min_size(pos2(left, rect.top()), vec2(width, height));
        ui.painter().rect_filled(fill, height / 2.0, c.primary);
    }

    // Labels on top: white where the fill is.
    for (i, text) in options.iter().enumerate() {
        let center = pos2(lefts[i] + widths[i] / 2.0, rect.center().y);
        let on = ui
            .ctx()
            .animate_bool_with_time(id.with(("on", i)), i == index, SLIDE);
        ui.painter().text(
            center,
            Align2::CENTER_CENTER,
            *text,
            font.clone(),
            mix(c.text_secondary, c.on_primary, on),
        );
    }
    changed
}

// ---------------------------------------------------------------------------
// Toggle
// ---------------------------------------------------------------------------

/// On / off switch: the knob slides and the track turns blue.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let c = theme::colors(ui);
    let (rect, mut response) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    let response_hover = response.hovered();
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
    let hover = ui
        .ctx()
        .animate_bool_with_time(response.id.with("hover"), response_hover, FADE);
    let painter = ui.painter();
    let track = mix(c.track, c.primary, t);
    let track = mix(track, Color32::WHITE, hover * 0.06);
    painter.rect_filled(rect, rect.height() / 2.0, track);
    let radius = 7.5;
    let x = egui::lerp(
        (rect.left() + radius + 3.5)..=(rect.right() - radius - 3.5),
        t,
    );
    let knob = pos2(x, rect.center().y);
    painter.circle_filled(knob, radius, Color32::WHITE);
    // A dark dot in the knob when off (like a power ring).
    painter.circle_filled(knob, 2.5 * (1.0 - t), track);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

/// Round button with an icon (search, arrows, add…). `accent` = blue.
pub fn round_button(ui: &mut Ui, icon: &str, accent: bool, enabled: bool) -> Response {
    let c = theme::colors(ui);
    let size = 28.0;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), sense);
    let hover = if enabled { hover_fade(ui, &response) } else { 0.0 };
    let painter = ui.painter();
    let (fill, stroke, color) = if accent {
        (mix(c.primary, c.primary_hover, hover), Stroke::NONE, c.on_primary)
    } else {
        (
            mix(c.button, c.button_hover, hover),
            Stroke::new(1.0, c.button_border),
            c.text,
        )
    };
    let alpha = if enabled { 1.0 } else { 0.4 };
    painter.circle(
        rect.center(),
        size / 2.0 - 0.5,
        fill.gamma_multiply(alpha),
        stroke,
    );
    paint_icon(painter, rect.center(), icon, 12.0, color.gamma_multiply(alpha));
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

/// Big bottom-bar button: "▶ Start   F1". Blue when enabled, gray when not.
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
    let (rect, response) = ui.allocate_exact_size(vec2(width, 34.0), sense);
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
    let fill = mix(c.card, blue, on);
    let text = mix(c.text_secondary, c.on_primary, on);
    let painter = ui.painter();
    painter.rect_filled(rect, CONTROL_RADIUS, fill);
    paint_icon(painter, pos2(rect.left() + 18.0, rect.center().y), icon, 13.0, text);
    painter.text(
        pos2(rect.left() + 34.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::new(15.0, theme::strong_family()),
        text,
    );
    painter.text(
        pos2(rect.right() - 12.0, rect.center().y),
        Align2::RIGHT_CENTER,
        key,
        FontId::new(14.0, theme::strong_family()),
        text,
    );
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

// ---------------------------------------------------------------------------
// Cards
// ---------------------------------------------------------------------------

/// Bottom-bar panel: bold label on the left, value on the right, then
/// optional small controls (`extra`, drawn right to left).
pub fn chip(
    ui: &mut Ui,
    width: f32,
    label: &str,
    value: &str,
    value_color: Option<Color32>,
    extra: impl FnOnce(&mut Ui),
) {
    let c = theme::colors(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    ui.painter().rect_filled(rect, CONTROL_RADIUS, c.card);
    ui.painter().text(
        pos2(rect.left() + 12.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::new(14.0, theme::strong_family()),
        c.text,
    );
    let inner = rect.shrink2(vec2(4.0, 3.0));
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::right_to_left(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            extra(ui);
            ui.add_space(6.0);
            let label = egui::Label::new(
                egui::RichText::new(value)
                    .size(13.5)
                    .color(value_color.unwrap_or(c.text_secondary)),
            )
            .truncate();
            ui.add(label);
        },
    );
}

/// Settings row: rounded card with a label (and gray detail) on the left
/// and controls on the right (`controls`, laid out right to left).
pub fn card_row(ui: &mut Ui, label: &str, detail: &str, controls: impl FnOnce(&mut Ui)) {
    let c = theme::colors(ui);
    let height = if detail.is_empty() { 42.0 } else { 52.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let hover = hover_fade(ui, &response);
    let painter = ui.painter();
    painter.rect_filled(rect, CONTROL_RADIUS, mix(c.card, c.card_hover, hover));
    let text_y = if detail.is_empty() {
        rect.center().y
    } else {
        rect.center().y - 8.0
    };
    painter.text(
        pos2(rect.left() + 14.0, text_y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.0),
        c.text,
    );
    if !detail.is_empty() {
        painter.text(
            pos2(rect.left() + 14.0, rect.center().y + 9.0),
            Align2::LEFT_CENTER,
            detail,
            FontId::proportional(12.0),
            c.text_secondary,
        );
    }
    // A detached child: the row keeps its height whatever the controls are.
    let mut controls_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(vec2(12.0, 0.0)))
            .layout(Layout::right_to_left(Align::Center)),
    );
    controls(&mut controls_ui);
}

/// Small title above a group of cards.
pub fn section(ui: &mut Ui, title: &str) {
    let c = theme::colors(ui);
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new(title.to_uppercase())
            .size(11.5)
            .color(c.text_secondary),
    );
}

/// Colored badge with a dot: "● Running".
pub fn paint_badge(painter: &egui::Painter, left_center: egui::Pos2, text: &str, color: Color32) -> f32 {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(12.5), color);
    let pill = Rect::from_min_size(
        pos2(left_center.x, left_center.y - 11.0),
        vec2(galley.size().x + 30.0, 22.0),
    );
    painter.rect_filled(pill, 11.0, color.gamma_multiply(0.16));
    painter.circle_filled(pos2(pill.left() + 12.0, left_center.y), 3.5, color);
    let width = pill.width();
    painter.galley(
        pos2(pill.left() + 21.0, left_center.y - galley.size().y / 2.0),
        galley,
        color,
    );
    width
}

/// Summary tile: small title, big value, gray detail, optional bar.
pub fn stat_tile(
    ui: &mut Ui,
    width: f32,
    title: &str,
    value: &str,
    detail: &str,
    bar: Option<&[(f32, Color32)]>,
) -> Response {
    let c = theme::colors(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 88.0), Sense::hover());
    let hover = hover_fade(ui, &response);
    let painter = ui.painter();
    painter.rect_filled(rect, CONTROL_RADIUS, mix(c.card, c.card_hover, hover));
    let left = rect.left() + 14.0;
    painter.text(
        pos2(left, rect.top() + 18.0),
        Align2::LEFT_CENTER,
        title.to_uppercase(),
        FontId::proportional(11.0),
        c.text_secondary,
    );
    painter.text(
        pos2(left, rect.top() + 41.0),
        Align2::LEFT_CENTER,
        value,
        FontId::new(19.0, theme::strong_family()),
        c.text,
    );
    painter.with_clip_rect(rect.shrink(4.0)).text(
        pos2(left, rect.top() + 63.0),
        Align2::LEFT_CENTER,
        detail,
        FontId::proportional(11.5),
        c.text_secondary,
    );
    if let Some(segments) = bar {
        let track = Rect::from_min_size(pos2(left, rect.bottom() - 13.0), vec2(width - 28.0, 5.0));
        theme::paint_bar(painter, track, segments, c.track);
    }
    response
}

/// Slider: a rounded track filled in blue up to the value, and a white
/// knob that grows a little under the mouse. Click or drag anywhere on it.
/// Returns `true` when the value changed.
pub fn slider(
    ui: &mut Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    step: f32,
    width: f32,
) -> bool {
    let c = theme::colors(ui);
    let (min, max) = (*range.start(), *range.end());
    let (rect, response) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click_and_drag());
    let knob_radius = 8.0;
    let left = rect.left() + knob_radius;
    let right = rect.right() - knob_radius;

    let mut changed = false;
    if let Some(pointer) = response.interact_pointer_pos() {
        let t = ((pointer.x - left) / (right - left)).clamp(0.0, 1.0);
        let new = ((min + t * (max - min)) / step).round() * step;
        let new = new.clamp(min, max);
        if new != *value {
            *value = new;
            changed = true;
        }
    }

    let target = if max > min {
        ((*value - min) / (max - min)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    // While dragging, follow the mouse exactly; otherwise glide.
    let t = if response.dragged() {
        target
    } else {
        ui.ctx()
            .animate_value_with_time(response.id.with("t"), target, 0.15)
    };
    let hover = hover_fade(ui, &response).max(if response.dragged() { 1.0 } else { 0.0 });
    let track = Rect::from_min_max(
        pos2(left, rect.center().y - 3.0),
        pos2(right, rect.center().y + 3.0),
    );
    let painter = ui.painter();
    theme::paint_bar(painter, track, &[(t, c.primary)], c.track);
    let knob = pos2(egui::lerp(left..=right, t), rect.center().y);
    painter.circle(
        knob,
        knob_radius + hover * 1.5,
        Color32::WHITE,
        Stroke::new(2.0, c.primary),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    changed
}
