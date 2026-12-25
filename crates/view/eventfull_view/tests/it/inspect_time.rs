//! When a track's data is and by which clock (TL-346): the clock's maps with their error, a strip per layer, and the
//! holes with their kinds.

use std::collections::BTreeSet;
use std::sync::Arc;

use eventfull_core::{CallOwned, PutMapSegment, TrackId};
use eventfull_samples::references::AttachedPair;
use eventfull_samples::store::{PHASE_END, PLACED_AT, SampleStore};
use eventfull_samples::{FILE_CLOCK, hosts};
use eventfull_store::{Aborted, Catalogue, LaneTrack, RunOptions, Store, StoreOptions, Tracks};
use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Tick, TickSpan};
use eventfull_view::LayoutOwned;
use eventfull_view::holes::HoleKind;
use eventfull_view::inspect::time::{MapFacts, TimeFacts};
use exact_units::{Magnitude, Ratio64};

use crate::heatmap_levels::record;
use crate::settings::write_stereo;

const MS: i64 = 1_000_000;

fn tracks(store: &Store) -> Arc<Tracks> {
    let mut catalogue = Catalogue::new();
    catalogue.refresh(store, &[]).expect("the catalogue");
    catalogue.tracks().clone()
}

fn time(store: &Store, track: TrackId) -> TimeFacts {
    TimeFacts::read(store, (&tracks(store), LaneTrack::of(track))).expect("the track's time")
}

fn named(store: &Store, name: &str) -> TrackId {
    let tracks = tracks(store);
    let found = tracks.facts().find(|f| f.display == name);
    found.unwrap_or_else(|| panic!("no track {name}")).id
}

/// The one item of `items`.
fn only<T: std::fmt::Debug>(items: &[T]) -> &T {
    let [item] = items else { panic!("one item: {items:?}") };
    item
}

fn span(from: i64, to: i64) -> TickSpan {
    TickSpan::new(Tick(from), Tick(to)).expect("ordered")
}

#[test]
fn a_track_without_holes_says_its_clock_and_length() {
    let s = SampleStore::short(1).expect("samples");
    let t = time(&s.store, named(&s.store, "motor.phase"));
    assert_eq!(t.clock.name, "host");
    assert_eq!(t.clock.rate, "1 GHz");
    assert_eq!(t.clock.tick, "1 ns");
    assert_eq!(t.fact(), format!("{}, no gaps", t.length));
    let marks = &only(&t.strips).marks;
    assert_eq!(marks.len(), 1, "one stretch of data: {marks:?}");
    let ticks: Vec<Tick> = t.axis.iter().map(|(at, _)| *at).collect();
    assert!((2..=8).contains(&ticks.len()), "{:?} over {:?}", t.axis, t.span);
    assert!(ticks.is_sorted() && ticks.iter().all(|at| (0..=PHASE_END.0).contains(&at.0)), "{:?}", t.axis);
}

/// A track lasts to the end of its data: the last sample or time step one period, an instant no time.
#[test]
fn a_track_lasts_to_the_end_of_its_last_item() {
    let s = SampleStore::with_spectrogram(3).expect("samples");
    let grid = *s.more.last().expect("the grid");
    let run = s.store.read_run(s.run).expect("the run");
    let index = run.chain_of(grid).grid_index(grid).expect("its index");
    let (whole, parts) = index.shape().period.parts();
    let steps = index.items();
    let (first, last) = (index.tick_of(steps.start), index.tick_of(steps.end - 1));
    let (first, last) = (first.expect("a step"), last.expect("a step"));
    let period = i64::try_from(whole.div_ceil(parts)).expect("a period");
    let t = time(&s.store, grid);
    assert_eq!(t.span, Some(span(first, last + period)));
    let [strip] = t.strips.as_slice() else { panic!("{:?}", t.strips) };
    assert_eq!(strip.reach, t.span);
    assert_eq!(strip.covers, t.covers);
    assert_eq!(strip.marks.last().map(|m| m.span.end()), Some(Tick(last + period)), "its data is drawn to the end");

    let s = SampleStore::short(1).expect("samples");
    let ticks: Vec<i64> = (0..100).map(|k| k * 10 * MS).collect();
    let instants = s.gapped("probe.instants", &ticks, (2_000 * MS, 2_100 * MS)).expect("instants");
    let t = time(&s.store, instants);
    assert_eq!((t.span, t.length.as_str()), (Some(span(0, 990 * MS)), "990 ms"));
}

