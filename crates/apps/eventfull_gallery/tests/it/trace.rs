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
    use eventfull_gallery::{Globals, Page};
    use eventfull_samples::store::SampleStore;
    use eventfull_store::LaneTrack;
    use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
    use eventfull_timeline::surface::{Body, SurfaceProvider};
    use eventfull_timeline::trace_panel::TracePanel;
    use eventfull_timeline::widget::{Frame, Timeline};
    use eventfull_view::arrange::NarrowRuler;
    use eventfull_view::events::Mark;
    use eventfull_view::lanes::Entry;
    use eventfull_view::{LayoutOwned, ViewState, Window};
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

    fn panel(g: &Gallery) -> &TracePanel {
        g.trace_panel().expect("the trace is on")
    }

    /// The lanes of the panel's group `name`.
    fn group(g: &Gallery, name: &str) -> Vec<LaneTrack> {
        let groups = &panel(g).layout().groups;
        let members = groups.iter().find(|g| g.name == name).map(|g| g.members.clone());
        members.unwrap_or_default().into_iter().map(LaneTrack::of).collect()
    }

    /// The texts on the panel's lanes of the frame thread.
    fn names(g: &Gallery) -> Vec<String> {
        let t = panel(g).timeline();
        let mut out = Vec::new();
        for lane in group(g, "Frames") {
            if let Some(Body::Events(body)) = t.body(lane) {
                out.extend(body.labels.iter().map(|l| body.text(l).to_owned()));
            }
        }
        out
    }

    /// The marks of the frame thread's outermost lane, one or more spans each, and where the lane stands on screen.
    fn frames(g: &Gallery) -> Option<(Vec<Mark>, Rect)> {
        let lane = *group(g, "Frames").first()?;
        let t = panel(g).timeline();
        let Some(Body::Events(body)) = t.body(lane) else { return None };
        Some((body.marks.clone(), t.lane_rect(lane)?))
    }

    /// The newest of [frames] and the point at its middle.
    fn newest_frame(g: &Gallery) -> Option<(Mark, Pos2)> {
        let (marks, rect) = frames(g)?;
        let newest = marks.into_iter().max_by(|a, b| a.along0.total_cmp(&b.along0))?;
        #[expect(clippy::cast_possible_truncation, reason = "points on screen")]
        let along = f64::midpoint(newest.along0, newest.along1) as f32;
        Some((newest, pos2(rect.left() + along, rect.center().y)))
    }

    /// Zooms in until one frame alone is `wide` lanes long, and gives its start.
    fn zoom_to_a_frame(h: &mut Harness<'_, Gallery>, wide: f64) -> Tick {
        for _ in 0..200 {
            let (mark, at) = newest_frame(h.state()).expect("a frame in view");
            let (_, rect) = frames(h.state()).expect("the lane of the frames");
            if mark.count == 1 && mark.reach.1 - mark.reach.0 >= wide * f64::from(rect.width()) {
                return mark.start;
            }
            wheel(h, at, vec2(0.0, 40.0), Modifiers::CTRL);
        }
        panic!("no frame grew {wide} lanes wide");
    }

    /// The names in the panel while its view passes over the frame that starts at `start`, from its start to its end.
    fn names_along(h: &mut Harness<'_, Gallery>, start: Tick) -> Vec<String> {
        let mut out = Vec::new();
        let mut from_its_start = false;
        loop {
            let (marks, rect) = frames(h.state()).expect("the lane of the frames");
            let mark = marks.iter().find(|m| m.start == start).expect("the frame stays in view");
            #[expect(clippy::cast_possible_truncation, reason = "points on screen")]
            let (first, last) = (mark.reach.0 as f32, mark.reach.1 as f32);
            if !from_its_start {
                from_its_start = true;
                wheel(h, rect.center(), vec2(-first, 0.0), Modifiers::NONE);
                continue;
            }
            out.extend(names(h.state()));
            if last <= rect.width() {
                return out;
            }
            wheel(h, rect.center(), vec2(-0.8 * rect.width(), 0.0), Modifiers::NONE);
        }
    }

    /// Looks along frames of the page, closer until the spans wanted have room for their names.
    fn the_names_of_a_frame_are_found(h: &mut Harness<'_, Gallery>) {
        let wanted = ["gallery.frame", "timeline.frame", "timeline.lane.layout"];
        let mut found = Vec::new();
        // the longer a frame took, the closer its lanes' spans are to be looked at
        for wide in [1.0, 8.0, 32.0] {
            let start = zoom_to_a_frame(h, wide);
            found.extend(names_along(h, start));
            if wanted.iter().all(|w| found.iter().any(|n| n.starts_with(w))) {
                break;
            }
        }
        for name in wanted {
            assert!(found.iter().any(|n| n.starts_with(name)), "{name} is named in the panel: {found:?}");
        }
        let timelines: BTreeSet<&String> = found.iter().filter(|n| n.starts_with("timeline.frame timeline=")).collect();
        assert_eq!(timelines.len(), 1, "the page's timeline alone, not the panel's: {timelines:?}");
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

        // the person stops the panel over the pan's frames, then zooms in until spans have room for their names
        until(&mut h, "frame in the panel", |g| newest_frame(g).is_some());
        let (_, over) = newest_frame(h.state()).expect("a frame in view");
        wheel(&mut h, over, vec2(-60.0, 0.0), Modifiers::NONE);
        assert!(!panel(h.state()).follows(), "a pan stops the panel");
        the_names_of_a_frame_are_found(&mut h);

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
