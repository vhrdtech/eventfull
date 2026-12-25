//! A ww_tape tape's definitions for the benches that write ww_tape blocks directly: a series track of i16 samples at
//! 48 kHz on a 1 ns clock, the heads of its chunks, and an events track beside it.

use shrink_wrap::prelude::RefVec;
use ww_tape::chunk::ChunkHead;
use ww_tape::{
    BlockKind, ClockOrigin, ClockSpec, Definitions, EndMode, GridDef, ItemNum, Magnitude, Ratio64, Segment, SeriesGrid, TrackKind,
    TrackNum, TrackSpec, clock_key, track_key,
};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// The series track's period: 48 kHz on a 1 ns clock.
fn period() -> Res<Ratio64> {
    Ratio64::new(62_500, 3).ok_or_else(|| "48 kHz on a 1 ns clock".into())
}

/// The definitions of the series track and its clock, and the track's number.
pub(crate) fn definitions() -> Res<(Definitions, TrackNum)> {
    let mut defs = Definitions::new();
    let clock = defs
        .define_clock(ClockSpec {
            key: clock_key(0xc4, &[], 1),
            rate: Magnitude::pow10(9).into(),
            resolution: Magnitude::pow10(-9).into(),
            origin: ClockOrigin::Boot,
            label: "bench",
            owner: [0; 32],
        })
        .map_err(|e| format!("{e:?}"))?;
    let track = defs
        .define_track(TrackSpec {
            key: track_key(0xc4, &[Segment::Name("samples")]),
            clock,
            dimensions: RefVec::Slice { slice: &[] },
            items: ww_tape::Items::numbers::<i16>(None),
            label: "bench",
            repeat: ww_tape::TrackRepeat::Stream,
            kind: TrackKind::Series(GridDef::of::<i16>(1, period()?)),
            relations: RefVec::Slice { slice: &[] },
            owner: [0; 32],
            defined_twice: false,
        })
        .map_err(|e| format!("{e:?}"))?;
    Ok((defs, track))
}

/// An events track of instants on the series track's clock, defined in `defs`.
pub(crate) fn events_track(defs: &mut Definitions) -> Res<TrackNum> {
    Ok(defs
        .define_track(TrackSpec {
            key: track_key(0xc4, &[Segment::Name("events")]),
            clock: ww_tape::ClockNum::new(1),
            dimensions: RefVec::Slice { slice: &[] },
            items: ww_tape::Items::numbers::<i16>(None),
            label: "bench",
            repeat: ww_tape::TrackRepeat::Stream,
            kind: TrackKind::Events(ww_tape::EventsDef::INSTANTS),
            relations: RefVec::Slice { slice: &[] },
            owner: [0; 32],
            defined_twice: false,
        })
        .map_err(|e| format!("{e:?}"))?)
}

/// The head of chunk `k` of `count` i16 samples on track `track`.
pub(crate) fn head(track: TrackNum, k: u64, count: u32) -> Res<ChunkHead> {
    let grid = SeriesGrid::start(0, 0, Magnitude::ONE);
    let first = k * u64::from(count);
    let (first_tick, last_tick) = grid.chunk_ticks(period()?, ItemNum::new(first), count).map_err(|e| format!("{e:?}"))?;
    Ok(ChunkHead {
        kind: BlockKind::Series,
        // the track's id: its key, it has no dimensions
        track_id: track_key(0xc4, &[Segment::Name("samples")]).id(),
        track_number: track,
        first_item: ItemNum::new(first),
        count,
        first_tick,
        last_tick,
        latest_end: last_tick,
        time_mode: 0,
        end_mode: EndMode::Absent,
        grid: Some(grid),
        tile: ww_tape::TileCoords::NONE,
        level: 0,
    })
}