#[test]
fn mapped_clocks_say_their_error_drift_and_source() {
    let s = SampleStore::with_hosts(1).expect("samples");
    let [first, second] = hosts::LABELS;
    let map = |label: &str, to: &str| -> MapFacts {
        let t = time(&s.store, named(&s.store, label));
        let found = t.maps.iter().find(|m| m.to == to);
        found.unwrap_or_else(|| panic!("no map to {to}: {:?}", t.maps)).clone()
    };
    let exact = map(first, "host");
    assert_eq!((exact.error.as_str(), exact.drift.as_str()), ("exact", "none"));
    assert_eq!(exact.unmapped, None);
    assert!(exact.source.starts_with("run "), "{}", exact.source);
    let slow = map(second, "host");
    assert_eq!((slow.error.as_str(), slow.drift.as_str()), ("± 2 µs", "+50.000 ppm"));
    assert!(slow.start_at.is_some());
    let over = map(second, "pc-a");
    assert!(over.source.ends_with("; over host"), "{}", over.source);
}

#[test]
fn a_clock_nothing_maps_is_counted_not_listed() {
    let s = SampleStore::with_device_clock(1).expect("samples");
    let t = time(&s.store, named(&s.store, "dev0.events"));
    assert_eq!(t.maps, []);
    assert_eq!(t.maps_left, "1 other clock of the project has no map to this one.");
    assert_eq!(t.trouble, Vec::<String>::new());
}

#[test]
fn a_newer_layer_is_on_top_and_takes_its_ticks_from_the_older() {
    let s = SampleStore::short(1).expect("samples");
    let track = named(&s.store, "motor.phase");
    let rerun = s.rerun_phase(4_000, 2_000).expect("a second run");
    let t = time(&s.store, track);
    let [top, under] = t.strips.as_slice() else {
        panic!("two layers: {:?}", t.strips)
    };
    assert_eq!((top.run, under.run), (rerun, s.run));
    let top: Vec<TickSpan> = top.marks.iter().map(|m| m.span).collect();
    assert_eq!(top, [span(400 * MS, 600 * MS)]);
    let under: Vec<TickSpan> = under.marks.iter().map(|m| m.span).collect();
    let [before, after] = under.as_slice() else {
        panic!("cut in two by the newer run: {under:?}")
    };
    assert_eq!((before.end(), after.start()), (Tick(400 * MS), Tick(600 * MS)));
    assert_eq!(t.fact(), format!("{}, no gaps", t.length));
}

#[test]
fn a_gap_is_marked_counted_and_listed() {
    let s = SampleStore::short(1).expect("samples");
    let ticks: Vec<i64> = (0..100).map(|k| k * 10 * MS).filter(|t| !(300 * MS..500 * MS).contains(t)).collect();
    let track = s.gapped("probe.gapped", &ticks, (300 * MS, 500 * MS)).expect("a gap");
    let t = time(&s.store, track);
    let counts: Vec<(HoleKind, usize, &str)> = t.counts.iter().map(|c| (c.kind, c.count, c.length.as_str())).collect();
    assert_eq!(counts, [(HoleKind::Gap, 1, "200 ms")]);
    let rows: Vec<(HoleKind, Option<Tick>, &str)> = t.holes.iter().map(|h| (h.kind, h.start, h.length.as_str())).collect();
    assert_eq!(rows, [(HoleKind::Gap, Some(Tick(300 * MS)), "200 ms")]);
    let marks = &only(&t.strips).marks;
    assert!(
        marks.iter().any(|m| m.hole == Some(HoleKind::Gap) && m.span == span(300 * MS, 500 * MS)),
        "{marks:?}"
    );
    assert!(t.fact().ends_with(", 1 gap"), "{}", t.fact());
}

