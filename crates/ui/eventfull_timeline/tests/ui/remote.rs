//! The timeline over a project on another PC (TL-378), through the real remote files and a link in memory: no read of a
//! frame waits, what is not here is marked as loading and drawn once it came, and a lost link takes nothing away.
//!
//! A read that waited behind the shut gate would hang the test: the frames that end have shown that none did.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Duration;

use egui::{pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use eventfull_core::RunId;
use eventfull_core::TrackId;
use eventfull_remote_store::{Bell, FakeHome, LONG, RemoteStoreFiles};
use eventfull_samples::store::SampleStore;
use eventfull_store::files::MovedFiles;
use eventfull_store::{Follow, HoleWhy, LaneTrack, Missed, Missing, Store, StoreFiles as _, StoreOptions};
use eventfull_time::{FloatSecs, Tick};
use eventfull_timeline::lane::LaneReader;
use eventfull_timeline::small::{LaneSource, LaneState, SmallLane, SmallLaneAnswer, Span};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::{Motion, Theme};
use eventfull_view::Window;
use eventfull_view::series::SeriesLane;

use crate::small::Nobody;
use crate::widget::{State, harness_of, lane_frames, state, state_of};

/// Samples of the lane tested: 100 s at 10 kHz, two bytes each.
const SAMPLES: usize = 1_000_000;
/// Two windows far apart in it, start and span in seconds, each narrow enough to read the samples themselves.
const HERE: (f64, f64) = (40.0, 0.05);
const THERE: (f64, f64) = (70.0, 0.05);

/// Where the other PC's folder is shown: nothing is there on this PC.
const SHOWN: &str = "/other-pc/project";

/// A project with a long series, read here and through a link.
struct Both {
    /// The project's owner on this PC.
    near: SampleStore,
    track: TrackId,
    home: FakeHome,
    files: Arc<RemoteStoreFiles>,
    bell: Bell,
    /// The folder of the block cache.
    _cache: tempfile::TempDir,
}

fn both() -> Both {
    both_of(|near| near.noise_series("mic.level", SAMPLES, 7).expect("a series"))
}

/// The project that `write` writes, the track it answers the one looked at.
fn both_of(write: impl FnOnce(&SampleStore) -> TrackId) -> Both {
    let near = SampleStore::short(1).expect("a sample store");
    let track = write(&near);
    near.store.project().flush().expect("on disk");
    let dir = near.project_path().parent().expect("a folder");
    let home = FakeHome::of(dir).expect("its files");
    let cache = tempfile::tempdir().expect("a scratch folder");
    let files = home.files(cache.path(), Path::new(SHOWN), LONG);
    let bell = Bell::of(&files);
    Both { near, track, home, files, bell, _cache: cache }
}

impl Both {
    /// The timeline over the link, its store open and no lane read yet.
    fn far(&self) -> Harness<'static, State> {
        // the harness reads the store of a sample: here the one over the link
        let mut sample = SampleStore::short(2).expect("a sample store");
        sample.store = self.far_store();
        let mut h = harness_of(state_of(sample));
        show(&mut h, HERE);
        h
    }

    /// The project opened over the link.
    fn far_store(&self) -> Arc<Store> {
        let name = self.near.project_path().file_name().expect("a name");
        let options = StoreOptions { files: self.files.clone(), ..StoreOptions::deterministic() };
        let store = Store::open_read(&Path::new(SHOWN).join(name), options, Follow::OnRefresh).expect("the project over the link");
        Arc::new(store)
    }

    /// The lane as it is drawn over the files of this PC, in `window`.
    fn local(&self, window: (f64, f64)) -> SeriesLane {
        let mut s = state(3);
        s.sample.store = Arc::clone(&self.near.store);
        let mut h = harness_of(s);
        show(&mut h, window);
        rest(&mut h);
        assert_eq!(timeline_missed(&h), None, "files of this PC are never away");
        lane(&h, self.track)
    }

    /// Steps as the store tells of bytes and of opened runs until the timeline lacks none.
    fn complete(&self, h: &mut Harness<'_, State>) {
        let store = Arc::clone(&h.state().sample.store);
        until_told(&store, || {
            rest(h);
            (timeline_missed(h).is_none() && lacks(h, self.track).is_none()).then_some(())
        });
    }

    /// Takes the link down or brings it back, and waits until the files know.
    fn set_down(&self, down: bool) {
        self.home.set_down(down);
        self.bell.until(|| (self.files.link_error().is_some() == down).then_some(()));
    }
}

