//! The histogram producer over a store: frames of a standard, an extended or a remote ID on a 1 ns clock, counted per
//! standard ID and window, read back as a grid whole, live and over a span, and the inputs and settings refused.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use std::path::Path;

use eventfull_core::{RunId, TrackId};
use eventfull_datagen::bundled::{Id, Msg};
use eventfull_histogram::{BINS_MAX, Cause, Error, EventsProducer, FieldError, InputError, Producer, SettingsError, SettingsOwned};
use eventfull_samples::frames::{FRAMES, Frame, FramesInput, closed, frames_def, push};
use eventfull_store::{CloseAs, GridValues, ReadMode, RunOptions, RunReader, Store, StoreOptions};
use eventfull_time::{Tick, TickSpan};
use exact_units::Nanos;
use shrink_wrap::prelude::*;
use ww_self::signature::no_resolve;
use ww_tape::{AxisCoordsOwned, DimensionOwned, Element, ElementDesc, ItemsOwned, TrackDefOwned, TrackKindOwned};

/// A window, ns.
const WINDOW: u64 = 4_000_000;
/// From a window to the next, ns: the windows overlap.
const STEP: u64 = 2_000_000;

/// Every standard ID of the frames, 0x0f0 to 0x12f, in bins of 4.
fn settings() -> SettingsOwned {
    SettingsOwned::of("id.Standard", (0x0f0, 4, 16), (Nanos::new(WINDOW), Nanos::new(STEP)))
}

/// The first window's middle and each window's counts per bin of `s`, counted frame by frame: the windows from the
/// first that holds the first frame, or overlaps the span, to the last that starts at or before the last frame, or in
/// the span.
fn expected(frames: &[Frame], s: &SettingsOwned) -> (i64, Vec<Vec<u32>>) {
    let (window, step) = (WINDOW.cast_signed(), STEP.cast_signed());
    let (lo, hi) = match s.span {
        Some(span) => (span.start().0, span.end().0 - 1),
        None => (frames[0].0, frames[frames.len() - 1].0),
    };
    let (first, last) = ((lo - window).div_euclid(step) + 1, hi.div_euclid(step));
    let inside = |t: i64| s.span.is_none_or(|span| span.contains(Tick(t)));
    let bins = s.bins as usize;
    let rows = (first..=last)
        .map(|k| {
            let mut row = vec![0; bins];
            for f in frames.iter().filter(|f| k * step <= f.0 && f.0 < k * step + window && inside(f.0)) {
                if let Ok(Msg { id: Id::Standard(v), .. }) = Msg::from_ww_bytes_owned(&f.3) {
                    let at = (i64::from(v) - s.origin).div_euclid(s.width.cast_signed());
                    if let Some(n) = usize::try_from(at).ok().and_then(|at| row.get_mut(at)) {
                        *n += 1;
                    }
                }
            }
            row
        })
        .collect();
    (first * step + window / 2, rows)
}

/// The grid track `track` of run `run` read back: its first time step's tick and each step's cells.
fn read_grid(path: &Path, run: RunId, track: TrackId) -> (i64, Vec<Vec<u32>>) {
    let reader = RunReader::open(path, run, ReadMode::Prefix).expect("result read");
    let chain = reader.chain_of(track);
    let index = chain.grid_index(track).expect("a grid");
    let bins = index.shape().axes[0].extent.0;
    let steps = index.items();
    let mut rows = vec![vec![u32::MAX; bins as usize]; (steps.end - steps.start) as usize];
    let visit = chain
        .grid_cells::<u32>(&index, i64::MIN..i64::MAX, std::slice::from_ref(&(0..bins)), 0, |c| {
            let GridValues::Cells(values) = c.values else {
                panic!("level 0 is cells")
            };
            let cells = c.cells[0].clone();
            for k in 0..c.count as usize {
                let row = &mut rows[(c.first_item - steps.start) as usize + k];
                row[cells.start as usize..cells.end as usize].copy_from_slice(&values[k * cells.len()..(k + 1) * cells.len()]);
            }
        })
        .expect("cells");
    assert_eq!(visit.unread, 0, "every chunk reads");
    (index.tick_of(steps.start).expect("a first step"), rows)
}

