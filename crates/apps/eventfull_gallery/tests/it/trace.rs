//! The gallery's Trace switch (TL-382).

use egui::accesskit::Role;
use egui_kittest::Harness;
#[cfg(not(feature = "trace"))]
use egui_kittest::kittest::NodeT as _;
use egui_kittest::kittest::Queryable as _;
use eventfull_gallery::{Gallery, Settings};

/// The switch in the bar over the pages.
fn switch<'h>(h: &'h Harness<'_, Gallery>) -> egui_kittest::Node<'h> {
    h.get_by_role_and_label(Role::CheckBox, "Trace")
}

#[cfg(not(feature = "trace"))]
#[test]
fn without_the_writer_the_switch_is_disabled_and_says_why() {
    let mut h = crate::gallery(Settings { trace: true, ..Settings::default() });
    (0..3).for_each(|_| h.step());
    assert!(switch(&h).accesskit_node().is_disabled());
    assert!(h.state().trace_panel().is_none(), "a saved setting starts nothing");
    assert!(h.state().trace_error().is_none());
    switch(&h).hover();
    // egui shows a tooltip once the pointer rests
    for _ in 0..200 {
        h.step();
        if h.query_by_label_contains("no trace writer").is_some() {
            assert!(h.query_by_label_contains("feature trace").is_some(), "what would enable it");
            return;
        }
    }
    panic!("the disabled switch says no reason");
}

#[cfg(feature = "trace")]
mod on {
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use egui::{Event, Modifiers, MouseWheelUnit, Pos2, Rect, Sense, TouchPhase, Ui, UiBuilder, Vec2, pos2, vec2};
    use eventfull_core::TrackId;
    use eventfull_gallery::{Globals, Page};
    use eventfull_samples::store::SampleStore;
    use eventfull_store::{Follow, LaneTrack, ProjectOptions, Store, StoreOptions};
    use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
    use eventfull_timeline::surface::{Body, SurfaceProvider};
    use eventfull_timeline::trace_panel::TracePanel;
    use eventfull_timeline::widget::{Frame, Timeline};
    use eventfull_view::arrange::NarrowRuler;
    use eventfull_view::decode::{Decoders, RunAt};
    use eventfull_view::lanes::Entry;
    use eventfull_view::{LayoutOwned, Texts, ViewState, Window};
    use logweaver_marks::Filter;

    use super::*;

    /// The page the trace is opened under: one the gallery registers.
    const PAGE: &str = "Timeline over a store";
    /// Waiting for the writer's thread ends here, a failure of the test.
    const WAIT_MAX: Duration = Duration::from_secs(60);

    /// A timeline over the sample store, as the store's pages show it.
    struct Data {
        sample: SampleStore,
        timeline: Option<Timeline>,
        view: ViewState,
        layout: LayoutOwned,
        rect: Rect,
    }

    /// The page, its state shared with the test.
    struct DataPage(Rc<RefCell<Data>>);

    impl Page for DataPage {
        fn ui(&mut self, ui: &mut Ui, g: &Globals) {
            let Data { sample, timeline, view, layout, rect } = &mut *self.0.borrow_mut();
            let timeline = timeline.get_or_insert_with(|| Timeline::new(Arc::clone(&sample.store), ui.ctx(), view));
            (*rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
            let frame = Frame {
                title: "sample store",
                clock_name: "host",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(2_000_000_000)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let mut child = ui.new_child(UiBuilder::new().max_rect(*rect));
            let mut lanes = g.lanes.as_ref().map(|l| l.borrow_mut());
            let provider = lanes.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
            timeline.show(&mut child, *rect, &g.theme, view, layout, &frame, provider).expect("shown");
        }
    }

    /// The gallery on [PAGE], and what the page shows.
    fn over_data(settings: Settings) -> (Harness<'static, Gallery>, Rc<RefCell<Data>>) {
        let clock = eventfull_samples::ns_clock().expect("a clock");
        let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(2.0)).expect("a window");
        let data = Rc::new(RefCell::new(Data {
            sample: SampleStore::new(7).expect("a sample store"),
            timeline: None,
            view: ViewState::new(clock, window).expect("a view"),
            layout: LayoutOwned::new("data"),
            rect: Rect::NOTHING,
        }));
        let mut h = crate::gallery(Settings { page: PAGE.to_owned(), ..settings });
        assert!(h.state_mut().set_page(PAGE, Box::new(DataPage(Rc::clone(&data)))), "a page of the gallery");
        steps(&mut h, 8);
        (h, data)
    }

    fn steps(h: &mut Harness<'_, Gallery>, n: usize) {
        (0..n).for_each(|_| h.step());
    }

