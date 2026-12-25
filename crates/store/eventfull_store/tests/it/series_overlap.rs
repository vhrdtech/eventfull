//! A series track whose chunks of one grid and scale overlap (FMT-10): the timeline from the closed piece's stretches
//! is the one from every chunk's head, and the reader reports no damage.

use crate::common;
use eventfull_store::ReadMode;
use shrink_wrap::prelude::RefVec;
use ww_tape::chunk::ChunkHead;
use ww_tape::{
    BlockKind, ClockOrigin, ClockSpec, Codec, ColumnKind, ColumnSpec, Definitions, EndMode, GridDef, ItemNum, Magnitude, MemSink, Ratio64,
    SampleShape, Segment, SeriesGrid, SeriesTimeline, SeriesValue, SyncPolicy, TapeWriter, TrackKind, TrackNum, TrackSpec, clock_key,
    track_key,
};

/// 48 kHz on a 1 ns clock.
fn period() -> Ratio64 {
    Ratio64::new(62_500, 3).expect("a ratio")
}

fn defs() -> (Definitions, TrackNum) {
    let mut defs = Definitions::new();
    let clock = defs
        .define_clock(ClockSpec {
            key: clock_key(0x9b, &[], 1),
            rate: Magnitude::pow10(9).into(),
            resolution: Magnitude::pow10(-9).into(),
            origin: ClockOrigin::Boot,
            label: "overlap",
            owner: [0; 32],
        })
        .expect("clock");
    let track = defs
        .define_track(TrackSpec {
            key: key(),
            clock,
            dimensions: RefVec::Slice { slice: &[] },
            items: ww_tape::Items::numbers::<i16>(None),
            label: "overlap",
            repeat: ww_tape::TrackRepeat::Stream,
            kind: TrackKind::Series(GridDef::of::<i16>(1, period())),
            relations: RefVec::Slice { slice: &[] },
            owner: [0; 32],
            defined_twice: false,
        })
        .expect("track");
    (defs, track)
}

fn key() -> ww_tape::TrackKey {
    track_key(0x9b, &[Segment::Name("samples")])
}

/// The head of `count` samples from sample `first` on `grid`.
fn head(track: TrackNum, first: u64, count: u32, grid: SeriesGrid) -> ChunkHead {
    let (first_tick, last_tick) = grid.chunk_ticks(period(), ItemNum::new(first), count).expect("ticks");
    ChunkHead {
        kind: BlockKind::Series,
        track_id: key().id(),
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
    }
}

/// Samples 0..8 and 4..12 on one grid and scale, then 16..24: the second overlaps the first, a hole follows. The
/// timeline built from the closed piece's stretches is the one every head gives, with no damage. Fails on ww_tape
/// 0.27.0, whose heads path refused the overlapping chunk as damage while the stretches took the union.
#[test]
fn chunks_of_one_grid_and_scale_that_overlap_give_the_timeline_of_the_heads() {
    let (defs, track) = defs();
    let grid = SeriesGrid::start(0, 1_000, Magnitude::ONE);
    let planned = [(0u64, 8u32), (4, 8), (16, 8)];
    let heads: Vec<ChunkHead> = planned.iter().map(|(first, count)| head(track, *first, *count, grid)).collect();
    let shape = SampleShape::new(i16::ELEMENT, 1);
    let zeros = [0i16; 8];
    let mut samples = vec![0u8; ww_tape::samples::max_encoded_len(Codec::DELTA, shape, zeros.len()).expect("room")];
    let n = ww_tape::samples::encode(Codec::DELTA, shape, &zeros, &mut samples).expect("encoded");
    samples.truncate(n);
    let spec = ColumnSpec {
        kind: ColumnKind::Samples,
        codec: Codec::DELTA,
        param: 0,
        len: samples.len(),
    };
    let mut w = TapeWriter::create_on(MemSink::new(), SyncPolicy::None);
    for h in &heads {
        w.write_chunk(&defs, h, &[(spec, samples.as_slice())]).expect("chunk");
    }
    let tape = w.sink().tape();
    w.close().expect("closed");
    let bytes = tape.to_vec().expect("bytes");

    let r = common::from_bytes(vec![bytes], ReadMode::Prefix).expect("open");
    assert!(r.damage().is_empty(), "no damage: {:?}", r.damage());
    let (got, damage) = r.series_timeline(eventfull_core::TrackId(key().id().get())).expect("timeline");
    let (want, refused) = SeriesTimeline::from_chunks(got.period(), heads.iter());
    assert!(refused.is_empty(), "the heads give the timeline: {refused:?}");
    assert!(damage.is_empty(), "no chunk is damage: {damage:?}");
    assert_eq!(got, want);
}
