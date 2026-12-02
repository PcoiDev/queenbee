//! Simple list with column headers: rounded box, one line per item,
//! click to select, double-click to open.

use eframe::egui::{self, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::theme::{self, BOX_RADIUS};

const HEADER_HEIGHT: f32 = 32.0;
const ROW_HEIGHT: f32 = 32.0;
/// Space between the box border and the rows.
const INSET: f32 = 4.0;
/// Space between a cell border and its text.
const CELL_PADDING: f32 = 10.0;

/// A column: title and relative width (a column with weight 2 is twice as
/// wide as a column with weight 1).
pub struct Column {
    pub title: &'static str,
    pub weight: f32,
}

/// How a cell's text is colored.
#[derive(Clone, Copy)]
pub enum Tone {
    Normal,
    Secondary,
    Error,
}

/// One cell: text and its tone.
pub struct Cell {
    pub text: String,
    pub tone: Tone,
}

impl Cell {
    pub fn new(text: impl Into<String>) -> Self {
        Self::toned(text, Tone::Normal)
    }

    pub fn toned(text: impl Into<String>, tone: Tone) -> Self {
        Self {
            text: text.into(),
            tone,
        }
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

    // Header: gray titles and a thin line below.
    let header = Rect::from_min_size(inner.min, vec2(inner.width(), HEADER_HEIGHT));
    for (index, column) in columns.iter().enumerate() {
        theme::cell_text(
            ui,
            cell(index, header.y_range()),
            column.title,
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
            egui::Align2::CENTER_CENTER,
            empty_text,
            egui::FontId::proportional(13.0),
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

        // Selected = blue, hovered = lighter; drawn slightly inset and rounded.
        let highlight = row_rect.shrink2(vec2(0.0, 1.0));
        if selected == Some(row_index) {
            painter.rect_filled(highlight, 5.0, c.row_selected);
        } else if row_response.hovered() {
            painter.rect_filled(highlight, 5.0, c.row_hover);
        }

        for (index, value) in row.iter().enumerate().take(columns.len()) {
            let color = match value.tone {
                Tone::Normal => c.text,
                Tone::Secondary => c.text_secondary,
                Tone::Error => c.error,
            };
            theme::cell_text(ui, cell(index, row_rect.y_range()), &value.text, color);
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
