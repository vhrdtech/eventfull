//! Frames of CAN buses and levels of pins.

use eventfull_export_module::api::{
    CanFlags, CanFramesOwned, Clock, DataOwned, Level, LevelsOwned, Ratio, ScalarOwned, ShapeOwned, TrackOwned,
};

use crate::recorded::Recorded;
use crate::table::{clock, fact};

/// A frame of a CAN bus.
#[derive(Debug, Clone, Copy)]
pub struct Frame<'a> {
    /// When it was on the bus.
    pub tick: i64,
    /// The bus.
    pub bus: u16,
    /// The identifier.
    pub id: u32,
    /// What kind of frame it is.
    pub flags: CanFlags,
    /// The length it states.
    pub len: u8,
    /// Its data.
    pub data: &'a [u8],
}

/// `frames` as a block.
///
/// # Panics
///
/// When they hold 4 GiB.
pub fn frames(frames: &[Frame<'_>]) -> DataOwned {
    let mut bytes = Vec::new();
    let ends = frames.iter().map(|frame| {
        bytes.extend_from_slice(frame.data);
        u32::try_from(bytes.len()).expect("less than 4 GiB")
    });
    let ends = ends.collect();
    DataOwned::CanFrames(CanFramesOwned {
        ticks: frames.iter().map(|frame| frame.tick).collect(),
        buses: frames.iter().map(|frame| frame.bus).collect(),
        ids: frames.iter().map(|frame| frame.id).collect(),
        flags: frames.iter().map(|frame| frame.flags).collect(),
        lens: frames.iter().map(|frame| frame.len).collect(),
        ends,
        bytes,
    })
}

/// Two CAN buses on a clock of nanoseconds.
///
/// They hold a standard, an extended, a remote and an empty frame, an FD frame with both
/// flags that the recorder sent, and one of 64 bytes. The third and the fourth are on both buses at the same tick.
pub fn bus() -> Recorded {
    let none = CanFlags::default();
    let extended = CanFlags { extended: true, ..none };
    let fd = CanFlags { fd: true, ..none };
    let both = CanFlags { rate_switch: true, error_state: true, sent: true, ..fd };
    let long: [u8; 64] = core::array::from_fn(|n| u8::try_from(n * 4).unwrap_or_default());
    let frame = |tick, bus, id, flags, data| Frame { tick, bus, id, flags, len: 0, data };
    let stated = |frame: Frame<'static>, len| Frame { len, ..frame };
    let blocks = vec![
        frames(&[
            stated(frame(1_000_000_000, 0, 0x123, none, &[0x11, 0x22, 0x33]), 3),
            stated(frame(1_000_250_001, 0, 0x18da_f110, extended, &[0x02, 0x10, 0x03, 0, 0, 0, 0, 0xff]), 8),
            stated(frame(1_000_500_000, 0, 0x7ff, CanFlags { remote: true, ..none }, &[]), 4),
            stated(frame(1_000_500_000, 1, 0, none, &[]), 0),
        ]),
        frames(&[
            stated(frame(1_000_750_999, 1, 0x1fff_ffff, CanFlags { extended: true, ..both }, &[0xa5; 12]), 12),
            Frame {
                tick: 3_000_000_000,
                bus: 0,
                id: 0x100,
                flags: fd,
                len: 64,
                data: &long,
            },
        ]),
    ];
    let buses = vec!["can0".to_owned(), "Body CAN".to_owned()];
    let clock = Clock {
        ticks_per_second: Ratio { num: 1_000_000_000, den: 1 },
        start: 1_000_000_000,
        ..clock()
    };
    let track = TrackOwned {
        name: "Buses".to_owned(),
        source: "Bench 1".to_owned(),
        clock,
        facts: vec![fact("Not recorded", ScalarOwned::Text("1.5 s to 2.5 s".to_owned()), "")],
        shape: ShapeOwned::CanFrames { buses, frames: Some(6) },
    };
    Recorded::new(track, blocks)
}

/// Three pins on a clock of 24 MHz.
///
/// They have their levels at the start, one of them unknown, two changes at the same tick, a stretch
/// that was not recorded, and an end after the last change.
pub fn pins() -> Recorded {
    let changes = |changes: &[(i64, u16, Level)]| {
        DataOwned::Levels(LevelsOwned {
            ticks: changes.iter().map(|(tick, ..)| *tick).collect(),
            signals: changes.iter().map(|(_, signal, _)| *signal).collect(),
            levels: changes.iter().map(|(.., level)| *level).collect(),
        })
    };
    let (low, high, unknown) = (Level::Low, Level::High, Level::NotRecorded);
    let blocks = vec![
        changes(&[(24_000_000, 0, high), (24_000_000, 1, low), (24_000_000, 2, unknown)]),
        changes(&[(24_000_001, 0, low), (24_000_001, 1, high), (24_000_007, 2, high)]),
        changes(&[(30_000_000, 0, unknown), (30_000_000, 1, unknown), (30_000_000, 2, unknown)]),
        changes(&[(36_000_000, 0, high)]),
    ];
    let signals = ["SCL", "SDA [1]", "IRQ"].map(str::to_owned).to_vec();
    let clock = Clock {
        ticks_per_second: Ratio { num: 24_000_000, den: 1 },
        start: 24_000_000,
        ..clock()
    };
    let track = TrackOwned {
        name: "Pins".to_owned(),
        source: "Bench 1".to_owned(),
        clock,
        facts: vec![fact("Threshold", ScalarOwned::Decimal { mantissa: 165, exponent: -2 }, "V")],
        shape: ShapeOwned::Levels { signals, changes: Some(10), end: 48_000_000 },
    };
    Recorded::new(track, blocks)
}
