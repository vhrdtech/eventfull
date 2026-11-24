//! Series tracks: a run of events and two series round-trips, writes the same bytes twice, keeps its segments
//! and summaries, and reads what damage left.

use std::path::Path;

use eventfull_store::write::{SUMMARY_BLOCK_BYTES_DEFAULT, SUMMARY_BLOCK_BYTES_MAX};
use eventfull_store::{
    ChainReader, CloseAs, Damage, ReadMode, Refused, RunClosed, RunOptions, RunReader, SampleRun, StoreError, default_codec,
};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use ww_tape::{Element, GridDefOwned, SampleShape, SeriesGrid, TrackDefOwned, TrackKindOwned};
use ww_tape_summary::{SeriesStats, SeriesSummarySpec};

use crate::common::{self, Written};

/// Ticks of a 1 ns clock per sample at 48 kHz.
fn period_48k() -> Ratio64 {
    Ratio64::new(62_500, 3).expect("positive")
}

pub(crate) fn series_track(number: u32, clock: u32, label: &str, shape: SampleShape, period: Ratio64, scale: Magnitude) -> TrackDefOwned {
    let stats = SeriesStats::all(shape.element);
    TrackDefOwned {
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: shrink_wrap::UNib32(shape.channels),
            period,
            scale,
            summaries: Some(SeriesSummarySpec { base_shift: 6, stats, clip: None }),
            media: None,
            axes: Vec::new(),
        }),
        items: ww_tape::ItemsOwned::Numbers { element: shape.element, unit: None },
        ..common::track(number, clock, label, "s", eventfull_core::EventsDef::INSTANTS)
    }
}

/// Millivolts on the host clock at 48 kHz, as fixed-point `i32`, with a gap and a change to microvolts.
pub fn voltage() -> TrackDefOwned {
    series_track(
        10,
        1,
        "adc.v",
        SampleShape::scalar(ww_tape::ElementDesc::of(Element::I32)),
        period_48k(),
        Magnitude::pow10(-3),
    )
}

/// Two channels of I/Q pairs of `i16` on the device clock, one sample per 1000 ticks.
pub fn iq() -> TrackDefOwned {
    series_track(
        11,
        2,
        "radio.iq",
        SampleShape::new(ww_tape::ElementDesc::of(Element::ComplexI16), 2),
        Ratio64::new(1000, 1).expect("positive"),
        Magnitude::ONE,
    )
}

/// A seeded ramp of `n` values that wraps inside `T`'s range.
pub fn wave_i32(n: usize, seed: i32) -> Vec<i32> {
    (0..i32::try_from(n).expect("a test-sized count"))
        .map(|i| (i.wrapping_mul(37) + seed).rem_euclid(20_000) - 10_000)
        .collect()
}

fn wave_i16(n: usize, seed: i16) -> Vec<i16> {
    (0..n).map(|i| (i as u16).cast_signed().wrapping_mul(13).wrapping_add(seed)).collect()
}

/// The voltage samples by segment, as written: 4000, then a gap, 1500, then microvolts, 1000.
struct Volts {
    parts: [Vec<i32>; 3],
}

impl Volts {
    fn all(&self) -> Vec<i32> {
        self.parts.concat()
    }
}

pub const V_START: i64 = 1_000_000;
pub const V_GAP: i64 = 900_000_000;

/// Write a run of the [common::workloads] and the two series; returns what was written.
fn write_all(root: &Path, options: RunOptions) -> (RunClosed, Vec<Written>, Volts, Vec<i16>) {
    write_all_in(root, options, eventfull_store::SeriesChain::Own)
}

