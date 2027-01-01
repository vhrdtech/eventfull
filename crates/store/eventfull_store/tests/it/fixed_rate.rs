//! Fixed-rate series as a recorder writes them: two rates in one run read back exactly, summaries equal a naive
//! model at every level, a zoomed-out read costs the same at 1 min and at 10 h, and the codec follows the chain.

use eventfull_store::{ChainReader, CloseAs, ReadMode, RunOptions, SampleRun, SeriesChain, SummaryNode};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use ww_tape::{Codec, Element, GridDefOwned, SampleShape, SeriesGrid, TrackDefOwned, TrackKindOwned};
use ww_tape_summary::{SeriesStats, SeriesSummarySpec, Value};

use crate::common::{self, HOST};

fn series(number: u32, label: &str, shape: SampleShape, period: Ratio64, base_shift: u8) -> TrackDefOwned {
    TrackDefOwned {
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: shrink_wrap::UNib32(shape.channels),
            period,
            scale: Magnitude::pow10(-3),
            summaries: Some(SeriesSummarySpec { base_shift, stats: SeriesStats::all(shape.element), clip: None }),
            media: None,
            axes: Vec::new(),
        }),
        items: ww_tape::ItemsOwned::Numbers { element: shape.element, unit: None },
        ..common::track(number, 1, label, "s", eventfull_core::EventsDef::INSTANTS)
    }
}

fn id(def: &TrackDefOwned) -> eventfull_core::TrackId {
    eventfull_store::describe::track_def_id(def)
}

/// 48 kHz on a 1 ns clock: 62500/3 ns per sample.
fn audio() -> TrackDefOwned {
    series(
        1,
        "mic",
        SampleShape::scalar(ww_tape::ElementDesc::of(Element::I32)),
        Ratio64::new(62_500, 3).expect("positive"),
        6,
    )
}

/// 100 kHz of complex i16, two channels.
fn radio() -> TrackDefOwned {
    series(
        2,
        "iq",
        SampleShape::new(ww_tape::ElementDesc::of(Element::ComplexI16), 2),
        Ratio64::new(10_000, 1).expect("positive"),
        4,
    )
}

/// A seeded walk of `n` values within ±`range`.
fn walk(n: usize, seed: u64, range: i64) -> Vec<i64> {
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut v = 0i64;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            v = (v + (x % 2001).cast_signed() - 1000).clamp(-range, range);
            v
        })
        .collect()
}

/// What was written of one series: the values, and the flags of each frame.
struct Written {
    values: Vec<i64>,
    flags: Vec<u32>,
    lanes: usize,
}

const AUDIO_START: i64 = 5_000;
const AUDIO_GAP: i64 = 2_000_000_000;

/// A run with the 48 kHz and the 100 kHz series, pushed in a driver's batches with some flags, the audio with a gap.
/// `chains`: where the audio and the radio go.
fn write(root: &std::path::Path, options: RunOptions, chains: [SeriesChain; 2]) -> (common::RunAt, Written, Written) {
    let mut w = common::InProject::create(root, &common::run_record(70), options).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut a = w.add_series_track(&audio(), Tick(AUDIO_START), None, chains[0]).expect("audio");
    let mut r = w.add_series_track(&radio(), Tick(0), None, chains[1]).expect("radio");
    // squares and their sums stay exact in f64 at every level
    let audio_values = walk(48_000, 1, 50_000);
    let radio_values = walk(100_000 * 4, 2, i64::from(i16::MAX));
    let mut aw = Written { values: Vec::new(), flags: Vec::new(), lanes: 1 };
    let mut rw = Written { values: Vec::new(), flags: Vec::new(), lanes: 4 };
    for (i, (ab, rb)) in audio_values.chunks(480).zip(radio_values.chunks(4 * 1000)).enumerate() {
        if i == 50 {
            a.gap(Tick(AUDIO_GAP)).expect("gap");
        }
        // an overrun now and then, and runs of single frames with alternating flags
        let flags = if i % 17 == 3 { 1 << (i % 5) } else { 0 };
        let ab: Vec<i32> = ab.iter().map(|&v| v as i32).collect();
        a.push_flagged(&ab, flags).expect("audio samples");
        aw.values.extend(ab.iter().map(|&v| i64::from(v)));
        aw.flags.extend(std::iter::repeat_n(flags, ab.len()));
        let rb: Vec<i16> = rb.iter().map(|&v| v as i16).collect();
        if i == 7 {
            for (j, frame) in rb.chunks(4).enumerate() {
                let f = (j % 2) as u32 * 8;
                r.push_flagged(frame, f).expect("radio frame");
                rw.flags.push(f);
            }
        } else {
            r.push_flagged(&rb, flags).expect("radio samples");
            rw.flags.extend(std::iter::repeat_n(flags, rb.len() / 4));
        }
        rw.values.extend(rb.iter().map(|&v| i64::from(v)));
    }
    drop((a, r));
    let done = w.close(CloseAs::Closed).expect("close");
    (common::RunAt::new(root, done.id), aw, rw)
}

