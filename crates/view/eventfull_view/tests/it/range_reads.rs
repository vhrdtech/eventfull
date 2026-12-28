//! What a series track's value range costs to know: a bounded number of raw samples a call, however long the track
//! and whether or not its summaries tell the range (TL-383).

use eventfull_samples::ns_clock;
use eventfull_samples::series::{CountedFiles, LiveSeries, SeriesRun, bare_floats_run, floats_run};
use eventfull_store::ChainReader;
use eventfull_view::series::{RANGE_RAW_BYTES_MAX, RangeRule, SeriesTrack, ValueScale};

/// Samples of the tracks here: 16 MB of f32, eight times what one call may read.
const SAMPLES: usize = 4 << 20;

/// What a call may read besides the raw samples: the chunks its places cut, and the index.
const BESIDE: u64 = 1 << 20;

/// A slow swing within -1 to 1, a spike of 5 near the start, one of -7 near the end, and 0.25 the smallest value over 0
/// where the logarithmic axis starts.
fn values() -> Vec<f32> {
    let mut v: Vec<f32> = (0..SAMPLES).map(|i| if i % 2000 < 1000 { 1.0 } else { -1.0 }).collect();
    *v.get_mut(1_234).expect("a sample") = 5.0;
    *v.get_mut(SAMPLES - 777).expect("a sample") = -7.0;
    v
}

fn counted(run: &SeriesRun) -> ChainReader<CountedFiles> {
    run.counted_chain().expect("the run opens")
}

/// The bytes `f` reads through `chain`, and its answer.
fn cost<T>(chain: &ChainReader<CountedFiles>, f: impl FnOnce() -> T) -> (u64, T) {
    let before = chain.sources().bytes_read();
    let t = f();
    (chain.sources().bytes_read() - before, t)
}

/// A track without summaries, as a foreign file may hold one: opening it reads a bounded part, it says that its range is
/// not whole, and the range widens call by call to the one of all samples.
#[test]
fn a_range_without_summaries_widens_as_it_is_read() {
    let run = bare_floats_run(ns_clock().expect("a clock"), "bare", 1, 1000, &values()).expect("a run");
    let chain = counted(&run);
    let (read, track) = cost(&chain, || SeriesTrack::open(&chain, run.track()));
    let mut track = track.expect("a track");
    assert!(read <= RANGE_RAW_BYTES_MAX + BESIDE, "the open read {read} bytes");
    assert!(!track.is_range_whole(), "a part of the samples is read");
    let first = track.extents().whole().expect("a range from the start");
    assert_eq!(first, (-1.0, 1.0), "the range of what was read");

    let mut calls = 0;
    let mut last = first;
    while !track.is_range_whole() {
        let (read, widened) = cost(&chain, || track.read_range_on(&chain));
        assert!(!widened.expect("read on"), "the samples were there from the start: no widening is marked");
        assert!(read <= RANGE_RAW_BYTES_MAX + BESIDE, "a call read {read} bytes");
        let now = track.extents().whole().expect("a range");
        assert!(now.0 <= last.0 && now.1 >= last.1, "{now:?} is narrower than {last:?}");
        last = now;
        calls += 1;
        assert!(calls <= 16, "16 MB at 2 MiB a call");
    }
    assert_eq!(last, (-7.0, 5.0), "every sample");
    assert_eq!(track.value_range(&[0]), Some((-7.0, 5.0)));
    assert!(track.widened().is_empty(), "{:?}", track.widened());

    let summed = floats_run(ns_clock().expect("a clock"), "summed", 1, 1000, &values()).expect("a run");
    let summed = SeriesTrack::open(summed.chain(), summed.track()).expect("a track");
    for scale in [ValueScale::Linear, ValueScale::Log] {
        assert_eq!(track.axis(scale), summed.axis(scale), "the axis summaries give, {scale:?}");
    }
    assert_eq!(cost(&chain, || track.read_range_on(&chain).expect("nothing to read")).0, 0);
}

/// An axis held to the range of the open is of all samples there then, read late or not.
#[test]
fn a_fixed_range_fits_the_samples_of_the_open() {
    let run = bare_floats_run(ns_clock().expect("a clock"), "bare", 1, 1000, &values()).expect("a run");
    let mut track = SeriesTrack::open_with(run.chain(), run.track(), RangeRule::Fixed).expect("a track");
    while !track.is_range_whole() {
        track.read_range_on(run.chain()).expect("read on");
    }
    let r = track.axis(ValueScale::Linear).range;
    assert!(r.lo.value() <= -7.0 && r.hi.value() >= 5.0, "{r:?}");
}

