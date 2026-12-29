//! The trace panel (TL-382) over a run shaped as logweaver's writer shapes one: its lanes' groups, its following, and
//! that its own work leaves no marks.

use std::sync::Arc;

use egui::{Event, Modifiers, MouseWheelUnit, TouchPhase, pos2, vec2};
use egui_kittest::Harness;
use eventfull_core::{ProducerOwned, RunRecordOwned, TrackId};
use eventfull_samples::frames::frames_def;
use eventfull_samples::store::SampleStore;
use eventfull_store::{EventsWriter, Marks, MemoryBound, ProjectOptions, RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::{ClockKey, Tick};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::trace_panel::{FOLLOWED, Trace, TraceError, TracePanel};
use eventfull_timeline::widget::{Timeline, TimelineOptions};
use eventfull_view::decode::Decoders;
use eventfull_view::lanes::Entry;
use logweaver_marks::fakes::Collect;
use logweaver_marks::{Drain, Filter, Level, set_filter};
use ww_tape::{DimensionOwned, Segment, TrackDefOwned, TrackNum, track_key};
use ww_version::{FullVersionOwned, VersionOwned};

const NS_PER_S: i64 = 1_000_000_000;
/// When the trace starts on its clock.
const STARTED: Tick = Tick(100 * NS_PER_S);
const FRAME_THREAD: &str = "main";

/// A lane named `label` with `dimensions`, numbered `number` on `clock`.
fn def(number: u32, clock: u32, label: &str, dimensions: &[(&str, &str)]) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(number),
        key: track_key(382, &[Segment::Name(label)]),
        dimensions: dimensions.iter().map(|(n, v)| DimensionOwned { name: (*n).into(), value: (*v).into() }).collect(),
        label: label.into(),
        ..frames_def(clock)
    }
}

/// A lane of `thread` at `depth`.
fn lane(number: u32, clock: u32, thread: &str, depth: &str) -> TrackDefOwned {
    def(number, clock, &format!("{thread} {depth}"), &[("depth", depth), ("thread", thread)])
}

/// The record of the run, of a producer of the tests.
fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "trace-panel-test".into(),
            version: FullVersionOwned::new("trace".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

struct Written {
    store: Arc<Store>,
    writer: StoreWriter,
    clock: u32,
    lanes: Vec<EventsWriter>,
}

impl Written {
    /// A run with a lane for each of a few threads and depths, a system reading, and a track of the writer's own.
    fn new() -> Self {
        Self::with(|clock| {
            vec![
                lane(1, clock, "main", "10"),
                lane(2, clock, "main", "2"),
                lane(3, clock, "shared", "0"),
                lane(4, clock, "eventfull-open", "0"),
                lane(5, clock, "main", "0"),
                lane(6, clock, "input pads", "0"),
                def(7, clock, "cpu.user", &[("group", "cpu")]),
                def(8, clock, "logweaver.callsites", &[]),
            ]
        })
    }

    /// A run of the lanes `defs` gives on its clock, an item on each. Its store marks none of its work, as one that holds a
    /// trace.
    fn with(defs: impl FnOnce(u32) -> Vec<TrackDefOwned>) -> Self {
        let project = ProjectOptions { marks: Marks::Off, ..ProjectOptions::deterministic() };
        let store = Arc::new(Store::memory(StoreOptions::new(project), MemoryBound::default()).expect("a store"));
        let record = record();
        let mut writer = store.begin_run(&record, RunOptions::deterministic()).expect("a run");
        let clock = writer.add_clock(&eventfull_samples::ns_clock().expect("a clock")).expect("its clock");
        let lanes = writer.add_events_tracks(&defs(clock)).expect("the lanes");
        let mut written = Self { store, writer, clock, lanes };
        written.push(STARTED);
        written
    }

    /// An item on every lane at `at`.
    fn push(&mut self, at: Tick) {
        for lane in &mut self.lanes {
            lane.push(at, at, 0, &[1]).expect("an item");
        }
    }

    fn trace(&self) -> Trace {
        Trace {
            run: self.writer.id(),
            clock: eventfull_samples::ns_clock().expect("a clock").key(),
            started: STARTED,
            wall_zero: None,
            frame_thread: FRAME_THREAD.into(),
        }
    }

    fn panel(&self, ctx: &egui::Context) -> Result<TracePanel, TraceError> {
        TracePanel::new(Arc::clone(&self.store), self.trace(), Arc::new(Decoders::default()), ctx)
    }
}

struct State {
    written: Written,
    panel: Option<TracePanel>,
    now: Tick,
}

impl State {
    fn shown(&self) -> &TracePanel {
        self.panel.as_ref().expect("the panel is shown")
    }

    /// The labels of the lanes shown under the header of the group `name`, in order.
    fn members(&self, name: &str) -> Vec<String> {
        let mut group = None;
        let mut out = Vec::new();
        for e in self.shown().timeline().lanes().groups.iter().flat_map(|g| &g.entries) {
            match e {
                Entry::Group { label, .. } => group = Some(label.as_str()),
                Entry::Track { track, .. } if group == Some(name) => out.push(self.label(track.track)),
                _ => {}
            }
        }
        out
    }

    fn label(&self, id: TrackId) -> String {
        self.shown().timeline().tracks().get(id).expect("a track of the trace").label.clone()
    }

    /// How far the end of the window lies after now, in seconds.
    fn ahead(&self) -> f64 {
        let w = self.shown().view().window();
        #[expect(clippy::cast_precision_loss, reason = "a few seconds")]
        let anchor = (w.anchor().tick.0 - self.now.0) as f64 / 1e9;
        anchor + w.start().get() + w.span().get()
    }
}

fn harness() -> Harness<'static, State> {
    harness_over(Written::new())
}