crate::common::on_both_layouts! {
fn a_48k_and_a_100k_series_in_one_run_read_back_exactly() {
    let root = tempfile::tempdir().expect("scratch");
    let (dir, aw, rw) = write(root.path(), RunOptions::deterministic(), [SeriesChain::Shared, crate::common::own_series()]);
    let r = dir.open(ReadMode::Prefix).expect("open");
    assert!(!r.streams.contains_key(&id(&audio())));
    assert!(r.streams.contains_key(&id(&radio())));
    let a = r.chain_of(id(&audio()));
    let samples = a.samples::<i32>(id(&audio()), None).expect("audio").runs;
    let values: Vec<i64> = samples.iter().flat_map(|s| s.values.iter().map(|&v| i64::from(v))).collect();
    assert_eq!(values, aw.values);
    assert_eq!(samples[0].first_index, 0);
    let (timeline, errors) = a.series_timeline(id(&audio())).expect("timeline");
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        timeline.stretches().iter().map(|s| (s.first_item.get(), s.grid)).collect::<Vec<_>>(),
        [
            (0, SeriesGrid::start(0, AUDIO_START, Magnitude::pow10(-3))),
            (50 * 480, SeriesGrid::start(50 * 480, AUDIO_GAP, Magnitude::pow10(-3))),
        ]
    );
    // exact periods, no time per sample: sample 48 000 * k / 1000 is k ms after the start, to the nanosecond
    assert_eq!(timeline.tick(ww_tape::ItemNum::new(48)), Some(AUDIO_START + 1_000_000));
    assert_eq!(timeline.tick(ww_tape::ItemNum::new(50 * 480 + 3)), Some(AUDIO_GAP + 62_500));
    let q = r.chain_of(id(&radio()));
    let samples = q.samples::<i16>(id(&radio()), None).expect("radio").runs;
    assert_eq!(samples.len(), 1);
    let values: Vec<i64> = samples[0].values.iter().map(|&v| i64::from(v)).collect();
    assert_eq!(values, rw.values);
    let (timeline, _) = q.series_timeline(id(&radio())).expect("timeline");
    assert_eq!(timeline.tick(ww_tape::ItemNum::new(100_000 - 1)), Some(999_990_000));
    // a range read in the middle
    let mid = q.samples::<i16>(id(&radio()), Some(12_345..12_350)).expect("range").runs;
    let want: Vec<i16> = rw.values[4 * 12_345..4 * 12_350].iter().map(|&v| v as i16).collect();
    assert_eq!(mid, vec![SampleRun { first_index: 12_345, values: want, suspect: false }]);
}
}

/// The statistics of samples `from..from + items` of `w`, channel `ch`, as ww_tape keeps them.
fn naive(w: &Written, complex: bool, ch: usize, from: u64, items: u64) -> ww_tape_summary::ChannelStats {
    let parts = if complex { 2 } else { 1 };
    let (lo, hi) = if complex {
        (i64::from(i16::MIN), i64::from(i16::MAX))
    } else {
        (i64::from(i32::MIN), i64::from(i32::MAX))
    };
    let mut s = ww_tape_summary::ChannelStats::empty(ww_tape::ElementDesc::of(if complex { Element::ComplexI16 } else { Element::I32 }));
    let (mut sum, mut sq, mut pow, mut pmax) = ([0i128; 2], [0i128; 2], 0i128, 0i128);
    let (mut min, mut max) = ([i64::MAX; 2], [i64::MIN; 2]);
    for f in from..from + items {
        let f = f as usize;
        let frame = &w.values[f * w.lanes + ch * parts..f * w.lanes + ch * parts + parts];
        for (c, &v) in frame.iter().enumerate() {
            min[c] = min[c].min(v);
            max[c] = max[c].max(v);
            sum[c] += i128::from(v);
            sq[c] += i128::from(v) * i128::from(v);
        }
        if frame.iter().any(|&v| v <= lo || v >= hi) {
            s.clipped += 1;
        }
        if complex {
            let p = i128::from(frame[0]) * i128::from(frame[0]) + i128::from(frame[1]) * i128::from(frame[1]);
            pow += p;
            pmax = pmax.max(p);
        }
        s.flags |= w.flags[f];
    }
    for c in 0..parts {
        s.min[c] = Value::I64(min[c]);
        s.max[c] = Value::I64(max[c]);
        s.sum[c] = sum[c] as f64;
        s.sum_sq[c] = sq[c] as f64;
    }
    if complex {
        s.power_mean = (pow as f64 / items as f64) as f32;
        s.power_max = pmax as f32;
    }
    s
}

