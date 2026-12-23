//! The Contents section of the inspector (TL-348): what a count of each kind of track is laid out as.

#![expect(clippy::indexing_slicing, reason = "the tests index what they wrote")]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::channel;

use eventfull_core::{Burst, RunId, TrackId};
use eventfull_samples::frames;
use eventfull_spread::{Job, Report, State, Target};
use eventfull_store::{CloseAs, MemoryBound, RunOptions, SeriesChain, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use eventfull_view::inspect::contents::{
    BarsScale, EventsFigure, FieldRow, FieldShown, Figure, Figures, GridFigure, SeriesFigure, Step, Subject,
};
use exact_units::{Fixed, Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_self::signature::no_resolve;
use ww_tape::{
    AxisCoordsOwned, Element, ElementDesc, Ends, EventsDef, FixedAxisOwned, GridDefOwned, ItemsOwned, TrackDefOwned, TrackKindOwned,
};

use crate::heatmap_levels::record;

/// Ticks of the tests' clock in a second.
const SECOND: i64 = 1_000_000;

fn memory() -> Arc<Store> {
    Arc::new(Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a memory store"))
}

/// A run on a 1 MHz clock.
fn begin(store: &Store) -> StoreWriter {
    let mut w = store.begin_run(&record("made"), RunOptions::deterministic()).expect("a run");
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(6)), "host".into());
    w.add_clock(&clock.expect("a clock")).expect("added");
    w
}

fn def(items: ItemsOwned, kind: TrackKindOwned) -> TrackDefOwned {
    TrackDefOwned { items, kind, ..frames::frames_def(1) }
}

fn series_def(element: Element, channels: u32, scale: Magnitude, axes: Vec<FixedAxisOwned>) -> TrackDefOwned {
    let series = GridDefOwned {
        channels: UNib32(channels),
        period: Ratio64::int(1_000).expect("positive"),
        scale,
        summaries: None,
        media: None,
        axes,
    };
    def(
        ItemsOwned::Numbers { element: ElementDesc::of(element), unit: None },
        TrackKindOwned::Series(series),
    )
}

fn id_of(def: &TrackDefOwned) -> TrackId {
    eventfull_store::describe::track_def_id(def)
}

/// What the track is laid out as when `wanted` holds of its count.
fn laid_out_when(store: &Arc<Store>, of: (RunId, TrackId), wanted: impl Fn(&Report) -> bool) -> Figures {
    let described = store.described(of.0).expect("described");
    laid_out_by(store, of, &described.bundles, wanted)
}

/// [laid_out_when] with the types of `bundles` alone.
fn laid_out_by(
    store: &Arc<Store>,
    (run, track): (RunId, TrackId),
    bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>,
    wanted: impl Fn(&Report) -> bool,
) -> Figures {
    let described = store.described(run).expect("described");
    let def = described.track_by_id(track).expect("the track");
    let clock = &described.clocks[&def.clock.get()];
    let subject = Subject::of(def, clock, bundles, &no_resolve).expect("it has figures");
    let (woken, reports) = channel();
    let target = Target { run, track, what: subject.what().clone() };
    let wake = Arc::new(move || {
        // the test may be over before the thread
        woken.send(()).ok();
    });
    let job = Job::start(Arc::clone(store), target, no_resolve, wake).expect("started");
    loop {
        let report = job.report();
        if wanted(&report) {
            return subject.figures(&report);
        }
        assert!(!report.state.is_end(), "ended otherwise: {:?}", report.state);
        reports.recv().expect("the thread lives until it ends");
    }
}

fn laid_out(store: &Arc<Store>, of: (RunId, TrackId)) -> Figures {
    let figures = laid_out_when(store, of, |r| matches!(r.state, State::Done));
    assert_eq!((&figures.progress.step, figures.progress.share), (&Step::Done, 1.0));
    figures
}

fn events(figures: &Figures) -> &EventsFigure {
    let Some(Figure::Events(figure)) = &figures.figure else {
        panic!("{figures:?}")
    };
    figure
}

fn series(figures: &Figures) -> &SeriesFigure {
    let Some(Figure::Series(figure)) = &figures.figure else {
        panic!("{figures:?}")
    };
    figure
}

fn grid(figures: &Figures) -> &GridFigure {
    let Some(Figure::Grid(figure)) = &figures.figure else {
        panic!("{figures:?}")
    };
    figure
}

/// A closed run of bursts at `(start, end, peak)`, each `ratio` 2 and of a rise of 2.5 ms.
fn bursts(store: &Store, items: &[(i64, i64, f32)]) -> (RunId, TrackId) {
    let mut w = begin(store);
    let d = def(
        ItemsOwned::ShrinkWrap(eventfull_core::type_ref_owned(eventfull_core::BURST_PATH)),
        TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: false }),
    );
    let mut e = w.add_events_track(&d).expect("a track");
    for (i, (start, end, peak)) in items.iter().enumerate() {
        let burst = Burst {
            peak: Fixed::try_new(*peak).expect("a number"),
            rise: Fixed::try_new(0.0025).expect("a number"),
            energy: Fixed::try_new(*peak * 1e-6).expect("a number"),
            centroid: Fixed::try_new(12_000.0 + *peak).expect("a number"),
            ratio: Fixed::try_new(2.0).expect("a number"),
            cut: i == 1,
        };
        e.push(Tick(*start), Tick(*end), 0, &burst.to_ww_bytes_owned().expect("bytes")).expect("pushed");
    }
    drop(e);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    (run, id_of(&d))
}

