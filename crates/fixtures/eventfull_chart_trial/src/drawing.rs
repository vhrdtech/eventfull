//! The body of the fuzz target `chart-drawing`: what a module sends, from bytes, all the way to a picture.

use eventfull_chart_api::{Card, Charts, Checked, Deed, DrawnOwned, Filler, LayerOwned, Offered, Refused, Tables};
use eventfull_chart_draw::{DrawError, Origin};
use eventfull_table_api::{Stored, ValuesOwned};
use shrink_wrap::prelude::*;
use ve_chart::{Canvas, Layout, Palette, Words, describe, svg};

use crate::charts::{all_marks, ladder, overlay, pack, smith, supply, under};
use crate::sheet::offered;

/// Numbers that are given to a drawing at most: what comes out of more is a matter of the limits, not of the bytes.
const VALUES_MAX: usize = 4_096;

/// What came of the bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Seen {
    /// Bytes of an honest drawing that were changed.
    pub edits: usize,
    /// Whether its structure was that of a drawing.
    pub read: bool,
    /// Whether its numbers were right too.
    pub checked: bool,
    /// Whether it became a chart.
    pub drawn: bool,
    /// Whether the chart became a picture.
    pub pictured: bool,
}

/// The tables of [offered], every number in its place.
struct Made;

impl Tables for Made {
    fn column(&self, table: u64, column: u16) -> Option<ValuesOwned> {
        let offered = offered(false);
        let table = offered.tables.iter().find(|of| of.key == table)?;
        let stored = (*table.columns.get(usize::from(column))?)?;
        Some(values(stored, table.rows as usize, 0))
    }
}

/// Takes `input` as a drawing.
///
/// Byte 0 says how. With bit 4 the rest is what a module says about its charts, which is only read. Else its low 3 bits say which honest drawing is changed by the rest, a place (2 bytes) and a new byte at a
/// time; 5 is a drawing as the rest is, 6 one block after the honest ladder, 7 an honest drawing that sets a property. Bit 3 allows to set properties. Byte 1
/// picks the numbers of the columns.
///
/// # Panics
///
/// The app would do what it must not: draw what was refused, or set a property without the right to.
pub fn drawing(input: &[u8]) -> Seen {
    let mut seen = Seen::default();
    let [how, numbers, rest @ ..] = input else { return seen };
    if how & 16 != 0 {
        seen.read = Charts::read(rest).is_ok();
        return seen;
    }
    let offered = offered(how & 8 != 0);
    let how = usize::from(how & 7);
    let honest = [smith, ladder, pack, all_marks, overlay, ladder, ladder, supply];
    let sent = honest.get(how).expect("there are 8")();
    let mut messages = sent.messages().expect("a drawing has a wire form");
    let bytes = match how {
        5 => rest.to_vec(),
        _ => messages.swap_remove(0),
    };
    let mut bytes = bytes;
    if how < 5 || how == 7 {
        for edit in rest.as_chunks::<3>().0 {
            let [low, high, new] = *edit;
            let at = usize::from(u16::from_le_bytes([low, high]));
            if let Some(byte) = bytes.get_mut(at) {
                *byte = new;
                seen.edits += 1;
            }
        }
    }
    let Ok(mut filler) = Filler::new(&bytes, &offered) else {
        return seen;
    };
    seen.read = true;
    if how == 6 && filler.block(rest).is_err() {
        return seen;
    }
    if fill(&mut filler, *numbers).is_none() {
        return seen;
    }
    let Ok(checked) = filler.finish(&Made) else { return seen };
    seen.checked = true;
    click(&checked, &offered);
    let rows = (0..checked.panes())
        .flat_map(|pane| checked.layers(pane))
        .map(|layer| checked.rows(layer))
        .sum::<usize>();
    if rows > VALUES_MAX {
        return seen;
    }
    let chart = match &checked.drawing().drawn {
        DrawnOwned::Overlay(_) => eventfull_chart_draw::overlay(&checked, &under()),
        _ => eventfull_chart_draw::chart(&checked),
    };
    let chart = match chart {
        Ok(chart) => chart,
        // colours on a scale that has no place for any of the values
        Err(DrawError::Data { cause: ve_chart::DataError::Colours, .. }) => return seen,
        Err(other) => panic!("the checker let through what is no chart: {other}"),
    };
    seen.drawn = true;
    let words = Words::default();
    let mut layout = Layout::new();
    match chart.lay_out(&mut layout, &Canvas::new([760.0, 1500.0], &words)) {
        Ok(scene) => {
            seen.pictured = true;
            svg(scene, &Palette::PAPER, "chart");
            for at in [[320.0, 240.0], [100.0, 60.0]] {
                if let Some(Origin::Module { pane, layer, row }) = chart.hit(scene, at, 20.0).map(|(_, origin)| origin) {
                    let layers = checked.layers(pane);
                    let layer = layers.get(layer).expect("a hit is of a layer that was sent");
                    assert!(row < checked.rows(layer), "a hit is of a row that was sent");
                }
            }
        }
        Err(DrawError::Layout(_) | DrawError::Far) => {}
        Err(other) => panic!("the layout failed for another reason: {other}"),
    }
    let _ = describe(chart.chart());
    seen
}