/// The histogram of `input` in `store` at `path` by `s`, the input closed: its run and track, and the frames it did
/// not count, unread and outside the bins.
fn histogram(store: &Store, (path, input): (&Path, &FramesInput), s: &SettingsOwned) -> (RunId, TrackId, (u64, u64)) {
    let reader = RunReader::open(path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p = Producer::begin(store, (input.id, chain, input.track), s, RunOptions::deterministic(), &no_resolve).expect("producer");
    assert_eq!(p.catch_up(chain).expect("caught up").lag(), 0);
    let not_counted = (p.unread(), p.outside());
    let (run, track) = (p.run().id(), p.track());
    p.finish().expect("closed");
    (run, track, not_counted)
}

#[test]
fn the_frames_are_counted_per_standard_id_and_window() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let (store, input) = closed(&path).expect("the input");
    let (run, track, not_counted) = histogram(&store, (&path, &input), &settings());
    let def = store.described(run).expect("described").track_by_id(track).cloned().expect("the grid's definition");
    store.close().expect("store closed");

    assert_eq!(
        not_counted,
        ((FRAMES / 50) as u64, 0),
        "each payload that does not decode is counted, none is outside"
    );
    let (first, want) = expected(&input.frames, &settings());
    let (got_first, got) = read_grid(&path, run, track);
    assert_eq!(got_first, first, "the first window's middle: a heat map draws a step around its tick");
    assert_eq!(got, want, "each window's counts per bin");
    let total: u32 = want.iter().flatten().sum();
    assert!(total > 300, "the overlapping windows count most frames twice: {total}");
    assert_eq!(def.items, ItemsOwned::Numbers { element: ElementDesc::of(Element::U32), unit: None });
    let TrackKindOwned::Series(grid) = &def.kind else {
        panic!("a grid: {:?}", def.kind)
    };
    assert_eq!(grid.axes.len(), 1);
    assert_eq!((grid.axes[0].name.as_str(), grid.axes[0].extent.0), ("id.Standard", 16));
    assert_eq!(grid.axes[0].coords, AxisCoordsOwned::Regular { origin: 0x0f0, step: 4 });
    assert_eq!(def.label, "can0 frames id.Standard histogram");
}

#[test]
fn a_live_input_is_followed_to_the_same_grid() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = eventfull_samples::frames::begin(&store).expect("the input");
    let part = FRAMES / 3;
    push(&mut e, &input.frames[..part]).expect("pushed");
    e.seal().expect("sealed");
    store.project().flush().expect("placed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p =
        Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &no_resolve).expect("producer");
    assert_eq!(p.catch_up(chain).expect("early").read, part as u64);
    let early = p.written();
    assert!(early > 0, "the windows the early frames close are written");
    push(&mut e, &input.frames[part..]).expect("pushed");
    drop(e);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read again");
    assert_eq!(p.catch_up(reader.chain_of(input.track)).expect("late").lag(), 0);
    let (run, track) = (p.run().id(), p.track());
    p.finish().expect("closed");
    store.close().expect("store closed");
    assert_eq!(read_grid(&path, run, track), expected(&input.frames, &settings()));
}

#[test]
fn a_span_and_narrow_bins_count_only_theirs_and_the_rest_is_outside() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let (store, input) = closed(&path).expect("the input");
    let span = TickSpan::new(Tick(20_000_000), Tick(50_000_000)).expect("a span");
    let narrow = SettingsOwned {
        origin: 0x100,
        width: 1,
        bins: 0x10,
        span: Some(span),
        ..settings()
    };
    let (run, track, (_, outside)) = histogram(&store, (&path, &input), &narrow);
    let described = store.described(run).expect("described");
    let read = &described.run.as_ref().expect("a record").inputs[0].tracks[0];
    assert_eq!(read.range.map(|r| r.span), Some(span), "the record names the span read");
    store.close().expect("store closed");
    let (first, want) = expected(&input.frames, &narrow);
    assert_eq!(read_grid(&path, run, track), (first, want.clone()));
    let in_span = |f: &&Frame| span.contains(Tick(f.0));
    let standard = input
        .frames
        .iter()
        .filter(in_span)
        .filter(|f| matches!(Msg::from_ww_bytes_owned(&f.3), Ok(Msg { id: Id::Standard(_), .. })))
        .count() as u64;
    let inside = input
        .frames
        .iter()
        .filter(in_span)
        .filter(|f| matches!(Msg::from_ww_bytes_owned(&f.3), Ok(Msg { id: Id::Standard(0x100..=0x10f), .. })))
        .count() as u64;
    assert!(inside > 0 && inside < standard, "{inside} of {standard}");
    assert_eq!(outside, standard - inside, "the span's standard IDs outside the bins");
}

