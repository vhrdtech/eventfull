//! What a module is given to export: a plain track of each shape, and ones at the bounds of the contract.

use eventfull_export_host::Cell;
use eventfull_export_module::api::{
    BLOCK_BYTES_MAX, CanFlags, CellsOwned, DataOwned, Kind, Level, LevelsOwned, ScalarOwned, Scale, ShapeKind, ShapeOwned, Stored,
    TrackOwned, ValuesOwned,
};

use crate::buses::{Frame, bus, frames, pins};
use crate::clip::{channel, clip, samples};
use crate::grid::{grid, spectrogram};
use crate::recorded::Recorded;
use crate::table::{Table, column, every_kind, fact};

/// A track to export.
pub(crate) struct Case {
    /// What is special about it.
    pub(crate) name: String,
    pub(crate) track: Recorded,
}

/// The track of `shape` that every format of that shape must take.
pub(crate) fn plain(shape: ShapeKind) -> Recorded {
    match shape {
        ShapeKind::Table => Recorded::of(every_kind()),
        ShapeKind::Samples => clip(Stored::I16),
        ShapeKind::CanFrames => bus(),
        ShapeKind::Levels => pins(),
        ShapeKind::Grid => spectrogram(),
        ShapeKind::SampleBlocks | ShapeKind::SignalBlocks => panic!("check_blocks has its own tracks"),
        ShapeKind::Unknown(n) => panic!("a shape the contract does not have: {n}"),
    }
}

/// Tracks of `shape` that a format writes or refuses with a reason.
pub(crate) fn bounds(shape: ShapeKind) -> Vec<Case> {
    let case = |name: &str, track| Case { name: name.to_owned(), track };
    let mut cases = vec![
        case("nothing recorded", empty(plain(shape))),
        case("a length nobody knows", uncounted(plain(shape))),
        case("facts and names at their bounds", awkward(plain(shape))),
    ];
    match shape {
        ShapeKind::Table => cases.extend([
            case("numbers at their bounds", numbers()),
            case("texts at their bounds", texts()),
            case("times at their bounds", times()),
        ]),
        ShapeKind::Samples => {
            cases.extend(STORED.map(|stored| case(&format!("samples of {stored:?}"), clip(stored))));
            cases.extend([case("a scale", scaled()), case("a gap at the end", open_end())]);
        }
        ShapeKind::Grid => cases.extend(STORED.map(|stored| case(&format!("a grid of {stored:?}"), flat(stored)))),
        _ => {}
    }
    cases
}

/// A track of `shape` with one block of the most bytes.
pub(crate) fn largest(shape: ShapeKind) -> Recorded {
    match shape {
        ShapeKind::Table => {
            let rows = BLOCK_BYTES_MAX / 8;
            let mut table = Table::new(vec![column("N", "", Kind::Int { min: i64::MIN.into(), max: i64::MAX.into() })], vec![]).track;
            if let ShapeOwned::Table { rows: count, .. } = &mut table.shape {
                *count = Some(rows as u64);
            }
            let values = ValuesOwned::I64((0..).take(rows).collect());
            Recorded::new(table, vec![DataOwned::Table(vec![CellsOwned { states: vec![], values }])])
        }
        ShapeKind::Samples => {
            let values = (i16::MIN..=i16::MAX).cycle().take(BLOCK_BYTES_MAX / 2).collect();
            let channels = vec![channel("Left", ""), channel("Right", "")];
            samples(channels, Stored::I16, 48_000, vec![(0, ValuesOwned::I16(values))])
        }
        ShapeKind::CanFrames => {
            // the lists of a frame take 20 bytes
            let count = BLOCK_BYTES_MAX / 28;
            let frame = |tick| Frame {
                tick,
                bus: 0,
                id: 1,
                flags: CanFlags::default(),
                len: 8,
                data: &[0x5a; 8],
            };
            let held: Vec<_> = (0..).take(count).map(|n| frame(1_000_000_000 + n * 1000)).collect();
            let mut track = bus().track;
            if let ShapeOwned::CanFrames { frames, .. } = &mut track.shape {
                *frames = Some(count as u64);
            }
            Recorded::new(track, vec![frames(&held)])
        }
        ShapeKind::Levels => {
            let count = BLOCK_BYTES_MAX / 11;
            let levels = LevelsOwned {
                ticks: (24_000_000..).take(count).collect(),
                signals: vec![0; count],
                levels: [Level::High, Level::Low].into_iter().cycle().take(count).collect(),
            };
            let mut track = pins().track;
            if let ShapeOwned::Levels { changes, .. } = &mut track.shape {
                *changes = Some(count as u64);
            }
            Recorded::new(track, vec![DataOwned::Levels(levels)])
        }
        ShapeKind::Grid => {
            // three places of 16 bits and the time of a step
            let steps = BLOCK_BYTES_MAX / 14;
            let values = (i16::MIN..=i16::MAX).cycle().take(steps * 3).collect();
            grid(Stored::I16, 3, (0..).take(steps).collect(), ValuesOwned::I16(values))
        }
        ShapeKind::SampleBlocks | ShapeKind::SignalBlocks => panic!("check_blocks has its own tracks"),
        ShapeKind::Unknown(n) => panic!("a shape the contract does not have: {n}"),
    }
}

