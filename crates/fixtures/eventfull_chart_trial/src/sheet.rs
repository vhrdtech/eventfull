//! A drawing being written, and its way to the app.

use eventfull_chart_api::{
    AxisOfOwned, AxisOwned, ChartOwned, Checked, ColumnInfo, Counted, Data, DrawingOwned, DrawnOwned, Filler, Flow, Ground, LayerOwned,
    Look, MarkOwned, Offered, OfferedTable, On, OverlayOwned, PaneOwned, Property, Refused, Role, Scale, SeriesOwned, Shown, Side, Tables,
    TimeOrigin, blocks,
};
use eventfull_table_api::{Stored, ValuesOwned};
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

    /// A column of whole numbers.
    pub fn whole(&mut self, values: impl IntoIterator<Item = u32>) -> Data {
        self.column(ValuesOwned::U32(values.into_iter().collect()))
    }

    /// Any column.
    ///
    /// # Panics
    ///
    /// There are more columns than a place can name.
    pub fn column(&mut self, values: ValuesOwned) -> Data {
        let at = u16::try_from(self.columns.len()).expect("fewer columns than a drawing may have");
        self.columns.push(values);
        Data::Sent(at)
    }

    /// A chart of `panes`, one under the other.
    pub fn chart(self, panes: Vec<PaneOwned>, notes: &[&str]) -> Sent {
        let notes = notes.iter().map(|note| (*note).to_owned()).collect();
        self.sent(DrawnOwned::Chart(ChartOwned { panes, flow: Flow::Down, fine_lines: true, notes }))
    }

    /// Layers over charts of the app.
    pub fn overlay(self, overlay: OverlayOwned) -> Sent {
        self.sent(DrawnOwned::Overlay(overlay))
    }

    fn sent(self, drawn: DrawnOwned) -> Sent {
        let info = |values: &ValuesOwned| ColumnInfo {
            stored: values.stored().unwrap_or(Stored::F64),
            rows: values.len() as u32,
        };
        let columns = self.columns.iter().map(info).collect();
        Sent { drawing: DrawingOwned { columns, drawn }, columns: self.columns }
    }
}

impl Sent {
    /// The messages, the drawing first.
    ///
    /// # Panics
    ///
    /// A part of it has no wire form.
    pub fn messages(&self) -> Vec<Vec<u8>> {
        let drawing = self.drawing.to_ww_bytes_owned().expect("a drawing has a wire form");
        let blocks = blocks(self.columns.clone()).map(|block| block.to_ww_bytes_owned().expect("a block has a wire form"));
        std::iter::once(drawing).chain(blocks).collect()
    }

    /// The drawing as the app takes it.
    ///
    /// # Errors
    ///
    /// The app refuses it.
    ///
    /// # Panics
    ///
    /// Never: there is always a first message.
    pub fn take(&self, offered: &Offered<'_>, tables: &impl Tables) -> Result<Checked, Refused> {
        let messages = self.messages();
        let (drawing, blocks) = messages.split_first().expect("the drawing is the first message");
        let mut filler = Filler::new(drawing, offered)?;
        blocks.iter().try_for_each(|block| filler.block(block))?;
        filler.finish(tables)
    }

    /// The first layer of the first pane, to change it.
    ///
    /// # Panics
    ///
    /// There is none.
    pub fn first(&mut self) -> &mut LayerOwned {
        self.layer(0)
    }

    /// A layer of the first pane, to change it.
    ///
    /// # Panics
    ///
    /// There is none.
    pub fn layer(&mut self, at: usize) -> &mut LayerOwned {
        let layers = match &mut self.drawing.drawn {
            DrawnOwned::Chart(chart) => chart.panes.first_mut().map(|pane| &mut pane.layers),
            DrawnOwned::Overlay(overlay) => overlay.over.first_mut().map(|over| &mut over.layers),
            DrawnOwned::Unknown(_) => unreachable!("a sheet writes charts and overlays"),
        };
        layers.and_then(|layers| layers.get_mut(at)).expect("the test chart has this layer")
    }
}

/// An axis of numbers.
pub fn axis(title: &str, unit: &str) -> AxisOwned {
    AxisOwned {
        title: title.to_owned(),
        unit: unit.to_owned(),
        scale: Scale::Linear,
        range: Shown::Fit,
        reversed: false,
        second: None,
        names: Vec::new(),
        folds: Vec::new(),
    }
}

/// `axis` as the pane's own.
pub const fn own(axis: AxisOwned) -> AxisOfOwned {
    AxisOfOwned::Own(axis)
}

/// Marks in the look of `role`.
pub fn layer(name: &str, mark: MarkOwned, role: Role) -> LayerOwned {
    LayerOwned {
        name: name.to_owned(),
        mark,
        look: Look::role(role),
        side: Side::Left,
        lift: 0.0,
        shades: None,
        ids: None,
        card: Vec::new(),
        click: None,
    }
}

/// Rows without gaps and errors.
pub const fn series(x: Data, y: Data) -> SeriesOwned {
    SeriesOwned { x, y, gaps: Vec::new(), x_error: None, y_error: None }
}

/// The keys of the tables, the first track and the property of [offered].
pub const FRAMES: u64 = 70;
pub const POINTS: u64 = 71;
pub const TRACKS: u64 = 1_000;
pub const LIMIT: u64 = 900;

/// What an axis of the panes of [under](crate::under) counts.
pub const fn counted(unit: &str, scale: Scale) -> Counted<'_> {
    Counted { unit, scale, names: 0 }
}

/// What the app offers in the tests: two tables, 200 tracks, a property, and the panes of [under](crate::under).
pub fn offered(may_set: bool) -> Offered<'static> {
    const KEYS: [u64; 200] = {
        let mut keys = [0; 200];
        let (mut rest, mut key) = (keys.as_mut_slice(), TRACKS);
        while let Some((first, after)) = rest.split_first_mut() {
            *first = key;
            key += 1;
            rest = after;
        }
        keys
    };
    const TABLES: [OfferedTable<'static>; 2] = [
        OfferedTable {
            key: FRAMES,
            rows: 60,
            columns: &[Some(Stored::F64), None, Some(Stored::I64)],
        },
        OfferedTable {
            key: POINTS,
            rows: 4,
            columns: &[Some(Stored::F64), Some(Stored::F32)],
        },
    ];
    const GROUNDS: [Ground<'static>; 2] = [
        Ground {
            on: On::Xy {
                x: counted("s", Scale::Time(TimeOrigin::Start)),
                y: counted("V", Scale::Linear),
                right: Some(counted("A", Scale::Linear)),
            },
            has_colours: false,
        },
        Ground { on: On::Smith { reference: Some(50.0) }, has_colours: false },
    ];
    Offered {
        tables: &TABLES,
        tracks: &KEYS,
        properties: &[Property { key: LIMIT, unit: "A", min: 0.0, max: 5.0 }],
        may_set,
        grounds: &GROUNDS,
    }
}
