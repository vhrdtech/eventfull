//! The file read like a page: line after line, what each stretch of it is used for, and each chunk of the track with its
//! number and the time it starts at.

use std::ops::Range;

use egui::{Align2, Color32, CursorIcon, Pos2, Rect, Sense, Ui, WidgetInfo, WidgetType, pos2, vec2};
use eventfull_view::group_digits;
use eventfull_view::inspect::storage::{FileChunk, FilePicture, FileUse, Storage};

use super::super::parts;
use super::Page;
use super::figure::{self, Marks, Pen, Pointed, Sign, counted, size};

/// The most lines.
const ROWS_MAX: usize = 18;
/// The least cells of a line, for a file of few.
const ROW_CELLS_MIN: usize = 32;
/// A line's height.
const ROW_PX: f32 = 17.0;
/// Between two lines.
const ROW_GAP_PX: f32 = 3.0;
/// Left of the lines, for how far into the file each starts.
const MARGIN_PX: f32 = 60.0;
/// The least room for a chunk's number.
const NUMBER_PX: f32 = 26.0;
/// The least room for its start time beside it.
const TIME_PX: f32 = 70.0;
/// Between the starts of two chunks that are marked apart.
const APART_PX: f32 = 3.0;

/// What a stretch in `of` is called; the track itself is `name`.
fn use_name(of: FileUse, name: &str) -> &str {
    match of {
        FileUse::Chunks => name,
        FileUse::Summaries => "its summaries",
        FileUse::Others => "other tracks",
        FileUse::Records => "types and records",
        FileUse::Index => "index",
        FileUse::Unused => "unused",
        FileUse::Damaged => "damaged",
    }
}

/// The colour of a stretch in `of`; none for what nothing uses.
fn use_colour(of: FileUse, pen: &Pen<'_>) -> Option<Color32> {
    let c = &pen.theme.colors;
    match of {
        FileUse::Chunks => Some(pen.colour),
        FileUse::Summaries => Some(pen.colour.gamma_multiply(0.5)),
        FileUse::Others => Some(c.ink3.gamma_multiply(0.28)),
        FileUse::Records => Some(c.ink2.gamma_multiply(0.8)),
        FileUse::Index => Some(c.ink4.gamma_multiply(0.8)),
        FileUse::Unused => None,
        FileUse::Damaged => Some(c.error),
    }
}

/// Where the cells of the file lie in the figure.
#[derive(Clone, Copy)]
struct Lines {
    /// Where the first line starts.
    min: Pos2,
    /// Cells of a line.
    per: usize,
    cell_px: f32,
}

impl Lines {
    /// The place of `cells`, all on one line.
    fn rect(&self, cells: &Range<usize>) -> Rect {
        let row = cells.start / self.per;
        let x = |cell: usize| self.min.x + (cell - row * self.per) as f32 * self.cell_px;
        let y = self.min.y + row as f32 * (ROW_PX + ROW_GAP_PX);
        Rect::from_min_max(pos2(x(cells.start), y), pos2(x(cells.end), y + ROW_PX))
    }

    /// The cell at `at`.
    fn cell(&self, at: Pos2) -> Option<usize> {
        let (x, y) = ((at.x - self.min.x) / self.cell_px, (at.y - self.min.y) / (ROW_PX + ROW_GAP_PX));
        if x < 0.0 || y < 0.0 || y.fract() * (ROW_PX + ROW_GAP_PX) > ROW_PX {
            return None;
        }
        let column = x as usize;
        (column < self.per).then_some(y as usize * self.per + column)
    }

    /// Gives `each` the stretches of `cells` in `range` used for one thing, broken at the ends of the lines.
    fn runs(&self, cells: &[FileUse], range: Range<usize>, mut each: impl FnMut(Range<usize>, FileUse)) {
        let end = range.end.min(cells.len());
        let mut at = range.start;
        while at < end {
            let row_end = ((at / self.per + 1) * self.per).min(end);
            let row = cells.get(at..row_end).unwrap_or_default();
            let Some(first) = row.first().copied() else { return };
            let to = at + row.iter().take_while(|u| **u == first).count();
            each(at..to, first);
            at = to;
        }
    }