fn said(figure: &EventsFigure, name: &str) -> String {
    let row = figure.times.iter().chain(&figure.fields).find(|r| r.name == name).expect("a row");
    match &row.shown {
        FieldShown::Said(text) => text.clone(),
        FieldShown::Spread { texts, unit, .. } => format!("{} {unit}", texts.join(" ")),
    }
}

#[test]
fn a_types_fields_name_themselves_with_their_units() {
    let store = memory();
    let items = [
        (0, 2_000, 0.001),
        (SECOND, SECOND + 4_000, 0.01),
        (3 * SECOND, 3 * SECOND + 4_000, 0.1),
        (4 * SECOND - 9_000, 4 * SECOND, 1.0),
    ];
    let of = bursts(&store, &items);
    let figures = laid_out(&store, of);
    let figure = events(&figures);
    let names = |rows: &[FieldRow]| rows.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&figure.times), ["length", "quiet between"]);
    assert_eq!(names(&figure.fields), ["peak", "rise", "energy", "centroid", "ratio", "cut"]);
    assert_eq!(figure.field("cut").map(|r| r.name.as_str()), Some("cut"));
    assert_eq!(figure.field("length"), None, "the time of the items is no field of them");
    assert_eq!(said(figure, "length"), "2.00 4.00 9.00 9.00 ms");
    // two lie below or at the middle one, and a plain number keeps its own decimals
    assert_eq!(said(figure, "peak"), "0.00100 0.0100 1.00 1.00 ");
    assert_eq!(said(figure, "rise"), "2.50 ms in all 4 items", "a constant is one sentence");
    assert_eq!(said(figure, "ratio"), "2.00 in all 4 items");
    assert_eq!(said(figure, "cut"), "true in 1 of 4 items");
    assert!(said(figure, "centroid").ends_with("kHz"), "{}", said(figure, "centroid"));
    assert!(figures.quiet.is_empty(), "{:?}", figures.quiet);

    // each item is as high as its peak on a log scale, where a decade is a third of the way
    assert_eq!(figure.height, Some(("peak".to_owned(), BarsScale::Log)));
    let heights: Vec<f64> = figure.items.iter().map(|i| i.height).collect();
    assert_eq!(heights.len(), 4);
    let steps: Vec<f64> = heights.windows(2).map(|w| w[1] - w[0]).collect();
    assert!((heights[3] - 1.0).abs() < 1e-6 && steps.iter().all(|s| (s - steps[0]).abs() < 1e-3), "{heights:?}");
    assert!((figure.items[1].at.0 - 0.25).abs() < 0.002, "{:?}", figure.items);

    let marks: Vec<&str> = figure.time.marks.iter().map(|m| m.text.as_str()).collect();
    assert_eq!((marks[0], figure.time.end.as_str()), ("0 s", "4 s"), "{marks:?}");
    assert!(figure.time.marks.windows(2).all(|w| w[0].at < w[1].at), "{:?}", figure.time.marks);
}