/// [write_all] with the series in chains `chain` says.
fn write_all_in(root: &Path, options: RunOptions, chain: eventfull_store::SeriesChain) -> (RunClosed, Vec<Written>, Volts, Vec<i16>) {
    let mut w = common::start(root, 9, options);
    w.chain = chain;
    let written = common::push_events(&mut w, 300, 9);
    let (v, q) = (voltage(), iq());
    w.add_series_track(&v, Tick(V_START), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("voltage track");
    w.add_series_track(&q, Tick(0), default_codec(ww_tape::ElementDesc::of(Element::ComplexI16)))
        .expect("iq track");
    let volts = Volts { parts: [wave_i32(4000, 1), wave_i32(1500, 2), wave_i32(1000, 3)] };
    let iq_values = wave_i16(2 * 2 * 3000, 5);
    // interleaved in batches, as a live producer would
    for (part, batch) in volts.parts[0].chunks(700).zip(iq_values.chunks(4 * 500)) {
        w.push_samples(10, part).expect("volts");
        w.push_samples(11, batch).expect("iq");
    }
    w.series_gap(10, Tick(V_GAP)).expect("gap");
    w.push_samples(10, &volts.parts[1]).expect("volts after the gap");
    w.series_rescale(10, Magnitude::pow10(-6)).expect("rescale");
    w.push_samples(10, &volts.parts[2]).expect("microvolts");
    (w.close(CloseAs::Closed).expect("close"), written, volts, iq_values)
}

fn small_chunks() -> RunOptions {
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = 2048;
    o
}

pub fn id(def: &TrackDefOwned) -> eventfull_core::TrackId {
    eventfull_store::describe::track_def_id(def)
}

/// The voltage track's timeline in `v`: three stretches (the gap, then the rescale), ticks of 48 kHz on 1 ns, and
/// every chunk inside one stretch.
fn voltage_timeline(v: &ChainReader<eventfull_store::PieceFiles>) {
    let (timeline, errors) = v.series_timeline(id(&voltage())).expect("timeline");
    assert!(errors.is_empty(), "{errors:?}");
    let first = SeriesGrid::start(0, V_START, Magnitude::pow10(-3));
    let gap = SeriesGrid::start(4000, V_GAP, Magnitude::pow10(-3));
    let stretches: Vec<_> = timeline.stretches().iter().map(|s| (s.first_item.get(), s.grid)).collect();
    assert_eq!(stretches, [(0, first), (4000, gap), (5500, gap.rescaled(Magnitude::pow10(-6)))]);
    // 48 kHz on 1 ns: sample 3 is 62500 ns after sample 0
    assert_eq!(timeline.tick(ww_tape::ItemNum::new(3)), Some(V_START + 62_500));
    assert_eq!(timeline.tick(ww_tape::ItemNum::new(4001)), Some(V_GAP + 20_833));
    assert_eq!(timeline.scale(ww_tape::ItemNum::new(5499)), Some(Magnitude::pow10(-3)));
    assert_eq!(timeline.scale(ww_tape::ItemNum::new(5500)), Some(Magnitude::pow10(-6)));
    for c in v.chunks(id(&voltage())) {
        let s = timeline.stretch_of(ww_tape::ItemNum::new(c.first_item)).expect("a stretch");
        assert_eq!(
            timeline.stretch_of(ww_tape::ItemNum::new(c.first_item + c.count - 1)),
            Some(s),
            "a chunk lies in one stretch"
        );
    }
}

/// Each of `pieces` holds summary blocks, and every series chunk's payload starts aligned.
fn summaries_and_aligned_payloads(pieces: &[eventfull_store::ClosedPiece]) {
    for f in pieces {
        let t = ww_tape::TapeReader::open(ww_tape_fs::FileSource::open(f.path.as_ref().expect("a file")).expect("open")).expect("a piece");
        let entries = t.entries(0).expect("entries");
        assert!(
            entries.iter().any(|e| e.kind == ww_tape::BlockKind::Summary),
            "summary blocks in {}",
            f.path.as_ref().expect("a file").display()
        );
        let block = |e: &ww_tape::index::IndexEntry| {
            t.read_block(0, e, &mut Vec::new()).map(|b| {
                b.chunk()
                    .map(|c| c.columns().next().map(|col| e.offset + c.payload_offset() as u64 + col.offset as u64))
            })
        };
        for e in entries.iter().filter(|e| e.kind == ww_tape::BlockKind::Series) {
            let at = block(e).expect("block").flatten().expect("a column");
            assert_eq!((t.pieces()[0].start + at) % u64::from(ww_tape::ALIGNMENT), 0, "payload aligned");
        }
    }
}

/// How many level-0 summary nodes of `pieces` hold samples on both sides of sample 5500; each at the common scale.
fn nodes_across_5500(pieces: &[eventfull_store::ClosedPiece]) -> usize {
    let mut across = 0;
    for f in pieces {
        let t = ww_tape::TapeReader::open(ww_tape_fs::FileSource::open(f.path.as_ref().expect("a file")).expect("open")).expect("a piece");
        for e in t.entries(0).expect("entries").iter().filter(|e| e.kind == ww_tape::BlockKind::Summary) {
            let mut buf = Vec::new();
            let block = t.read_block(0, e, &mut buf).expect("block");
            let head = block.summary_head().expect("a summary");
            if head.level != 0 {
                continue;
            }
            for i in 0..head.node_count() {
                let (from, n) = head.node_items(i).expect("i is below the node count");
                if from < 5500 && from + n > 5500 {
                    across += 1;
                    assert_eq!(
                        ww_tape_summary::Summary::of_block(&block).and_then(|s| s.scale()),
                        Some(Magnitude::pow10(-6)),
                        "the common scale"
                    );
                }
            }
        }
    }
    across
}

#[test]
fn a_run_with_events_and_two_series_round_trips() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, written, volts, iq_values) = write_all(root.path(), small_chunks());
    assert_eq!(done.series.len(), 2);
    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    common::assert_items(&r.events, &written);
    assert_eq!(r.events.end(), ww_tape::piece::ChainEnd::Closed { reason: ww_tape::CloseReason::Closed });
    assert_eq!(r.series.len(), 2);

    let v = &r.series[&id(&voltage())];
    assert_eq!(v.end(), ww_tape::piece::ChainEnd::Closed { reason: ww_tape::CloseReason::Closed });
    assert!(v.chunks(id(&voltage())).len() > 5, "several chunks");
    let all = volts.all();
    assert_eq!(
        v.samples::<i32>(id(&voltage()), None).expect("samples").runs,
        vec![SampleRun { first_index: 0, values: all.clone(), suspect: false }]
    );
    assert_eq!(
        v.samples::<i32>(id(&voltage()), Some(3990..4010)).expect("across the gap").runs,
        vec![SampleRun {
            first_index: 3990,
            values: all[3990..4010].to_vec(),
            suspect: false
        }]
    );
    voltage_timeline(v);

    // every piece of a series chain has its summaries and aligned chunk payloads
    summaries_and_aligned_payloads(&done.series[&id(&voltage())]);
    // summaries go on across the change of scale: a level-0 node holds samples on both sides, at microvolts
    let across = nodes_across_5500(&done.series[&id(&voltage())]);
    assert_eq!(across, 1, "one level-0 node spans the rescale");

    let q = &r.series[&id(&iq())];
    assert_eq!(
        q.samples::<i16>(id(&iq()), None).expect("samples").runs,
        vec![SampleRun { first_index: 0, values: iq_values, suspect: false }]
    );
    let refused = q.samples::<i32>(id(&iq()), None);
    assert!(refused.is_err(), "samples of another type than the element");
    let def = q.described().track_by_id(id(&iq())).expect("the chain describes its track");
    assert_eq!(def, &iq());
    assert!(q.described().run.is_some(), "every chain carries the run record");
}