fn harness_over(written: Written) -> Harness<'static, State> {
    let state = State { written, panel: None, now: Tick(STARTED.0 + NS_PER_S) };
    crate::cpu_harness().with_size([1000.0, 600.0]).build_ui_state(
        |ui, s: &mut State| {
            let State { written, panel, now } = s;
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let panel = panel.get_or_insert_with(|| written.panel(ui.ctx()).expect("a panel"));
            panel.show(ui, ui.max_rect(), &Theme::of(Mode::Light), *now, None).expect("shown");
        },
        state,
    )
}

fn settle(h: &mut Harness<'_, State>) {
    (0..6).for_each(|_| h.step());
}

/// A wheel turned by `delta` over the lanes.
fn wheel(h: &mut Harness<'_, State>, delta: egui::Vec2, modifiers: Modifiers) {
    h.event(Event::PointerMoved(pos2(700.0, 300.0)));
    h.event(Event::MouseWheel {
        source: egui::MouseWheelSource::Unknown,
        unit: MouseWheelUnit::Point,
        delta,
        phase: TouchPhase::Move,
        modifiers,
    });
    settle(h);
}

#[test]
fn lanes_stand_in_groups_by_their_dimensions() {
    let mut h = harness();
    settle(&mut h);
    let s = h.state();
    assert_eq!(s.members("Frames"), ["main 0", "main 2", "main 10"], "by depth, as numbers");
    assert_eq!(s.members("Input"), ["input pads 0"]);
    assert_eq!(s.members("Store"), ["eventfull-open 0"]);
    assert_eq!(s.members("Workers"), ["shared 0"]);
    assert_eq!(s.members("System"), ["cpu.user"]);
    let groups = &s.shown().timeline().lanes().groups;
    let lanes = groups.iter().flat_map(|g| &g.entries).filter(|e| matches!(e, Entry::Track { .. })).count();
    assert_eq!(lanes, 7, "the writer's own track is no lane");
}

#[test]
fn a_lane_that_comes_later_joins_its_group_in_order() {
    let mut h = harness();
    settle(&mut h);
    let written = &mut h.state_mut().written;
    let defs = [lane(9, written.clock, "main", "1"), lane(10, written.clock, "player", "0")];
    let came = written.writer.add_events_tracks(&defs).expect("two more lanes");
    written.lanes.extend(came);
    written.push(Tick(STARTED.0 + NS_PER_S / 2));
    settle(&mut h);
    let s = h.state();
    assert_eq!(s.members("Frames"), ["main 0", "main 1", "main 2", "main 10"]);
    assert_eq!(s.members("Workers"), ["player 0", "shared 0"]);
}

#[test]
fn the_first_lane_stays_at_the_top_when_lanes_come_above_the_others() {
    // the system's readings come first and fill the panel
    let mut h = harness_over(Written::with(|clock| {
        (1..=20).map(|n| def(n, clock, &format!("cpu.{n:02}"), &[("group", "cpu")])).collect()
    }));
    settle(&mut h);
    let come = |h: &mut Harness<'_, State>, number: u32, depth: &str| {
        let written = &mut h.state_mut().written;
        let came = written
            .writer
            .add_events_tracks(&[lane(number, written.clock, "main", depth)])
            .expect("one more lane");
        written.lanes.extend(came);
        written.push(Tick(STARTED.0 + i64::from(number) * NS_PER_S / 100));
        settle(h);
    };
    come(&mut h, 30, "1");
    assert_eq!(h.state().members("Frames"), ["main 1"]);
    let scroll = h.state().shown().timeline().lane_scroll();
    assert!(scroll <= 0.0, "the frames' lane is in view, not {scroll} points above");

    // where a person scrolled, what they look at stays
    wheel(&mut h, vec2(0.0, -200.0), Modifiers::NONE);
    let scrolled = h.state().shown().timeline().lane_scroll();
    assert!(scrolled > 0.0, "the wheel scrolls the lanes");
    come(&mut h, 31, "0");
    let scroll = h.state().shown().timeline().lane_scroll();
    assert!(scroll > scrolled, "a lane above adds its size to the scroll: {scrolled} to {scroll}");
}

