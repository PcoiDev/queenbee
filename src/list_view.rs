//! "Details" list, like the Windows Explorer or a tkinter Treeview:
//! white box, column headers, one line per item, click to select,
//! double-click to open.

use eframe::egui::{self, Color32, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::theme::{self, color};

const HEADER_HEIGHT: f32 = 24.0;
const ROW_HEIGHT: f32 = 22.0;
/// Space between a cell border and its text.
const CELL_PADDING: f32 = 6.0;

/// A column: title and relative width (a column with weight 2 is twice as
/// wide as a column with weight 1).
pub struct Column {
    pub title: &'static str,
    pub weight: f32,
}

/// One cell: text and its color.
pub struct Cell {
    pub text: String,
    pub color: Color32,
}

impl Cell {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            color: color::TEXT,
        }
    }

    pub fn colored(text: impl Into<String>, color: Color32) -> Self {
        Self {
            text: text.into(),
            color,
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
    let mut response = ListResponse::default();

    let visible_rows = rows.len().max(min_rows) as f32;
    let size = vec2(
        ui.available_width(),
        HEADER_HEIGHT + ROW_HEIGHT * visible_rows + 2.0,
    );
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, color::WINDOW);
    let inner = rect.shrink(1.0);

    // X position of each column border, computed from the weights.
    let total_weight: f32 = columns.iter().map(|c| c.weight).sum();
    let mut edges = vec![inner.left()];
    for column in columns {
        let last = *edges.last().unwrap();
        edges.push(last + inner.width() * column.weight / total_weight);
    }
    let cell = |index: usize, y: egui::Rangef| {
        Rect::from_x_y_ranges(edges[index]..=edges[index + 1], y).shrink2(vec2(CELL_PADDING, 0.0))
    };

    // Header: titles in blue-gray, thin vertical dividers.
    let header = Rect::from_min_size(inner.min, vec2(inner.width(), HEADER_HEIGHT));
    let divider = Stroke::new(1.0, color::HEADER_DIVIDER);
    for (index, column) in columns.iter().enumerate() {
        theme::cell_text(
            ui,
            cell(index, header.y_range()),
            column.title,
            color::HEADER_TEXT,
        );
        painter.vline(edges[index + 1] - 1.0, header.y_range(), divider);
    }
    painter.hline(header.x_range(), header.bottom(), divider);

    if rows.is_empty() {
        let body = Rect::from_min_max(pos2(inner.left(), header.bottom()), inner.max);
        painter.text(
            body.center(),
            egui::Align2::CENTER_CENTER,
            empty_text,
            egui::FontId::proportional(12.0),
            color::GRAY_TEXT,
        );
    }

    for (row_index, row) in rows.iter().enumerate() {
        let top = header.bottom() + 1.0 + ROW_HEIGHT * row_index as f32;
        let row_rect =
            Rect::from_min_size(pos2(inner.left(), top), vec2(inner.width(), ROW_HEIGHT));
        let row_response = ui.interact(
            row_rect,
            ui.make_persistent_id((id_salt, row_index)),
            Sense::click(),
        );

        // Selected = blue with a border, hovered = lighter blue.
        if selected == Some(row_index) {
            painter.rect(
                row_rect,
                0.0,
                color::ROW_SELECTED,
                Stroke::new(1.0, color::ROW_SELECTED_BORDER),
                StrokeKind::Inside,
            );
        } else if row_response.hovered() {
            painter.rect_filled(row_rect, 0.0, color::ROW_HOT);
        }

        for (index, value) in row.iter().enumerate().take(columns.len()) {
            theme::cell_text(
                ui,
                cell(index, row_rect.y_range()),
                &value.text,
                value.color,
            );
        }

        if row_response.clicked() {
            response.clicked = Some(row_index);
        }
        if row_response.double_clicked() {
            response.double_clicked = Some(row_index);
        }
    }

    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, color::LIST_BORDER),
        StrokeKind::Inside,
    );
    response
}