#[test]
fn series_with_events_write_the_same_bytes_twice() {
    let (a, b) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let mut o = small_chunks();
    o.cut.chunks = exact_units::Count::new(4);
    let (done_a, ..) = write_all(a.path(), o.clone());
    write_all(b.path(), o);
    assert!(done_a.series.values().all(|p| p.len() > 1), "several pieces per series chain");
    let (fa, fb) = (crate::determinism::files(a.path()), crate::determinism::files(b.path()));
    assert_eq!(fa.len(), fb.len());
    for ((name_a, bytes_a), (name_b, bytes_b)) in fa.iter().zip(&fb) {
        assert_eq!(name_a, name_b);
        assert!(bytes_a == bytes_b, "{name_a} differs");
    }
}

#[test]
fn a_series_chain_cut_at_its_head_keeps_its_grids() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = small_chunks();
    o.cut.chunks = exact_units::Count::new(3);
    let (done, _, volts, _) = write_all(root.path(), o);
    let pieces = &done.series[&id(&voltage())];
    assert!(pieces.len() > 3);
    // the pieces after the gap, alone
    let tail: Vec<Vec<u8>> = pieces[pieces.len() - 2..]
        .iter()
        .map(|f| std::fs::read(f.path.as_ref().expect("a file")).expect("read"))
        .collect();
    let r = ChainReader::from_bytes(tail, ReadMode::Prefix).expect("open");
    let runs = r.samples::<i32>(id(&voltage()), None).expect("samples").runs;
    assert_eq!(runs.len(), 1);
    let from = runs[0].first_index as usize;
    assert!(from > 0);
    assert_eq!(runs[0].values, volts.all()[from..]);
    let (timeline, errors) = r.series_timeline(id(&voltage())).expect("timeline");
    assert!(errors.is_empty(), "{errors:?}");
    assert!(
        timeline.stretch_of(ww_tape::ItemNum::new(from as u64)).is_some(),
        "the chunk's own grid times the first sample"
    );
    assert_eq!(
        timeline.tick(ww_tape::ItemNum::new(5999)),
        Some(V_GAP + period_48k().apply_rounded(1999, ww_tape::Rounding::Floor).expect("fits"))
    );
}

#[test]
fn the_writer_refuses_series_out_of_rule() {
    use eventfull_store::{Refused, StoreError};
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 4, RunOptions::deterministic());
    let def = voltage();
    let state = TrackDefOwned { repeat: ww_tape::TrackRepeat::STATE, ..def.clone() };
    assert!(w.add_series_track(&state, Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32))).is_err());
    assert!(matches!(w.add_events_track(&def), Err(StoreError::Refused(Refused::WrongKind { .. }))));
    assert!(w.add_series_track(&def, Tick(0), ww_tape::Codec::ALP).is_err(), "a float codec for integers");
    w.add_series_track(&def, Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    assert!(w.push_samples(10, &[1.0f32]).is_err(), "floats on an integer track");
    w.push_samples(10, &[1i32, 2, 3]).expect("samples");
    assert!(w.series_gap(10, Tick(20_000)).is_err(), "a gap that goes back in time");
    // samples 0 to 2 at 48 kHz from 0: the last at 41 666 ns; a period rounded up is 20 834 ns
    assert!(w.series_gap(10, Tick(41_666 + 20_834)).is_err(), "a new grid within a period of the last sample");
    w.series_gap(10, Tick(41_666 + 20_835)).expect("a gap of more than a period");
    let bad_shape = series_track(
        12,
        1,
        "x",
        SampleShape { element: ww_tape::ElementDesc::of(Element::I32), channels: 0 },
        period_48k(),
        Magnitude::ONE,
    );
    assert!(
        w.add_series_track(&bad_shape, Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32)))
            .is_err(),
        "no channels"
    );
}

/// The kinds of the blocks of a file, in order.
/// Blocks of puts (marked repeat) in the file at `path`, and the other record blocks.
fn record_blocks(path: &Path) -> (usize, usize) {
    let mut blocks = ww_tape::FileBlocks::with_recovery(std::fs::File::open(path).expect("open"), ww_tape::Recovery::Prefix);
    let (mut puts, mut other) = (0, 0);
    while let Some(Ok(b)) = blocks.next_block() {
        match (b.kind, b.is_repeat()) {
            (ww_tape::BlockKind::Records, true) => puts += 1,
            (ww_tape::BlockKind::Records, false) => other += 1,
            _ => {}
        }
    }
    (puts, other)
}

#[test]
fn a_gap_writes_no_puts_of_the_series() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 6, RunOptions::deterministic());
    let def = voltage();
    w.add_series_track(&def, Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    let gaps: i32 = 200;
    for i in 0..gaps {
        w.push_samples(10, &[i]).expect("a sample");
        w.series_gap(10, Tick(i64::from(i + 1) * 1_000_000)).expect("gap");
    }
    w.push_samples(10, &[0]).expect("a sample");
    let done = w.close(CloseAs::Closed).expect("close");
    let grids = gaps as usize + 1;
    let (puts, other) = record_blocks(done.series[&id(&def)][0].path.as_ref().expect("a file"));
    assert_eq!(other, 1, "a series chain's records are puts, and the block of the close's facts");
    // the chunk heads carry the grids: puts only for the definitions and the run's items
    assert!(puts < 10, "{puts} blocks of puts for {grids} grids");
    let r = ChainReader::open_dir(&done.dir.as_ref().expect("a folder").series(id(&def)), ReadMode::Prefix).expect("open");
    assert_eq!(r.series_timeline(id(&def)).expect("timeline").0.stretches().len(), grids);
}

