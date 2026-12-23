//! The tracks the tests write, and the naive count they compare with.

use eventfull_core::{RunId, TrackId};
use eventfull_spread::{Counter, Open, Scale, Spread, What};
use eventfull_store::{MemoryBound, RunOptions, SeriesWriter, Store, StoreOptions, StoreWriter};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_tape::{
    AxisCoordsOwned, ClockNum, Element, ElementDesc, FixedAxisOwned, GridDefOwned, ItemsOwned, TrackDefOwned, TrackKey, TrackKindOwned,
    TrackNum, TrackRepeat,
};
use ww_tape_summary::{SeriesStats, SeriesSummarySpec};

/// Cells of the tests' grids along each of their two axes, in tiles of [TILE].
pub const CELLS: [u32; 2] = [5, 6];
const TILE: u32 = 4;

/// A deterministic store in memory.
pub fn memory() -> Store {
    Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a memory store")
}

/// A series of `channels` of `element`, summarised from 16 samples up; a grid with `axes`.
pub fn numbers(element: ElementDesc, channels: u32, axes: Vec<FixedAxisOwned>) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(1),
        key: TrackKey(0xadc),
        clock: ClockNum::new(1),
        dimensions: Vec::new(),
        items: ItemsOwned::Numbers { element, unit: None },
        label: "adc".into(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: UNib32(channels),
            period: Ratio64::int(1_000).expect("positive"),
            scale: Magnitude::ONE,
            // the store writes no summaries of an element with a zero
            summaries: element
                .zero
                .is_none()
                .then_some(SeriesSummarySpec { base_shift: 4, stats: SeriesStats::all(element), clip: None }),
            media: None,
            axes,
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// The two axes of a grid of [CELLS].
pub fn axes() -> Vec<FixedAxisOwned> {
    let axis = |name: &str, extent: u32| FixedAxisOwned {
        name: name.to_owned(),
        extent: UNib32(extent),
        tile_extent: UNib32(TILE),
        unit: None,
        scale: Magnitude::ONE,
        coords: AxisCoordsOwned::Regular { origin: 0, step: 1 },
        downsample: false,
    };
    vec![axis("row", CELLS[0]), axis("column", CELLS[1])]
}

/// A run of `store` with small chunks and the tests' clock.
pub fn begin(store: &Store) -> StoreWriter {
    begin_named(store, "")
}

/// [begin] for one run of several: a run's id is its record's, so each has a name of its own.
pub fn begin_named(store: &Store, name: &str) -> StoreWriter {
    let options = RunOptions { chunk_bytes: 1 << 14, ..RunOptions::deterministic() };
    let record = eventfull_core::RunRecordOwned {
        producer: eventfull_core::ProducerOwned {
            id: "adc".into(),
            version: ww_version::FullVersionOwned::new("test".into(), ww_version::VersionOwned::new(0, 1, 0)),
            git_sha: name.into(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    };
    let mut w = store.begin_run(&record, options).expect("a run");
    w.add_clock(&eventfull_samples::ns_clock().expect("a clock")).expect("added");
    w
}

/// The track of a run begun with [begin], a series of one or more channels of `element`.
pub fn series(w: &mut StoreWriter, element: Element, channels: u32) -> (SeriesWriter, TrackId) {
    let def = numbers(ElementDesc::of(element), channels, Vec::new());
    let s = w.add_series_track(&def, Tick(0), None, eventfull_store::SeriesChain::Shared).expect("series");
    (s, eventfull_store::describe::track_def_id(&def))
}

/// Everything `what` names of track `track`, counted to its end.
pub fn counted(store: &Store, (run, track): (RunId, TrackId), what: What) -> Counter {
    let held = store.read_run(run).expect("read");
    let mut c = Counter::new(held.chain_of(track), track, what, &ww_self::signature::no_resolve).expect("counted as asked");
    while !c.read_piece(held.chain_of(track), Open::Count).expect("a piece").is_whole() {}
    c
}

/// Compare `spread` with a count of `values` the plain way.
#[track_caller]
pub fn assert_counts(spread: &Spread, values: &[f64]) {
    let number = |f: fn(f64) -> bool| values.iter().filter(|v| f(**v)).count() as u64;
    assert_eq!(spread.nan(), number(f64::is_nan), "NaN");
    assert_eq!(spread.above(), number(|v| v == f64::INFINITY), "infinity");
    assert_eq!(spread.below(), number(|v| v == f64::NEG_INFINITY), "minus infinity");
    let mut sorted: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    sorted.sort_by(f64::total_cmp);
    assert_eq!(spread.count(), sorted.len() as u64, "values");
    assert_eq!((spread.least(), spread.most()), (sorted.first().copied(), sorted.last().copied()));
    let Some(largest) = sorted.iter().map(|v| v.abs()).reduce(f64::max) else {
        assert_eq!((spread.mean(), spread.middle()), (None, None));
        assert!(spread.bins(Scale::Linear, 64).is_empty() && spread.bins(Scale::Log, 64).is_empty());
        return;
    };
    let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
    assert!((spread.mean().expect("a mean") - mean).abs() <= largest * 1e-12, "{:?} for {mean}", spread.mean());
    for per_mille in [0, 10, 500, 950, 1000] {
        let rank = (sorted.len() * per_mille as usize).div_ceil(1000).max(1);
        let (is, near) = (sorted[rank - 1], spread.quantile(per_mille).expect("a quantile"));
        assert!(near.least <= is && is <= near.most, "{per_mille}: {is} in {near:?}");
        assert!(near.most - near.least <= is.abs() / 512.0, "{per_mille}: {near:?} is near {is}");
    }
    let positive: Vec<f64> = sorted.iter().filter(|v| **v > 0.0).map(|v| v.log2()).collect();
    assert_eq!(spread.not_positive(), (sorted.len() - positive.len()) as u64);
    // a log bin's edges are multiples of a power of two in the logarithm; its value rounds them
    let exact = |edge: f64| (edge.log2() * 1024.0).round() / 1024.0;
    for bins_max in [eventfull_spread::BINS_MAX, 40] {
        assert_bins(&spread.bins(Scale::Linear, bins_max), &sorted, bins_max, |edge| edge);
        assert_bins(&spread.bins(Scale::Log, bins_max), &positive, bins_max, exact);
    }
}

/// Each of `bins` holds as many of `sorted` as lie between its edges, read by `edge`, and together they hold all.
#[track_caller]
fn assert_bins(bins: &[eventfull_spread::Bin], sorted: &[f64], bins_max: usize, edge: impl Fn(f64) -> f64) {
    assert!(bins.len() <= bins_max);
    assert_eq!(bins.iter().map(|b| b.count).sum::<u64>(), sorted.len() as u64);
    if let [one] = bins
        && one.least == one.end
    {
        assert_eq!(sorted.first(), sorted.last(), "one bin for one value");
        return;
    }
    for b in bins {
        let under = |end: f64| sorted.partition_point(|v| *v < end) as u64;
        assert_eq!(b.count, under(edge(b.end)) - under(edge(b.least)), "{b:?}");
    }
}