#[test]
fn paths_without_a_number_tracks_and_settings_out_of_range_are_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let (store, input) = closed(&path).expect("the input");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let begin =
        |s: SettingsOwned, track: TrackId| Producer::begin(&store, (input.id, chain, track), &s, RunOptions::deterministic(), &no_resolve);
    for field in ["id", "id.Remote", "nope"] {
        let on = SettingsOwned { field: field.into(), ..settings() };
        assert!(matches!(begin(on, input.track), Err(Error::Field(FieldError::NoField))), "{field}");
    }
    assert!(matches!(begin(settings(), TrackId(0xdead)), Err(Error::Input(InputError::NoTrack))));
    let causes = [("nope", input.track), ("id", TrackId(0xdead)), ("", input.track)];
    let causes =
        causes.map(|(f, track)| Producer::cause(&begin(SettingsOwned { field: f.into(), ..settings() }, track).err().expect("refused")));
    assert_eq!(causes, [Cause::Field, Cause::Input, Cause::Settings]);
    let refused = |s: SettingsOwned| match begin(s, input.track) {
        Err(Error::Settings(e)) => e,
        other => panic!("refused settings, not {:?}", other.map(|_| ())),
    };
    for path in ["", "id..Standard", &["a"; 17].join("."), &"x".repeat(65)] {
        assert_eq!(refused(SettingsOwned { field: path.into(), ..settings() }), SettingsError::Path, "{path:?}");
    }
    for bins in [
        SettingsOwned { bins: 0, ..settings() },
        SettingsOwned { bins: BINS_MAX + 1, ..settings() },
        SettingsOwned { width: 0, ..settings() },
        SettingsOwned { tile_bins: 0, ..settings() },
        SettingsOwned { origin: i64::MAX - 10, ..settings() },
    ] {
        assert_eq!(refused(bins), SettingsError::Bins);
    }
    // 2^16 bins of windows of 2^9 buckets each: 2^25 counts held
    let held = SettingsOwned {
        bins: BINS_MAX,
        window: Nanos::new(512),
        step: Nanos::new(1),
        ..settings()
    };
    assert_eq!(refused(held), SettingsError::Held);
    let zero = SettingsOwned { window: Nanos::new(0), ..settings() };
    assert_eq!(refused(zero), SettingsError::Windows(eventfull_rate::SettingsError::Zero));
    let empty = SettingsOwned { span: TickSpan::new(Tick(5), Tick(5)), ..settings() };
    assert_eq!(refused(empty), SettingsError::Span);
    store.close().expect("store closed");
}

#[test]
fn values_fall_in_bins_by_their_scale() {
    let mut s = settings();
    assert_eq!(
        [0x0ef, 0x0f0, 0x0f3, 0x0f4, 0x12f, 0x130].map(|v| s.bin_of(f64::from(v))),
        [None, Some(0), Some(0), Some(1), Some(15), None]
    );
    assert_eq!(s.bin_of(f64::NAN), None);
    // bins of hundredths from 0.5: 0.5 to 0.54 the first
    s.scale = exact_units::Magnitude::pow10(-2);
    (s.origin, s.width, s.bins) = (50, 5, 10);
    assert_eq!(
        [0.49, 0.5, 0.546, 0.55, 0.999, 1.0].map(|v| s.bin_of(v)),
        [None, Some(0), Some(0), Some(1), Some(9), None]
    );
}

#[test]
fn the_histograms_of_two_inputs_two_fields_or_two_instances_are_two_tracks() {
    let of = |value: &str, field: &str, instance| {
        let input = TrackDefOwned {
            dimensions: vec![DimensionOwned { name: "bus".into(), value: value.into() }],
            ..frames_def(1)
        };
        let s = SettingsOwned { field: field.into(), instance, ..settings() };
        let step = exact_units::Ratio64::int(STEP).expect("a step");
        eventfull_store::describe::track_def_id(&eventfull_histogram::grid_def(&input, 1, 1, (&s, step)))
    };
    assert_ne!(of("can0", "id.Standard", 0), of("can1", "id.Standard", 0), "one result track per input");
    assert_eq!(
        of("can0", "id.Standard", 0),
        of("can0", "id.Standard", 0),
        "a rerun over the same input is the same track"
    );
    assert_ne!(
        of("can0", "id.Standard", 0),
        of("can0", "id.Standard", 1),
        "a second result over one input is a track of its own"
    );
}

#[test]
fn a_label_names_the_grid_and_an_empty_or_long_one_is_refused() {
    let step = exact_units::Ratio64::int(STEP).expect("a step");
    let labelled = SettingsOwned { label: Some("Frames per ID".into()), ..settings() };
    let def = eventfull_histogram::grid_def(&frames_def(1), 1, 1, (&labelled, step));
    assert_eq!(def.label, "Frames per ID");
    assert_eq!(
        eventfull_histogram::grid_def(&frames_def(1), 1, 1, (&settings(), step)).label,
        "can0 frames id.Standard histogram"
    );
    let long = "x".repeat(eventfull_follow::LABEL_LEN_MAX + 1);
    for label in ["", long.as_str()] {
        let labelled = SettingsOwned { label: Some(label.into()), ..settings() };
        assert_eq!(labelled.check(), Err(SettingsError::Label), "{label:?}");
    }
}