/// A restart at another scale is one new stretch; a gap then a rescale would leave one without samples.
#[test]
fn a_restart_at_a_new_scale_is_one_stretch() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 7, RunOptions::deterministic());
    let def = voltage();
    w.add_series_track(&def, Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    w.push_samples(10, &wave_i32(300, 1)).expect("millivolts");
    w.series_restart(10, Tick(V_GAP), Magnitude::pow10(-6)).expect("restart");
    w.push_samples(10, &wave_i32(200, 2)).expect("microvolts");
    let refused = w.series_gap(10, Tick(2 * V_GAP)).and_then(|()| w.series_rescale(10, Magnitude::pow10(-3)));
    assert!(matches!(refused, Err(StoreError::Refused(Refused::BadItem { .. }))), "{refused:?}");
    let done = w.close(CloseAs::Closed).expect("close");
    let r = ChainReader::open_dir(&done.dir.as_ref().expect("a folder").series(id(&def)), ReadMode::Prefix).expect("open");
    let (timeline, errors) = r.series_timeline(id(&def)).expect("timeline");
    assert!(errors.is_empty(), "{errors:?}");
    let stretches: Vec<_> = timeline.stretches().iter().map(|s| (s.first_item.get(), s.end_item.get(), s.grid)).collect();
    assert_eq!(
        stretches,
        [
            (0, 300, SeriesGrid::start(0, 0, Magnitude::pow10(-3))),
            (300, 500, SeriesGrid::start(300, V_GAP, Magnitude::pow10(-6)))
        ]
    );
    assert!(timeline.gap_before(1));
}

/// The summary blocks of `pieces` at level `level`: how many, and the longest.
fn summary_blocks(pieces: &[eventfull_store::ClosedPiece], level: u8) -> (usize, usize) {
    let (mut count, mut longest) = (0, 0);
    for f in pieces {
        let t = ww_tape::TapeReader::open(ww_tape_fs::FileSource::open(f.path.as_ref().expect("a file")).expect("open")).expect("a piece");
        for e in t.entries(0).expect("entries").iter().filter(|e| e.kind == ww_tape::BlockKind::Summary) {
            let mut buf = Vec::new();
            let block = t.read_block(0, e, &mut buf).expect("block");
            if block.summary_head().expect("a summary").level == level {
                count += 1;
                longest = longest.max(buf.len());
            }
        }
    }
    (count, longest)
}

/// Three `i16` channels of `frames` frames at 48 kHz in a run written with `options`: the run, the track and its
/// level-0 nodes over all samples.
fn three_channels(
    root: &Path,
    options: RunOptions,
    frames: usize,
) -> (RunClosed, eventfull_core::TrackId, Vec<eventfull_store::SummaryNode>) {
    let mut w = common::start(root, 8, options);
    let def = series_track(
        10,
        1,
        "phase",
        SampleShape::new(ww_tape::ElementDesc::of(Element::I16), 3),
        period_48k(),
        Magnitude::ONE,
    );
    w.add_series_track(&def, Tick(0), ww_tape::Codec::RAW).expect("track");
    for part in wave_i16(3 * frames, 7).chunks(3 * 4096) {
        w.push_samples(10, part).expect("samples");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    let r = ChainReader::open_dir(&done.dir.as_ref().expect("a folder").series(id(&def)), ReadMode::Prefix).expect("open");
    let nodes = r.series_reads(id(&def)).expect("reads").summaries(0, 0..frames as u64).expect("level 0").nodes;
    (done, id(&def), nodes)
}

#[test]
fn summary_blocks_hold_up_to_the_runs_bytes() {
    let frames = 200_000;
    let (a, b) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let mut small = RunOptions::deterministic();
    small.summary_block_bytes = 2048;
    let (done_small, track, nodes_small) = three_channels(a.path(), small, frames);
    let (done, _, nodes) = three_channels(b.path(), RunOptions::deterministic(), frames);
    assert_eq!(nodes.len(), frames.div_ceil(64), "a level-0 node a 64 samples");
    // compared as text: a statistic not kept is NaN, which equals nothing
    assert_eq!(format!("{nodes:?}"), format!("{nodes_small:?}"), "the same nodes in larger blocks");
    let (count_small, longest_small) = summary_blocks(&done_small.series[&track], 0);
    let (count, longest) = summary_blocks(&done.series[&track], 0);
    assert!(longest_small <= 2048, "{longest_small} bytes");
    assert!(longest <= SUMMARY_BLOCK_BYTES_DEFAULT as usize, "{longest} bytes");
    assert!(count * 16 < count_small, "{count} blocks of 64 KiB against {count_small} of 2 KiB");
}

#[test]
fn summary_blocks_above_the_max_are_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.summary_block_bytes = SUMMARY_BLOCK_BYTES_MAX + 1;
    let run = eventfull_store::RunWriter::create(root.path(), &common::run_record(8), o);
    assert!(
        matches!(run, Err(StoreError::Refused(Refused::SummaryBlockAboveMax { bytes, max })) if bytes == SUMMARY_BLOCK_BYTES_MAX + 1 && max == SUMMARY_BLOCK_BYTES_MAX),
        "{:?}",
        run.err()
    );
}