    /// The stretches of `chunk` itself, without what lies between its blocks. Those of one with damage may be damaged.
    fn of_chunk(&self, file: &FilePicture, chunk: &FileChunk) -> Vec<Rect> {
        let cell = file.cell_bytes.max(1);
        let cells = (chunk.place.start / cell) as usize..chunk.place.end.div_ceil(cell) as usize;
        let mut out = Vec::new();
        self.runs(&file.cells, cells, |cells, of| {
            if is_of(of, chunk) {
                out.push(self.rect(&cells));
            }
        });
        out
    }
}

/// Whether a cell in `of`, where `chunk` lies, shows that chunk.
fn is_of(of: FileUse, chunk: &FileChunk) -> bool {
    of == FileUse::Chunks || (of == FileUse::Damaged && chunk.damaged > 0)
}

/// The chunk of the cell from byte `from` to `to`, in `of`.
fn chunk_in(file: &FilePicture, (from, to): (u64, u64), of: FileUse) -> Option<usize> {
    let i = file.index_in(&(from..to))?;
    file.chunks.get(i).filter(|c| is_of(of, c)).map(|_| i)
}

/// What stands over the figure: which file it is.
fn title(s: &Storage) -> &'static str {
    match (s.in_memory, s.own_file) {
        (true, _) => "The blocks in memory, read like a page",
        (false, true) => "The track's own file, read like a page",
        (false, false) => "The file, read like a page",
    }
}

/// Draws the file, its track called `name`, with the chunk `lit` brought out.
pub(super) fn show(ui: &mut Ui, pen: &Pen<'_>, page: &Page, (name, lit): (&str, Option<usize>)) -> Pointed {
    let s = &page.storage;
    let file = &s.file;
    let rows = file.cells.len().div_ceil(ROW_CELLS_MIN).clamp(1, ROWS_MAX);
    let per = file.cells.len().div_ceil(rows).max(1);
    let one = if s.tiles.is_some() { "column of chunks" } else { "chunk" };
    let beside = format!(
        "{} a line; each {one} of this track with its number and the time it starts at",
        size((per as u64 * file.cell_bytes).min(file.bytes))
    );
    parts::heading(ui, pen.theme, title(s), &beside);
    let high = rows as f32 * (ROW_PX + ROW_GAP_PX) - ROW_GAP_PX;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), high), Sense::CLICK);
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Image, true, "The chunks in the file"));
    let lines = Lines {
        min: pos2(rect.min.x + MARGIN_PX, rect.min.y),
        per,
        cell_px: (rect.width() - MARGIN_PX).max(1.0) / per as f32,
    };
    if ui.is_rect_visible(rect) {
        paint(ui, pen, file, (&lines, rows, lit));
    }
    let mut out = Pointed::default();
    let cell = resp.hover_pos().and_then(|at| lines.cell(at));
    if let Some((cell, of)) = cell.and_then(|i| Some((i, *file.cells.get(i)?))) {
        let from = cell as u64 * file.cell_bytes;
        let to = (from + file.cell_bytes).min(file.bytes.max(from + 1));
        out.chunk = chunk_in(file, (from, to), of);
        let clicked = resp.clicked();
        let chunk = out.chunk.and_then(|i| file.chunks.get(i));
        if let Some(chunk) = chunk {
            out.cursor = clicked.then_some(chunk.ticks.0);
            figure::tip(resp.on_hover_cursor(CursorIcon::PointingHand), pen.theme, &chunk_lines(pen, chunk));
        } else {
            let at = format!("{} to {} into it", size(from), size(to));
            figure::tip(resp, pen.theme, &[use_name(of, name).to_owned(), at]);
        }
    }
    let signs = page.uses.iter().map(|&of| {
        let sign = match (of, use_colour(of, pen)) {
            (FileUse::Damaged, _) => Sign::Cross(pen.theme.colors.error, Color32::TRANSPARENT),
            (_, Some(fill)) => Sign::Fill(fill),
            (_, None) => Sign::Edge(pen.theme.colors.line, Color32::TRANSPARENT),
        };
        (sign, use_name(of, name).to_owned())
    });
    figure::legend(ui, pen.theme, signs);
    out
}