#[test]
fn the_grid_is_named_from_the_store_and_there_before_the_first_window() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let (store, input) = closed(&path).expect("the input");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p =
        Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &no_resolve).expect("producer");
    let named = Producer::track_of(&store, p.run().id(), (input.id, input.track), &settings());
    let grid = named.expect("a name");
    let begun = store.read_run(p.run().id()).expect("the result's run read");
    let kept = begun.chain_of(grid).described().track_by_id(grid);
    assert_eq!(kept.map(|d| &d.kind), Some(&p.def().kind), "a result over the grid finds it at once");
    drop(begun);
    assert_eq!(grid, p.track());
    p.catch_up(chain).expect("caught up");
    p.finish().expect("closed");
    store.close().expect("store closed");
}

/// [SettingsOwned] as recorded before it kept which end of its lane is on top.
#[derive_shrink_wrap(owned, derive(Debug, Clone))]
struct SettingsBefore<'i> {
    window: Nanos<u64>,
    step: Nanos<u64>,
    field: &'i str,
    origin: i64,
    width: u64,
    bins: u32,
    scale: exact_units::Magnitude,
    tile_bins: u32,
    span: Option<TickSpan>,
    instance: u32,
    label: Option<&'i str>,
}

#[test]
fn a_record_from_before_the_low_end_on_top_reads_rising_and_one_after_keeps_it() {
    let now = SettingsOwned { label: Some("Frames per ID".into()), ..settings() };
    let before = SettingsBeforeOwned {
        window: now.window,
        step: now.step,
        field: now.field.clone(),
        origin: now.origin,
        width: now.width,
        bins: now.bins,
        scale: now.scale,
        tile_bins: now.tile_bins,
        span: now.span,
        instance: now.instance,
        label: now.label.clone(),
    };
    let bytes = before.to_ww_bytes_owned().expect("encoded");
    let read = SettingsOwned::from_ww_bytes_owned(&bytes).expect("read by the settings of now");
    assert_eq!(read, now, "rising, the rest as recorded");
    let on_top = SettingsOwned { low_end_on_top: true, ..now };
    let bytes = on_top.to_ww_bytes_owned().expect("encoded");
    assert_eq!(SettingsOwned::from_ww_bytes_owned(&bytes).expect("read"), on_top, "kept");
}

/// The late frames of a closed input are counted in their windows; those that come while the grid is made are left out,
/// counted, and noted in its run.
#[test]
fn late_frames_are_counted_or_said() {
    let late_of = |frames: &[Frame], late: bool| -> Vec<Frame> {
        frames.iter().enumerate().filter(|(k, _)| (k % 5 == 2) == late).map(|(_, f)| f.clone()).collect()
    };
    for is_live in [false, true] {
        let root = tempfile::tempdir().expect("scratch");
        let path = root.path().join("p.wwt");
        let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
        let (mut w, mut e, input) = eventfull_samples::frames::begin(&store).expect("the input");
        let (own, late) = (late_of(&input.frames, false), late_of(&input.frames, true));
        push(&mut e, &own).expect("pushed");
        let begin = |chain: &_| {
            Producer::begin(&store, (input.id, chain, input.track), &settings(), RunOptions::deterministic(), &no_resolve)
                .expect("producer")
        };
        let read = || RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
        let mut p = is_live.then(|| {
            e.seal().expect("sealed");
            store.project().flush().expect("placed");
            begin(read().chain_of(input.track))
        });
        push(&mut e, &late).expect("pushed");
        drop(e);
        w.close(CloseAs::Closed).expect("closed");
        let reader = read();
        let chain = reader.chain_of(input.track);
        let mut p = p.take().unwrap_or_else(|| begin(chain));
        while p.catch_up_by(chain, 70).expect("caught up").lag() > 0 {}
        assert_eq!(p.late_left(), if is_live { late.len() as u64 } else { 0 });
        let (run, track) = (p.run().id(), p.track());
        p.finish().expect("closed");
        assert_eq!(store.described(run).expect("described").track_notes.len(), usize::from(is_live));
        store.close().expect("store closed");
        let counted = if is_live { &own } else { &input.frames };
        assert_eq!(read_grid(&path, run, track), expected(counted, &settings()));
    }
}