#[test]
fn one_item_has_no_rate() {
    let store = memory();
    let of = bursts(&store, &[(SECOND, SECOND + 2_000, 1.0)]);
    let figures = laid_out(&store, of);
    let figure = events(&figures);
    assert_eq!((&figure.rate.most, figure.rate.bars.len()), (&None, 0), "one start is no rate");
    assert_eq!(said(figure, "length"), "always 2 ms");
    assert_eq!(said(figure, "peak"), "1.00 in the one item");

    // one store holds one run of the samples
    let store = memory();
    let of = bursts(&store, &[(0, 2_000, 1.0), (SECOND / 2, SECOND, 1.0)]);
    let figures = laid_out(&store, of);
    assert!(events(&figures).rate.most.is_some(), "{figures:?}");
}

#[test]
fn a_field_that_not_every_item_holds_says_how_many_do() {
    let store = memory();
    let (mut w, mut e, input) = frames::begin(&store).expect("begun");
    frames::push(&mut e, &input.frames).expect("pushed");
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    let figures = laid_out(&store, (input.id, input.track));
    let figure = events(&figures);
    let row = figure.field("id.Standard").expect("a variant's number");
    assert!(
        row.held_by.as_deref().is_some_and(|t| t.starts_with("in ") && t.ends_with(" items")),
        "{:?}",
        row.held_by
    );
    assert!(figures.quiet.iter().any(|q| q == "6 did not read and are left out."), "{:?}", figures.quiet);
}

#[test]
fn damaged_items_are_said_without_a_number_field() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = frames::begin(&store).expect("begun");
    for part in input.frames.chunks(100) {
        frames::push(&mut e, part).expect("pushed");
        e.seal().expect("sealed");
    }
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    let held = store.read_run(input.id).expect("read");
    let chain = held.chain_of(input.track);
    let chunk = chain.chunks(input.track).expect("chunks")[1];
    let source = chain.pieces().get(chunk.piece).expect("its piece").source;
    let file = chain.sources().paths()[source].clone();
    drop(held);
    store.close().expect("closed");
    let mut bytes = std::fs::read(&file).expect("read");
    bytes[usize::try_from(chunk.offset + u64::from(chunk.len) - 8).expect("in the file")] ^= 0x20;
    std::fs::write(&file, bytes).expect("written");

    let store = Arc::new(Store::open(&path, StoreOptions::deterministic()).expect("store"));
    // without its type's bundle the track has no field to count
    let figures = laid_out_by(&store, (input.id, input.track), &BTreeMap::new(), |r| matches!(r.state, State::Done));
    let lost = format!("{} did not read and are left out.", chunk.count);
    assert!(figures.quiet.contains(&lost), "{:?}", figures.quiet);
}

#[test]
fn a_live_track_is_laid_out_as_far_as_it_is_written() {
    let store = memory();
    let (w, mut e, input) = frames::begin(&store).expect("begun");
    frames::push(&mut e, &input.frames[..120]).expect("pushed");
    e.seal().expect("sealed");
    let following = |r: &Report| matches!(r.state, State::Following) && r.progress.passed == 120;
    let figures = laid_out_when(&store, (input.id, input.track), following);
    assert_eq!(figures.progress.step, Step::Following);
    assert_eq!(figures.progress.text, "120 of 120 items");
    assert!(!events(&figures).items.is_empty(), "{figures:?}");
    drop((e, w));
}

#[test]
fn a_track_without_items_has_no_figure() {
    let store = memory();
    let (mut w, e, input) = frames::begin(&store).expect("begun");
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    assert_eq!(laid_out(&store, (input.id, input.track)).figure, None);
}

fn series_of(store: &Store, values: &[i16], channels: u32, scale: Magnitude) -> (RunId, TrackId) {
    let mut w = begin(store);
    let d = series_def(Element::I16, channels, scale, Vec::new());
    let mut s = w.add_series_track(&d, Tick(0), None, SeriesChain::Shared).expect("a series");
    s.push_samples(values).expect("samples");
    drop(s);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    (run, id_of(&d))
}

