//! The page over a count held at a point of the test's choosing, and over tracks no sample has.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use egui::Color32;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_core::{RunId, TrackId};
use eventfull_samples::frames;
use eventfull_spread::Wake;
use eventfull_store::{CloseAs, MemoryBound, SeriesChain, Store, StoreOptions};
use eventfull_time::Tick;
use eventfull_view::inspect::contents::{FieldShown, Subject};
use eventfull_view::known_types::KnownTypes;
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_tape::{
    AxisCoordsOwned, Element, ElementDesc, FixedAxisOwned, GridDefOwned, ItemsOwned, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum,
};

use super::tally::{defined, subject_of};
use super::*;
use crate::theme::{Mode, install_fonts};

/// A page as a window holds it, and the last thing asked on it.
struct Shown {
    count: Count,
    view: PageView,
    asked: Option<CountAsk>,
}

type Page = Harness<'static, Shown>;

fn show(count: Count) -> Page {
    // a frame is longer than a live track's figures hold still
    let builder = Harness::builder().with_size([1200.0, 1600.0]).with_step_dt(0.3);
    let theme = Theme::of(Mode::Light);
    let state = Shown { count, view: PageView::default(), asked: None };
    builder.build_ui_state(
        move |ui, s| {
            if install_fonts(ui.ctx()) {
                let ink = Ink { theme: &theme, colour: Color32::from_rgb(40, 110, 180) };
                s.asked = page(ui, ink, &mut s.count, &mut s.view).or(s.asked);
            }
        },
        state,
    )
}