    /// Steps until `is_so`, the writer's thread at work beside.
    fn until(h: &mut Harness<'_, Gallery>, what: &str, is_so: impl Fn(&Gallery) -> bool) {
        let started = Instant::now();
        while !is_so(h.state()) {
            assert!(started.elapsed() < WAIT_MAX, "no {what} in {WAIT_MAX:?}; the trace: {:?}", h.state().trace_error());
            h.step();
        }
    }

    fn wheel(h: &mut Harness<'_, Gallery>, at: Pos2, delta: Vec2, modifiers: Modifiers) {
        h.event(Event::PointerMoved(at));
        h.event(Event::MouseWheel {
            source: egui::MouseWheelSource::Unknown,
            unit: MouseWheelUnit::Point,
            delta,
            phase: TouchPhase::Move,
            modifiers,
        });
        steps(h, 4);
    }

    /// What the wheel, a zoom and a drag over the page's lanes did to its window, back where it was after.
    fn gestures(h: &mut Harness<'_, Gallery>, data: &Rc<RefCell<Data>>) -> Vec<(f64, f64)> {
        let first = data.borrow().view.window();
        let at = data.borrow().rect.left_top() + vec2(600.0, 180.0);
        let mut windows = Vec::new();
        let mut seen = |data: &Rc<RefCell<Data>>| {
            let w = data.borrow().view.window();
            windows.push((w.start().get(), w.span().get()));
        };
        wheel(h, at, vec2(0.0, 30.0), Modifiers::CTRL);
        seen(data);
        wheel(h, at, vec2(-40.0, 0.0), Modifiers::NONE);
        seen(data);
        let middle = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Middle,
            pressed,
            modifiers: Modifiers::NONE,
        };
        h.event(middle(at, true));
        steps(h, 1);
        h.event(Event::PointerMoved(at + vec2(50.0, 0.0)));
        steps(h, 2);
        h.event(middle(at + vec2(50.0, 0.0), false));
        steps(h, 2);
        seen(data);
        data.borrow_mut().view.set_window(first).expect("the first window again");
        steps(h, 2);
        windows
    }

    fn lanes(data: &Rc<RefCell<Data>>) -> Vec<LaneTrack> {
        let data = data.borrow();
        let groups = &data.timeline.as_ref().expect("the page is shown").lanes().groups;
        let entries = groups.iter().flat_map(|g| &g.entries);
        let tracks = entries.filter_map(|e| if let Entry::Track { track, .. } = e { Some(*track) } else { None });
        tracks.collect()
    }

    /// Opens the page's project once more on the frame thread and reads a track of it, as an app opens a recording: nothing
    /// of it is in that store's cache.
    fn open_again(data: &Rc<RefCell<Data>>) {
        let data = data.borrow();
        let path = data.sample.store.project().path().expect("a project in a file").to_owned();
        let options = StoreOptions::new(ProjectOptions::deterministic());
        let store = Store::open_read(&path, options, Follow::OnRefresh).expect("open");
        let run = store.read_run(data.sample.run).expect("the run");
        let track = data.sample.tracks[0];
        let read = run.chain_of(track).items(track, None).expect("its items").items.len();
        assert!(read > 0, "the track has items");
    }

    fn panel(g: &Gallery) -> &TracePanel {
        g.trace_panel().expect("the trace is on")
    }

    /// The lanes of the panel's group `name`.
    fn group(g: &Gallery, name: &str) -> Vec<LaneTrack> {
        let groups = &panel(g).layout().groups;
        let members = groups.iter().find(|g| g.name == name).map(|g| g.members.clone());
        members.unwrap_or_default().into_iter().map(LaneTrack::of).collect()
    }

    /// Whether a span that begins with `name` is named on the panel's lane `track`.
    fn is_named(g: &Gallery, track: TrackId, name: &str) -> bool {
        match panel(g).timeline().body(LaneTrack::of(track)) {
            Some(Body::Events(body)) => body.labels.iter().any(|l| body.text(l).starts_with(name)),
            _ => false,
        }
    }

    /// A span of the frame thread as the store holds it.
    struct Span {
        track: TrackId,
        name: String,
        start: i64,
        end: i64,
    }

    /// Every span of the frame thread sealed so far, named by the decoder the panel uses.
    fn spans(g: &Gallery) -> Vec<Span> {
        let p = panel(g);
        let id = p.trace().run;
        let mut decoders = Decoders::default();
        logweaver_decoder::register_with_own_run(&mut decoders, id);
        let run = p.store().read_run(id).expect("the live run reads");
        let mut out = Vec::new();
        for lane in group(g, "Frames") {
            let chain = run.chain_of(lane.track);
            // a lane shows in the panel before its first items are sealed
            let Some((_, Some(def))) = chain.tracks().find(|(t, _)| *t == lane.track) else {
                continue;
            };
            let decoder = decoders.for_run_def(def, RunAt::new(id, &run));
            for item in chain.items(lane.track, None).expect("its items").items {
                let mut texts = Texts::default();
                decoder.labels(&item.payload, item.flags, &mut texts);
                let name = texts.list(texts.list_since(0)).next().unwrap_or_default().to_owned();
                out.push(Span { track: lane.track, name, start: item.start, end: item.end });
            }
        }
        out
    }

