//! What the app offers in the tests, and a drawing changed to be wrong.

use eventfull_chart_api::{Counted, DrawnOwned, Ground, LayerOwned, Offered, OfferedTable, On, Property, Scale, TimeOrigin};
use eventfull_chart_module::Sent;
use eventfull_table_api::Stored;

/// Changes a drawing.
pub trait Change {
    /// The first layer of the first pane.
    ///
    /// # Panics
    ///
    /// There is none.
    fn first(&mut self) -> &mut LayerOwned {
        self.layer(0)
    }

    /// A layer of the first pane.
    ///
    /// # Panics
    ///
    /// There is none.
    fn layer(&mut self, at: usize) -> &mut LayerOwned;
}

impl Change for Sent {
    fn layer(&mut self, at: usize) -> &mut LayerOwned {
        let layers = match &mut self.drawing.drawn {
            DrawnOwned::Chart(chart) => chart.panes.first_mut().map(|pane| &mut pane.layers),
            DrawnOwned::Overlay(overlay) => overlay.over.first_mut().map(|over| &mut over.layers),
            DrawnOwned::Unknown(_) => unreachable!("a sheet writes charts and overlays"),
        };
        layers.and_then(|layers| layers.get_mut(at)).expect("the test chart has this layer")
    }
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