#[test]
fn damage_shows_once_a_read_found_it() {
    let s = SampleStore::short(1).expect("samples");
    let ticks: Vec<i64> = (0..80).map(|k| k * 10 * MS).collect();
    let track = s.damaged("probe.damaged", &ticks, (16, 2)).expect("a damaged chunk");
    assert_eq!(time(&s.store, track).counts, [], "nothing read it yet");
    let read = s
        .store
        .timeline()
        .expect("the timeline")
        .track(track)
        .expect("the track")
        .items(None)
        .expect("read around it");
    assert_eq!(read.holes.len(), 1, "{:?}", read.holes);
    let t = time(&s.store, track);
    let hole = only(&t.holes);
    assert_eq!((hole.kind, hole.start), (HoleKind::Damaged, Some(Tick(320 * MS))));
    let marks = &only(&t.strips).marks;
    assert!(marks.iter().any(|m| m.hole == Some(HoleKind::Damaged)), "{marks:?}");
}

/// A grid's damage shows once a read found it, whether of its cells or of the summaries a zoomed-out lane is drawn from,
/// once for all tiles and levels over the same steps.
#[test]
fn a_grids_damage_shows_once_a_read_found_it() {
    for summaries in [true, false] {
        let s = SampleStore::with_spectrogram(3).expect("samples");
        let track = *s.more.last().expect("the grid");
        s.damage_grid(track, summaries).expect("damaged");
        assert_eq!(time(&s.store, track).counts, [], "summaries {summaries}: nothing read it yet");
        let run = s.store.read_run(s.run).expect("the run");
        let chain = run.chain_of(track);
        let index = chain.grid_index(track).expect("its index");
        let cells: Vec<_> = index.shape().axes.iter().map(|a| 0..a.extent.0).collect();
        let all = i64::MIN..i64::MAX;
        let visit = if summaries {
            chain.grid_nodes(&index, all, &cells, 0, |_| ())
        } else {
            chain.grid_cells::<f32>(&index, all, &cells, 0, |_| ())
        };
        let unread = visit.expect("read around it").unread;
        assert!(unread > 0, "summaries {summaries}: the read met it");
        let t = time(&s.store, track);
        let [damaged] = t.counts.as_slice() else {
            panic!("summaries {summaries}: {:?}", t.counts)
        };
        assert_eq!(damaged.kind, HoleKind::Damaged);
        assert_eq!(damaged.count, t.holes.len());
        assert!(t.holes.array_windows().all(|[a, b]| a.start < b.start), "summaries {summaries}: each step once");
        if !summaries {
            let steps: BTreeSet<u64> = index.cell_chunks().map(|(_, c)| c.first_item).collect();
            assert_eq!(damaged.count, steps.len(), "a hole for the chunks of all tiles over the same steps");
        }
        let marks = &only(&t.strips).marks;
        assert!(marks.iter().any(|m| m.hole == Some(HoleKind::Damaged)), "{marks:?}");
    }
}

#[test]
fn a_pruned_layer_is_a_hole_over_its_whole_reach() {
    let s = SampleStore::short(1).expect("samples");
    let track = named(&s.store, "motor.phase");
    s.store.prune_track(s.run, track).expect("pruned");
    let t = time(&s.store, track);
    let strip = only(&t.strips);
    assert!(strip.trouble.is_some());
    assert!(strip.marks.iter().all(|m| m.hole == Some(HoleKind::Pruned)), "{:?}", strip.marks);
    assert_eq!(t.counts.iter().map(|c| c.kind).collect::<Vec<_>>(), [HoleKind::Pruned]);
}

#[test]
fn a_run_being_written_ends_at_its_newest_item() {
    let s = SampleStore::short(1).expect("samples");
    let mut live = s.live_put("probe.live", 100 * MS).expect("a live run");
    live.push(8).expect("pushed");
    let track = named(&s.store, "probe.live");
    let t = time(&s.store, track);
    let whole = t.span.expect("it has items");
    assert_eq!(whole.start(), Tick(100 * MS));
    assert!(whole.end().0 < i64::MAX, "held to the items, not to the end of time");
    let strip = only(&t.strips);
    assert!(strip.live);
    assert!(strip.covers.starts_with("since "), "{}", strip.covers);
}