/// Looks until there is an answer, again each time `store` tells its subscribers something: bytes that came, runs that
/// its threads opened.
fn until_told<T>(store: &Store, mut look: impl FnMut() -> Option<T>) -> T {
    let mut told = store.subscribe();
    loop {
        if let Some(found) = look() {
            return found;
        }
        let since = std::time::Instant::now();
        told.wait(LONG);
        assert!(since.elapsed() < LONG, "the store told nothing that ends the wait");
    }
}

fn show(h: &mut Harness<'_, State>, (start, span): (f64, f64)) {
    let view = &mut h.state_mut().view;
    let window = Window::new(view.window().anchor(), FloatSecs::of(start), FloatSecs::of(span)).expect("a window");
    view.set_window(window).expect("shown");
}

/// Steps until the timeline asks for no frame of its own accord.
fn rest(h: &mut Harness<'_, State>) {
    for _ in 0..200 + lane_frames() {
        h.step();
        if h.state().timeline.is_some() && !h.ctx.has_requested_repaint() {
            return;
        }
    }
    panic!("the timeline asks for frame after frame");
}

fn timeline_missed(h: &Harness<'_, State>) -> Option<Missed> {
    h.state().timeline.as_ref().expect("a timeline").missed()
}

/// Why the lane of `track` lacks data.
fn lacks(h: &Harness<'_, State>, track: TrackId) -> Option<Missed> {
    h.state().timeline.as_ref().expect("a timeline").lane_lacks(track).map(|l| l.why)
}

fn lane(h: &Harness<'_, State>, track: TrackId) -> SeriesLane {
    let t = h.state().timeline.as_ref().expect("a timeline");
    match t.body(track) {
        Some(Body::Series(lane)) => lane.clone(),
        other => panic!("a series lane: {other:?}, {:?}", t.lane_error(track)),
    }
}

/// The other PC answers no more: the whole widget is laid out and drawn, with the pointer over it, through jumps and zooms,
/// and no read of it waited. It says what it lacks, and once at rest it asks for no frame.
#[test]
fn nothing_drawn_waits_for_a_pc_that_never_answers() {
    let b = both();
    let mut h = b.far();
    // what the first frames asked for is here before the gate shuts: that of [THERE] is not among it
    b.complete(&mut h);
    b.home.shut();
    let given = b.home.given().len();
    for window in [HERE, THERE, (0.0, 100.0), HERE, (69.0, 2.0), THERE] {
        show(&mut h, window);
        rest(&mut h);
        for y in [10.0, 40.0, 120.0, 240.0, 400.0, 690.0] {
            h.hover_at(pos2(600.0, y));
            h.run_steps(3);
        }
    }
    assert_eq!(lacks(&h, b.track), Some(Missed::NotHere), "the lane says that its data is on its way");
    assert!(h.state().timeline.as_ref().is_some_and(|t| t.lane_error(b.track).is_none()), "no fault of the lane");
    assert_eq!(b.home.given().len(), given, "not one answer came, and every frame ended");

    h.remove_cursor();
    rest(&mut h);
    h.step();
    assert!(!h.ctx.has_requested_repaint(), "waiting asks for no frame");
    b.home.open_gate();
}

