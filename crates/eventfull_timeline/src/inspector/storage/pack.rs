//! How the track's parts pack, and what everything in the file takes: two tables with bars.

use egui::{Align, Color32, FontId, Label, Layout, Rect, RichText, Ui, UiBuilder, pos2, vec2};
use eventfull_view::inspect::storage::{Owner, OwnerRow, PackRow, Part, Storage};
use ww_tape::Codec;
use ww_tape::chunk::ColumnKind;

use super::super::parts;
use super::figure::{self, Marks, Pen, counted, size};
use super::time::level_name;
use crate::theme::Theme;

/// A row of a table.
const ROW_PX: f32 = 24.0;
/// Between two columns.
const GAP_PX: f32 = 14.0;
/// The room of the bars: the least and the most.
const BAR_MIN_PX: f32 = 40.0;
const BAR_MAX_PX: f32 = 220.0;
/// A bar's height.
const BAR_PX: f32 = 7.0;
/// The side of the square that says whose bytes a row is.
const SWATCH_PX: f32 = 9.0;
/// Other tracks named before the smaller ones fold.
const OWNERS_SHOWN: usize = 6;

/// What a column of a chunk is called.
fn column_name(kind: ColumnKind) -> String {
    match kind {
        ColumnKind::Starts => "starts".to_owned(),
        ColumnKind::Ends => "ends".to_owned(),
        ColumnKind::Flags => "flags".to_owned(),
        ColumnKind::PayloadLengths => "payload lengths".to_owned(),
        ColumnKind::Payloads => "payloads".to_owned(),
        ColumnKind::Samples => "samples".to_owned(),
        ColumnKind::Relation => "relation".to_owned(),
        ColumnKind::OverviewMin => "least of each cell".to_owned(),
        ColumnKind::OverviewMax => "most of each cell".to_owned(),
        ColumnKind::OverviewMean => "mean of each cell".to_owned(),
        ColumnKind::Other(n) => format!("column {n}"),
    }
}

fn part_name(part: &Part) -> String {
    match part {
        Part::Column(kind) => column_name(*kind),
        Part::Relation(name) if name.is_empty() => "relation".to_owned(),
        Part::Relation(name) => name.clone(),
        Part::Around => "heads and checksums".to_owned(),
        Part::Level(level) => level_name(*level),
    }
}

/// What a codec does, in words; its number where this build does not know it.
fn codec_name(codec: Codec) -> String {
    let inner = match codec.inner() {
        Codec::RAW => "plain".to_owned(),
        Codec::DURATIONS => "durations".to_owned(),
        Codec::FLAGS | Codec::FLAG_RUNS | Codec::RUNS => "runs".to_owned(),
        Codec::LENGTHS => "lengths".to_owned(),
        Codec::BIG_ENDIAN => "plain, big-endian".to_owned(),
        Codec::PACKED10_LSB | Codec::PACKED10_MSB => "10 bits packed".to_owned(),
        Codec::PACKED12_LSB | Codec::PACKED12_MSB => "12 bits packed".to_owned(),
        Codec::PACKED24_LSB | Codec::PACKED24_MSB => "24 bits packed".to_owned(),
        Codec::ALP => "ALP".to_owned(),
        Codec::DELTA => "delta".to_owned(),
        Codec::STARTS | Codec::DELTA2 => "delta of delta".to_owned(),
        Codec::LZ4 => "lz4".to_owned(),
        Codec::SERIES => "series".to_owned(),
        Codec(n) => format!("codec {n}"),
    };
    if codec.is_outer() {
        format!("{inner}, compressed again")
    } else {
        inner
    }
}

/// A cell's text and how it looks.
struct Text {
    text: String,
    bold: bool,
    ink: Color32,
}

impl Text {
    fn font(&self, theme: &Theme) -> FontId {
        if self.bold { theme.label_bold_font() } else { theme.label_font() }
    }
}