/// A project kept apart has a lane of its own: its time is that of its runs, not of a track that holds nothing.
#[test]
fn a_lane_of_a_project_kept_apart_has_its_own_layers() {
    let pair = AttachedPair::new().expect("samples");
    let mut layout = LayoutOwned::new("compare");
    assert!(layout.set_apart(pair.b, true), "kept apart");
    let mut catalogue = Catalogue::new();
    catalogue.set_apart(&layout.apart());
    catalogue.refresh(&pair.store, &[]).expect("the catalogue");
    let t = TimeFacts::read(&pair.store, (catalogue.tracks(), LaneTrack::apart(pair.frames, pair.b))).expect("its time");
    assert_eq!(t.strips.iter().map(|s| s.run).collect::<Vec<_>>(), [pair.b_run], "the one run of its project");
    assert!(t.span.is_some(), "it holds the frames of that run");
}

/// A lane pinned to a run tells of its track: the run's layer stands among the others.
#[test]
fn a_pinned_lane_has_the_layers_of_its_track() {
    let s = SampleStore::short(1).expect("samples");
    let track = named(&s.store, "motor.phase");
    let rerun = s.rerun_phase(4_000, 2_000).expect("a second run");
    let pinned = LaneTrack { run: Some(s.run), ..LaneTrack::of(track) };
    let t = TimeFacts::read(&s.store, (&tracks(&s.store), pinned)).expect("its time");
    assert_eq!(t.strips.iter().map(|s| s.run).collect::<Vec<_>>(), [rerun, s.run], "both layers, the newest first");
}

/// Reads every item of `track`, around what does not read, so the store knows its damage.
fn read_all(store: &Store, track: TrackId) {
    let timeline = store.timeline().expect("the timeline");
    timeline.track(track).expect("the track").items(None).expect("read around the damage");
}

#[test]
fn damage_of_a_layer_on_another_clock_lies_where_its_data_does() {
    let s = SampleStore::short(1).expect("samples");
    let ticks: Vec<i64> = (0..80).map(|k| k * 10 * MS).collect();
    // from 320 ms of the file's clock: twice as far from host tick PLACED_AT
    let track = s.damaged_placed("probe.placed", &ticks, (16, 2)).expect("a placed track");
    read_all(&s.store, track);
    let t = time(&s.store, track);
    let [hole] = t.holes.as_slice() else {
        panic!("one hole: {:?}", t.holes)
    };
    assert_eq!((hole.kind, hole.start), (HoleKind::Damaged, Some(Tick(PLACED_AT.0 + 640 * MS))));
}

#[test]
fn damage_under_a_newer_layer_is_no_hole() {
    let s = SampleStore::short(1).expect("samples");
    let ticks: Vec<i64> = (0..80).map(|k| k * 20 * MS).collect();
    let track = s.damaged("probe.damaged", &ticks, (16, 1)).expect("a damaged chunk");
    read_all(&s.store, track);
    assert_eq!(time(&s.store, track).counts.len(), 1, "the chunk from 320 ms shows");
    let newer = s.chunk_events("probe.damaged", 1, 10).expect("a run over the first second");
    assert_eq!(newer, track, "the same track");
    assert_eq!(time(&s.store, track).counts, [], "a newer run gives what the damaged chunk held");
}

#[test]
fn each_of_many_damaged_chunks_is_a_hole_of_its_own() {
    let s = SampleStore::short(1).expect("samples");
    let ticks: Vec<i64> = (0..160 * 8).map(|k| k * MS).collect();
    let bad: Vec<usize> = (0..80).map(|k| k * 2).collect();
    let track = s.damaged_chunks("probe.damaged", &ticks, (8, &bad)).expect("damaged chunks");
    read_all(&s.store, track);
    let t = time(&s.store, track);
    assert_eq!(t.counts.iter().map(|c| (c.kind, c.count)).collect::<Vec<_>>(), [(HoleKind::Damaged, 80)]);
    assert!(t.holes.iter().all(|h| !h.why.starts_with("0 bytes")), "each says its bytes: {:?}", t.holes);
}