/// What is said of a chunk at the pointer: its number, when it is, how much it holds.
pub(super) fn chunk_lines(pen: &Pen<'_>, c: &FileChunk) -> Vec<String> {
    // a grid writes a chunk for each tile over the same steps: they count as one column
    let tiled = c.blocks > c.chunks;
    let one = if tiled { "Column" } else { "Chunk" };
    let name = if c.chunks > 1 {
        format!("{one}s {} to {}", group_digits(c.number), group_digits(c.number + c.chunks - 1))
    } else {
        format!("{one} {}", group_digits(c.number))
    };
    let items = pen.items((c.items.start, c.items.end));
    let mut out = vec![name, pen.span(c.ticks), format!("{items}, {}", size(c.bytes))];
    if tiled {
        out.push(counted(c.blocks, "chunk"));
    }
    match (c.damaged, c.blocks) {
        (0, _) => {}
        (_, ..=1) => out.push("Does not read: damaged".to_owned()),
        (n, all) => {
            let verb = if n == 1 { "does" } else { "do" };
            out.push(format!("{} of {} {verb} not read: damaged", group_digits(n), counted(all, "chunk")));
        }
    }
    out
}

fn paint(ui: &Ui, pen: &Pen<'_>, file: &FilePicture, (lines, rows, lit): (&Lines, usize, Option<usize>)) {
    let c = &pen.theme.colors;
    let painter = ui.painter();
    let mut marks = Marks::default();
    lines.runs(&file.cells, 0..file.cells.len(), |cells, of| {
        if let Some(fill) = use_colour(of, pen) {
            marks.fill(lines.rect(&cells), fill);
        }
    });
    for chunk in file.chunks.iter().filter(|c| c.damaged > 0) {
        for r in lines.of_chunk(file, chunk) {
            marks.fill(r, c.error);
            if r.width() >= APART_PX {
                marks.cross(r, pen.theme.sizes.hairline_px, c.bg);
            }
        }
    }
    if let Some(chunk) = lit.and_then(|i| file.chunks.get(i)) {
        for r in lines.of_chunk(file, chunk) {
            marks.fill(r, c.ink.gamma_multiply(0.45));
            marks.edge(r, pen.theme.sizes.emphasis_px, c.ink);
        }
    }
    // where each chunk starts, as far apart as can be told
    let mut last: Option<Pos2> = None;
    let mut roomy = Vec::new();
    for chunk in &file.chunks {
        let stretches = lines.of_chunk(file, chunk);
        let Some(start) = stretches.first().copied() else { continue };
        if last.is_none_or(|l| l.y < start.min.y || start.min.x - l.x >= APART_PX) {
            marks.fill(start.with_max_x(start.min.x + 1.5), c.bg);
            last = Some(start.min);
        }
        // a chunk that starts at a line's end has its number on the next
        let wide = stretches.iter().take(2).find(|r| r.width() >= TIME_PX);
        let some = || stretches.iter().take(2).find(|r| r.width() >= NUMBER_PX);
        roomy.extend(wide.or_else(some).map(|r| (chunk, *r)));
    }
    marks.paint(painter);
    labels(ui, pen, (file, lines), &roomy);
    for row in 0..rows {
        let start = row * lines.per;
        let line = lines.rect(&(start..start));
        let at = pos2(line.min.x - 8.0, line.center().y);
        let into = size(start as u64 * file.cell_bytes);
        painter.text(at, Align2::RIGHT_CENTER, into, pen.theme.tick_font(), c.ink3);
    }
}