/// One row to draw.
struct Row {
    /// The square before the first cell.
    swatch: Option<Color32>,
    cells: Vec<Text>,
    /// The bars, one above the other: what part of the longest each takes.
    bars: Vec<(f32, Color32)>,
}

/// Where a table's columns and its bars lie, from its left edge.
struct Columns {
    /// Each column's start and width.
    cells: Vec<(f32, f32)>,
    /// The first column after the bars.
    after_bars: usize,
    /// The bars' start and room.
    bars: (f32, f32),
    /// The room before the first column's texts, for the squares.
    swatch: f32,
    whole: f32,
}

impl Columns {
    /// The columns of `rows` under `titles` in the room `ui` has; `last` has the last one after the bars.
    fn of(ui: &Ui, pen: &Pen<'_>, (titles, rows): (&[&str], &[Row]), last: bool) -> Self {
        let theme = pen.theme;
        let wide = |text: &str, font| ui.painter().layout_no_wrap(text.to_owned(), font, theme.colors.ink3).size().x.ceil() + 1.0;
        let mut widths: Vec<f32> = titles.iter().map(|t| wide(t, theme.ui_font())).collect();
        let squares = rows.iter().any(|r| r.swatch.is_some());
        let swatch = if squares { SWATCH_PX + 7.0 } else { 0.0 };
        for row in rows {
            for (i, (cell, width)) in row.cells.iter().zip(&mut widths).enumerate() {
                let before = if i == 0 { swatch } else { 0.0 };
                *width = width.max(wide(&cell.text, cell.font(theme)) + before);
            }
        }
        // a long name gives way to the numbers, and then the bars do
        let room = ui.available_width();
        let gaps = titles.len() as f32 * GAP_PX;
        let others: f32 = widths.iter().skip(1).sum();
        if let Some(first) = widths.first_mut() {
            *first = first.min((room - others - gaps - BAR_MIN_PX).max(80.0));
        }
        let texts: f32 = widths.iter().sum();
        let bar_px = (room - texts - gaps).clamp(BAR_MIN_PX, BAR_MAX_PX);
        let after_bars = titles.len().saturating_sub(usize::from(last));
        let before_bars: f32 = widths.iter().take(after_bars).map(|w| w + GAP_PX).sum();
        let mut x = 0.0;
        let mut cells = Vec::with_capacity(widths.len());
        for (i, width) in widths.into_iter().enumerate() {
            if i == after_bars {
                x += bar_px + GAP_PX;
            }
            cells.push((x, width));
            x += width + GAP_PX;
        }
        Self {
            cells,
            after_bars,
            bars: (before_bars, bar_px),
            swatch,
            whole: (texts + gaps + bar_px).min(room.max(1.0)),
        }
    }
}

/// Draws `rows` under `titles` in the room `ui` has: the first column reads from the left, the others end at the right,
/// `last` reads from the left after the bars.
fn table(ui: &mut Ui, pen: &Pen<'_>, titles: &[&str], rows: &[Row], last: bool) {
    let theme = pen.theme;
    let columns = Columns::of(ui, pen, (titles, rows), last);
    if let Some(rect) = row_rect(ui, &columns) {
        let titles = titles.iter().map(|t| RichText::new(*t).font(theme.ui_font()).color(theme.colors.ink3));
        row_texts(ui, &columns, rect, titles);
        row_marks(ui, pen, &columns, (rect, None));
    }
    for row in rows {
        if let Some(rect) = row_rect(ui, &columns) {
            let texts = row.cells.iter().map(|t| RichText::new(&t.text).font(t.font(theme)).color(t.ink));
            row_texts(ui, &columns, rect, texts);
            row_marks(ui, pen, &columns, (rect, Some(row)));
        }
    }
}

/// Takes the room of the next row; None where it is out of sight.
fn row_rect(ui: &mut Ui, columns: &Columns) -> Option<Rect> {
    let rect = Rect::from_min_size(ui.cursor().min, vec2(columns.whole, ROW_PX));
    ui.advance_cursor_after_rect(rect);
    ui.is_rect_visible(rect).then_some(rect)
}