/// One clock with no way to it is another clock: the page names it, and does not say there is none.
#[test]
fn a_clock_reached_one_way_only_is_not_no_other_clock() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("a store");
    let (run, track) = write_stereo(&store);
    store.put(run, &[track], None, Aborted::Refuse).expect("shown");
    let alone = time(&store, track);
    assert_eq!((alone.maps_left.as_str(), alone.trouble.len()), ("The project has no other clock.", 0));

    let segment = MapSegment::new(Tick(0), None, Tick(0), Ratio64::new(1, 1).expect("a slope"), 0).expect("a segment");
    let put = PutMapSegment {
        from: FILE_CLOCK,
        to: ClockKey(1),
        segment,
        one_way: true,
        from_run: None,
        to_run: None,
    };
    store.call(CallOwned::PutMapSegment(put)).expect("a map");
    let t = time(&store, track);
    assert_eq!((t.maps.len(), t.maps_left.as_str()), (0, ""));
    let [trouble] = t.trouble.as_slice() else {
        panic!("one sentence: {:?}", t.trouble)
    };
    assert!(trouble.contains("goes one way"), "{trouble}");
}

/// Two runs define one key at two rates: the page of the clock says which, though the other run is not shown.
#[test]
fn a_key_that_runs_define_differently_is_told() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("a store");
    let (run, track) = write_stereo(&store);
    store.put(run, &[track], None, Aborted::Refuse).expect("shown");
    let slow = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(6)), "host".into());
    let mut other = store.begin_run(&record("other"), RunOptions::deterministic()).expect("a run");
    other.add_clock(&slow.expect("a clock")).expect("added");

    let t = time(&store, track);
    assert_eq!((t.clock.rate.as_str(), t.clock.key), ("1 GHz", ClockKey(1)), "the track's clock is as its run says");
    let trouble = only(&t.trouble);
    assert!(trouble.starts_with("Runs define host differently: run "), "{trouble}");
    assert!(trouble.contains(" at 1 GHz, run ") && trouble.contains(" at 1 MHz. "), "{trouble}");
    assert!(trouble.ends_with("they are not lined up."), "{trouble}");
}

/// The sentence on a key that many runs define differently names the first of them and counts the others.
#[test]
fn a_key_of_many_clocks_is_told_in_a_bounded_line() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("a store");
    let (run, track) = write_stereo(&store);
    store.put(run, &[track], None, Aborted::Refuse).expect("shown");
    let others = (0..19).filter(|e| *e != 9).map(|exponent| {
        let rate = Rate::new(Magnitude::pow10(exponent));
        let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, rate, "host".into()).expect("a clock");
        let mut w = store.begin_run(&record(&format!("other {exponent}")), RunOptions::deterministic()).expect("a run");
        w.add_clock(&clock).expect("added");
        w
    });
    let _others: Vec<_> = others.collect();
    let t = time(&store, track);
    let trouble = only(&t.trouble);
    assert_eq!(trouble.matches("run ").count(), 8, "{trouble}");
    assert!(trouble.contains(" and 11 clocks more. Without a map"), "{trouble}");
}

/// A module that says how two recordings lie is not believed, and the page of either clock says so (FEED-7).
#[test]
fn a_map_a_module_may_not_give_is_told() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("a store");
    let (run, track) = write_stereo(&store);
    store.put(run, &[track], None, Aborted::Refuse).expect("shown");
    let clock = |key, name: &str| {
        let clock = Clock::with_tick_resolution(ClockKey(key), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), name.into());
        clock.expect("a clock")
    };
    let mut device = store.begin_run(&record("device"), RunOptions::deterministic()).expect("a run");
    device.add_clock(&clock(7, "device")).expect("added");

    let mut module = store.begin_run(&record("module"), RunOptions::deterministic()).expect("a run");
    module.mark_by_module().expect("marks");
    module.add_clock(&clock(1, "host")).expect("added");
    module.add_clock(&clock(7, "device")).expect("added");
    let segment = MapSegment::new(Tick(0), None, Tick(5), Ratio64::ONE, 0).expect("a segment");
    module
        .add_map(&ClockMap::new(ClockKey(1), ClockKey(7), vec![segment]).expect("a map"))
        .expect("added");

    let t = time(&store, track);
    assert_eq!(t.maps.len(), 0, "the map is not used: {:?}", t.maps);
    let trouble = only(&t.trouble);
    assert!(trouble.starts_with("The map from host to clock 7 of module run "), "{trouble}");
    assert!(trouble.ends_with(" is not used: a module places only clocks of its own."), "{trouble}");
}