#[test]
fn a_series_shows_its_quiet_part_its_largest_sample_and_its_limit() {
    let store = memory();
    // 20 s of a quiet square wave with one full-scale sample 5 s in
    let mut values: Vec<i16> = (0..20_000).map(|i| if i % 2 == 0 { 100 } else { -100 }).collect();
    values[5_000] = i16::MIN;
    let of = series_of(&store, &values, 1, Magnitude::ratio(1, 32_768));
    let figures = laid_out(&store, of);
    let figure = series(&figures);
    assert_eq!(figure.lanes.len(), 1);
    let lane = &figure.lanes[0];
    assert_eq!((lane.name.as_str(), lane.range), ("", (-1.0, 1.0)));
    assert_eq!(lane.quiet_times, Some(256.0), "the largest power of two under 32768 / 100");
    let loudest = lane.columns.iter().filter(|c| c.ends.0 == -1.0).collect::<Vec<_>>();
    assert!(loudest.len() == 1 && (loudest[0].at - 0.25).abs() < 0.01, "{loudest:?}");
    let largest = lane.largest.as_ref().expect("a largest sample");
    assert!(largest.points.iter().any(|p| p.1 == -1.0), "{largest:?}");
    assert_eq!((largest.start.as_str(), largest.width.as_str()), ("4.8 s", "400 ms"));
    let rows: Vec<_> = lane.in_all.iter().map(|r| (r.name, r.stored.as_str(), r.text.as_str())).collect();
    assert_eq!(rows[1], ("least", "−32\u{2009}768", "−1.00"), "{rows:?}");
    assert_eq!(rows.last(), Some(&("at the limit", "", "1 sample")));
    assert_eq!(lane.bar_texts.as_ref().map(|t| t.2.is_some()), Some(true), "zero lies between the ends");
}

/// A closed run with a series of the numbers `values`.
fn floats_of(store: &Store, values: &[f32]) -> (RunId, TrackId) {
    let mut w = begin(store);
    let d = series_def(Element::F32, 1, Magnitude::ONE, Vec::new());
    let mut s = w.add_series_track(&d, Tick(0), None, SeriesChain::Shared).expect("a series");
    s.push_samples(values).expect("samples");
    drop(s);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    (run, id_of(&d))
}

#[test]
fn an_infinite_sample_is_a_gap_beside_the_largest() {
    let store = memory();
    let mut values = [1.0_f32; 1_000];
    values[500] = 8.0;
    values[501] = f32::INFINITY;
    let of = floats_of(&store, &values);
    let figures = laid_out(&store, of);
    let largest = series(&figures).lanes[0].largest.as_ref().expect("a largest sample");
    assert_eq!(largest.range, (1.0, 8.0));
    assert_eq!(largest.points.iter().filter(|p| p.1.is_nan()).count(), 1, "{largest:?}");
    assert_eq!(figures.quiet, ["1 is infinite and is left out."]);
}

#[test]
fn the_last_sample_and_the_last_step_have_their_length() {
    let store = memory();
    let of = series_of(&store, &[5], 1, Magnitude::ONE);
    let figures = laid_out(&store, of);
    assert_eq!(series(&figures).time.end, "1 ms");

    // one store holds one run of the samples
    let store = memory();
    let of = grid_of(&store, vec![axis("row", 3, 1)], |_, _| 4.0);
    let figures = laid_out(&store, of);
    assert_eq!(grid(&figures).time.end, "40 ms");
}

#[test]
fn a_constant_series_is_a_line_without_bars() {
    let store = memory();
    let of = series_of(&store, &[7; 4_000], 2, Magnitude::ONE);
    let figures = laid_out(&store, of);
    let figure = series(&figures);
    let names: Vec<&str> = figure.lanes.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["[0]", "[1]"]);
    let lane = &figure.lanes[1];
    assert_eq!((&lane.bars, lane.quiet_times), (&None, None));
    assert!(lane.range.0 < 7.0 && 7.0 < lane.range.1, "{:?}", lane.range);
    assert!(lane.columns.iter().all(|c| c.inner == (7.0, 7.0)));
}

fn axis(name: &str, extent: u32, step: u64) -> FixedAxisOwned {
    FixedAxisOwned {
        name: name.to_owned(),
        extent: UNib32(extent),
        tile_extent: UNib32(extent),
        unit: (name == "frequency").then(eventfull_samples::grid::hz_unit),
        scale: Magnitude::ONE,
        coords: AxisCoordsOwned::Regular { origin: 0, step: i64::try_from(step).expect("fits") },
        downsample: false,
    }
}