#[test]
fn series_chunks_stay_within_a_block() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = usize::MAX;
    let mut w = common::start(root.path(), 8, o);
    let channels = 65_535;
    let def = series_track(
        10,
        1,
        "wide",
        SampleShape::new(ww_tape::ElementDesc::of(Element::I64), channels),
        period_48k(),
        Magnitude::ONE,
    );
    let def = TrackDefOwned {
        kind: match def.kind {
            TrackKindOwned::Series(s) => TrackKindOwned::Series(GridDefOwned { summaries: None, ..s }),
            k => k,
        },
        ..def
    };
    w.add_series_track(&def, Tick(0), ww_tape::Codec::RAW).expect("track");
    // 130 frames of 512 KiB: 65 MiB, over a block
    let values: Vec<i64> = (0..130 * i64::from(channels)).collect();
    w.push_samples(10, &values).expect("samples");
    let done = w.close(CloseAs::Closed).expect("close");
    let r = ChainReader::open_dir(&done.dir.as_ref().expect("a folder").series(id(&def)), ReadMode::Prefix).expect("open");
    assert!(r.chunks(id(&def)).len() >= 2);
    assert!(r.chunks(id(&def)).iter().all(|c| c.len as usize <= ww_tape::MAX_BLOCK_LEN));
    let runs = r.samples::<i64>(id(&def), None).expect("samples").runs;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].values, values);
}

#[test]
fn a_reader_names_exactly_the_chain_that_is_missing() {
    use eventfull_core::ChainRef;
    let chains = [ChainRef::Shared, ChainRef::Stream(id(&voltage())), ChainRef::Stream(id(&iq()))];
    for gone in chains {
        let root = tempfile::tempdir().expect("scratch");
        let (done, written, volts, iq_values) = write_all(root.path(), small_chunks());
        let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
        assert!(r.missing.is_empty() && r.failed.is_empty());
        assert_eq!(r.manifest.keys().copied().collect::<Vec<_>>(), chains);
        let dir = match gone {
            ChainRef::Stream(t) => done.dir.as_ref().expect("a folder").series(t),
            _ => done.dir.as_ref().expect("a folder").events(),
        };
        std::fs::remove_dir_all(dir).expect("remove a chain");
        let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("a missing chain is no error");
        assert_eq!(r.missing, [gone], "{gone:?} removed");
        assert!(r.failed.is_empty());
        // what is there still reads
        if gone != ChainRef::Shared {
            common::assert_items(&r.events, &written);
        }
        if let Some(v) = r.series.get(&id(&voltage())) {
            assert_eq!(v.samples::<i32>(id(&voltage()), None).expect("samples").runs[0].values, volts.all());
        }
        if let Some(q) = r.series.get(&id(&iq())) {
            assert_eq!(q.samples::<i16>(id(&iq()), None).expect("samples").runs[0].values, iq_values);
        }
    }
}

#[test]
fn damage_in_one_chain_hides_no_other() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, written, volts, iq_values) = write_all(root.path(), small_chunks());
    let clean = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    let v = &clean.series[&id(&voltage())];
    let hit = v.chunks(id(&voltage()))[3];
    let at = v.pieces()[hit.piece];
    let path = &done.series[&id(&voltage())][at.source].path.as_ref().expect("a file");
    let mut bytes = std::fs::read(path).expect("read");
    bytes[(hit.offset + u64::from(hit.len) - 8) as usize] ^= 0x20;
    std::fs::write(path, bytes).expect("write");

    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("damage is no error");
    assert!(r.missing.is_empty() && r.failed.is_empty());
    let read = r.series[&id(&voltage())].samples::<i32>(id(&voltage()), None).expect("samples");
    assert_eq!(
        read.runs,
        vec![SampleRun {
            first_index: 0,
            values: volts.all()[..hit.first_item as usize].to_vec(),
            suspect: false
        }]
    );
    assert_eq!(
        read.stopped,
        Some(Damage::new(at.source, hit.offset, u64::from(hit.len)).with_ordinals(hit.first_item, hit.first_item + hit.count))
    );
    let q = r.series[&id(&iq())].samples::<i16>(id(&iq()), None).expect("samples");
    assert_eq!((q.runs[0].values.clone(), q.stopped), (iq_values, None));
    common::assert_items(&r.events, &written);
}

#[test]
fn an_empty_events_chain_reads_as_missing_beside_the_series() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, _, _, iq_values) = write_all(root.path(), small_chunks());
    std::fs::remove_dir_all(done.dir.as_ref().expect("a folder").events()).expect("remove the events chain");
    // what a crash right after the events folder was made leaves
    std::fs::create_dir(done.dir.as_ref().expect("a folder").events()).expect("an empty events chain");
    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("an empty events chain is no error");
    assert!(r.events.pieces().is_empty());
    assert_eq!(r.events.end(), ww_tape::piece::ChainEnd::Unclosed);
    assert_eq!(r.missing, [eventfull_core::ChainRef::Shared]);
    assert_eq!(r.series[&id(&iq())].samples::<i16>(id(&iq()), None).expect("samples").runs[0].values, iq_values);
}