/// Every node of every level of `track` equals the naive statistics of its samples.
fn check_levels<P: eventfull_store::PieceSources + Sync>(r: &ChainReader<P>, def: &TrackDefOwned, w: &Written, complex: bool) -> usize {
    let frames = (w.values.len() / w.lanes) as u64;
    let levels = r.series_levels(id(def)).expect("levels");
    assert!(levels.len() >= 3, "{levels:?}");
    let mut checked = 0;
    for (level, _) in levels {
        let read = r.series_summaries(id(def), level, 0..frames).expect("summaries");
        assert_eq!(read.stopped, None);
        let mut next = 0;
        for SummaryNode { first_item, items, node, .. } in &read.nodes {
            assert_eq!(*first_item, next, "level {level}: nodes cover the samples in order");
            next += items;
            assert_eq!(node.scale, Magnitude::pow10(-3));
            for (ch, got) in node.channels.iter().enumerate() {
                let want = naive(w, complex, ch, *first_item, *items);
                let near = |a: f32, b: f32| (a - b).abs() <= b.abs() * 1e-5;
                assert!(near(got.power_mean, want.power_mean), "level {level} node at {first_item}: {got:?} vs {want:?}");
                // a real element stores no power: it reads as none, NaN, which equals nothing
                let power_max = if complex { got.power_max } else { 0.0 };
                let want = ww_tape_summary::ChannelStats { power_max, ..want };
                assert_eq!(
                    ww_tape_summary::ChannelStats { power_mean: want.power_mean, power_max, ..*got },
                    want,
                    "level {level} node at {first_item} channel {ch}"
                );
                checked += 1;
            }
        }
        assert_eq!(next, frames, "level {level} covers the track");
    }
    checked
}

crate::common::on_both_layouts! {
fn summaries_match_a_naive_model_at_every_level() {
    for chain in [crate::common::own_series(), SeriesChain::Shared] {
        let root = tempfile::tempdir().expect("scratch");
        let mut o = RunOptions::deterministic();
        // pieces of a few chunks, so summaries end and start again at cuts
        o.chunk_bytes = 64 << 10;
        o.cut.bytes = exact_units::Bytes::new(300 << 10);
        let (dir, aw, rw) = write(root.path(), o, [chain, chain]);
        let r = dir.open(ReadMode::Prefix).expect("open");
        assert!(check_levels(r.chain_of(id(&audio())), &audio(), &aw, false) > 0);
        assert!(check_levels(r.chain_of(id(&radio())), &radio(), &rw, true) > 0);
        // the flags of an overrun reach the summaries
        let flagged = r
            .chain_of(id(&audio()))
            .series_summaries(id(&audio()), 0, 0..48_000)
            .expect("level 0")
            .nodes
            .iter()
            .filter(|n| n.node.channels[0].flags != 0)
            .count();
        assert!(flagged > 0, "{chain:?}");
    }
}
}

