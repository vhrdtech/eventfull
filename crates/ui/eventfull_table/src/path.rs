//! The rows and columns a path over the window touches (TBL-7): for a host whose tool draws over its whole window.

use std::collections::BTreeSet;

use egui::Pos2;
use eventfull_core::ItemRef;
use eventfull_time::TickSpan;
use eventfull_view::shape::{ShapeKind, meets_rect};
use eventfull_view::table::Column;

use crate::EventTableView;
use crate::rows::EventRows;

/// The most rows a [TablePath] names; the rest are counted.
pub const PATH_ROWS_MAX: usize = 200;

/// What a path touches of a table as last drawn (TBL-7).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TablePath {
    /// The names of the columns touched, from the left.
    pub columns: Vec<String>,
    /// The rows touched, from the top, at most [PATH_ROWS_MAX].
    pub rows: Vec<PathRow>,
    /// The rows touched past those.
    pub rows_left_out: usize,
}

/// A row a path touches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathRow {
    /// Its event.
    pub item: ItemRef,
    /// Its start and end on the table's clock.
    pub span: TickSpan,
    /// Its start as the table writes it.
    pub time: String,
    /// Its cells as the table writes them, one for each of [TablePath::columns].
    pub cells: Vec<String>,
}

impl TablePath {
    /// Whether the path touches no cell.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

impl EventTableView {
    /// The rows and columns a drag of the `kind` tool through `path`, in window points, touches (TBL-7).
    ///
    /// A cell counts where its part on screen is touched: a stroke by its line, a rectangle and a lasso by what they
    /// hold. A rectangle's corners are the path's first and last points. The answer is for the table as last drawn;
    /// its column heads are no cells, so a path over them alone touches nothing.
    pub fn under_path(&self, kind: ShapeKind, path: &[Pos2]) -> TablePath {
        let mut out = TablePath::default();
        let Some(table) = self.rows.as_ref().map(EventRows::table) else {
            return out;
        };
        let points = outline(kind, path);
        let point = |p: Pos2| [f64::from(p.x), f64::from(p.y)];
        let mut touched: Vec<_> = self.cells.drawn.iter().filter(|c| c.rect.is_positive()).collect();
        touched.retain(|c| meets_rect(&points, kind.closed(), point(c.rect.min), point(c.rect.max)));
        touched.sort_by(|a, b| a.rect.left().total_cmp(&b.rect.left()));
        let mut columns: Vec<Column> = Vec::new();
        for c in &touched {
            if !columns.contains(&c.column) {
                columns.push(c.column);
            }
        }
        out.columns = columns.iter().map(|&c| table.head(c).map_or_else(String::new, |h| h.name.to_owned())).collect();
        touched.sort_by(|a, b| a.rect.top().total_cmp(&b.rect.top()));
        let mut seen = BTreeSet::new();
        for r in touched.iter().map(|c| c.row).filter(|r| seen.insert(*r)) {
            let Some(row) = table.row(r) else { continue };
            if out.rows.len() == PATH_ROWS_MAX {
                out.rows_left_out += 1;
                continue;
            }
            let text = |column: Column| {
                let mut s = String::new();
                table.cell(r, column, &mut s);
                s
            };
            out.rows.push(PathRow {
                item: row.item,
                span: row.span,
                time: text(Column::Start),
                cells: columns.iter().map(|&c| text(c)).collect(),
            });
        }
        out
    }
}

/// The outline a `kind` tool draws through `path`; empty where a point is none on the screen.
fn outline(kind: ShapeKind, path: &[Pos2]) -> Vec<[f64; 2]> {
    if path.iter().any(|p| !p.is_finite()) {
        return Vec::new();
    }
    let point = |x: f32, y: f32| [f64::from(x), f64::from(y)];
    match (kind, path) {
        (ShapeKind::Rect, [a, .., b]) => vec![point(a.x, a.y), point(b.x, a.y), point(b.x, b.y), point(a.x, b.y)],
        _ => path.iter().map(|p| point(p.x, p.y)).collect(),
    }
}