#[test]
fn a_series_started_late_is_in_the_manifests_written_after_it() {
    use eventfull_core::ChainRef;
    let root = tempfile::tempdir().expect("scratch");
    let mut o = small_chunks();
    o.cut.chunks = exact_units::Count::new(2);
    let mut w = common::start(root.path(), 13, o);
    let written = common::push_events(&mut w, 400, 13);
    let v = voltage();
    w.add_series_track(&v, Tick(V_START), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("voltage");
    let before = wave_i32(3000, 1);
    w.push_samples(10, &before).expect("samples");
    let late = series_track(
        12,
        1,
        "adc.late",
        SampleShape::scalar(ww_tape::ElementDesc::of(Element::I16)),
        period_48k(),
        Magnitude::ONE,
    );
    w.add_series_track(&late, Tick(V_START), default_codec(ww_tape::ElementDesc::of(Element::I16)))
        .expect("late track");
    let late_values = wave_i16(3000, 7);
    w.push_samples(12, &late_values).expect("late samples");
    let after = wave_i32(3000, 2);
    w.push_samples(10, &after).expect("samples");
    let done = w.close(CloseAs::Closed).expect("close");

    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    assert_eq!(r.missing, [] as [eventfull_core::ChainRef; 0]);
    // the manifest is ordered by chain, series chains by track id
    let mut chains = vec![ChainRef::Shared, ChainRef::Stream(id(&v)), ChainRef::Stream(id(&late))];
    chains.sort();
    assert_eq!(r.manifest.keys().copied().collect::<Vec<_>>(), chains);
    common::assert_items(&r.events, &written);
    assert_eq!(r.series[&id(&late)].samples::<i16>(id(&late), None).expect("samples").runs[0].values, late_values);
    assert_eq!(
        r.series[&id(&v)].samples::<i32>(id(&v), None).expect("samples").runs[0].values,
        [before, after].concat()
    );

    let lists_late = |path: &Path| {
        let r = ChainReader::from_bytes(vec![std::fs::read(path).expect("read")], ReadMode::Prefix).expect("a piece");
        r.described().manifest.contains_key(&ChainRef::Stream(id(&late)))
    };
    let pieces = &done.series[&id(&v)];
    assert!(pieces.len() > 2, "{} pieces", pieces.len());
    assert!(
        !lists_late(pieces[0].path.as_ref().expect("a file")),
        "a piece written before the late track doesn't name it"
    );
    assert!(lists_late(pieces[pieces.len() - 1].path.as_ref().expect("a file")), "the newest piece names it");
    assert!(
        lists_late(done.events[done.events.len() - 1].path.as_ref().expect("a file")),
        "the events chain's finish names it"
    );
}

#[test]
fn a_float_series_is_noted_in_every_chain() {
    use eventfull_core::StoreNote;
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 14, small_chunks());
    let fixed = voltage();
    w.add_series_track(&fixed, Tick(V_START), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("fixed point");
    let float = series_track(
        12,
        1,
        "adc.f",
        SampleShape::scalar(ww_tape::ElementDesc::of(Element::F32)),
        period_48k(),
        Magnitude::ONE,
    );
    assert_eq!(default_codec(ww_tape::ElementDesc::of(Element::F32)), ww_tape::Codec::ALP, "floats default to ALP");
    w.add_series_track(&float, Tick(V_START), default_codec(ww_tape::ElementDesc::of(Element::F32)))
        .expect("float");
    let values: Vec<f32> = (0..3000).map(|i| i as f32 * 0.25).collect();
    w.push_samples(12, &values).expect("samples");
    let done = w.close(CloseAs::Closed).expect("close");

    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    let want = [StoreNote::FloatSeries { track: id(&float) }];
    assert_eq!(r.events.described().notes, want, "the events chain");
    assert_eq!(r.series[&id(&fixed)].described().notes, want, "the fixed-point track's chain");
    let floats = &r.series[&id(&float)];
    assert_eq!(floats.described().notes, want);
    assert_eq!(floats.samples::<f32>(id(&float), None).expect("samples").runs[0].values, values);
}

#[test]
fn own_chains_past_the_limit_are_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.own_chains_max = 1;
    let mut w = common::start(root.path(), 12, o);
    w.add_series_track(&voltage(), Tick(V_START), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("the first");
    let e = w
        .add_series_track(&iq(), Tick(0), default_codec(ww_tape::ElementDesc::of(Element::ComplexI16)))
        .expect_err("past the limit");
    assert!(matches!(e, StoreError::Refused(Refused::OwnChainsMax { max: 1 })), "{e}");
    let chains = std::fs::read_dir(w.dir().expect("a folder").path())
        .expect("list")
        .filter(|e| e.as_ref().is_ok_and(|e| e.path().is_dir()))
        .count();
    assert_eq!(chains, 2, "no chain folder for the refused track");
    w.push_samples(10, &wave_i32(100, 1)).expect("the first goes on");
    w.chain = eventfull_store::SeriesChain::Shared;
    w.add_series_track(&iq(), Tick(0), default_codec(ww_tape::ElementDesc::of(Element::ComplexI16)))
        .expect("a series in the shared chain is not limited");
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn series_in_the_shared_chain_round_trip_across_cuts() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = small_chunks();
    o.cut.chunks = exact_units::Count::new(7);
    let (done, written, volts, iq_values) = write_all_in(root.path(), o, eventfull_store::SeriesChain::Shared);
    assert!(done.series.is_empty(), "no chain of their own");
    assert!(done.events.len() > 3, "{} pieces", done.events.len());
    let names: Vec<_> = std::fs::read_dir(done.dir.as_ref().expect("a folder").path())
        .expect("list")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(
        names.contains(&"events".into()) && names.contains(&eventfull_store::recover::WRITER_LOCK.into()),
        "one chain folder, and the run's writer lock: {names:?}"
    );
    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    common::assert_items(&r.events, &written);
    let v = r.chain_of(id(&voltage()));
    assert_eq!(
        v.samples::<i32>(id(&voltage()), None).expect("samples").runs,
        vec![SampleRun { first_index: 0, values: volts.all(), suspect: false }]
    );
    let (timeline, errors) = v.series_timeline(id(&voltage())).expect("timeline");
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(timeline.stretches().len(), 3);
    assert_eq!(
        r.chain_of(id(&iq())).samples::<i16>(id(&iq()), None).expect("samples").runs,
        vec![SampleRun { first_index: 0, values: iq_values, suspect: false }]
    );
    let shared = &r.manifest[&eventfull_core::ChainRef::Shared];
    assert!(
        shared.contains(&id(&voltage())) && shared.contains(&id(&iq())),
        "the manifest names them in the shared chain"
    );
    // every piece holding a voltage chunk holds its summaries, and reads alone with its grids
    let mut pieces_with_chunks = 0;
    for f in &done.events {
        let t = ww_tape::TapeReader::open(ww_tape_fs::FileSource::open(f.path.as_ref().expect("a file")).expect("open")).expect("a piece");
        let entries = t.entries(0).expect("entries");
        let ours = |kind| entries.iter().any(|e| e.kind == kind && e.number == 10);
        if ours(ww_tape::BlockKind::Series) {
            pieces_with_chunks += 1;
            assert!(ours(ww_tape::BlockKind::Summary), "summaries in {}", f.path.as_ref().expect("a file").display());
            let alone = ChainReader::from_bytes(vec![std::fs::read(f.path.as_ref().expect("a file")).expect("read")], ReadMode::Prefix)
                .expect("alone");
            let (timeline, errors) = alone.series_timeline(id(&voltage())).expect("timeline");
            assert!(
                errors.is_empty() && !timeline.stretches().is_empty(),
                "the grids in {}",
                f.path.as_ref().expect("a file").display()
            );
        }
    }
    assert!(pieces_with_chunks > 1, "the series spans pieces");
}

#[test]
fn a_series_goes_to_its_own_chain_by_its_declared_rate() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 14, RunOptions::deterministic());
    w.chain = eventfull_store::SeriesChain::Auto;
    // 48 kHz of i32: 192 kB/s, below 1 MiB/s
    w.add_series_track(&voltage(), Tick(V_START), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("voltage");
    // 1 MHz of two channels of complex i16: 8 MB/s
    w.add_series_track(&iq(), Tick(0), default_codec(ww_tape::ElementDesc::of(Element::ComplexI16)))
        .expect("iq");
    assert!(!w.series[&10].has_own_chain());
    assert!(w.series[&11].has_own_chain());
    let done = w.close(CloseAs::Closed).expect("close");
    assert_eq!(done.series.keys().copied().collect::<Vec<_>>(), [id(&iq())]);
}

