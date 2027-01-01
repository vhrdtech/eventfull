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
use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_remote_store::{Bell, FakeHome, LONG, RemoteStoreFiles};
use eventfull_samples::store::SampleStore;
use eventfull_store::files::MovedFiles;
use eventfull_store::{Follow, HoleWhy, LaneTrack, LateRead, Missed, Missing, Store, StoreFiles as _, StoreOptions};
use eventfull_time::{FloatSecs, Tick, Ticks};
use eventfull_timeline::lane::LaneReader;
use eventfull_timeline::small::{LaneSource, LaneState, SmallLane, SmallLaneAnswer, Span};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::{Motion, Theme};
use eventfull_timeline::widget::TimelineOptions;
use eventfull_view::Window;
use eventfull_view::events::{EventLane, Glyph, Mark};
use eventfull_view::series::SeriesLane;

use crate::small::Nobody;
use crate::widget::{SIZE, State, harness_of, harness_sized, lane_frames, state, state_of};

mod asks;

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
        self.far_with(TimelineOptions::default())
    }

    /// [Self::far], its timeline run with `options`.
    fn far_with(&self, options: TimelineOptions) -> Harness<'static, State> {
        // the harness reads the store of a sample: here the one over the link
        let mut sample = SampleStore::short(2).expect("a sample store");
        sample.store = self.far_store();
        let mut h = harness_sized(state_of(sample), options, SIZE);
        show(&mut h, HERE);
        h
    }

    /// [Self::far_with], opened in `window`: no byte is asked for another view before it, one a busy PC may still fetch.
    fn far_in(&self, options: TimelineOptions, window: (f64, f64)) -> Harness<'static, State> {
        let mut sample = SampleStore::short(2).expect("a sample store");
        sample.store = self.far_store();
        let mut state = state_of(sample);
        show_in(&mut state, window);
        harness_sized(state, options, SIZE)
    }

    /// The project opened over the link.
    fn far_store(&self) -> Arc<Store> {
        let name = self.near.project_path().file_name().expect("a name");
        let options = StoreOptions { files: self.files.clone(), ..StoreOptions::deterministic() };
        let store = Store::open_read(&Path::new(SHOWN).join(name), options, Follow::OnRefresh).expect("the project over the link");
        Arc::new(store)
    }

    /// The event lane as it is drawn over the files of this PC, in `window`.
    fn near_events(&self, window: (f64, f64)) -> EventLane {
        let mut h = far_over(Arc::clone(&self.near.store));
        show(&mut h, window);
        rest(&mut h);
        events(&h, self.track)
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

fn show(h: &mut Harness<'_, State>, window: (f64, f64)) {
    show_in(h.state_mut(), window);
}

/// [show] of a state no harness draws yet.
fn show_in(state: &mut State, (start, span): (f64, f64)) {
    let window = Window::new(state.view.window().anchor(), FloatSecs::of(start), FloatSecs::of(span)).expect("a window");
    state.view.set_window(window).expect("shown");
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

fn is_settled(h: &Harness<'_, State>) -> bool {
    h.state().timeline.as_ref().expect("a timeline").settled()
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
    small_over((store, track), (Tick(40_000_000_000), Tick(40_050_000_000)))
}

/// A small lane of a track in a store, drawn over the ticks from `from` to `to`.
fn small_over((store, track): (Arc<Store>, TrackId), (from, to): (Tick, Tick)) -> Harness<'static, Panel> {
    let source = LaneSource { track: LaneTrack::of(track), field: None };
    let panel = Panel { store, reader: None, source, answer: None };
    let draw = move |ui: &mut egui::Ui, s: &mut Panel| {
        if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
            return;
        }
        let clock = eventfull_samples::ns_clock().expect("a clock");
        let reader = s.reader.get_or_insert_with(|| LaneReader::new(Arc::clone(&s.store), clock));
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
    assert!(!is_settled(&h), "lanes are still to come");
    assert_eq!(b.home.given().len(), given, "not one answer came, and every frame ended");

    until_told(&store, || {
        rest(&mut h);
        b.home.let_through(1);
        (timeline_missed(&h).is_none() && lacks(&h, b.track).is_none()).then_some(())
    });
    b.home.open_gate();
    rest(&mut h);
    assert!(is_settled(&h), "every run is open");
    let openings = openings(&h);
    assert!(openings.len() >= 11, "{openings:?}");
    assert!(openings.iter().all(|(_, count)| *count == 1), "{openings:?}");
    assert_eq!(lane(&h, b.track), b.local((4.0, 0.05)), "the lane over the files of this PC");
}

/// A list of files that names the project file with a run's close and half of the run's stream file (CORE-261): the lane
/// draws what there is, and once a newer list has the file whole it is the lane drawn over the files of this PC.
#[test]
fn a_lane_drawn_from_a_lagging_list_is_whole_after_the_next_one() {
    const WHOLE: (f64, f64) = (0.0, 100.0);
    let b = both();
    let dir = b.near.project_path().parent().expect("a folder");
    let seen = b.files.folder().listing().mark;
    let half = |name: &str, len| Some(if name.contains('/') { len / 2 } else { len });
    b.home.publish_cut(dir, half).expect("its files");
    b.files.folder().wait_listing(seen, LONG);
    let mut h = b.far();
    show(&mut h, WHOLE);
    b.complete(&mut h);
    let want = b.local(WHOLE);
    assert_ne!(lane(&h, b.track), want, "the run is short");

    b.home.publish(dir).expect("its files");
    let store = Arc::clone(&h.state().sample.store);
    until_told(&store, || {
        rest(&mut h);
        (timeline_missed(&h).is_none() && lacks(&h, b.track).is_none() && lane(&h, b.track) == want).then_some(())
    });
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
        // the project file does not tell of its track, so its lane comes with its stream file
        let top = near.aborted_noise_series("mic.00", 1000, 0).expect("a series");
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

/// A closed run's tracks are told by the project file (CORE-254): with every stream file on its way still, the lanes are
/// listed, each says that its run is being opened, and nothing is drawn as if the run held no data.
#[test]
fn lanes_told_by_the_project_file_wait_for_their_runs() {
    let mut tracks = Vec::new();
    let b = both_of(|near| {
        tracks.extend((0..4).map(|k| near.noise_series(&format!("mic.{k:02}"), 1000, k).expect("a series")));
        *tracks.first().expect("a track")
    });
    b.home.shut();
    b.home.let_files_through(&b.near.project_path().file_name().expect("a name").to_string_lossy());
    let store = b.far_store();
    let mut sample = SampleStore::short(2).expect("a sample store");
    sample.store = Arc::clone(&store);
    let mut h = harness_of(state_of(sample));
    show(&mut h, (0.0, 0.1));
    until_told(&store, || {
        rest(&mut h);
        let timeline = h.state().timeline.as_ref()?;
        tracks.iter().all(|t| timeline.tracks().get(LaneTrack::from(*t)).is_some()).then_some(())
    });
    for track in &tracks {
        assert_eq!(lacks(&h, *track), Some(Missed::Opening), "{track:?}");
    }
    let runs = runs_of(&store);
    let mut small = small_over((Arc::clone(&store), b.track), (Tick(0), Tick(100_000_000)));
    assert_eq!(answer(&mut small).state, LaneState::Waiting);

    b.home.open_gate();
    b.complete(&mut h);
    assert_eq!(lane(&h, b.track), b.local((0.0, 0.1)), "the lane over the files of this PC");
    assert!(runs.iter().all(|run| store.openings_of(*run) == 1), "{:?}", openings(&h));
}

/// The list set to its start stays there as a group of lanes slides in on top (TL-383). The group comes in from its end:
/// its first lane has no size for some frames, and the list was held at the next one, which pushed it on.
#[test]
fn the_list_at_its_start_takes_a_group_that_slides_in() {
    let store = SampleStore::short(4).expect("a sample store");
    for k in 0..30 {
        store.noise_series(&format!("mic.{k:02}"), 1000, k).expect("a series");
    }
    let mut h = harness_of(state_of(store));
    rest(&mut h);
    let group = ["aa.0", "aa.1"].map(|label| h.state().sample.chunk_events(label, 1, 10).expect("events"));
    h.state_mut().timeline.as_mut().expect("a timeline").set_lane_scroll(0.0);
    rest(&mut h);
    let t = h.state().timeline.as_ref().expect("a timeline");
    assert!(t.lane_scroll() <= 0.0, "the lanes stand {} points past their start", t.lane_scroll());
    assert!(group.iter().all(|track| t.lane_rect(*track).is_some()), "the group is in view");
}

/// Shuts the gate of `b`, but for the project file, the other runs and of long run `run` its first 2 MiB and its index.
fn shut_past_the_start(b: &Both, run: RunId) {
    let project = b.near.project_path();
    let name = eventfull_store::layout::run_name(&run);
    let files = std::fs::read_dir(project.with_extension("files")).expect("its files");
    let file = files.map(|f| f.expect("a file")).find(|f| f.file_name().to_string_lossy().contains(&name));
    let len = file.expect("a stream file").metadata().expect("its size").len();
    assert!(len > 8 << 20, "{len} bytes: far more than a call reads");
    b.home.shut();
    for other in runs_of(&b.near.store).iter().filter(|r| **r != run) {
        b.home.let_files_through(&eventfull_store::layout::run_name(other));
    }
    b.home.let_files_through(&project.file_name().expect("a name").to_string_lossy());
    b.home.let_bytes_through(&name, 0..2 << 20);
    b.home.let_bytes_through(&name, len - (1 << 20)..len);
}

/// `len` samples from -1 to 1 of noise, which no codec makes small.
fn noise(len: usize) -> Vec<f32> {
    let mut rng = eventfull_datagen::Rng::new(5);
    (0..len).map(|_| (rng.unit() * 2.0 - 1.0) as f32).collect()
}

/// A long series without summaries over the link, the samples in view here and the others not (TL-383): the lane is drawn
/// on the range of what was read, waits without asking for frames, and is not final. The range only widens as bytes come.
#[test]
fn a_lane_is_drawn_while_its_range_is_on_another_pc() {
    const SAMPLES: usize = 4 << 20;
    let b = both_of(|near| {
        let mut values = noise(SAMPLES);
        values[SAMPLES / 7] = 50.0;
        near.bare_series("bare.level", &values).expect("a series")
    });
    let run = *b
        .near
        .store
        .project()
        .state()
        .runs
        .iter()
        .find(|(_, r)| r.tracks.contains(&b.track))
        .expect("its run")
        .0;
    let store = b.far_store();
    // what opening the run reads is here before the gate shuts
    drop(store.opened_run(run).expect("the run opens"));
    shut_past_the_start(&b, run);
    let mut sample = SampleStore::short(2).expect("a sample store");
    sample.store = Arc::clone(&store);
    let mut h = harness_of(state_of(sample));
    show(&mut h, (0.0, 0.1));
    let drawn = |h: &Harness<'_, State>| match h.state().timeline.as_ref()?.body(b.track) {
        Some(Body::Series(lane)) => Some(lane.clone()),
        _ => None,
    };
    let part = until_told(&store, || {
        rest(&mut h);
        drawn(&h)
    });
    assert!(!part.envelopes.is_empty() || !part.traces.is_empty(), "the samples in view are drawn");
    assert!(part.range_unread, "the range is of a part");
    assert_eq!(part.range_waits, Some(Missed::NotHere));
    assert_eq!(lacks(&h, b.track), None, "nothing in view is missing");
    let t = h.state().timeline.as_ref().expect("a timeline");
    assert!(!t.settled(), "a range of a part is not final");
    assert_eq!(t.missed(), Some(Missed::NotHere));
    h.step();
    assert!(!h.ctx.has_requested_repaint(), "waiting asks for no frame");

    b.home.open_gate();
    let mut top = f64::NEG_INFINITY;
    let whole = until_told(&store, || {
        // as rest does, looking at each frame
        for _ in 0..200 + lane_frames() {
            h.step();
            if let Some(hi) = drawn(&h).and_then(|lane| lane.axis).map(|a| a.range.hi.value()) {
                assert!(hi >= top - 1e-9, "the range went from {top} back to {hi}");
                top = hi;
            }
            if !h.ctx.has_requested_repaint() {
                break;
            }
        }
        drawn(&h).filter(|lane| !lane.range_unread && timeline_missed(&h).is_none())
    });
    assert!(whole.axis.expect("an axis").range.hi.value() >= 50.0, "every sample is in the range");
    rest(&mut h);
    assert!(
        h.state().timeline.as_ref().is_some_and(eventfull_timeline::widget::Timeline::settled),
        "and it is final"
    );
}

/// A run of a small lane that comes while the range of another run waits for bytes (TL-383): the lane shows it at once,
/// not when the range is whole.
#[test]
fn a_run_that_comes_joins_a_small_lane_whose_range_waits() {
    const SHORT: usize = 1000;
    let b = both_of(|near| near.bare_runs("bare.level", &[&[9.0; SHORT], &noise(4 << 20)]).expect("a series"));
    let snap = b.near.store.project().state();
    let of_track: Vec<RunId> = snap.runs.iter().filter(|(_, r)| r.tracks.contains(&b.track)).map(|(run, _)| *run).collect();
    let size = |run: &RunId| {
        let name = eventfull_store::layout::run_name(run);
        let files = std::fs::read_dir(b.near.project_path().with_extension("files")).expect("the files");
        let of_run = files.map(|f| f.expect("a file")).filter(|f| f.file_name().to_string_lossy().contains(&name));
        of_run.map(|f| f.metadata().expect("its size").len()).sum::<u64>()
    };
    let long = *of_track.iter().max_by_key(|r| size(r)).expect("the long run");
    let short = *of_track.iter().find(|r| **r != long).expect("the short run");

    let store = b.far_store();
    drop(store.opened_run(long).expect("the run opens"));
    shut_past_the_start(&b, long);
    b.home.hold_files(&eventfull_store::layout::run_name(&short));
    // the last half of the short run and as much of the long one
    let mut h = small_over((Arc::clone(&store), b.track), (Tick(50_000_000), Tick(150_000_000)));
    let long_name = eventfull_store::layout::run_name(&long);
    until_told(&store, || {
        assert_eq!(answer(&mut h).state, LaneState::Waiting, "a run in view is not open");
        let is_range = |(name, bytes): &(String, std::ops::Range<u64>)| name.contains(&long_name) && bytes.start >= 2 << 20;
        b.home.wait_asked(1).iter().any(is_range).then_some(())
    });

    b.home.let_files_through(&eventfull_store::layout::run_name(&short));
    let shown = until_told(&store, || answer(&mut h).extremes.clone());
    assert!(shown.highest >= 9.0, "the lane shows values, and the run that came is among them: {shown:?}");
    let waiting = b.home.wait_asked(1);
    assert!(waiting.iter().all(|(name, _)| name.contains(&long_name)), "the range still waits: {waiting:?}");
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

/// Bytes of the other PC's files that were given.
fn bytes_given(b: &Both) -> u64 {
    b.home.given().iter().map(|(_, r)| r.end - r.start).sum()
}

/// Bytes of all files of the project.
fn bytes_of(b: &Both) -> u64 {
    let project = b.near.project_path();
    let folder = std::fs::read_dir(project.with_extension("files")).into_iter().flatten();
    let files = folder.map(|f| f.expect("a file").metadata().expect("its size").len());
    files.sum::<u64>() + project.metadata().expect("the project").len()
}

/// The whole length of a series and of an events track over a link that takes many ranges in a request: the summaries come in
/// one request, and no chunk is read for them (CORE-247). The event lane shows every item in the groups it draws.
#[test]
fn a_track_is_shown_whole_from_its_summaries_alone() {
    const ITEMS: u32 = 1_000_000;
    let step = Ticks(20_000);
    let events = both_of(|near| {
        near.noise_events("bus.frames", (0..ITEMS).map(|i| (Tick(i64::from(i) * step.0), 0)), 5)
            .expect("events")
    });
    let series = both_of(|near| near.noise_series("mic.level", 8 * SAMPLES, 7).expect("a series"));
    for (b, whole) in [(&events, (0.0, 20.0)), (&series, (0.0, 800.0))] {
        b.home.take_ranges(1024);
        // the first picture alone: nothing coarse is made exact
        let mut h = b.far_with(TimelineOptions { refine_bytes: 0, ..TimelineOptions::default() });
        b.complete(&mut h);
        let (before, requests, ranges) = (bytes_given(b), b.home.requests().len(), b.home.given().len());
        show(&mut h, whole);
        b.complete(&mut h);
        let (given, all) = (bytes_given(b) - before, bytes_of(b));
        assert!(
            given * 10 < all,
            "{given} of {all} bytes were fetched to show the whole length: {:?}",
            &b.home.given()[ranges..]
        );
        let asked = b.home.requests().split_off(requests);
        assert!(asked.len() <= 4, "the ranges came one after another: {asked:?}");
        let t = h.state().timeline.as_ref().expect("a timeline");
        if let Some(Body::Events(lane)) = t.body(b.track) {
            let shown: u64 = lane.marks.iter().map(|m| m.ordinals.end - m.ordinals.start).sum();
            assert_eq!(shown, u64::from(ITEMS), "each item is in a group");
        }
    }
}

/// The timeline over `store`, one opened over the link.
fn far_over(store: Arc<Store>) -> Harness<'static, State> {
    let mut sample = SampleStore::short(2).expect("a sample store");
    sample.store = store;
    harness_of(state_of(sample))
}

/// Items of [bursty]: enough for the project to keep summaries of blocks of 2048.
const BURSTY: i64 = 300 * 2048;
/// Ticks of a block of 2048 of its items, in a window of [BURSTY_WINDOW] some 24 points wide.
const BLOCK: i64 = 400_000_000;
/// Where its burst and the pause after it lie.
const PAUSE_BLOCK: i64 = 24;
/// 50 blocks of it, start and span in seconds.
const BURSTY_WINDOW: (f64, f64) = (0.0, 20.0);

/// A steady track but for one block of 2048 items: half of them come at its start at once, then none until its last eighth.
fn bursty() -> Both {
    let at = |i: i64| {
        let (block, k) = (i / 2048, i % 2048);
        let steady = k * (BLOCK / 2048);
        let within = match k {
            _ if block != PAUSE_BLOCK => steady,
            0..1024 => k * 100,
            _ => BLOCK / 8 * 7 + (k - 1024) * 40_000,
        };
        (Tick(block * BLOCK + within), 0)
    };
    let b = both_of(|near| near.noise_events("bus.frames", (0..BURSTY).map(at), 5).expect("events"));
    b.home.take_ranges(1024);
    b
}

fn events(h: &Harness<'_, State>, track: TrackId) -> EventLane {
    let t = h.state().timeline.as_ref().expect("a timeline");
    match t.body(track) {
        Some(Body::Events(lane)) => lane.clone(),
        other => panic!("an event lane: {other:?}, {:?}", t.lane_error(track)),
    }
}

fn is_refining(h: &Harness<'_, State>) -> bool {
    h.state().timeline.as_ref().expect("a timeline").refining()
}

/// Items drawn inside the pause of [bursty], by the height of the bars there.
fn drawn_in_pause(lane: &EventLane) -> f64 {
    let px = |t: i64| t as f64 / 1e9 / BURSTY_WINDOW.1 * lane_len(lane);
    let from = PAUSE_BLOCK * BLOCK;
    // two bars from both ends, whose heights share what lies beside them
    let (from, to) = (px(from) + 4.0, px(from + BLOCK / 8 * 7) - 4.0);
    assert!(to > from, "the pause is wide enough to see");
    let mut high = 0.0_f64;
    for m in &lane.marks {
        let Glyph::Group(g) = &m.glyph else { continue };
        for (i, share) in lane.bins(g).iter().enumerate() {
            let at = g.bins_from + i as f64 * g.bin_px;
            if at >= from && at + g.bin_px <= to {
                high = high.max(*share);
            }
        }
    }
    high
}

/// The lane's length in points, items to its end.
fn lane_len(lane: &EventLane) -> f64 {
    lane.marks.iter().map(|m| m.along1).fold(0.0, f64::max)
}

/// Steps until the lanes are drawn whole for the first time, frame by frame: nothing past it was asked for.
fn first_look(b: &Both, h: &mut Harness<'_, State>, window: (f64, f64)) {
    show(h, window);
    let store = Arc::clone(&h.state().sample.store);
    until_told(&store, || {
        (0..20).find_map(|_| {
            h.step();
            let is_drawn = h.state().timeline.as_ref().is_some_and(|t| t.body(b.track).is_some());
            let is_whole = is_drawn && timeline_missed(h).is_none() && lacks(h, b.track).is_none();
            is_whole.then_some(())
        })
    });
}

/// Steps until the times asked for are here and drawn.
fn refined(h: &mut Harness<'_, State>) {
    let store = Arc::clone(&h.state().sample.store);
    until_told(&store, || {
        rest(h);
        (!is_refining(h) && timeline_missed(h).is_none()).then_some(())
    });
}

/// A burst and a pause inside one block of the item tree: the first picture draws the block evenly and says that it is coarse,
/// and once its times came by themselves the lane shows the pause and nothing of it is coarse.
#[test]
fn a_coarse_block_says_so_and_becomes_exact() {
    let b = bursty();
    // the first picture fetched by a timeline that refines nothing, then the link stands still: no time comes before the look
    let mut first = b.far_in(TimelineOptions { refine_bytes: 0, ..TimelineOptions::default() }, BURSTY_WINDOW);
    first_look(&b, &mut first, BURSTY_WINDOW);
    b.home.shut();
    let mut h = far_over(Arc::clone(&first.state().sample.store));
    first_look(&b, &mut h, BURSTY_WINDOW);
    let coarse = events(&h, b.track);
    let blocks = &h.state().timeline.as_ref().expect("a timeline").lane_coarse(b.track);
    let of_items: u64 = blocks.iter().map(|c| c.ordinals.end - c.ordinals.start).sum();
    assert!(of_items >= 48 * 2048, "every block shown is coarse: {of_items} items");
    assert!(is_refining(&h), "and is not the last word");
    assert!(drawn_in_pause(&coarse) > 0.0, "the pause is not known yet");

    b.home.open_gate();
    refined(&mut h);
    let exact = events(&h, b.track);
    assert_eq!(exact.coarse, [], "nothing is coarse any more");
    assert_eq!(drawn_in_pause(&exact), 0.0, "the pause is seen");
    assert_eq!(b.near_events(BURSTY_WINDOW).coarse, [], "a lane over the files of this PC never is");

    // what is here is exact at once: another timeline over the same bytes
    let mut again = far_over(Arc::clone(&h.state().sample.store));
    first_look(&b, &mut again, BURSTY_WINDOW);
    assert_eq!(events(&again, b.track).coarse, []);
}

/// What the budget does not reach stays coarse and marked, and no byte of it is fetched.
#[test]
fn the_budget_of_a_view_bounds_what_is_made_exact() {
    let b = bursty();
    let none = TimelineOptions { refine_bytes: 0, ..TimelineOptions::default() };
    let start = bytes_given(&b);
    let mut h = b.far_in(none, BURSTY_WINDOW);
    first_look(&b, &mut h, BURSTY_WINDOW);
    let picture = bytes_given(&b) - start;
    refined(&mut h);
    let whole = events(&h, b.track).coarse;
    assert!(!whole.is_empty(), "without a budget it stays coarse");
    assert_eq!(bytes_given(&b) - start, picture, "and nothing is fetched for it");

    let some = TimelineOptions { refine_bytes: 400_000, ..TimelineOptions::default() };
    // the first picture is in the cache by now: what is fetched is the budget's
    let start = bytes_given(&b);
    let mut h = b.far_in(some, BURSTY_WINDOW);
    first_look(&b, &mut h, BURSTY_WINDOW);
    refined(&mut h);
    let left = events(&h, b.track).coarse;
    assert!(!left.is_empty() && left.len() < whole.len(), "{} of {} blocks", left.len(), whole.len());
    let fetched = bytes_given(&b) - start;
    assert!(fetched > 0 && fetched <= 400_000, "{fetched} bytes");
}

/// A zoom drops what was asked for to make the view before it exact.
#[test]
fn a_zoom_drops_what_was_asked_to_refine() {
    let b = bursty();
    // the first picture fetched by a timeline that refines nothing, then the link stands still
    let mut first = b.far_with(TimelineOptions { refine_bytes: 0, ..TimelineOptions::default() });
    first_look(&b, &mut first, BURSTY_WINDOW);
    b.home.shut();
    // a few ranges a request: what waits behind the request under way can be dropped
    b.home.take_ranges(4);
    let mut h = far_over(Arc::clone(&first.state().sample.store));
    first_look(&b, &mut h, BURSTY_WINDOW);
    rest(&mut h);
    assert!(is_refining(&h));
    let awaited = b.files.folder().stats().awaited;
    assert!(awaited.get() > 1_000_000, "{awaited:?} for the view");
    show(&mut h, (0.0, 2.0));
    rest(&mut h);
    let left = b.files.folder().stats().awaited;
    // the request under way can't be taken back
    assert!(left < awaited, "{left:?} of {awaited:?}");
    b.home.open_gate();
    refined(&mut h);
    assert_eq!(events(&h, b.track).coarse, []);
}

/// Late items of [late_blocks] in each block of 2048.
const LATE_A_BLOCK: i64 = 3;

/// [BURSTY] items in steady blocks and [LATE_A_BLOCK] late ones in each.
fn late_blocks() -> Both {
    let step = BLOCK / 2048;
    let steady = (0..BURSTY).map(|i| (Tick(i * step), 0));
    let blocks = BURSTY / 2048;
    let late = (0..blocks * LATE_A_BLOCK).map(|i| {
        let (block, k) = (i / LATE_A_BLOCK, i % LATE_A_BLOCK);
        (Tick(block * BLOCK + (k + 1) * (BLOCK / 4) + 7), 0)
    });
    let b = both_of(|near| near.noise_events("bus.frames", steady.chain(late), 5).expect("events"));
    b.home.take_ranges(1024);
    b
}

/// The run of `track` in `store` and the backfill run beside it.
fn late_runs_of(store: &Store, track: TrackId) -> (RunId, RunId) {
    let runs: Vec<RunId> = store.project().state().runs.keys().copied().collect();
    let with_late = runs.iter().find_map(|run| {
        let late = store.late(*run, track, LateRead::Whole).ok().flatten()?;
        Some((*run, late.runs().next()?))
    });
    with_late.expect("a run with late items")
}

/// The items the marks of the lane hold.
fn items_drawn(lane: &EventLane) -> u64 {
    lane.marks.iter().take(lane.errors_from).map(|m| m.count).sum()
}

/// Late items of a project on another PC: the coarse blocks count them, and once the blocks are exact the lane is the one
/// over the files of this PC. Hover and selection name each item by its own run in both.
#[test]
fn late_items_are_in_coarse_blocks_and_named_right() {
    let b = late_blocks();
    let (run, backfill) = late_runs_of(&b.near.store, b.track);
    // nothing is made exact until the lanes stand still
    let mut h = b.far_with(TimelineOptions { refine_bytes: 0, ..TimelineOptions::default() });
    first_look(&b, &mut h, BURSTY_WINDOW);
    refined(&mut h);
    let near = b.near_events(BURSTY_WINDOW);
    let coarse = events(&h, b.track);
    assert!(!coarse.coarse.is_empty(), "coarse first");
    assert_eq!(items_drawn(&coarse), items_drawn(&near), "the late items count");
    let of_mark = click_in(&mut h, b.track, &coarse);
    let late_picked = |items: &[ItemRef]| items.iter().filter(|i| i.run == backfill).count() as u64;
    let picked = h.state().view.selection().items().to_vec();
    assert!(picked.iter().all(|i| i.run == run || i.run == backfill));
    assert_eq!(picked.len() as u64, of_mark, "each item of the mark");
    assert!(late_picked(&picked) > 0, "its late ones among them");

    let mut h = b.far();
    first_look(&b, &mut h, BURSTY_WINDOW);
    refined(&mut h);
    let exact = events(&h, b.track);
    assert_eq!(exact.coarse, []);
    // the chunks of its last mark that lie past the view are not asked for
    let here = |lane: &EventLane| lane.marks.iter().map(|m| Mark { unread: 0, ..m.clone() }).collect::<Vec<_>>();
    assert_eq!(here(&exact), here(&near), "the lane of the files of this PC");

    // a late item alone, a few items wide
    let at = 100 * BLOCK + BLOCK / 4 + 7;
    let want = ItemRef {
        run: backfill,
        track: b.track,
        ordinal: (100 * LATE_A_BLOCK) as u64,
    };
    let step = BLOCK as f64 / 2048.0;
    show(&mut h, ((at as f64 - 2.0 * step) / 1e9, 4.0 * step / 1e9));
    refined(&mut h);
    let lane = events(&h, b.track);
    let m = lane.marks.iter().find(|m| m.start == Tick(at)).expect("the late mark").clone();
    let rect = crate::selection::lane_rect(&h, b.track);
    let p = pos2(rect.left() + f64::midpoint(m.along0, m.along1) as f32, rect.center().y);
    h.hover_at(p);
    refined(&mut h);
    let (_, _, items) = h.state().timeline.as_ref().expect("a timeline").hovered().expect("hovered");
    assert_eq!(items.iter().map(|i| i.start).collect::<Vec<_>>(), [at]);
    crate::selection::click(&mut h, egui::Modifiers::NONE, p);
    assert_eq!(h.state().view.selection().items(), [want]);
}

/// Clicks the middle of a mark in the middle of `lane`; the items it holds.
fn click_in(h: &mut Harness<'_, State>, track: TrackId, lane: &EventLane) -> u64 {
    let m = lane.marks.get(lane.errors_from / 2).expect("a mark").clone();
    let rect = crate::selection::lane_rect(h, track);
    let p = pos2(rect.left() + f64::midpoint(m.along0, m.along1) as f32, rect.center().y);
    crate::selection::click(h, egui::Modifiers::NONE, p);
    m.count
}

/// A host that asks for the items under the pointer is told while their read waits for the other PC, and named them once
/// it came.
#[test]
fn a_host_is_told_that_the_items_under_the_pointer_are_on_their_way() {
    let b = bursty();
    let mut first = b.far_in(TimelineOptions { refine_bytes: 0, ..TimelineOptions::default() }, BURSTY_WINDOW);
    first_look(&b, &mut first, BURSTY_WINDOW);
    b.home.shut();
    let mut h = far_over(Arc::clone(&first.state().sample.store));
    first_look(&b, &mut h, BURSTY_WINDOW);
    rest(&mut h);
    let lane = events(&h, b.track);
    let m = lane.marks.get(lane.errors_from / 2).expect("a mark").clone();
    let rect = crate::selection::lane_rect(&h, b.track);
    let p = pos2(rect.left() + f64::midpoint(m.along0, m.along1) as f32, rect.center().y);
    h.hover_at(p);
    rest(&mut h);
    let told = |h: &Harness<'_, State>| h.state().timeline.as_ref().expect("a timeline").items_under_pointer();
    let waiting = told(&h).expect("a mark under the pointer");
    assert!(waiting.is_reading, "{waiting:?}");

    b.home.open_gate();
    refined(&mut h);
    let came = told(&h).expect("still there");
    assert!(!came.is_reading, "{came:?}");
    assert!(!came.items.is_empty());
}
