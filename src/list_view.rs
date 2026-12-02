//! Simple list with column headers: rounded box, one line per item,
//! click to select, double-click to open.
//!
//! A cell can be plain text (with an optional gray second line), a colored
//! badge ("● Running"), or a small gauge ("1.4 / 4 GB" with a bar).

use eframe::egui::{
    self, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

use crate::theme::{self, BOX_RADIUS, Colors};

const HEADER_HEIGHT: f32 = 34.0;
const ROW_HEIGHT: f32 = 48.0;
/// Space between the box border and the rows.
const INSET: f32 = 4.0;
/// Space between a cell border and its text.
const CELL_PADDING: f32 = 12.0;

/// A column: title and relative width (a column with weight 2 is twice as
/// wide as a column with weight 1).
pub struct Column {
    pub title: &'static str,
    pub weight: f32,
}

/// Color of a cell's text, badge or gauge.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Secondary,
    Accent,
    Good,
    Warning,
    Error,
}

impl Tone {
    fn color(self, c: &Colors) -> Color32 {
        match self {
            Tone::Normal => c.text,
            Tone::Secondary => c.text_secondary,
            Tone::Accent => c.primary,
            Tone::Good => c.success,
            Tone::Warning => c.warning,
            Tone::Error => c.error,
        }
    }
}

/// How a cell is drawn.
pub enum Kind {
    Text,
    /// Rounded colored label with a dot.
    Badge,
    /// Text above a bar filled to this fraction (0 to 1).
    Gauge(f32),
}

/// One cell.
pub struct Cell {
    pub text: String,
    pub tone: Tone,
    pub kind: Kind,
    /// Gray second line under the text.
    pub detail: Option<String>,
    /// Bold text (first column).
    pub strong: bool,
}

impl Cell {
    pub fn new(text: impl Into<String>) -> Self {
        Self::toned(text, Tone::Normal)
    }

    pub fn toned(text: impl Into<String>, tone: Tone) -> Self {
        Self {
            text: text.into(),
            tone,
            kind: Kind::Text,
            detail: None,
            strong: false,
        }
    }

    pub fn badge(text: impl Into<String>, tone: Tone) -> Self {
        Self {
            kind: Kind::Badge,
            ..Self::toned(text, tone)
        }
    }

    pub fn gauge(text: impl Into<String>, fraction: f32, tone: Tone) -> Self {
        Self {
            kind: Kind::Gauge(fraction.clamp(0.0, 1.0)),
            ..Self::toned(text, tone)
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        self.detail = (!detail.is_empty()).then_some(detail);
        self
    }

    pub fn strong(mut self) -> Self {
        self.strong = true;
        self
    }
}

/// What the user did with the list during this frame.
#[derive(Default)]
pub struct ListResponse {
    pub clicked: Option<usize>,
    pub double_clicked: Option<usize>,
}

/// Draws the list. `selected` is the highlighted row; `min_rows` keeps the
/// box from collapsing when there are few items; `empty_text` is shown when
/// there are none.
pub fn show(
    ui: &mut Ui,
    id_salt: &str,
    columns: &[Column],
    rows: &[Vec<Cell>],
    selected: Option<usize>,
    min_rows: usize,
    empty_text: &str,
) -> ListResponse {
    let c = theme::colors(ui);
    let mut response = ListResponse::default();

    let visible_rows = rows.len().max(min_rows) as f32;
    let size = vec2(
        ui.available_width(),
        HEADER_HEIGHT + ROW_HEIGHT * visible_rows + 2.0 * INSET,
    );
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        BOX_RADIUS,
        c.surface,
        Stroke::new(1.0, c.border),
        StrokeKind::Inside,
    );
    let inner = rect.shrink(INSET);

    // X position of each column border, computed from the weights.
    let total_weight: f32 = columns.iter().map(|column| column.weight).sum();
    let mut edges = vec![inner.left()];
    for column in columns {
        let last = *edges.last().unwrap();
        edges.push(last + inner.width() * column.weight / total_weight);
    }
    let cell = |index: usize, y: egui::Rangef| {
        Rect::from_x_y_ranges(edges[index]..=edges[index + 1], y).shrink2(vec2(CELL_PADDING, 0.0))
    };