    /// Pans and zooms the panel with the wheel to the start of `span`, where its name stands, until its lane says `name`:
    /// marks right beside it share its place, and a count for a name, until there is room.
    fn zoom_to_the_name(h: &mut Harness<'_, Gallery>, span: &Span, name: &str) {
        for _ in 0..200 {
            let g = h.state();
            let w = panel(g).view().window();
            let rect = panel(g).timeline().bodies_rect().expect("the panel is shown");
            #[expect(clippy::cast_precision_loss, reason = "a trace of seconds")]
            let part = |tick: i64| ((tick - w.anchor().tick.0) as f64 / 1e9 - w.start().get()) / w.span().get();
            let first = part(span.start);
            #[expect(clippy::cast_possible_truncation, reason = "points on screen")]
            let along = |part: f64| part as f32 * rect.width();
            if !(0.05..=0.3).contains(&first) {
                wheel(h, rect.center(), vec2(along(0.1 - first), 0.0), Modifiers::NONE);
            } else if is_named(g, span.track, name) {
                return;
            } else {
                wheel(h, pos2(rect.left() + along(first), rect.center().y), vec2(0.0, 40.0), Modifiers::CTRL);
            }
        }
        panic!("the panel does not name {}", span.name);
    }

    #[test]
    fn the_trace_under_a_page_shows_the_frames_and_lanes_of_a_pan() {
        let (mut h, data) = over_data(Settings::default());
        let lanes_before = lanes(&data);
        assert!(!lanes_before.is_empty(), "the page has lanes");
        let before = gestures(&mut h, &data);
        let filter = logweaver_marks::filter();

        switch(&h).click();
        steps(&mut h, 3);
        assert!(h.state().settings().trace);
        assert_eq!(h.state().trace_error(), None);
        until(&mut h, "lane of the frame thread", |g| group(g, "Frames").len() >= 3);
        assert_eq!(lanes(&data), lanes_before, "the page's lanes stay");
        assert_eq!(gestures(&mut h, &data), before, "and so do its gestures");
        assert!(panel(h.state()).follows(), "the page's gestures are not the panel's");
        until(&mut h, "reading of the system", |g| !group(g, "System").is_empty());

        // a pan of the panel stops it; then it is brought to spans of the page's pan, close enough for their names
        let over = panel(h.state()).timeline().bodies_rect().expect("the panel is shown").center();
        wheel(&mut h, over, vec2(60.0, 0.0), Modifiers::NONE);
        assert!(!panel(h.state()).follows(), "a pan stops the panel");
        open_again(&data);
        let wanted = ["gallery.frame", "timeline.frame", "timeline.lane.layout", "store.read"];
        until(&mut h, "span of each name", |g| {
            let held = spans(g);
            wanted.iter().all(|w| held.iter().any(|s| s.name.starts_with(w)))
        });
        let held = spans(h.state());
        for name in wanted {
            let of_name = held.iter().filter(|s| s.name.starts_with(name));
            let span = of_name.max_by_key(|s| s.end - s.start).unwrap_or_else(|| panic!("the trace holds no {name}"));
            zoom_to_the_name(&mut h, span, name);
        }
        let timelines: BTreeSet<&str> = held.iter().map(|s| s.name.as_str()).filter(|n| n.starts_with("timeline.frame ")).collect();
        assert_eq!(timelines.len(), 1, "the page's timeline alone, not the panel's: {timelines:?}");

        switch(&h).click();
        steps(&mut h, 3);
        assert!(h.state().trace_panel().is_none(), "off again, the panel goes");
        assert_eq!(h.state().trace_error(), None);
        assert_eq!(logweaver_marks::filter(), filter, "and the filter is as it was");
        assert_eq!(gestures(&mut h, &data), before);
    }

    #[test]
    fn a_bound_out_of_range_is_said_and_starts_nothing() {
        let mut h = crate::gallery(Settings { trace: true, trace_bound_mib: Some(0), ..Settings::default() });
        steps(&mut h, 3);
        assert!(h.state().trace_panel().is_none());
        let said = h.state().trace_error().expect("why there is no trace");
        assert!(said.contains("trace_bound_mib"), "{said}");
        assert_eq!(logweaver_marks::filter(), Filter::OFF);
    }
}