/// Bytes that come ask for a frame, and the lane is then the one drawn over the files of this PC.
#[test]
fn a_lane_completes_as_its_bytes_come() {
    let b = both();
    let mut h = b.far();
    b.complete(&mut h);
    b.home.shut();
    show(&mut h, THERE);
    rest(&mut h);
    assert_eq!(lacks(&h, b.track), Some(Missed::NotHere));
    let (tell, told) = channel();
    // the context may outlive the test's interest in it
    h.ctx.set_request_repaint_callback(move |_| tell.send(()).unwrap_or_default());
    b.home.open_gate();
    told.recv_timeout(LONG).expect("the bytes that came ask for a frame");
    b.complete(&mut h);
    assert_eq!(lane(&h, b.track), b.local(THERE), "the lane over the files of this PC");
}

/// A lost link leaves what is drawn, a place not read yet says that the other PC is not reached, and once it is back the
/// lane completes by itself.
#[test]
fn a_lane_outlives_a_lost_link() {
    let b = both();
    let mut h = b.far();
    b.complete(&mut h);
    let here = b.local(HERE);
    assert_eq!(lane(&h, b.track), here);

    b.set_down(true);
    rest(&mut h);
    assert_eq!(lane(&h, b.track), here, "what was read stays");
    assert_eq!(lacks(&h, b.track), None, "and lacks nothing");

    show(&mut h, THERE);
    rest(&mut h);
    assert_eq!(lacks(&h, b.track), Some(Missed::Link), "the other PC is not reached");
    show(&mut h, HERE);
    rest(&mut h);
    assert_eq!(lane(&h, b.track), here, "what was read is drawn again without the link");

    show(&mut h, THERE);
    rest(&mut h);
    b.set_down(false);
    b.complete(&mut h);
    assert_eq!(lane(&h, b.track), b.local(THERE), "nothing of the lost link is kept");
}

/// What a small lane of the series over [HERE] answered last.
struct Panel {
    store: Arc<Store>,
    reader: Option<LaneReader>,
    source: LaneSource,
    answer: Option<SmallLaneAnswer>,
}

/// A small lane of `track` in `store`, drawn over [HERE].
fn small(store: Arc<Store>, track: TrackId) -> Harness<'static, Panel> {
    let source = LaneSource { track: LaneTrack::of(track), field: None };
    let panel = Panel { store, reader: None, source, answer: None };
    let draw = |ui: &mut egui::Ui, s: &mut Panel| {
        if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
            return;
        }
        let clock = eventfull_samples::ns_clock().expect("a clock");
        let reader = s.reader.get_or_insert_with(|| LaneReader::new(Arc::clone(&s.store), clock));
        let (from, to) = (Tick(40_000_000_000), Tick(40_050_000_000));
        reader.follow(ui.ctx(), to);
        let lane = SmallLane::new(&s.source, "Level").size(vec2(400.0, 60.0)).span(Span::Between(from, to));
        s.answer = Some(lane.show(ui, reader, &mut Nobody, &Theme::for_egui(egui::Theme::Light)));
    };
    Harness::builder().with_size(vec2(420.0, 100.0)).build_ui_state(draw, panel)
}

/// Steps the panel until it asks for no frame, and gives what its lane answered.
fn answer<'a>(h: &'a mut Harness<'_, Panel>) -> &'a SmallLaneAnswer {
    for _ in 0..200 {
        h.step();
        if h.state().answer.is_some() && !h.ctx.has_requested_repaint() {
            return h.state().answer.as_ref().expect("looked at above");
        }
    }
    panic!("the small lane asks for frame after frame");
}

/// A lane outside the timeline waits for nothing either: it says that its data is on its way, then shows its values.
#[test]
fn a_small_lane_says_that_it_loads_and_completes() {
    let b = both();
    let store = b.far_store();
    b.home.shut();
    let mut h = small(Arc::clone(&store), b.track);
    assert_eq!(answer(&mut h).state, LaneState::Waiting);
    let said = h.get_by_label("Level").accesskit_node().value().expect("the lane says how it stands");
    assert_eq!(said, "loading");

    b.home.open_gate();
    let far = until_told(&store, || answer(&mut h).extremes.clone());
    let mut near = small(Arc::clone(&b.near.store), b.track);
    assert_eq!(Some(far), answer(&mut near).extremes, "the values over the files of this PC");
}