/// A closed grid of 40 steps, a cell's value from its step and its number.
fn grid_of(store: &Store, axes: Vec<FixedAxisOwned>, value: impl Fn(u32, u32) -> f32) -> (RunId, TrackId) {
    let mut w = begin(store);
    let cells: u32 = axes.iter().map(|a| a.extent.0).product();
    let d = series_def(Element::F32, 1, Magnitude::ONE, axes);
    let mut g = w.add_grid_track::<f32>(&d, Tick(0), None).expect("a grid");
    let values: Vec<f32> = (0..40).flat_map(|s| (0..cells).map(move |c| (s, c))).map(|(s, c)| value(s, c)).collect();
    g.push(&values).expect("pushed");
    drop(g);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    (run, id_of(&d))
}

#[test]
fn a_grid_of_one_axis_is_a_picture_and_two_curves() {
    let store = memory();
    // each cell is its own number; the first step is 100 higher
    #[expect(clippy::cast_precision_loss, reason = "small numbers")]
    let of = grid_of(&store, vec![axis("frequency", 8, 1_000)], |s, c| c as f32 + if s == 0 { 100.0 } else { 0.0 });
    let figures = laid_out(&store, of);
    let figure = grid(&figures);
    assert_eq!(figure.axes.len(), 1);
    let along = &figure.axes[0];
    assert_eq!((along.name.as_str(), along.extent.as_str()), ("frequency", "0 Hz to 7.00 kHz"));
    assert_eq!((along.mean.len(), along.most.len()), (8, 8));
    assert!(along.mean.windows(2).all(|w| w[0][0] < w[1][0] && w[0][1] < w[1][1]), "{:?}", along.mean);
    assert!(
        along.mean.iter().zip(&along.most).all(|(mean, most)| mean[1] < most[1]),
        "the first step is the most"
    );
    let [width, height] = along.picture.size;
    assert_eq!((height, along.picture.cells.len()), (8, width * height));
    let column = |x: usize| (0..height).map(|y| along.picture.cells[y * width + x]).collect::<Vec<_>>();
    assert!(column(width - 1).windows(2).all(|w| w[0] > w[1]), "the axis' far end is at the top");
    assert!(!along.coords.is_empty() && !along.levels.is_empty());
    assert!(figure.bars.is_some());
}

#[test]
fn a_grid_of_two_axes_has_a_figure_for_each() {
    let store = memory();
    #[expect(clippy::cast_precision_loss, reason = "small numbers")]
    let of = grid_of(&store, vec![axis("row", 3, 1), axis("column", 5, 1)], |_, c| (c % 5) as f32);
    let figures = laid_out(&store, of);
    let figure = grid(&figures);
    let names: Vec<_> = figure.axes.iter().map(|a| (a.name.as_str(), a.mean.len())).collect();
    assert_eq!(names, [("row", 3), ("column", 5)]);
    let rows = &figure.axes[0].mean;
    assert!(rows.iter().all(|p| (p[1] - rows[0][1]).abs() < 1e-9), "the mean over the columns is one");
}

#[test]
fn a_constant_grid_is_drawn_without_bars() {
    let store = memory();
    let of = grid_of(&store, vec![axis("row", 3, 1)], |_, _| 4.0);
    let figures = laid_out(&store, of);
    assert_eq!(grid(&figures).bars, None);
}

#[test]
fn a_fact_says_how_much_a_track_holds() {
    let fact = |def: &TrackDefOwned, held: u64| {
        let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(6)), "host".into());
        let bundles = BTreeMap::new();
        let subject = Subject::of(def, &clock.expect("a clock"), &bundles, &no_resolve).expect("it has figures");
        subject.fact(&Report {
            state: State::Counting,
            progress: eventfull_spread::Progress { passed: 0, held },
            spreads: Vec::new(),
            detail: None,
            worth: Magnitude::ONE,
            dropped: 0,
        })
    };
    let series = series_def(Element::I16, 1, Magnitude::ONE, Vec::new());
    assert_eq!(fact(&series, 0), None);
    assert_eq!(fact(&series, 1).as_deref(), Some("1 sample"));
    let grid = series_def(Element::F32, 1, Magnitude::ONE, vec![axis("row", 3, 1), axis("column", 5, 1)]);
    assert_eq!(fact(&grid, 40).as_deref(), Some("600 cells"));
}