#[test]
fn set_current_points_every_series_track_at_the_run_in_any_chain() {
    for chain in [eventfull_store::SeriesChain::Own, eventfull_store::SeriesChain::Shared] {
        let root = tempfile::tempdir().expect("scratch");
        let (done, _, _, _) = write_all_in(root.path(), small_chunks(), chain);
        let run = done.id;
        let store = eventfull_store::Store::open(
            eventfull_store::StoreRoots::one(root.path()),
            eventfull_store::StoreOptions {
                session: Some(1),
                ..eventfull_store::StoreOptions::deterministic()
            },
        )
        .expect("open");
        let moved = store.set_current(run).expect("current");
        for series in [id(&voltage()), id(&iq())] {
            assert!(moved.contains(&series), "{chain:?}: {moved:?}");
            assert_eq!(store.pointer(series).expect("pointer")[0].run, run, "{chain:?}");
        }
    }
}

#[test]
fn a_chunk_whose_head_is_damaged_is_named_by_the_timeline() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 7, RunOptions::deterministic());
    let def = voltage();
    w.add_series_track(&def, Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    w.push_samples(10, &wave_i32(100, 1)).expect("samples");
    w.series_gap(10, Tick(1_000_000_000)).expect("gap");
    w.push_samples(10, &wave_i32(100, 2)).expect("samples");
    let done = w.close(CloseAs::Closed).expect("close");
    // the series' own chain, one piece: a byte of the second grid's chunk head flipped
    let path = &done.series[&id(&def)][0].path.as_ref().expect("a file");
    let mut bytes = std::fs::read(path).expect("read");
    let clean = ChainReader::from_bytes(vec![bytes.clone()], ReadMode::Prefix).expect("open");
    let second = clean
        .chunks(id(&def))
        .iter()
        .find(|c| c.first_item == 100)
        .copied()
        .expect("the second grid's chunk");
    bytes[(second.offset + 40) as usize] ^= 0x10;
    let r = ChainReader::from_bytes(vec![bytes], ReadMode::Prefix).expect("open");
    let (timeline, damage) = r.series_timeline(id(&def)).expect("timeline");
    assert_eq!(damage.iter().map(|d| d.offset).collect::<Vec<_>>(), [second.offset], "the chunk named");
    assert_eq!(timeline.stretches().len(), 1, "the first grid only");
    assert_eq!(timeline.tick(ww_tape::ItemNum::new(150)), None, "no grid times the lost chunk's samples");
    let read = r.samples::<i32>(id(&def), None).expect("samples");
    assert_eq!(read.stopped.map(|d| d.offset), Some(second.offset), "the read stops at the damaged chunk");
}

