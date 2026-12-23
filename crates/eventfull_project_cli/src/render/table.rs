//! Rows in aligned columns.

use std::fmt::Write as _;

use vc_ui::{Paint, visible_width};

/// Rows under their heads. A head that starts with `>` is of a column aligned to the right.
pub(crate) struct Table {
    heads: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl Table {
    /// The columns of `heads`, split at spaces; `_` stands for a space in one.
    pub(crate) fn new(heads: &str) -> Self {
        Self {
            heads: heads.split(' ').map(|h| h.replace('_', " ")).collect(),
            rows: Vec::new(),
        }
    }

    pub(crate) fn row(&mut self, cells: impl IntoIterator<Item = String>) {
        self.rows.push(cells.into_iter().collect());
    }

    /// The table with a column more, headed `head`.
    pub(crate) fn column(&mut self, head: &str) {
        self.heads.push(head.to_owned());
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Writes the rows, the heads before them with `head`. `widths` holds the columns' widths from one page to the next.
    pub(crate) fn write(&self, out: &mut String, paint: Paint, head: bool, widths: &mut Vec<usize>) {
        let names: Vec<String> = self.heads.iter().map(|h| h.trim_start_matches('>').to_owned()).collect();
        widths.resize(names.len(), 0);
        for cells in self.rows.iter().chain([&names]) {
            for (width, cell) in widths.iter_mut().zip(cells) {
                *width = visible_width(cell).max(*width);
            }
        }
        if head {
            let dim = names.iter().map(|n| paint.dim(n)).collect::<Vec<_>>();
            self.line(out, &dim, widths);
        }
        for cells in &self.rows {
            self.line(out, cells, widths);
        }
    }

    fn line(&self, out: &mut String, cells: &[String], widths: &[usize]) {
        let mut line = String::new();
        for ((head, cell), width) in self.heads.iter().zip(cells).zip(widths) {
            let pad = " ".repeat(width.saturating_sub(visible_width(cell)));
            // writing to a String can't fail
            let _written = if head.starts_with('>') {
                write!(line, "{pad}{cell}  ")
            } else {
                write!(line, "{cell}{pad}  ")
            };
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_align_right_and_a_second_page_keeps_the_columns() {
        let (mut out, mut widths) = (String::new(), Vec::new());
        let mut t = Table::new("name >count");
        t.row(["a.long.name".to_owned(), "7".to_owned()]);
        t.write(&mut out, Paint::OFF, true, &mut widths);
        let mut t = Table::new("name >count");
        t.row(["b".to_owned(), "12".to_owned()]);
        t.write(&mut out, Paint::OFF, false, &mut widths);
        assert_eq!(out, "name         count\na.long.name      7\nb               12\n");
    }
}