/// The runs of the project of `store`.
fn runs_of(store: &Store) -> Vec<RunId> {
    store.project().state().runs.keys().copied().collect()
}

/// The runs of the project in `h`, and how often each was opened.
fn openings(h: &Harness<'_, State>) -> Vec<(RunId, u64)> {
    let store = &h.state().sample.store;
    runs_of(store).into_iter().map(|run| (run, store.openings_of(run))).collect()
}

/// Runs over a link (CORE-250): behind the shut gate every frame ends and says that they are on their way, and blocks that
/// come one at a time complete the lanes without a run being opened twice.
#[test]
fn runs_over_a_link_are_opened_once_as_blocks_come() {
    let b = both_of(|near| {
        let one = |k: u64| near.noise_series(&format!("mic.{k}"), SAMPLES / 10, k).expect("a series");
        for k in 1..11 {
            one(k);
        }
        one(11)
    });
    let store = b.far_store();
    b.home.shut();
    let given = b.home.given().len();
    let mut sample = SampleStore::short(2).expect("a sample store");
    sample.store = Arc::clone(&store);
    let mut h = harness_of(state_of(sample));
    show(&mut h, (4.0, 0.05));
    rest(&mut h);
    assert_eq!(timeline_missed(&h), Some(Missed::Opening), "the runs are being opened");
    assert_eq!(b.home.given().len(), given, "not one answer came, and every frame ended");

    until_told(&store, || {
        rest(&mut h);
        b.home.let_through(1);
        (timeline_missed(&h).is_none() && lacks(&h, b.track).is_none()).then_some(())
    });
    b.home.open_gate();
    let openings = openings(&h);
    assert!(openings.len() >= 11, "{openings:?}");
    assert!(openings.iter().all(|(_, count)| *count == 1), "{openings:?}");
    assert_eq!(lane(&h, b.track), b.local((4.0, 0.05)), "the lane over the files of this PC");
}

/// A project of `runs` closed runs in one lane, and their track.
fn many_runs(runs: u32) -> (SampleStore, TrackId) {
    let near = SampleStore::short(1).expect("a sample store");
    let track = near.chunk_events("many", runs, 3).expect("runs");
    near.store.project().flush().expect("on disk");
    (near, track)
}

/// The project of `near` opened anew from its files.
fn anew(near: &SampleStore) -> SampleStore {
    let mut sample = SampleStore::short(2).expect("a sample store");
    let opened = Store::open_read(near.project_path(), StoreOptions::deterministic(), Follow::OnRefresh);
    sample.store = Arc::new(opened.expect("the project"));
    sample
}

fn events_lane(h: &Harness<'_, State>, track: TrackId) -> String {
    match h.state().timeline.as_ref().and_then(|t| t.body(track)) {
        Some(Body::Events(lane)) => format!("{lane:?}"),
        other => panic!("an event lane: {other:?}"),
    }
}

/// More runs than a frame opens itself are opened by the store's thread, each once, and the lane is then the one drawn
/// where all of them were open before the first frame.
#[test]
fn many_runs_of_this_pc_are_opened_once_beside_the_frames() {
    let (near, track) = many_runs(200);
    let sample = anew(&near);
    let store = Arc::clone(&sample.store);
    let mut h = harness_of(state_of(sample));
    show(&mut h, (0.0, 250.0));
    until_told(&store, || {
        rest(&mut h);
        timeline_missed(&h).is_none().then_some(())
    });
    assert_eq!(lacks(&h, track), None);
    let openings = openings(&h);
    assert!(openings.len() >= 200, "{}", openings.len());
    assert!(openings.iter().all(|(_, count)| *count == 1), "{openings:?}");

    let sample = anew(&near);
    let store = Arc::clone(&sample.store);
    let _open: Vec<_> = runs_of(&store).into_iter().map(|run| store.opened_run(run).expect("it opens")).collect();
    let mut before = harness_of(state_of(sample));
    show(&mut before, (0.0, 250.0));
    rest(&mut before);
    assert_eq!(timeline_missed(&before), None);
    assert_eq!(events_lane(&h, track), events_lane(&before, track));
}