/// The pieces of the voltage series' own chain of a run of `samples` from tick `start`, sealed every `frames` samples,
/// a piece per chunk.
fn voltage_pieces(root: &Path, start: i64, samples: usize, frames: usize) -> Vec<Vec<u8>> {
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = frames * 4;
    o.cut.chunks = exact_units::Count::new(1);
    std::fs::create_dir_all(root).expect("root");
    let mut w = common::start(root, 21, o);
    w.add_series_track(&voltage(), Tick(start), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    w.push_samples(10, &wave_i32(samples, 1)).expect("samples");
    let done = w.close(CloseAs::Closed).expect("close");
    done.series[&id(&voltage())]
        .iter()
        .map(|f| std::fs::read(f.path.as_ref().expect("a file")).expect("read"))
        .collect()
}

#[test]
fn a_chunk_the_timeline_refuses_gives_no_samples() {
    let root = tempfile::tempdir().expect("scratch");
    // one run's first piece holds samples 0 to 99; the same run written again on another grid holds 60 to 119 in its
    // second piece, which links to the first: that chunk overlaps
    let a = voltage_pieces(&root.path().join("a"), 0, 200, 100);
    let b = voltage_pieces(&root.path().join("b"), 1_000_000_000, 240, 60);
    for mode in [ReadMode::Prefix, ReadMode::Salvage] {
        let r = ChainReader::from_bytes(vec![a[0].clone(), b[1].clone()], mode).expect("open");
        let over = r
            .chunks(id(&voltage()))
            .iter()
            .find(|c| c.first_item == 60)
            .copied()
            .expect("the overlapping chunk");
        let (_, damage) = r.series_timeline(id(&voltage())).expect("timeline");
        assert!(damage.iter().any(|d| d.offset == over.offset), "{mode:?}: the timeline refuses it: {damage:?}");
        let read = r.samples::<i32>(id(&voltage()), None).expect("samples");
        let last = read.runs.iter().map(|r| r.first_index + r.values.len() as u64).max();
        assert_eq!(last, Some(100), "{mode:?}: no sample of the refused chunk");
        match mode {
            ReadMode::Prefix => assert_eq!(read.stopped.map(|d| d.offset), Some(over.offset), "the read stops at it"),
            ReadMode::Salvage => assert_eq!(read.stopped, None, "a salvaging read leaves it out"),
        }
        // a read of samples only the refused chunk holds meets it; with a refusal, a read looks from the first chunk
        let tail = r.samples::<i32>(id(&voltage()), Some(100..110)).expect("samples");
        assert_eq!(tail.chunks_visited, 2, "{mode:?}: both chunks");
        assert!(tail.runs.is_empty(), "{mode:?}: no sample of the refused chunk");
        if mode == ReadMode::Prefix {
            assert_eq!(tail.stopped.map(|d| d.offset), Some(over.offset), "the tail's read stops at it too");
        }
    }
}

/// A read of a few samples looks at the chunks holding them, however many chunks the track has before them: a
/// lane followed while its run grows reads its new samples at a cost that doesn't grow with the run.
#[test]
fn a_read_of_a_range_looks_at_its_chunks_alone() {
    let root = tempfile::tempdir().expect("scratch");
    for chunks in [10u64, 400] {
        let pieces = voltage_pieces(&root.path().join(chunks.to_string()), 0, chunks as usize * 10, 10);
        let r = ChainReader::from_bytes(pieces, ReadMode::Prefix).expect("open");
        let whole = r.samples::<i32>(id(&voltage()), None).expect("samples");
        assert_eq!(whole.chunks_visited, chunks as usize, "every chunk for the whole track");
        let values = &whole.runs[0].values;
        let end = chunks * 10;
        for (range, visited) in [
            (end - 10..end, 1),
            (end - 15..end - 5, 2),
            (end - 3..end + 50, 1),
            (end..end + 5, 0),
        ] {
            let read = r.samples::<i32>(id(&voltage()), Some(range.clone())).expect("samples");
            assert_eq!(read.chunks_visited, visited, "{chunks} chunks, samples {range:?}");
            let got: Vec<i32> = read.runs.iter().flat_map(|run| run.values.iter().copied()).collect();
            let want = values.get(range.start as usize..(range.end.min(end)) as usize).unwrap_or_default();
            assert_eq!(got, want, "{chunks} chunks, samples {range:?}");
        }
    }
}

/// A gap before the first sample moves the first sample's tick: a producer declaring its tracks early learns it later.
#[test]
fn a_gap_before_the_first_sample_moves_its_tick() {
    for chain in [eventfull_store::SeriesChain::Shared, eventfull_store::SeriesChain::Own] {
        let root = tempfile::tempdir().expect("scratch");
        let mut w = common::start(root.path(), 8, RunOptions::deterministic());
        w.chain = chain;
        let def = voltage();
        w.add_series_track(&def, Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32)))
            .expect("track");
        w.series_gap(10, Tick(5_000_000)).expect("a gap before any sample");
        w.series_gap(10, Tick(7_000_000)).expect("and again");
        w.push_samples(10, &wave_i32(100, 3)).expect("samples");
        let done = w.close(CloseAs::Closed).expect("close");
        let dir = done.dir.as_ref().expect("a folder");
        let path = if matches!(chain, eventfull_store::SeriesChain::Own) {
            dir.series(id(&def))
        } else {
            dir.events()
        };
        let r = ChainReader::open_dir(&path, ReadMode::Prefix).expect("open");
        let (timeline, errors) = r.series_timeline(id(&def)).expect("timeline");
        assert!(errors.is_empty(), "{chain:?}: {errors:?}");
        let stretches: Vec<_> = timeline.stretches().iter().map(|s| (s.first_item.get(), s.end_item.get(), s.grid)).collect();
        assert_eq!(
            stretches,
            [(0, 100, SeriesGrid::start(0, 7_000_000, Magnitude::pow10(-3)))],
            "{chain:?}: one stretch at the tick last given"
        );
    }
}