/// Gives the columns their numbers. `None` where they are more than are made here, or refused.
fn fill(filler: &mut Filler, numbers: u8) -> Option<()> {
    let mut all = 0;
    while let Some((column, missing)) = filler.due() {
        all += missing as usize;
        if all > VALUES_MAX {
            return None;
        }
        let stored = filler.info(column)?.stored;
        let values = values(stored, missing as usize, numbers);
        let block = eventfull_chart_api::BlockOwned { column: column as u16, values };
        let bytes = block.to_ww_bytes_owned().expect("a block has a wire form");
        let taken: Result<(), Refused> = filler.block(&bytes);
        taken.expect("a block that was due");
    }
    Some(())
}

/// Rising numbers; `numbers` picks one of them that is odd, and how.
fn values(stored: Stored, rows: usize, numbers: u8) -> ValuesOwned {
    let odd = match numbers & 7 {
        0 => f64::NAN,
        1 => f64::INFINITY,
        2 => -1e100,
        3 => 1e100,
        4 => 1e101,
        5 => 0.0,
        6 => -3.0,
        _ => 5e-324,
    };
    let at = usize::from(numbers >> 3);
    let number = |row: usize| if numbers > 0 && row + 1 == at { odd } else { row as f64 };
    let all = 0..rows;
    match stored {
        Stored::I8 => ValuesOwned::I8(all.map(|row| number(row) as i8).collect()),
        Stored::U8 => ValuesOwned::U8(all.map(|row| number(row) as u8).collect()),
        Stored::I16 => ValuesOwned::I16(all.map(|row| number(row) as i16).collect()),
        Stored::U16 => ValuesOwned::U16(all.map(|row| number(row) as u16).collect()),
        Stored::I32 => ValuesOwned::I32(all.map(|row| number(row) as i32).collect()),
        Stored::U32 => ValuesOwned::U32(all.map(|row| number(row) as u32).collect()),
        Stored::I64 => ValuesOwned::I64(all.map(|row| number(row) as i64).collect()),
        Stored::U64 => ValuesOwned::U64(all.map(|row| number(row) as u64).collect()),
        Stored::F32 => ValuesOwned::F32(all.map(|row| number(row) as f32).collect()),
        Stored::F64 | Stored::Unknown(_) => ValuesOwned::F64(all.map(number).collect()),
    }
}

/// Reads the card and clicks on the first marks and past the last.
fn click(checked: &Checked, offered: &Offered<'_>) {
    let click = |layer: &LayerOwned, row: usize| {
        let Card { lines, click: deed } = checked.card(layer, row, offered);
        assert!(lines.len() <= layer.card.len(), "more lines than the card has");
        if let Ok(Some(Deed::Set { value, .. })) = deed {
            assert!(offered.may_set, "a property was set without the right to");
            assert!((0.0..=5.0).contains(&value), "a property was set past its bounds");
            let taken_back = Offered { may_set: false, ..*offered };
            assert!(checked.deed(layer, row, &taken_back).is_err(), "a right that was taken back still holds");
        }
    };
    for layer in (0..checked.panes()).flat_map(|pane| checked.layers(pane)) {
        let rows = checked.rows(layer);
        (0..rows.min(8)).chain([rows, usize::MAX]).for_each(|row| click(layer, row));
    }
}