/// A small project shows whole in the first frame its timeline draws: images and figures are made of one frame.
#[test]
fn a_small_project_is_whole_in_its_first_frame() {
    let (near, track) = many_runs(20);
    let mut h = harness_of(state_of(anew(&near)));
    while h.state().timeline.as_ref().and_then(|t| t.body(track)).is_none() {
        assert!(h.state().timeline.as_ref().is_none_or(|t| t.missed().is_none()), "no frame lacked a run");
        h.step();
    }
    assert_eq!(timeline_missed(&h), None);
    assert_eq!(lacks(&h, track), None);
}

/// Lanes of runs that open late come in above those drawn already: the lanes stay at their start, whichever runs open
/// first (TL-383). Held at the lane that came first, the list stood scrolled elsewhere from one opening to the next.
#[test]
fn the_lanes_stay_at_their_start_as_runs_open() {
    lanes_stay_at_their_start(0, None);
}

/// As above, where some runs are open before the first frame: it draws their lanes before any list said what is missing.
/// Lanes that do not slide in have their size in the next frame, and pushed the list on for good.
#[test]
fn the_lanes_stay_at_their_start_after_a_first_frame_with_lanes() {
    let lanes = Duration::ZERO;
    lanes_stay_at_their_start(5, Some(Motion { lanes, ..Motion::DEFAULT }));
}

/// Opens the runs of the last `early` lanes before the first frame, the others as they come, that of the first lane last;
/// lanes move as `motion` says, else as the theme does.
fn lanes_stay_at_their_start(early: usize, motion: Option<Motion>) {
    let mut below = Vec::new();
    let b = both_of(|near| {
        let top = near.noise_series("mic.00", 1000, 0).expect("a series");
        below.extend((1..45).map(|k| near.noise_series(&format!("mic.{k:02}"), 1000, k).expect("a series")));
        top
    });
    let store = b.far_store();
    let snap = store.project().state();
    let is_early = |tracks: &std::collections::BTreeSet<TrackId>| below.iter().rev().take(early).any(|t| tracks.contains(t));
    let first = snap.runs.iter().filter(|(_, r)| is_early(&r.tracks));
    let _open: Vec<_> = first.map(|(run, _)| store.opened_run(*run).expect("the run opens")).collect();
    b.home.shut();
    b.home.let_files_through(&b.near.project_path().file_name().expect("a name").to_string_lossy());
    for (run, _) in snap.runs.iter().filter(|(_, r)| !r.tracks.contains(&b.track)) {
        b.home.let_files_through(&eventfull_store::layout::run_name(run));
    }
    let mut sample = SampleStore::short(2).expect("a sample store");
    sample.store = Arc::clone(&store);
    let mut drawn = state_of(sample);
    drawn.motion = motion;
    let mut h = harness_of(drawn);
    show(&mut h, (0.0, 0.1));
    fn timeline<'a>(h: &'a Harness<'_, State>) -> &'a eventfull_timeline::widget::Timeline {
        h.state().timeline.as_ref().expect("a timeline")
    }
    let has_lane = |h: &Harness<'_, State>, track: TrackId| timeline(h).tracks().get(LaneTrack::from(track)).is_some();
    // the store does not tell of every run that opens while one is on its way: of enough for the list to scroll
    until_told(&store, || {
        rest(&mut h);
        let is_past_the_view = |t: &TrackId| has_lane(&h, *t) && timeline(&h).lane_rect(*t).is_none();
        below.iter().any(is_past_the_view).then_some(())
    });
    assert!(!has_lane(&h, b.track), "its run is not open");

    b.home.open_gate();
    b.complete(&mut h);
    assert!(has_lane(&h, b.track), "its run is open");
    let scroll = timeline(&h).lane_scroll();
    assert!(scroll <= 0.0, "the lanes stand {scroll} points past their start");
    let place = |track: TrackId| timeline(&h).lane_rect(track).map(|r| r.top());
    let first = place(b.track).expect("the lane that came last is in view");
    assert!(below.iter().filter_map(|t| place(*t)).all(|top| top > first), "it is the first lane");
}