    // Header: small gray titles and a thin line below.
    let header = Rect::from_min_size(inner.min, vec2(inner.width(), HEADER_HEIGHT));
    for (index, column) in columns.iter().enumerate() {
        let area = cell(index, header.y_range());
        painter.with_clip_rect(area).text(
            pos2(area.left(), area.center().y),
            Align2::LEFT_CENTER,
            column.title.to_uppercase(),
            FontId::proportional(11.0),
            c.text_secondary,
        );
    }
    painter.hline(
        rect.shrink(1.0).x_range(),
        header.bottom(),
        Stroke::new(1.0, c.divider),
    );

    if rows.is_empty() {
        let body = Rect::from_min_max(pos2(inner.left(), header.bottom()), inner.max);
        painter.text(
            body.center(),
            Align2::CENTER_CENTER,
            empty_text,
            FontId::proportional(13.0),
            c.text_secondary,
        );
    }

    for (row_index, row) in rows.iter().enumerate() {
        let top = header.bottom() + ROW_HEIGHT * row_index as f32;
        let row_rect =
            Rect::from_min_size(pos2(inner.left(), top), vec2(inner.width(), ROW_HEIGHT));
        let row_response = ui.interact(
            row_rect,
            ui.make_persistent_id((id_salt, row_index)),
            Sense::click(),
        );

        // Thin line between rows.
        if row_index > 0 {
            painter.hline(
                row_rect.shrink2(vec2(8.0, 0.0)).x_range(),
                top,
                Stroke::new(1.0, c.divider),
            );
        }
        // Selected = tinted with a blue mark on the left; hovered = lighter.
        let highlight = row_rect.shrink2(vec2(0.0, 2.0));
        if selected == Some(row_index) {
            painter.rect_filled(highlight, 6.0, c.row_selected);
            let mark = Rect::from_min_size(
                pos2(highlight.left() + 3.0, highlight.center().y - 9.0),
                vec2(3.0, 18.0),
            );
            painter.rect_filled(mark, 2.0, c.primary);
        } else if row_response.hovered() {
            painter.rect_filled(highlight, 6.0, c.row_hover);
        }

        for (index, value) in row.iter().enumerate().take(columns.len()) {
            draw_cell(ui, c, cell(index, row_rect.y_range()), value);
        }

        if row_response.clicked() {
            response.clicked = Some(row_index);
        }
        if row_response.double_clicked() {
            response.double_clicked = Some(row_index);
        }
    }
    response
}

fn draw_cell(ui: &Ui, c: &Colors, area: Rect, cell: &Cell) {
    let painter = ui.painter().with_clip_rect(area);
    let color = cell.tone.color(c);
    let font = if cell.strong {
        FontId::new(13.5, theme::strong_family())
    } else {
        FontId::proportional(13.0)
    };
    let middle = area.center().y;

    match cell.kind {
        Kind::Text => {
            let y = if cell.detail.is_some() {
                middle - 8.0
            } else {
                middle
            };
            painter.text(
                pos2(area.left(), y),
                Align2::LEFT_CENTER,
                &cell.text,
                font,
                color,
            );
            if let Some(detail) = &cell.detail {
                painter.text(
                    pos2(area.left(), middle + 9.0),
                    Align2::LEFT_CENTER,
                    detail,
                    FontId::proportional(11.5),
                    c.text_secondary,
                );
            }
        }
        Kind::Badge => {
            let galley =
                painter.layout_no_wrap(cell.text.clone(), FontId::proportional(12.0), color);
            let pill = Rect::from_min_size(
                pos2(area.left(), middle - 11.0),
                vec2(galley.size().x + 30.0, 22.0),
            );
            painter.rect_filled(pill, 11.0, color.gamma_multiply(0.16));
            painter.circle_filled(pos2(pill.left() + 12.0, middle), 3.5, color);
            painter.galley(
                pos2(pill.left() + 21.0, middle - galley.size().y / 2.0),
                galley,
                color,
            );
        }
        Kind::Gauge(fraction) => {
            painter.text(
                pos2(area.left(), middle - 7.0),
                Align2::LEFT_CENTER,
                &cell.text,
                FontId::proportional(12.5),
                c.text,
            );
            let track = Rect::from_min_size(
                pos2(area.left(), middle + 8.0),
                vec2(area.width().min(150.0), 5.0),
            );
            theme::paint_bar(&painter, track, &[(fraction, color)], c.track);
        }
    }
}