/// The number of each chunk in its place in `roomy`, and its start time where that fits too. A lone chunk with no room
/// has them beside it.
fn labels(ui: &Ui, pen: &Pen<'_>, (file, lines): (&FilePicture, &Lines), roomy: &[(&FileChunk, Rect)]) {
    let c = &pen.theme.colors;
    let painter = ui.painter();
    let ends = file.chunks.first().zip(file.chunks.last()).map(|(a, b)| (a.ticks.0, b.ticks.1));
    let long = ends.map_or(0.0, |(a, b)| (i128::from(b) - i128::from(a)) as f64);
    // as fine as tells the starts of the chunks apart
    let point = pen.seconds(long.max(1.0) / 1000.0);
    let number = |chunk: &FileChunk, ink| painter.layout_no_wrap(group_digits(chunk.number), pen.theme.label_bold_font(), ink);
    let time = |chunk: &FileChunk, ink| painter.layout_no_wrap(pen.time(chunk.ticks.0, point), pen.theme.label_font(), ink);
    for (chunk, r) in roomy {
        let (n, t) = (number(chunk, c.bg), time(chunk, c.bg));
        let at = pos2(r.min.x + 5.0, r.center().y - n.size().y / 2.0);
        let beside = pos2(at.x + n.size().x + 6.0, at.y);
        if beside.x + t.size().x + 3.0 <= r.max.x {
            painter.galley(beside, t, c.bg);
        }
        if beside.x - 6.0 <= r.max.x {
            painter.galley(at, n, c.bg);
        }
    }
    if let ([only], true) = (file.chunks.as_slice(), roomy.is_empty())
        && let Some(r) = lines.of_chunk(file, only).last()
    {
        let (n, t) = (number(only, c.ink), time(only, c.ink));
        let long = vec2(n.size().x + t.size().x + 16.0, r.height());
        let right = lines.min.x + lines.per as f32 * lines.cell_px;
        let x = if r.max.x + long.x <= right { r.max.x } else { r.min.x - long.x };
        let back = Rect::from_min_size(pos2(x, r.min.y), long);
        painter.rect_filled(back, 0.0, c.bg);
        let at = pos2(back.min.x + 5.0, r.center().y - n.size().y / 2.0);
        let beside = pos2(at.x + n.size().x + 6.0, at.y);
        painter.galley(at, n, c.ink);
        painter.galley(beside, t, c.ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Mode, Theme};

    /// Two chunks of 100 bytes with an index of 10 between them, the second one damaged.
    fn file() -> FilePicture {
        let chunk = |number: u64, at: u64, damaged| FileChunk {
            number,
            chunks: 1,
            blocks: 1,
            place: at..at + 100,
            bytes: 100,
            items: number * 8..number * 8 + 8,
            ticks: (0, 7),
            damaged,
        };
        let mut cells = vec![FileUse::Chunks; 10];
        cells.push(FileUse::Index);
        cells.extend([FileUse::Damaged; 10]);
        FilePicture {
            bytes: 210,
            cell_bytes: 10,
            cells,
            chunks: vec![chunk(1, 0, 0), chunk(2, 110, 1)],
            chunk_count: 2,
        }
    }

    /// The bytes of a chunk seen damaged are still its own: they are drawn, and found under the pointer.
    #[test]
    fn a_damaged_chunk_is_found_in_its_cells() {
        let file = file();
        let lines = Lines { min: Pos2::ZERO, per: 21, cell_px: 1.0 };
        let widths: Vec<f32> = file.chunks.iter().flat_map(|c| lines.of_chunk(&file, c)).map(|r| r.width()).collect();
        assert_eq!(widths, [10.0, 10.0]);
        assert_eq!(chunk_in(&file, (110, 120), FileUse::Damaged), Some(1));
        assert_eq!(chunk_in(&file, (0, 10), FileUse::Chunks), Some(0));
        assert_eq!(chunk_in(&file, (0, 10), FileUse::Damaged), None, "damage where a good chunk lies is not its own");
        assert_eq!(chunk_in(&file, (100, 110), FileUse::Index), None);
    }

    /// How many of a column's chunks do not read is said of its chunks, not of its steps in time.
    #[test]
    fn damage_is_counted_in_chunks() {
        let theme = Theme::of(Mode::Dark);
        let pen = Pen {
            theme: &theme,
            colour: Color32::WHITE,
            clock: None,
            item: "time step",
        };
        let mut chunk = file().chunks.remove(1);
        let mut said = |chunks, blocks, damaged| {
            (chunk.chunks, chunk.blocks, chunk.damaged) = (chunks, blocks, damaged);
            chunk_lines(&pen, &chunk)
        };
        assert_eq!(said(1, 1, 1).last().map(String::as_str), Some("Does not read: damaged"));
        assert_eq!(said(1, 129, 1).last().map(String::as_str), Some("1 of 129 chunks does not read: damaged"));
        assert_eq!(said(2, 2, 2).last().map(String::as_str), Some("2 of 2 chunks do not read: damaged"));
        assert_eq!(said(1, 1, 0).get(2).map(String::as_str), Some("8 time steps, 100 B"));
    }
}