crate::common::on_both_layouts! {
fn a_zoomed_out_read_costs_the_same_at_1_min_and_at_10_h() {
    const PIXELS: u64 = 300;
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::InProject::create(root.path(), &common::run_record(71), RunOptions::deterministic()).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    // 100 Hz: 10 h is 3.6 M samples
    let def = series(
        1,
        "load",
        SampleShape::scalar(ww_tape::ElementDesc::of(Element::I16)),
        Ratio64::new(10_000_000, 1).expect("positive"),
        4,
    );
    let mut s = w.add_series_track(&def, Tick(0), None, crate::common::own_series()).expect("track");
    let values: Vec<i16> = walk(3_600_000, 3, 30_000).into_iter().map(|v| v as i16).collect();
    for batch in values.chunks(100 * 60) {
        s.push_samples(batch).expect("samples");
    }
    drop(s);
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::open_stream(root.path(), done.id, id(&def), ReadMode::Prefix).expect("open");
    let mut cost = Vec::new();
    for (span, samples) in [("1 min", 6_000u64), ("10 h", 3_600_000)] {
        let level = r.series_level(id(&def), samples / PIXELS).expect("levels").expect("a level");
        // the last minute: the newest end of the track, where a live view looks
        let read = r.series_summaries(id(&def), level, 3_600_000 - samples..3_600_000).expect("summaries");
        assert!(read.nodes.len() as u64 >= PIXELS / 16, "{span}: {} nodes", read.nodes.len());
        assert!(read.nodes.len() as u64 <= 16 * PIXELS + 2, "{span}: {} nodes", read.nodes.len());
        let mins = read.nodes.iter().map(|n| match n.node.channels[0].min[0] {
            Value::I64(v) => v,
            v => panic!("{v:?}"),
        });
        let first = (3_600_000 - samples) as usize;
        let want = i64::from(*values[first..].iter().min().expect("samples"));
        assert_eq!(mins.min(), Some(want), "{span}: the minimum of the range");
        cost.push((read.nodes.len(), read.blocks));
    }
    let (minute, hours) = (cost[0], cost[1]);
    // same order of nodes and blocks: within the fan-out of one level
    assert!(hours.0 <= 16 * minute.0 && minute.0 <= 16 * hours.0, "{cost:?}");
    // a whole block above level 0 holds 16 nodes at least, so the nodes bound the blocks, whatever the length
    assert!(hours.1 <= hours.0 / 16 + 2 && minute.1 <= minute.0 / 16 + 2, "{cost:?}");
}
}

crate::common::on_both_layouts! {
fn the_codec_follows_the_chain_when_none_is_given() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::InProject::create(root.path(), &common::run_record(72), RunOptions::deterministic()).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let own = w.add_series_track(&audio(), Tick(0), None, crate::common::own_series()).expect("own");
    let shared = w.add_series_track(&radio(), Tick(0), None, SeriesChain::Shared).expect("shared");
    let (mut own, mut shared) = (own, shared);
    own.push_samples(&[1i32, 2, 3]).expect("samples");
    shared.push_samples(&[1i16, 2, 3, 4]).expect("samples");
    drop((own, shared));
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::RunAt::new(root.path(), done.id).open(ReadMode::Prefix).expect("open");
    let number = |c: &eventfull_store::ChainReader<eventfull_store::ProjectPieces>, t: &TrackDefOwned| {
        c.described().track_by_id(id(t)).expect("the track").number.get()
    };
    let own = (common::stream_path(root.path(), done.id, id(&audio())), number(r.chain_of(id(&audio())), &audio()));
    let shared = (common::project_path(root.path()), number(&r.events, &radio()));
    let codec_of = |(path, kind_track): &(std::path::PathBuf, u32)| -> Vec<Codec> {
        let mut codecs = Vec::new();
        let t = ww_tape::TapeReader::open(ww_tape_fs::FileSource::open(path).expect("open")).expect("a file");
        for piece in 0..t.pieces().len() {
            for e in t
                .entries(piece)
                .expect("entries")
                .iter()
                .filter(|e| e.kind == ww_tape::BlockKind::Series && e.number == *kind_track)
            {
                let mut buf = Vec::new();
                let b = t.read_block(piece, e, &mut buf).expect("block");
                codecs.extend(b.chunk().expect("a chunk").columns().map(|c| c.codec));
            }
        }
        codecs
    };
    assert_eq!(codec_of(&own), vec![Codec::RAW], "raw in a chain of its own");
    assert_eq!(codec_of(&shared), vec![Codec::DELTA], "compact in the shared chain");
}
}