fn row_texts(ui: &mut Ui, columns: &Columns, rect: Rect, texts: impl Iterator<Item = RichText>) {
    for (i, (text, (x, width))) in texts.zip(&columns.cells).enumerate() {
        let set_in = if i == 0 { columns.swatch } else { 0.0 };
        let place = Rect::from_min_size(pos2(rect.min.x + x + set_in, rect.min.y), vec2(width - set_in, ROW_PX));
        cell_ui(ui, place, i == 0 || i >= columns.after_bars, text);
    }
}

/// The square and the bars of `row`, and the line under it; the line alone for the titles.
fn row_marks(ui: &Ui, pen: &Pen<'_>, columns: &Columns, (rect, row): (Rect, Option<&Row>)) {
    let mut marks = Marks::default();
    if let Some(colour) = row.and_then(|r| r.swatch) {
        let square = Rect::from_center_size(pos2(rect.min.x + SWATCH_PX / 2.0, rect.center().y), vec2(SWATCH_PX, SWATCH_PX));
        marks.fill(square, colour);
    }
    let bars = row.map_or(&[][..], |r| r.bars.as_slice());
    let high = bars.len() as f32 * BAR_PX + bars.len().saturating_sub(1) as f32;
    let (x, room) = columns.bars;
    for (i, (part, colour)) in bars.iter().enumerate() {
        let y = rect.center().y - high / 2.0 + i as f32 * (BAR_PX + 1.0);
        // what takes anything at all is seen
        let wide = if *part > 0.0 { (part * room).max(1.0) } else { 0.0 };
        marks.fill(Rect::from_min_size(pos2(rect.min.x + x, y), vec2(wide, BAR_PX)), *colour);
    }
    let line = vec2(rect.width(), pen.theme.sizes.hairline_px);
    marks.fill(Rect::from_min_size(pos2(rect.min.x, rect.max.y - 1.0), line), pen.theme.colors.grid);
    marks.paint(ui.painter());
}

/// `text` as a label in `place`, cut where it is wider; a person can select it, and the whole of it shows at the pointer.
fn cell_ui(ui: &mut Ui, place: Rect, left: bool, text: RichText) {
    let layout = if left {
        Layout::left_to_right(Align::Center)
    } else {
        Layout::right_to_left(Align::Center)
    };
    ui.new_child(UiBuilder::new().max_rect(place).layout(layout)).add(Label::new(text).truncate());
}

/// Draws how each part packs: plain above stored.
pub(super) fn parts_table(ui: &mut Ui, pen: &Pen<'_>, s: &Storage) {
    parts::heading(ui, pen.theme, "How it packs", "each part of the chunks, plain above stored");
    let c = &pen.theme.colors;
    let most = s.parts.iter().map(|p| p.stored.max(p.plain.unwrap_or(0))).max().unwrap_or(0).max(1);
    let part = |bytes: u64| (bytes as f64 / most as f64) as f32;
    let row = |p: &PackRow| {
        let cell = |text: Option<String>, ink| Text {
            ink: if text.is_some() { ink } else { c.ink4 },
            text: text.unwrap_or_else(|| "—".to_owned()),
            bold: false,
        };
        let mut bars: Vec<(f32, Color32)> = p.plain.iter().map(|b| (part(*b), c.ink3.gamma_multiply(0.4))).collect();
        bars.push((part(p.stored), pen.colour));
        Row {
            swatch: None,
            cells: vec![
                cell(Some(part_name(&p.part)), c.ink),
                cell(p.plain.map(size), c.ink3),
                cell(Some(size(p.stored)), c.ink),
                cell(p.times_smaller().map(times), c.ink),
                cell(p.codec.map(codec_name), c.ink3),
            ],
            bars,
        }
    };
    let rows: Vec<Row> = s.parts.iter().map(row).collect();
    table(ui, pen, &["part", "plain", "stored", "smaller", "codec"], &rows, true);
}