/// A run on its way holds up its own stretch of a lane alone (CORE-250): the lane draws the run that is open and says
/// that the other two load.
#[test]
fn a_lane_draws_the_runs_that_are_open() {
    let b = both_of(|near| near.chunk_series("mic.level", 3).expect("a series"));
    let store = b.far_store();
    b.home.shut();
    let mut sample = SampleStore::short(2).expect("a sample store");
    sample.store = Arc::clone(&store);
    let mut h = harness_of(state_of(sample));
    show(&mut h, (0.0, 3.0));
    rest(&mut h);
    let snap = store.project().state();
    let of_lane = |run: &&RunId| snap.runs[*run].tracks.contains(&b.track);
    let run = *snap.runs.keys().find(of_lane).expect("a run of the lane");
    let project = b.near.project_path().file_name().expect("a name");
    b.home.let_files_through(&project.to_string_lossy());
    b.home.let_files_through(&eventfull_store::layout::run_name(&run));

    let waiting = |h: &Harness<'_, State>| {
        let lacking = h.state().timeline.as_ref().expect("a timeline").lane_lacks(b.track)?;
        Some((lacking.why, lacking.stretches.iter().map(|(from, to)| to - from).sum::<f64>()))
    };
    let whole = h.ctx.content_rect().width();
    let (why, len) = until_told(&store, || {
        rest(&mut h);
        let is_drawn = matches!(h.state().timeline.as_ref()?.body(b.track), Some(Body::Series(_)));
        (is_drawn && store.openings_of(run) == 1)
            .then(|| waiting(&h))
            .flatten()
            .filter(|(_, len)| *len < f64::from(whole) * 0.7)
    });
    assert_eq!(why, Missed::Opening);
    assert!(len > f64::from(whole) * 0.4, "two of three stretches wait: {len} of {whole} points");

    b.home.open_gate();
    b.complete(&mut h);
    assert_eq!(lane(&h, b.track), b.local((0.0, 3.0)), "the lane over the files of this PC");
}

/// A run whose opening panics is told as one that does not read (CORE-250): its stretch of the lane does not load for ever,
/// the other runs are drawn, and no frame opens it again.
#[test]
fn a_run_whose_opening_panics_is_told_as_failed() {
    let near = SampleStore::short(1).expect("a sample store");
    let track = near.chunk_series("mic.level", 3).expect("a series");
    near.store.project().flush().expect("on disk");
    let project = near.project_path();
    let files = MovedFiles::new(Path::new(SHOWN), project.parent().expect("a folder"), 1);
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let path = Path::new(SHOWN).join(project.file_name().expect("a name"));
    let store = Arc::new(Store::open_read(&path, options, Follow::OnRefresh).expect("the project"));
    let runs = store.project().state().runs.clone();
    let bad = *runs.iter().find(|(_, r)| r.tracks.contains(&track)).expect("a run of the lane").0;
    files.panic_at(&eventfull_store::layout::run_name(&bad));

    let mut sample = SampleStore::short(2).expect("a sample store");
    sample.store = Arc::clone(&store);
    let mut h = harness_of(state_of(sample));
    show(&mut h, (0.0, 3.0));
    let holes = until_told(&store, || {
        rest(&mut h);
        let is_whole = timeline_missed(&h).is_none() && lacks(&h, track).is_none();
        is_whole.then(|| lane(&h, track).holes)
    });
    let [hole] = &holes[..] else {
        panic!("the stretch of one run: {holes:?}")
    };
    assert_eq!(hole.hole.why, HoleWhy::Missing(Missing::Unreadable));
    assert_eq!(hole.hole.run, bad);

    let openings = store.openings_of(bad);
    for _ in 0..5 {
        h.step();
    }
    assert_eq!(store.openings_of(bad), openings, "no frame opens it again");
}