crate::common::on_both_layouts! {
fn flags_changing_at_every_frame_seal_the_chunk_early() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::InProject::create(root.path(), &common::run_record(73), RunOptions::deterministic()).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = series(
        1,
        "flaky",
        SampleShape::scalar(ww_tape::ElementDesc::of(Element::I16)),
        Ratio64::new(1000, 1).expect("positive"),
        4,
    );
    let mut s = w.add_series_track(&def, Tick(0), None, crate::common::own_series()).expect("track");
    for i in 0..10_000u32 {
        s.push_flagged(&[i as i16], i % 2).expect("a frame");
    }
    drop(s);
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::open_stream(root.path(), done.id, id(&def), ReadMode::Prefix).expect("open");
    // 4096 runs of flags at most in an open chunk: 10 000 frames are three chunks, not one
    assert_eq!(r.chunks(id(&def)).unwrap().len(), 3);
    let nodes = r.series_summaries(id(&def), 0, 0..10_000).expect("level 0").nodes;
    assert_eq!(nodes.len(), 625);
    assert!(nodes.iter().all(|n| n.node.channels[0].flags == 1), "every node of 16 has odd frames");
}
}

/// A run of one 100 Hz series of an hour, its samples, and the run.
fn hour(root: &std::path::Path) -> (TrackDefOwned, Vec<i16>, eventfull_core::RunId) {
    let mut w = common::InProject::create(root, &common::run_record(74), RunOptions::deterministic()).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = series(
        1,
        "load",
        SampleShape::scalar(ww_tape::ElementDesc::of(Element::I16)),
        Ratio64::new(10_000_000, 1).expect("positive"),
        4,
    );
    let mut s = w.add_series_track(&def, Tick(0), None, crate::common::own_series()).expect("track");
    let values: Vec<i16> = walk(360_000, 4, 30_000).into_iter().map(|v| v as i16).collect();
    s.push_samples(&values).expect("samples");
    drop(s);
    let done = w.close(CloseAs::Closed).expect("close");
    (def, values, done.id)
}

crate::common::on_both_layouts! {
fn a_read_names_what_no_summary_covers() {
    let root = tempfile::tempdir().expect("scratch");
    let (def, _, run) = hour(root.path());
    let r = common::open_stream(root.path(), run, id(&def), ReadMode::Prefix).expect("open");
    let read = r.series_summaries(id(&def), 0, 0..400_000).expect("level 0");
    // past the last sample nothing is summarised: a caller reads samples there, and finds none
    assert_eq!(read.uncovered, vec![360_000..400_000]);
    assert_eq!(read.stopped, None);
    assert_eq!(r.series_summaries(id(&def), 0, 0..360_000).expect("level 0").uncovered, vec![]);
}
}

crate::common::on_both_layouts! {
fn a_bad_summary_block_stops_a_prefix_read_and_a_salvage_read_goes_on() {
    let root = tempfile::tempdir().expect("scratch");
    let (def, values, run) = hour(root.path());
    let path = &common::stream_path(root.path(), run, id(&def));
    let t = ww_tape::TapeReader::open(ww_tape_fs::FileSource::open(path).expect("open")).expect("a piece");
    let entries = t.entries(0).expect("entries");
    let level0: Vec<_> = entries.iter().filter(|e| e.kind == ww_tape::BlockKind::Summary && e.level == 0).collect();
    let victim = level0[level0.len() / 2];
    let (from, to) = (victim.first_item.get(), victim.first_item.get() + victim.count);
    let mut bytes = std::fs::read(path).expect("read");
    let at = (t.pieces()[0].start + victim.offset) as usize + victim.len as usize / 2;
    bytes[at] ^= 0x40;
    std::fs::write(path, bytes).expect("damaged");

    let prefix = common::open_stream(root.path(), run, id(&def), ReadMode::Prefix).expect("open");
    let read = prefix.series_summaries(id(&def), 0, 0..360_000).expect("level 0");
    assert_eq!(read.stopped.map(|d| d.offset), Some(t.pieces()[0].start + victim.offset), "stops at the bad block");
    assert!(read.nodes.iter().all(|n| n.first_item + n.items <= from), "nothing past it");

    let salvage = common::open_stream(root.path(), run, id(&def), ReadMode::Salvage).expect("open");
    let read = salvage.series_summaries(id(&def), 0, 0..360_000).expect("level 0");
    assert_eq!(read.stopped, None);
    // the bad block's samples are named, the rest is summarised
    assert_eq!(read.uncovered, vec![from..to]);
    assert!(read.nodes.iter().any(|n| n.first_item >= to));
    let max = read.nodes.iter().filter_map(|n| match n.node.channels[0].max[0] {
        Value::I64(v) => Some(v),
        _ => None,
    });
    let want = values[..from as usize].iter().chain(&values[to as usize..]).map(|&v| i64::from(v)).max();
    assert_eq!(max.max(), want);
}
}
