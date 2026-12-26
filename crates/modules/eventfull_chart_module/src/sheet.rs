//! A drawing being written, and its way to the app.

use eventfull_chart_api::{
    AxisOfOwned, AxisOwned, ChartOwned, Checked, ColumnInfo, Data, DrawingOwned, DrawnOwned, FieldValuesOwned, Filler, Flow, LayerOwned,
    MarkOwned, Offered, OverOwned, OverlayOwned, PaneOwned, Place, PlaneOwned, Refused, TEXT_MAX, Tables, Why, blocks,
};
use eventfull_table_api::{Stored, ValuesOwned, is_text, name, sentence};
use shrink_wrap::prelude::*;

/// The columns of a drawing, as marks are given theirs.
#[derive(Debug, Clone, Default)]
pub struct Sheet {
    columns: Vec<ValuesOwned>,
}

/// A drawing with its columns, as a module sends it.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    /// The drawing.
    pub drawing: DrawingOwned,
    /// Its columns.
    pub columns: Vec<ValuesOwned>,
}

impl Sheet {
    /// A column of floats.
    pub fn numbers(&mut self, values: impl IntoIterator<Item = f64>) -> Data {
        self.column(ValuesOwned::F64(values.into_iter().collect()))
    }

    /// A column of whole numbers: ids, rows of a table, places in a list.
    pub fn whole(&mut self, values: impl IntoIterator<Item = u32>) -> Data {
        self.column(ValuesOwned::U32(values.into_iter().collect()))
    }

    /// Any column of numbers. The smaller its type, the sooner it is there.
    pub fn column(&mut self, values: ValuesOwned) -> Data {
        // far more columns than a drawing may have, which is refused as such
        let at = u16::try_from(self.columns.len()).unwrap_or(u16::MAX);
        self.columns.push(values);
        Data::Sent(at)
    }

    /// A chart of `panes`, one under the other, with `notes` below them.
    pub fn chart(self, panes: Vec<PaneOwned>, notes: &[&str]) -> Sent {
        let notes = notes.iter().map(|note| (*note).to_owned()).collect();
        self.sent(DrawnOwned::Chart(ChartOwned { panes, flow: Flow::Down, fine_lines: true, notes }))
    }

    /// Layers over panes of the app's chart. `on` of each is that of the request's
    /// [ground](eventfull_chart_api::RequestOwned::grounds), and `pane` its place there.
    pub fn overlay(self, over: Vec<OverOwned>) -> Sent {
        self.sent(DrawnOwned::Overlay(OverlayOwned { over }))
    }

    fn sent(self, drawn: DrawnOwned) -> Sent {
        let info = |values: &ValuesOwned| ColumnInfo {
            // a column of anything but numbers does not fit what is said here, and is refused
            stored: values.stored().unwrap_or(Stored::F64),
            rows: u32::try_from(values.len()).unwrap_or(u32::MAX),
        };
        let columns = self.columns.iter().map(info).collect();
        Sent { drawing: DrawingOwned { columns, drawn }, columns: self.columns }
    }
}

impl Sent {
    /// The messages, the drawing first.
    ///
    /// # Errors
    ///
    /// A part of it has no wire form.
    pub fn messages(&self) -> Result<Vec<Vec<u8>>, shrink_wrap::Error> {
        let drawing = self.drawing.to_ww_bytes_owned();
        let blocks = blocks(self.columns.clone()).map(|block| block.to_ww_bytes_owned());
        std::iter::once(drawing).chain(blocks).collect()
    }

    /// The drawing as an app takes it that offers `offered` and has `tables`.
    ///
    /// # Errors
    ///
    /// The app refuses it.
    pub fn take(&self, offered: &Offered<'_>, tables: &impl Tables) -> Result<Checked, Refused> {
        let whole = |cause| Refused { at: Place::Drawing, why: Why::Bytes(cause) };
        filled(&self.messages().map_err(whole)?, offered)?.finish(tables)
    }

    /// Makes the texts fit to be shown: names in them may come from outside. A text that fits stays as it is.
    pub(crate) fn fit(&mut self) {
        match &mut self.drawing.drawn {
            DrawnOwned::Chart(chart) => {
                chart.notes.iter_mut().for_each(|note| *note = sentence(note));
                for pane in &mut chart.panes {
                    fit_plane(&mut pane.plane);
                    pane.layers.iter_mut().for_each(fit_layer);
                }
            }
            DrawnOwned::Overlay(overlay) => overlay.over.iter_mut().flat_map(|over| &mut over.layers).for_each(fit_layer),
            DrawnOwned::Unknown(_) => {}
        }
    }
}

/// `messages` as an app takes them, up to the check of the numbers.
pub(crate) fn filled(messages: &[Vec<u8>], offered: &Offered<'_>) -> Result<Filler, Refused> {
    let (drawing, blocks) = messages.split_first().map_or((&[] as &[u8], messages), |(first, rest)| (first.as_slice(), rest));
    let mut filler = Filler::new(drawing, offered)?;
    blocks.iter().try_for_each(|block| filler.block(block))?;
    Ok(filler)
}

fn fit_plane(plane: &mut PlaneOwned) {
    match plane {
        PlaneOwned::Xy(xy) => {
            for axis in [&mut xy.x, &mut xy.y] {
                if let AxisOfOwned::Own(axis) = axis {
                    fit_axis(axis);
                }
            }
            xy.right.iter_mut().for_each(fit_axis);
        }
        PlaneOwned::Polar(polar) => fit_axis(&mut polar.radius),
        PlaneOwned::Triangle(triangle) => [&mut triangle.right, &mut triangle.top, &mut triangle.left].into_iter().for_each(fit_text),
        PlaneOwned::Smith(_) | PlaneOwned::Unknown(_) => {}
    }
}

fn fit_axis(axis: &mut AxisOwned) {
    fit_text(&mut axis.title);
    axis.names.iter_mut().for_each(fit_text);
    axis.second.iter_mut().for_each(|second| fit_text(&mut second.title));
}

fn fit_layer(layer: &mut LayerOwned) {
    fit_text(&mut layer.name);
    layer.shades.iter_mut().for_each(|shades| fit_axis(&mut shades.heat));
    match &mut layer.mark {
        MarkOwned::Cells(cells) => fit_axis(&mut cells.heat),
        MarkOwned::Names(names) => names.texts.iter_mut().for_each(fit_text),
        _ => {}
    }
    for field in &mut layer.card {
        fit_text(&mut field.name);
        if let FieldValuesOwned::Text { texts, .. } = &mut field.values {
            texts.iter_mut().for_each(fit_text);
        }
    }
}

/// Cuts `text` and takes out what misleads. An empty one stays empty.
fn fit_text(text: &mut String) {
    if text.is_empty() || is_text(text, TEXT_MAX) {
        return;
    }
    *text = name(text);
    if text.len() > TEXT_MAX {
        text.truncate(text.floor_char_boundary(TEXT_MAX - '…'.len_utf8()));
        text.push('…');
    }
}