/// "2.08 ×", "31 ×".
fn times(n: f64) -> String {
    let places = if n < 10.0 { 2 } else { usize::from(n < 100.0) };
    format!("{n:.places$} ×")
}

/// Draws what each track and the rest take of the file, this track called `name`; `open` whether the smaller tracks
/// show.
pub(super) fn owners_table(ui: &mut Ui, pen: &Pen<'_>, s: &Storage, (name, open): (&str, &mut bool)) {
    let kept = if s.in_memory { "the run in memory" } else { "the file" };
    parts::heading(ui, pen.theme, "Beside the others", &format!("{} of {kept}", size(s.file.bytes)));
    let small: Vec<&OwnerRow> = s.owners.iter().filter(|o| matches!(o.owner, Owner::Track(_))).skip(OWNERS_SHOWN).collect();
    let folds = |o: &OwnerRow| small.iter().any(|s| s.owner == o.owner);
    let most = s.owners.iter().map(|o| o.taken.bytes).max().unwrap_or(0).max(1);
    let row = |o: &OwnerRow| owner_row(pen, o, (name, s.file.bytes.max(1), most));
    let rows: Vec<Row> = s.owners.iter().filter(|o| *open || !folds(o)).map(row).collect();
    table(ui, pen, &["", "bytes", "share"], &rows, false);
    if !small.is_empty() {
        let bytes: u64 = small.iter().map(|o| o.taken.bytes).sum();
        let text = format!("{}, {}", counted(small.len() as u64, "smaller track"), size(bytes));
        ui.add_space(4.0);
        if figure::fold(ui, pen.theme, *open, &text) {
            *open = !*open;
        }
    }
}

fn owner_row(pen: &Pen<'_>, o: &OwnerRow, (name, all, most): (&str, u64, u64)) -> Row {
    let c = &pen.theme.colors;
    let other = c.ink3.gamma_multiply(0.45);
    let (text, colour) = match o.owner {
        Owner::Chunks => (name.to_owned(), pen.colour),
        Owner::Summaries => ("its summaries".to_owned(), pen.colour.gamma_multiply(0.5)),
        Owner::OtherRuns => ("its other runs".to_owned(), other),
        // the file holds a track no lane is of
        Owner::Track(_) => (o.name.clone().unwrap_or_else(|| "a track not shown".to_owned()), other),
        Owner::Definitions => ("definitions and types".to_owned(), other),
        Owner::Records => ("records".to_owned(), other),
        Owner::Index => ("index".to_owned(), other),
        Owner::Unused => ("unused".to_owned(), c.line),
        Owner::Damaged => ("damaged".to_owned(), c.error),
    };
    let own = o.owner == Owner::Chunks;
    let ink = if o.owner == Owner::Damaged { c.error } else { c.ink };
    let share = o.taken.bytes as f64 * 100.0 / all as f64;
    let cell = |text: String, ink| Text { text, bold: own, ink };
    Row {
        swatch: Some(colour),
        cells: vec![
            cell(text, ink),
            cell(size(o.taken.bytes), c.ink),
            cell(
                if share > 0.0 && share < 0.1 {
                    "< 0.1 %".to_owned()
                } else {
                    format!("{share:.1} %")
                },
                c.ink3,
            ),
        ],
        bars: vec![((o.taken.bytes as f64 / most as f64) as f32, colour)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_codec_says_what_it_does() {
        assert_eq!(codec_name(Codec::ALP), "ALP");
        assert_eq!(codec_name(Codec(Codec::LZ4.0 | Codec::OUTER)), "lz4, compressed again");
        assert_eq!(codec_name(Codec(99)), "codec 99", "one this build does not know has its number");
    }

    #[test]
    fn a_ratio_has_three_digits() {
        assert_eq!([2.078, 31.24, 412.7].map(times), ["2.08 ×", "31.2 ×", "413 ×"]);
    }
}