#[test]
fn the_newest_stays_in_view_until_a_pan() {
    let mut h = harness();
    settle(&mut h);
    assert!(h.state().ahead().abs() < 1e-6, "the window ends now");
    assert_eq!(h.state().shown().view().window().span().get(), FOLLOWED.get());

    h.state_mut().now.0 += 3 * NS_PER_S;
    settle(&mut h);
    assert!(h.state().ahead().abs() < 1e-6, "it moved with the time");

    // a zoom keeps following, with less of the newest in view
    wheel(&mut h, vec2(0.0, 40.0), Modifiers::CTRL);
    let span = h.state().shown().view().window().span().get();
    assert!(span < FOLLOWED.get(), "the wheel zoomed in: {span} s");
    assert!(h.state().shown().follows());
    h.state_mut().now.0 += NS_PER_S;
    settle(&mut h);
    assert!(h.state().ahead().abs() < 1e-6, "still at the newest");
    assert_eq!(h.state().shown().view().window().span().get(), span);

    wheel(&mut h, vec2(60.0, 0.0), Modifiers::NONE);
    assert!(!h.state().shown().follows(), "the person moved the view");
    let stands = h.state().shown().view().window();
    h.state_mut().now.0 += NS_PER_S;
    settle(&mut h);
    assert_eq!(h.state().shown().view().window(), stands, "time goes on, the view stands");

    h.state_mut().panel.as_mut().expect("the panel").set_follow(true);
    settle(&mut h);
    assert!(h.state().ahead().abs() < 1e-6, "back at the newest");
}

/// The names of the marks made since the last call, of every thread.
fn marked() -> Vec<&'static str> {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    let names = sink.marks.iter().filter_map(|m| logweaver_marks::callsite(m.callsite));
    names.map(logweaver_marks::Callsite::name).collect()
}

/// The marks of the first frames of a timeline over the sample store, its bins built on the pool, `untraced` or not. The
/// store under an untraced one marks none of its work.
fn marks_of(untraced: bool) -> Vec<&'static str> {
    let sample = if untraced { SampleStore::unmarked(7) } else { SampleStore::new(7) };
    let s = crate::widget::state_of(sample.expect("sample store"));
    let options = TimelineOptions { untraced, ..TimelineOptions::default() };
    let mut h = crate::cpu_harness().with_size([1000.0, 600.0]).build_ui_state(
        move |ui, (s, timeline): &mut (crate::widget::State, Option<Timeline>)| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let t = timeline.get_or_insert_with(|| Timeline::with_options(Arc::clone(&s.sample.store), ui.ctx(), &s.view, options));
            let frame = eventfull_timeline::widget::Frame {
                title: "",
                clock_name: "",
                markers: &[],
                run: None,
                narrow_ruler: eventfull_view::arrange::NarrowRuler::AsSet,
            };
            t.show(ui, ui.max_rect(), &Theme::of(Mode::Light), &mut s.view, &mut s.layout, &frame, None)
                .expect("shown");
        },
        (s, None),
    );
    h.event(Event::PointerMoved(pos2(700.0, 300.0)));
    (0..6).for_each(|_| h.step());
    marked()
}

#[test]
fn an_untraced_timeline_leaves_no_marks_on_any_thread() {
    set_filter(Filter::up_to(Level::Trace));
    let traced = marks_of(false);
    for name in ["timeline.frame", "timeline.lane.bins", "timeline.input"] {
        assert!(traced.contains(&name), "{name} of a timeline as usual: {traced:?}");
    }
    assert_eq!(marks_of(true), Vec::<&str>::new());
}

#[test]
fn the_panels_own_work_is_not_in_the_trace() {
    set_filter(Filter::up_to(Level::Trace));
    let mut h = harness();
    settle(&mut h);
    wheel(&mut h, vec2(60.0, 0.0), Modifiers::NONE);
    assert_eq!(marked(), Vec::<&str>::new());
}

#[test]
fn a_clock_the_run_lacks_is_refused() {
    let written = Written::new();
    let trace = Trace { clock: ClockKey(0xdead), ..written.trace() };
    let panel = TracePanel::new(Arc::clone(&written.store), trace, Arc::new(Decoders::default()), &egui::Context::default());
    assert!(matches!(panel, Err(TraceError::NoClock(ClockKey(0xdead)))), "{panel:?}");
}
