//! The shots the book takes: their names, windows and lanes.

use eventfull_time::FloatSecs;

/// A lane of one of the recordings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// The mode's state track, its puts as instants.
    Mode,
    /// The CAN frames, labelled by identifier.
    Can0,
    /// The phase current in A.
    PhaseA,
    /// The RF capture's IQ samples, I and Q in a lane each.
    Iq,
}

/// Which recording a lane comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tape {
    /// The drive's hour, on the board's µs clock.
    Drive,
    /// The RF capture's minute, on the front end's ns clock.
    Rf,
}

impl Lane {
    /// The name in the lane's head.
    pub fn name(self) -> &'static str {
        match self {
            Self::Mode => "mode",
            Self::Can0 => "can0",
            Self::PhaseA => "phase_a",
            Self::Iq => "iq",
        }
    }

    /// The recording it comes from.
    pub fn tape(self) -> Tape {
        match self {
            Self::Mode | Self::Can0 | Self::PhaseA => Tape::Drive,
            Self::Iq => Tape::Rf,
        }
    }
}

/// One window of a recording: a ruler over its lanes, all of one [Tape].
#[derive(Clone, Copy, Debug)]
pub struct Panel {
    /// A line above the ruler, or none.
    pub caption: Option<&'static str>,
    /// Where the window starts on the lanes' clock, from its tick 0.
    pub start: FloatSecs,
    /// The window's span.
    pub span: FloatSecs,
    /// The lanes under the ruler, top down.
    pub lanes: &'static [Lane],
}

/// One picture of the book.
#[derive(Clone, Copy, Debug)]
pub struct Shot {
    /// The file name's stem: `NAME-light.png` and `NAME-dark.png`.
    pub name: &'static str,
    /// The panels, top down.
    pub panels: &'static [Panel],
}

const ALL_LANES: &[Lane] = &[Lane::Mode, Lane::Can0, Lane::PhaseA];
/// When the drive faults: minute 52.
const FAULT: FloatSecs = FloatSecs::of(52.0 * 60.0);
/// When the RF capture's first burst starts.
const BURST: FloatSecs = FloatSecs::of(7.3);

/// The shots, in the order the book shows them.
pub const SHOTS: [Shot; 4] = [
    Shot {
        name: "drive-hour",
        // 64 minutes: the fault's label at minute 52 has room to show whole
        panels: &[Panel {
            caption: None,
            start: FloatSecs::of(0.0),
            span: FloatSecs::of(3840.0),
            lanes: ALL_LANES,
        }],
    },
    Shot {
        name: "fault",
        panels: &[
            Panel {
                caption: Some("40 ms up to the fault at minute 52: the current rises past its limit, then the drive stops it"),
                start: FloatSecs::of(FAULT.get() - 0.03),
                span: FloatSecs::of(0.04),
                lanes: ALL_LANES,
            },
            Panel {
                caption: Some("5 ms of it: each frame by its identifier"),
                start: FloatSecs::of(FAULT.get() - 0.003),
                span: FloatSecs::of(0.005),
                lanes: &[Lane::Mode, Lane::Can0],
            },
        ],
    },
    Shot {
        name: "summary-zoom",
        panels: &[
            Panel {
                caption: Some("The hour: each column the range of the summary nodes in it"),
                start: FloatSecs::of(0.0),
                span: FloatSecs::of(3600.0),
                lanes: &[Lane::PhaseA],
            },
            Panel {
                caption: Some("The second before the trip, from 51:59"),
                start: FloatSecs::of(FAULT.get() - 1.0),
                span: FloatSecs::of(1.0),
                lanes: &[Lane::PhaseA],
            },
            Panel {
                caption: Some("4 ms at the highest current, near 51:59.985: each sample a dot"),
                start: FloatSecs::of(FAULT.get() - 0.017),
                span: FloatSecs::of(0.004),
                lanes: &[Lane::PhaseA],
            },
        ],
    },
    Shot {
        name: "rf-minute",
        panels: &[
            Panel {
                caption: Some("The minute: five bursts above the carriers, from the summaries"),
                start: FloatSecs::of(0.0),
                span: FloatSecs::of(60.0),
                lanes: &[Lane::Iq],
            },
            Panel {
                caption: Some("200 ms around the burst at 7.3 s"),
                start: FloatSecs::of(BURST.get() - 0.1),
                span: FloatSecs::of(0.2),
                lanes: &[Lane::Iq],
            },
            Panel {
                caption: Some("3 ms around it: the 2 ms burst, sample by sample"),
                start: FloatSecs::of(BURST.get() - 0.0005),
                span: FloatSecs::of(0.003),
                lanes: &[Lane::Iq],
            },
        ],
    },
];