/// Every type of a sample.
pub(crate) const STORED: [Stored; 11] = [
    Stored::I8,
    Stored::U8,
    Stored::I16,
    Stored::U16,
    Stored::I24,
    Stored::I32,
    Stored::U32,
    Stored::I64,
    Stored::U64,
    Stored::F32,
    Stored::F64,
];

/// `recorded` without its blocks.
fn empty(recorded: Recorded) -> Recorded {
    let mut track = recorded.track;
    match &mut track.shape {
        ShapeOwned::Table { rows: count, .. }
        | ShapeOwned::CanFrames { frames: count, .. }
        | ShapeOwned::Levels { changes: count, .. }
        | ShapeOwned::Grid { steps: count, .. } => {
            *count = Some(0);
        }
        ShapeOwned::Samples { frames, missing, .. } => (*frames, *missing) = (Some(0), Some(0)),
        ShapeOwned::SampleBlocks { .. } | ShapeOwned::SignalBlocks { .. } | ShapeOwned::Unknown(_) => {}
    }
    Recorded::new(track, vec![])
}

fn uncounted(mut recorded: Recorded) -> Recorded {
    match &mut recorded.track.shape {
        ShapeOwned::Table { rows: count, .. }
        | ShapeOwned::CanFrames { frames: count, .. }
        | ShapeOwned::Levels { changes: count, .. }
        | ShapeOwned::Grid { steps: count, .. } => {
            *count = None;
        }
        ShapeOwned::Samples { frames, missing, .. } => (*frames, *missing) = (None, None),
        ShapeOwned::SampleBlocks { .. } | ShapeOwned::SignalBlocks { .. } | ShapeOwned::Unknown(_) => {}
    }
    recorded
}

/// A name with what has a meaning in some file format, and a character outside the 16-bit ones.
pub(crate) const NAME: &str = "a \"b\"; <c> & 'd',\t#\r\n]]> \\ 🦀\u{0}";

/// `recorded` with a fact of every type at its bounds, on a clock with neither date nor whole rate, and with the same
/// awkward name for each part.
fn awkward(mut recorded: Recorded) -> Recorded {
    let track = &mut recorded.track;
    NAME.clone_into(&mut track.name);
    NAME.clone_into(&mut track.source);
    track.clock.wall_zero = None;
    track.facts = vec![
        fact("", ScalarOwned::NotRecorded, ""),
        fact("Yes", ScalarOwned::Bool(true), ""),
        fact("Least", ScalarOwned::Int(i128::MIN), "V"),
        fact("Decimal", ScalarOwned::Decimal { mantissa: i128::MAX, exponent: i8::MIN }, "V"),
        fact("Large", ScalarOwned::Decimal { mantissa: 1, exponent: i8::MAX }, "V"),
        fact("Ratio", ScalarOwned::Ratio { num: i128::MIN, den: u64::MAX }, "Hz"),
        fact("Not a number", ScalarOwned::F64(f64::NAN), ""),
        fact("Infinite", ScalarOwned::F64(f64::NEG_INFINITY), ""),
        fact(NAME, ScalarOwned::Text(NAME.to_owned()), NAME),
        fact("Bytes", ScalarOwned::Bytes(vec![0, 0xff]), ""),
        fact("First", ScalarOwned::Time(i64::MIN), ""),
        fact("Last", ScalarOwned::Time(i64::MAX), ""),
    ];
    match &mut track.shape {
        ShapeOwned::Table { columns, .. } => {
            for column in columns {
                NAME.clone_into(&mut column.name);
                NAME.clone_into(&mut column.unit);
            }
        }
        ShapeOwned::Samples { channels, .. } => {
            for channel in channels {
                NAME.clone_into(&mut channel.name);
                NAME.clone_into(&mut channel.unit);
            }
        }
        ShapeOwned::CanFrames { buses: names, .. } | ShapeOwned::Levels { signals: names, .. } => names.fill(NAME.to_owned()),
        ShapeOwned::Grid { cell, axis, .. } => {
            for text in [&mut cell.name, &mut cell.unit, &mut axis.name, &mut axis.unit] {
                NAME.clone_into(text);
            }
        }
        ShapeOwned::SampleBlocks { .. } | ShapeOwned::SignalBlocks { .. } | ShapeOwned::Unknown(_) => {}
    }
    recorded
}