/// NaN among the samples: every summary node over one has no sum, but a minimum and a maximum of the others, which give
/// the range without a raw sample read.
#[test]
fn a_range_over_nan_comes_from_the_summaries() {
    let mut v = values();
    v.iter_mut().step_by(50).for_each(|x| *x = f32::NAN);
    let run = floats_run(ns_clock().expect("a clock"), "holed", 1, 1000, &v).expect("a run");
    let chain = counted(&run);
    let (read, track) = cost(&chain, || SeriesTrack::open(&chain, run.track()).expect("a track"));
    assert!(track.is_range_whole(), "the summaries tell it");
    assert_eq!(track.extents().whole(), Some((-7.0, 5.0)));
    assert!(read < 200_000, "the open read {read} bytes");
}

/// An infinity hides the range of the nodes over it, so their samples are read: a few at once, many over several calls.
#[test]
fn a_range_over_infinities_reads_a_bounded_number_of_samples() {
    let mut v = values();
    v.iter_mut().step_by(50).for_each(|x| *x = f32::INFINITY);
    let run = floats_run(ns_clock().expect("a clock"), "infinite", 1, 1000, &v).expect("a run");
    let chain = counted(&run);
    let mut track = SeriesTrack::open(&chain, run.track()).expect("a track");
    assert!(!track.is_range_whole(), "every node holds an infinity");
    let mut calls = 0;
    while !track.is_range_whole() {
        let (read, _) = cost(&chain, || track.read_range_on(&chain).expect("read on"));
        assert!(read <= RANGE_RAW_BYTES_MAX + BESIDE, "a call read {read} bytes");
        calls += 1;
        assert!(calls <= 16, "16 MB at 2 MiB a call");
    }
    assert_eq!(track.extents().whole(), Some((-7.0, 5.0)));
}

/// Samples that come later than the open, more than a call reads: they are read in their order, and the axis widens at
/// the sample that lies past it, as it does where all of them are read at once.
#[test]
fn later_samples_widen_the_axis_where_they_lie() {
    const LATER: usize = 3 << 20;
    const SPIKE: usize = LATER - 5_000;
    let mut live = LiveSeries::bare().expect("a live run");
    live.push(&[10, -10, 10, -10]).expect("samples");
    let mut r = live.counted_reader().expect("a run in a file").expect("open");
    let t = *live.series().first().expect("a series");
    let mut track = SeriesTrack::open(&r, t).expect("a track");
    assert!(track.is_range_whole(), "four samples are read at once");
    let before = track.axis(ValueScale::Linear);

    let mut later = vec![3_i16; LATER];
    *later.get_mut(SPIKE).expect("a sample") = 3000;
    // chunks of 512 KiB
    for part in later.chunks(256 << 10) {
        live.push(part).expect("samples");
    }
    assert!(!r.refresh().expect("refresh").reopened);
    assert!(!track.refresh(&r).expect("a refresh"), "the spike is not read yet");
    assert!(!track.is_range_whole());
    assert_eq!(track.axis(ValueScale::Linear), before);
    let mut widened = false;
    while !track.is_range_whole() {
        widened |= track.read_range_on(&r).expect("read on");
    }
    assert!(widened, "the spike is past the axis");
    let marks: Vec<u64> = track.widened().iter().filter(|w| w.from.scale() == ValueScale::Linear).map(|w| w.index).collect();
    assert_eq!(marks, [4 + SPIKE as u64]);
    let mut opened = SeriesTrack::open(&r, t).expect("a track");
    while !opened.is_range_whole() {
        opened.read_range_on(&r).expect("read on");
    }
    assert_eq!(track.axis(ValueScale::Linear), opened.axis(ValueScale::Linear));
}

/// A read that fails after others of its call: the axes hold what those found, and the next call reads on from there.
#[test]
fn the_axes_hold_what_was_read_before_a_failure() {
    let mut rng = eventfull_datagen::Rng::new(11);
    // each chunk goes past those before it, as noise on a slope that no codec makes small
    let v: Vec<f32> = (0..SAMPLES).map(|i| (i as f64 / 1000.0 + rng.unit()) as f32).collect();
    let run = bare_floats_run(ns_clock().expect("a clock"), "slope", 1, 1000, &v).expect("a run");
    let chain = counted(&run);
    let mut track = SeriesTrack::open(&chain, run.track()).expect("a track");
    let first = track.extents().whole().expect("a range");
    // one chunk of 1 MiB, and no second one
    chain.sources().fail_after(3 << 19);
    track.read_range_on(&chain).expect_err("the second chunk does not read");
    let (lo, hi) = track.extents().whole().expect("a range");
    assert!(lo < first.0 || hi > first.1, "a chunk was read before the failure");
    let axis = track.axis(ValueScale::Linear).range;
    assert!(axis.lo.value() <= lo && axis.hi.value() >= hi, "{axis:?} does not hold {lo} to {hi}");
    assert!(!track.is_range_whole());

    chain.sources().fail_after(u64::MAX);
    while !track.is_range_whole() {
        track.read_range_on(&chain).expect("read on");
    }
    let all = v
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| (lo.min(f64::from(*x)), hi.max(f64::from(*x))));
    assert_eq!(track.extents().whole(), Some(all));
}
