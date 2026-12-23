//! How the track's parts pack, and what everything in the file takes: two tables with bars.

use egui::{Align, Color32, Label, Layout, Rect, RichText, Ui, UiBuilder, pos2, vec2};
use eventfull_view::group_digits;
use eventfull_view::inspect::storage::{Owner, OwnerRow, PackRow, Part, Storage};
use ww_tape::Codec;
use ww_tape::chunk::ColumnKind;

use super::super::parts;
use super::figure::{self, Marks, Pen, counted, size};
use super::time::level_name;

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
        Codec::STARTS => "delta of delta".to_owned(),
        Codec::DURATIONS => "durations".to_owned(),
        Codec::FLAGS | Codec::FLAG_RUNS | Codec::RUNS => "runs".to_owned(),
        Codec::LENGTHS => "lengths".to_owned(),
        Codec::BIG_ENDIAN => "plain, big-endian".to_owned(),
        Codec::PACKED10_LSB | Codec::PACKED10_MSB => "10 bits packed".to_owned(),
        Codec::PACKED12_LSB | Codec::PACKED12_MSB => "12 bits packed".to_owned(),
        Codec::PACKED24_LSB | Codec::PACKED24_MSB => "24 bits packed".to_owned(),
        Codec::ALP => "ALP".to_owned(),
        Codec::DELTA => "delta".to_owned(),
        Codec::DELTA2 => "delta of delta".to_owned(),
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

/// One row to draw.
struct Row {
    /// The square before the first cell.
    swatch: Option<Color32>,
    cells: Vec<Text>,
    /// The bars, one above the other: what part of the longest each takes.
    bars: Vec<(f32, Color32)>,
}

/// Draws `rows` under `titles` in the room `ui` has: the first column reads from the left, the others end at the right,
/// `last` reads from the left after the bars.
fn table(ui: &mut Ui, pen: &Pen<'_>, titles: &[&str], rows: &[Row], last: bool) {
    let theme = pen.theme;
    let c = &theme.colors;
    let lay = |t: &Text| {
        let font = if t.bold { theme.label_bold_font() } else { theme.label_font() };
        ui.painter().layout_no_wrap(t.text.clone(), font, t.ink)
    };
    let title = |t: &str| ui.painter().layout_no_wrap(t.to_owned(), theme.ui_font(), c.ink3);
    let mut widths: Vec<f32> = titles.iter().map(|t| title(t).size().x.ceil() + 1.0).collect();
    let swatch = if rows.iter().any(|r| r.swatch.is_some()) {
        SWATCH_PX + 7.0
    } else {
        0.0
    };
    for row in rows {
        for (i, (cell, width)) in row.cells.iter().zip(&mut widths).enumerate() {
            *width = width.max(lay(cell).size().x.ceil() + 1.0 + if i == 0 { swatch } else { 0.0 });
        }
    }
    // a long name gives way to the numbers, and then the bars do
    let room = ui.available_width();
    let gaps = titles.len() as f32 * GAP_PX;
    let others: f32 = widths.iter().skip(1).sum();
    if let Some(first) = widths.first_mut() {
        *first = first.min((room - others - gaps - BAR_MIN_PX).max(80.0));
    }
    let bar_px = (room - widths.iter().sum::<f32>() - gaps).clamp(BAR_MIN_PX, BAR_MAX_PX);
    let after_bars = if last { titles.len().saturating_sub(1) } else { titles.len() };
    let whole = widths.iter().sum::<f32>() + gaps + bar_px;
    // where each column starts, the bars before the last one or after them all
    let mut x = 0.0;
    let mut at = Vec::with_capacity(titles.len() + 1);
    for (i, width) in widths.iter().enumerate() {
        if i == after_bars {
            at.push(x);
            x += bar_px + GAP_PX;
        }
        at.push(x);
        x += width + GAP_PX;
    }
    if after_bars == titles.len() {
        at.push(x);
    }
    let bars_x = at.get(after_bars).copied().unwrap_or(x);
    let column = |i: usize| at.get(i + usize::from(i >= after_bars)).copied().unwrap_or(x);

    let heads: Vec<Text> = titles.iter().map(|t| Text { text: (*t).to_owned(), bold: false, ink: c.ink3 }).collect();
    let none: &[(f32, Color32)] = &[];
    let head = std::iter::once((None, &heads, none));
    let body = rows.iter().map(|r| (r.swatch, &r.cells, r.bars.as_slice()));
    for (n, (mark, cells, bars)) in head.chain(body).enumerate() {
        let min = ui.cursor().min;
        let rect = Rect::from_min_size(min, vec2(whole.min(room.max(1.0)), ROW_PX));
        ui.advance_cursor_after_rect(rect);
        if !ui.is_rect_visible(rect) {
            continue;
        }
        for (i, (cell, width)) in cells.iter().zip(&widths).enumerate() {
            let set_in = if i == 0 { swatch } else { 0.0 };
            let left = i == 0 || i >= after_bars;
            let place = Rect::from_min_size(pos2(min.x + column(i) + set_in, min.y), vec2(width - set_in, ROW_PX));
            let font = match (n, cell.bold) {
                (0, _) => theme.ui_font(),
                (_, true) => theme.label_bold_font(),
                (_, false) => theme.label_font(),
            };
            cell_ui(ui, place, left, RichText::new(&cell.text).font(font).color(cell.ink));
        }
        let mut marks = Marks::default();
        if let Some(colour) = mark {
            let square = Rect::from_center_size(pos2(min.x + SWATCH_PX / 2.0, rect.center().y), vec2(SWATCH_PX, SWATCH_PX));
            marks.fill(square, colour);
        }
        let high = bars.len() as f32 * BAR_PX + bars.len().saturating_sub(1) as f32;
        for (i, (part, colour)) in bars.iter().enumerate() {
            let y = rect.center().y - high / 2.0 + i as f32 * (BAR_PX + 1.0);
            // what takes anything at all is seen
            let wide = if *part > 0.0 { (part * bar_px).max(1.0) } else { 0.0 };
            marks.fill(Rect::from_min_size(pos2(min.x + bars_x, y), vec2(wide, BAR_PX)), *colour);
        }
        marks.fill(
            Rect::from_min_size(pos2(min.x, rect.max.y - 1.0), vec2(rect.width(), theme.sizes.hairline_px)),
            c.grid,
        );
        marks.paint(ui.painter());
    }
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