/// A column of each type numbers travel in, with its bounds and an empty cell.
fn numbers() -> Recorded {
    let ints: [(i128, i128); 9] = [
        (0, u8::MAX.into()),
        (i8::MIN.into(), i8::MAX.into()),
        (0, u16::MAX.into()),
        (i16::MIN.into(), i16::MAX.into()),
        (0, u32::MAX.into()),
        (i32::MIN.into(), i32::MAX.into()),
        (0, u64::MAX.into()),
        (i64::MIN.into(), i64::MAX.into()),
        (i128::MIN, i128::MAX),
    ];
    let decimal = |mantissa, exponent| Cell::Decimal { mantissa, exponent };
    let mut held: Vec<(Kind, [Cell<'static>; 2])> =
        ints.map(|(min, max)| (Kind::Int { min, max }, [Cell::Int(min), Cell::Int(max)])).to_vec();
    held.extend([
        (Kind::Decimal { digits_max: 39 }, [decimal(i128::MIN, i8::MIN), decimal(i128::MAX, i8::MAX)]),
        (Kind::Decimal { digits_max: 1 }, [decimal(-9, 0), decimal(0, -3)]),
        (
            Kind::Ratio { den: u64::MAX },
            [
                Cell::Ratio { num: i128::MIN, den: u64::MAX },
                Cell::Ratio { num: i128::MAX, den: 1 },
            ],
        ),
        (Kind::F32, [Cell::F32(f32::MIN), Cell::F32(f32::from_bits(1))]),
        (Kind::F64, [Cell::F64(f64::MAX), Cell::F64(-f64::from_bits(1))]),
        (Kind::Bool, [Cell::Bool(false), Cell::Bool(true)]),
    ]);
    of_columns(&held)
}

fn texts() -> Recorded {
    of_columns(&[
        (Kind::Text { chars_max: None }, [Cell::Text(NAME), Cell::Text("\u{202e}\u{feff}e\u{301}")]),
        (Kind::Text { chars_max: Some(2) }, [Cell::Text("🦀é"), Cell::Text(" ")]),
        (Kind::Bytes { bytes_max: None }, [Cell::Bytes(&[0; 300]), Cell::Bytes(&[])]),
    ])
}

fn times() -> Recorded {
    let mut times = of_columns(&[(Kind::Time, [Cell::Time(i64::MIN), Cell::Time(i64::MAX)])]);
    times.track.clock.start = i64::MAX;
    times
}

/// A table of `held`, a row for each of the two cells, one without a value recorded and one empty.
fn of_columns(held: &[(Kind, [Cell<'static>; 2])]) -> Recorded {
    let columns = held.iter().enumerate().map(|(n, (kind, _))| column(&format!("C{n}"), "", *kind)).collect();
    let row = |pick: fn(&[Cell<'static>; 2]) -> Cell<'static>| held.iter().map(|(_, cells)| pick(cells)).collect();
    Recorded::of(Table::new(
        columns,
        vec![
            row(|[least, _]| *least),
            row(|[_, most]| *most),
            row(|_| Cell::NotRecorded),
            row(|_| Cell::Empty),
        ],
    ))
}

/// Samples whose stored numbers are thirds of a volt with an offset, and ones at the bounds of a scale.
fn scaled() -> Recorded {
    let mut clip = clip(Stored::I16);
    let scales = [
        Scale { factor_num: 1, factor_den: 3, offset_num: -1, offset_den: 2 },
        Scale {
            factor_num: i64::MIN,
            factor_den: u64::MAX,
            offset_num: i64::MAX,
            offset_den: 1,
        },
    ];
    if let ShapeOwned::Samples { channels, .. } = &mut clip.track.shape {
        for (channel, scale) in channels.iter_mut().zip(scales) {
            channel.scale = Some(scale);
        }
    }
    clip
}

/// A grid of one place, a step of the value 0 in each type.
fn flat(stored: Stored) -> Recorded {
    let values = match stored {
        Stored::I8 => ValuesOwned::I8(vec![0]),
        Stored::U8 => ValuesOwned::U8(vec![0]),
        Stored::I16 => ValuesOwned::I16(vec![0]),
        Stored::U16 => ValuesOwned::U16(vec![0]),
        Stored::I24 | Stored::I32 => ValuesOwned::I32(vec![0]),
        Stored::U32 => ValuesOwned::U32(vec![0]),
        Stored::I64 => ValuesOwned::I64(vec![0]),
        Stored::U64 => ValuesOwned::U64(vec![0]),
        Stored::F32 => ValuesOwned::F32(vec![0.0]),
        Stored::F64 => ValuesOwned::F64(vec![0.0]),
        Stored::Unknown(n) => ValuesOwned::Unknown(n),
    };
    grid(stored, 1, vec![0], values)
}

/// Samples that were lost at the end: the last block holds only frames that are missing.
fn open_end() -> Recorded {
    let values = |values: &[i16]| ValuesOwned::I16(values.to_vec());
    samples(vec![channel("Left", "V")], Stored::I16, 48_000, vec![(0, values(&[1, 2])), (7, values(&[]))])
}

/// Another shape than `shape`, with a block of it.
pub(crate) fn other(shape: ShapeKind) -> (TrackOwned, DataOwned) {
    let mut other = if shape == ShapeKind::Levels { bus() } else { pins() };
    let block = other.blocks.next().expect("a block");
    (other.track, block)
}