fn has(h: &Page, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

/// Draws until `done`, a frame after each report `woken` tells of.
fn until(h: &mut Page, woken: &Receiver<()>, done: impl Fn(&Page) -> bool) {
    loop {
        h.run_steps(3);
        if done(h) {
            return;
        }
        woken.recv().expect("the count ended otherwise");
    }
}

fn memory() -> Arc<Store> {
    Arc::new(Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a memory store"))
}

/// The definition of a series of `element`, a sample each millisecond of the frames' clock; a grid with `axes`.
fn series_def(element: Element, axes: Vec<FixedAxisOwned>) -> TrackDefOwned {
    let kind = TrackKindOwned::Series(GridDefOwned {
        channels: UNib32(1),
        period: Ratio64::int(1_000_000).expect("positive"),
        scale: Magnitude::ONE,
        summaries: None,
        media: None,
        axes,
    });
    let items = ItemsOwned::Numbers { element: ElementDesc::of(element), unit: None };
    TrackDefOwned {
        number: TrackNum::new(2),
        key: TrackKey(0xcb),
        items,
        kind,
        ..frames::frames_def(1)
    }
}

/// A closed run with a series of `values`, beside an events track without items.
fn series_of(store: &Store, values: &[i16]) -> (RunId, TrackId) {
    let (mut w, e, input) = frames::begin(store).expect("begun");
    let d = series_def(Element::I16, Vec::new());
    let mut s = w.add_series_track(&d, Tick(0), None, SeriesChain::Shared).expect("a series");
    s.push_samples(values).expect("pushed");
    drop((s, e));
    w.close(CloseAs::Closed).expect("closed");
    (input.id, eventfull_store::describe::track_def_id(&d))
}

/// A closed run with a grid of 40 steps over axes of `extents`, each a name and its cells.
fn grid_of(store: &Store, extents: &[(&str, u32)], value: impl Fn(usize) -> f32) -> (RunId, TrackId) {
    let (mut w, e, input) = frames::begin(store).expect("begun");
    let axes = extents.iter().map(|(name, extent)| FixedAxisOwned {
        name: (*name).to_owned(),
        extent: UNib32(*extent),
        tile_extent: UNib32(*extent),
        unit: None,
        scale: Magnitude::ONE,
        coords: AxisCoordsOwned::Regular { origin: 0, step: 1 },
        downsample: false,
    });
    let d = series_def(Element::F32, axes.collect());
    let cells: u32 = extents.iter().map(|(_, extent)| extent).product();
    let values: Vec<f32> = (0..40 * cells as usize).map(value).collect();
    let mut g = w.add_grid_track::<f32>(&d, Tick(0), None).expect("a grid");
    g.push(&values).expect("pushed");
    drop((g, e));
    w.close(CloseAs::Closed).expect("closed");
    (input.id, eventfull_store::describe::track_def_id(&d))
}

fn subject(store: &Store, (run, track): (RunId, TrackId)) -> Subject {
    subject_of(&store.described(run).expect("described"), track, &KnownTypes::default()).expect("it has figures")
}

/// Counts `of`, and tells of each report.
fn count(store: &Arc<Store>, of: (RunId, TrackId)) -> (Count, Receiver<()>) {
    let (tell, woken) = channel();
    let wake: Wake = Arc::new(move || {
        // the test may be over before the count
        tell.send(()).ok();
    });
    (Count::start(store, of, (subject(store, of), &KnownTypes::default()), wake), woken)
}

/// Counts a series long enough for a report midway, and holds the thread at each report until the test sends.
fn held_midway(store: &Arc<Store>) -> (Count, Receiver<()>, Sender<()>) {
    let values: Vec<i16> = (0..1_500_000).map(|i| i16::try_from(i % 30_000).expect("in range")).collect();
    let of = series_of(store, &values);
    let (tell, woken) = channel();
    let (go, gate) = channel::<()>();
    let gate = Mutex::new(gate);
    let wake: Wake = Arc::new(move || {
        tell.send(()).ok();
        gate.lock().expect("one thread").recv().ok();
    });
    let count = Count::start(store, of, (subject(store, of), &KnownTypes::default()), wake);
    woken.recv().expect("a first report");
    (count, woken, go)
}

#[test]
fn a_count_shows_its_progress_and_what_it_has_and_cancel_keeps_it() {
    let store = memory();
    let (count, woken, go) = held_midway(&store);
    let mut h = show(count);
    h.run_steps(4);
    assert!(has(&h, "Counted ") && has(&h, "of 1\u{2009}500\u{2009}000 samples"), "how far it is");
    assert!(h.query_by_role(egui::accesskit::Role::ProgressIndicator).is_some(), "a bar shows it too");
    assert!(has(&h, "Samples along time"), "what is counted so far is drawn");
    let words = h.get_by_label_contains("Counted ").rect();
    assert!(h.get_by_label("Cancel").rect().max.x < words.min.x, "longer words do not move the button");
    assert!(h.state().count.is_counting());

    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert_eq!(h.state().asked, Some(CountAsk::Cancel));
    go.send(()).expect("the thread waits");
    until(&mut h, &woken, |h| has(h, "Cancelled: the figures hold "));
    assert!(has(&h, "Samples along time"), "what was counted stays");
    assert!(h.query_by_label("Cancel").is_none(), "nothing is left to cancel");
    assert!(!h.state().count.is_running());
    h.get_by_label("Count again").click();
    h.run_steps(2);
    assert_eq!(h.state().asked, Some(CountAsk::Again));
    drop(go);
}

/// A tally in the middle of `count`, as a section drew it.
fn tally_of(count: Count) -> Tally {
    let mut tally = Tally::default();
    tally.count = Some(count);
    tally.asked = true;
    tally
}

#[test]
fn a_count_no_section_asks_for_stops_and_a_whole_one_is_kept() {
    let store = memory();
    let (count_midway, woken, go) = held_midway(&store);
    let mut tally = tally_of(count_midway);
    tally.frame_end();
    assert!(tally.is_reading() && tally.count.is_some(), "a section shows it: it goes on");
    tally.frame_end();
    assert!(tally.count.is_none() && !tally.is_reading(), "none asked for it in this frame");
    drop(go);
    // the thread is gone once nothing can tell of a report any more
    while woken.recv().is_ok() {}

    // the runs of the tests have one id, so a second one takes a store of its own
    let store = memory();
    let of = series_of(&store, &[1, 2, 3]);
    let (whole, woken) = count(&store, of);
    let mut h = show(whole);
    until(&mut h, &woken, |h| !h.state().count.is_running());
    let mut tally = tally_of(h.into_state().count);
    tally.frame_end();
    tally.frame_end();
    assert!(tally.count.is_some(), "its figures are there when a section asks again");
}

#[test]
fn a_live_track_counts_on_to_its_close() {
    let store = memory();
    let (mut w, mut e, input) = frames::begin(&store).expect("begun");
    let (first, rest) = input.frames.split_at(120);
    frames::push(&mut e, first).expect("pushed");
    e.seal().expect("sealed");
    let (count, woken) = count(&store, (input.id, input.track));
    let mut h = show(count);
    let shows = |h: &Page, step: Step, text: &str| {
        let shown = &h.state().count.figures().progress;
        shown.step == step && shown.text == text
    };
    until(&mut h, &woken, |h| shows(h, Step::Following, "120 of 120 items"));
    assert!(has(&h, "Items along time") && has(&h, "still being written"));
    assert!(h.query_by_label("Cancel").is_none(), "it waits for the writer: there is nothing to cancel");
    frames::push(&mut e, rest).expect("pushed");
    e.seal().expect("sealed");
    until(&mut h, &woken, |h| shows(h, Step::Following, "300 of 300 items"));
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    until(&mut h, &woken, |h| shows(h, Step::Done, "300 of 300 items"));
    assert!(!has(&h, "still being written"));
}

#[test]
fn a_live_tracks_figures_hold_still_between_two_layouts() {
    let store = memory();
    let (w, mut e, input) = frames::begin(&store).expect("begun");
    frames::push(&mut e, &input.frames).expect("pushed");
    e.seal().expect("sealed");
    let (mut count, woken) = count(&store, (input.id, input.track));
    let hold = Duration::from_millis(250);
    while count.figures().progress.step != Step::Following {
        woken.recv().expect("it follows the writer");
        assert_eq!(count.look(10.0, hold), None);
    }
    assert_eq!(count.look(10.125, hold), Some(Duration::from_millis(125)), "half of it is left");
    assert_eq!(count.look(10.25, hold), None, "the next report is taken");
    drop((e, w));
}

#[test]
fn an_empty_track_says_so() {
    let store = memory();
    let (mut w, e, input) = frames::begin(&store).expect("begun");
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    let (count, woken) = count(&store, (input.id, input.track));
    let mut h = show(count);
    until(&mut h, &woken, |h| has(h, "The track is empty"));
    assert!(!has(&h, "Along time"));
}

#[test]
fn a_track_of_nan_is_not_said_to_be_empty() {
    let store = memory();
    let (mut w, e, input) = frames::begin(&store).expect("begun");
    let d = series_def(Element::F32, Vec::new());
    let mut s = w.add_series_track(&d, Tick(0), None, SeriesChain::Shared).expect("a series");
    s.push_samples(&[f32::NAN; 100]).expect("pushed");
    drop((s, e));
    w.close(CloseAs::Closed).expect("closed");
    let of = (input.id, eventfull_store::describe::track_def_id(&d));
    let (count, woken) = count(&store, of);
    let mut h = show(count);
    until(&mut h, &woken, |h| !h.state().count.is_running());
    assert!(has(&h, "The track holds no number to draw.") && !has(&h, "The track is empty"));
    assert!(has(&h, "100 are not a number (NaN) and are left out."));
}

#[test]
fn a_track_a_live_run_adds_later_is_looked_for_again() {
    let store = memory();
    let (mut w, e, input) = frames::begin(&store).expect("begun");
    let before = store.described(input.id).expect("described");
    let d = series_def(Element::I16, Vec::new());
    let s = w.add_series_track(&d, Tick(0), None, SeriesChain::Shared).expect("a series");
    let after = store.described(input.id).expect("described");
    let track = eventfull_store::describe::track_def_id(&d);
    assert!(subject_of(&before, track, &KnownTypes::default()).is_err() && subject_of(&after, track, &KnownTypes::default()).is_ok());
    assert_ne!(defined(&before), defined(&after), "a series brings no bundle, yet its definition is new");
    drop((s, e, w));
}

#[test]
fn a_number_wider_than_its_column_is_cut() {
    let store = memory();
    let (mut w, mut e, input) = frames::begin(&store).expect("begun");
    frames::push(&mut e, &input.frames).expect("pushed");
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    let (count, woken) = count(&store, (input.id, input.track));
    let mut h = show(count);
    until(&mut h, &woken, |h| !h.state().count.is_running());
    let Some(Figure::Events(mut figure)) = h.into_state().count.figures().figure.clone() else {
        panic!("an events track")
    };
    let wide = "123\u{2009}456\u{2009}789\u{2009}012\u{2009}345";
    let row = figure.times.iter_mut().find_map(|r| match &mut r.shown {
        FieldShown::Spread { texts, .. } => Some(texts),
        FieldShown::Said(_) => None,
    });
    row.expect("a row of bars")[3] = wide.to_owned();
    let theme = Theme::of(Mode::Light);
    let mut h = Harness::builder().with_size([1200.0, 1600.0]).build_ui(move |ui| {
        if install_fonts(ui.ctx()) {
            events::page(ui, Ink { theme: &theme, colour: Color32::BLUE }, &figure);
        }
    });
    h.run_steps(4);
    let is_cut = |label: &str| label.starts_with("123") && label.ends_with(crate::cut::ELLIPSIS);
    assert!(h.query_all_by_label_contains("123").any(|n| n.accesskit_node().value().is_some_and(|l| is_cut(&l))));
}

#[test]
fn a_constant_series_is_a_line_and_a_sentence() {
    let store = memory();
    let (count, woken) = count(&store, series_of(&store, &[7; 4_000]));
    let mut h = show(count);
    until(&mut h, &woken, |h| !h.state().count.is_running());
    assert!(has(&h, "Every sample is one value.") && has(&h, "Samples along time"));
    assert!(!has(&h, "The quiet part"));
}

#[test]
fn a_grid_has_a_picture_for_each_axis() {
    for axes in [&[("row", 3)][..], &[("row", 3), ("column", 5)]] {
        let store = memory();
        let (count, woken) = count(&store, grid_of(&store, axes, |i| (i % 15) as f32));
        let mut h = show(count);
        until(&mut h, &woken, |h| !h.state().count.is_running());
        for name in ["row", "column"] {
            let shown = axes.iter().any(|(axis, _)| *axis == name);
            assert_eq!(has(&h, &format!("Heat map over {name}")), shown);
            assert_eq!(has(&h, &format!("Mean and most along {name}")), shown);
        }
        assert!(has(&h, "Cells by value"));
    }
}

#[test]
fn a_new_count_of_a_grid_gets_pictures_of_its_own() {
    let store = memory();
    let map = Theme::of(Mode::Light).colors.heat_map;
    let drawn = |h: &Page| {
        let state = h.state();
        state.count.report().is_some_and(|report| state.view.pictures.shows(report, map))
    };
    let (first, woken) = count(&store, grid_of(&store, &[("row", 3)], |i| i as f32));
    let mut h = show(first);
    until(&mut h, &woken, |h| !h.state().count.is_running());
    assert!(drawn(&h));
    // one store holds one run of the samples
    let store = memory();
    let (second, woken) = count(&store, grid_of(&store, &[("row", 3)], |i| -(i as f32)));
    h.state_mut().count = second;
    until(&mut h, &woken, |h| !h.state().count.is_running());
    assert!(drawn(&h), "not those of the count before");
}

#[test]
fn a_constant_grid_is_a_picture_and_a_sentence() {
    let store = memory();
    let (count, woken) = count(&store, grid_of(&store, &[("row", 3)], |_| 4.0));
    let mut h = show(count);
    until(&mut h, &woken, |h| !h.state().count.is_running());
    assert!(has(&h, "Every cell is one value.") && has(&h, "Heat map over row"));
}

#[test]
fn a_count_that_breaks_off_says_why() {
    let store = memory();
    let of = series_of(&store, &[1, 2, 3]);
    let (tell, woken) = channel();
    let wake: Wake = Arc::new(move || {
        tell.send(()).ok();
    });
    // a track the run does not have
    let mut other = series_def(Element::I16, Vec::new());
    other.key = TrackKey(0xcc);
    let missing = eventfull_store::describe::track_def_id(&other);
    let mut h = show(Count::start(&store, (of.0, missing), (subject(&store, of), &KnownTypes::default()), wake));
    until(&mut h, &woken, |h| has(h, "The count broke off: "));
    assert!(h.query_by_label("Count again").is_some());
}
