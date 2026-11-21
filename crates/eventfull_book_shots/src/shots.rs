//! The shots the book takes: their names, windows and rows.

/// A row of the drive's hour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// The mode's state track, its puts as instants.
    Mode,
    /// The CAN frames, labelled by identifier.
    Can0,
    /// The phase current in A.
    PhaseA,
}

impl Row {
    /// The name in the row's head.
    pub fn name(self) -> &'static str {
        match self {
            Self::Mode => "mode",
            Self::Can0 => "can0",
            Self::PhaseA => "phase_a",
        }
    }
}

/// One window of the hour: a ruler over its rows.
#[derive(Clone, Copy, Debug)]
pub struct Panel {
    /// A line above the ruler, or none.
    pub caption: Option<&'static str>,
    /// Seconds since the board's boot the window starts at.
    pub start_s: f64,
    /// Seconds the window spans.
    pub span_s: f64,
    /// The rows under the ruler, top down.
    pub rows: &'static [Row],
}

/// One picture of the book.
#[derive(Clone, Copy, Debug)]
pub struct Shot {
    /// The file name's stem: `NAME-light.png` and `NAME-dark.png`.
    pub name: &'static str,
    /// The panels, top down.
    pub panels: &'static [Panel],
}

const ALL_ROWS: &[Row] = &[Row::Mode, Row::Can0, Row::PhaseA];
/// The second the drive faults: minute 52.
const FAULT_S: f64 = 52.0 * 60.0;

/// The shots, in the order the book shows them.
pub const SHOTS: [Shot; 3] = [
    Shot {
        name: "drive-hour",
        panels: &[Panel { caption: None, start_s: 0.0, span_s: 3600.0, rows: ALL_ROWS }],
    },
    Shot {
        name: "fault",
        panels: &[
            Panel {
                caption: Some("40 ms up to the fault at minute 52"),
                start_s: FAULT_S - 0.03,
                span_s: 0.04,
                rows: ALL_ROWS,
            },
            Panel {
                caption: Some("6 ms of it: each frame by its identifier"),
                start_s: FAULT_S - 0.003,
                span_s: 0.006,
                rows: &[Row::Mode, Row::Can0],
            },
        ],
    },
    Shot {
        name: "summary-zoom",
        panels: &[
            Panel {
                caption: Some("The hour: each column the range of the summary nodes in it"),
                start_s: 0.0,
                span_s: 3600.0,
                rows: &[Row::PhaseA],
            },
            Panel {
                caption: Some("The second before the trip, from 51:59"),
                start_s: FAULT_S - 1.0,
                span_s: 1.0,
                rows: &[Row::PhaseA],
            },
            Panel {
                caption: Some("4 ms at the highest current, near 51:59.985: each sample a dot"),
                start_s: FAULT_S - 0.017,
                span_s: 0.004,
                rows: &[Row::PhaseA],
            },
        ],
    },
];
