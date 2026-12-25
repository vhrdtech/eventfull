//! A live run drawn exact on every frame (TL-181): each frame writes, moves the view and draws once, and each lane
//! holds the store's newest sample at its true place in that same frame. A window that follows the live edge moves the
//! columns drawn and changes none (TL-184).

use egui_kittest::Harness;
use eventfull_core::TrackId;
use eventfull_samples::store::{LiveSample, LiveSeries};
use eventfull_store::SeriesChain;
use eventfull_time::Tick;
use eventfull_timeline::surface::Body;
use eventfull_view::Viewport;

use crate::widget::{State, harness, settle};

/// A 60 Hz frame, in ticks of the host clock.
const FRAME_NS: i64 = 16_666_667;
/// A solver step.
const STEP_NS: i64 = 20_000_000;
/// The live events' period ([LiveSample::push]).
const ITEM_NS: i64 = 1_000_000;

/// A live series and how much of it is written.
struct Series {
    live: LiveSeries,
    period: i64,
    written: usize,
    /// Samples are left open, in the writer's open frames, as a writer that seals only full chunks leaves them.
    open: bool,
}

impl Series {
    fn new(h: &Harness<'_, State>, label: &str, period: i64) -> Self {
        let every = eventfull_time::Ticks(period);
        let live = h.state().sample.live_series_every(label, SeriesChain::Shared, every).expect("live run");
        Self { live, period, written: 0, open: false }
    }

    /// Writes every sample due up to `edge` and says the run is written up to it.
    fn write_to(&mut self, edge: Tick) {
        let due = usize::try_from(edge.0 / self.period + 1).expect("a count");
        if due > self.written {
            if self.open {
                self.live.push_open(due - self.written).expect("push");
            } else {
                self.live.push(due - self.written).expect("push");
            }
            self.written = due;
        }
        self.live.cover_to(edge);
    }

    /// The tick of the newest sample written.
    fn newest(&self) -> i64 {
        i64::try_from(self.written).expect("a count").saturating_sub(1) * self.period
    }
}

/// What a frame drew against what the store held, for one lane.
struct Late {
    frame: usize,
    what: &'static str,
    lane: &'static str,
    said: String,
}

/// The live run of a test: a 20 ms series, a 1 kHz series and 1 kHz events, and the frames found late.
struct Run {
    coarse: Series,
    fine: Series,
    events: LiveSample,
    items: usize,
    edge: Tick,
    frames: usize,
    late: Vec<Late>,
}

/// Where the window drawn puts `tick` along `track`'s lane, in points from the lane's start.
fn true_along(s: &State, track: TrackId, tick: i64) -> f64 {
    let lane = s.timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("the lane on screen");
    let w = s.view.window();
    (tick as f64 * 1e-9 - w.start().get()) / w.span().get() * f64::from(lane.width())
}

impl Run {
    fn new(h: &Harness<'_, State>) -> Self {
        Self {
            coarse: Series::new(h, "live.coarse", STEP_NS),
            fine: Series::new(h, "live.fine", ITEM_NS),
            events: h.state().sample.live("live.events").expect("live run"),
            items: 0,
            edge: Tick(0),
            frames: 0,
            late: Vec::new(),
        }
    }

    /// One frame: the run is written `by` further, the cursor follows the edge, `view` moves the window, and the
    /// timeline draws once. Each lane is then checked against the store.
    fn frame(&mut self, h: &mut Harness<'_, State>, what: &'static str, by: i64, view: impl FnOnce(&mut State)) {
        self.edge = Tick(self.edge.0 + by);
        self.coarse.write_to(self.edge);
        self.fine.write_to(self.edge);
        let due = usize::try_from(self.edge.0 / ITEM_NS + 1).expect("a count");
        self.events.push(due - self.items).expect("push");
        self.items = due;
        self.events.cover_to(self.edge);
        h.state_mut().view.set_cursor(Some(self.edge));
        view(h.state_mut());
        h.step();
        self.frames += 1;
        let s = h.state();
        for (lane, series) in [("20 ms series", &self.coarse), ("1 kHz series", &self.fine)] {
            if let Err(said) = Self::series(s, series, self.edge) {
                self.late.push(Late { frame: self.frames, what, lane, said });
            }
        }
        if let Err(said) = self.items_drawn(s) {
            self.late.push(Late { frame: self.frames, what, lane: "1 kHz events", said });
        }
    }

    /// The series lane of `series` against the store at `edge`: the cursor on the edge, the newest sample drawn at its
    /// true place, nothing past the cursor.
    fn series(s: &State, series: &Series, edge: Tick) -> Result<(), String> {
        let track = series.live.track;
        let Some(Body::Series(l)) = s.timeline.as_ref().and_then(|t| t.body(track)) else {
            return Err("no series lane laid out".to_owned());
        };
        let newest = series.newest();
        let want = true_along(s, track, newest);
        let cursor = l.cursor.as_ref().ok_or("no cursor")?;
        if cursor.tick != edge {
            return Err(format!("the cursor on {} ns, the edge on {} ns", cursor.tick.0, edge.0));
        }
        let reach = l.columns.iter().map(|c| c.along).chain(l.points.iter().map(|p| p.along)).reduce(f64::max);
        let reach = reach.ok_or("nothing drawn")?;
        if reach > cursor.along + 0.01 {
            return Err(format!("drawn to {reach} past the cursor at {}", cursor.along));
        }
        match l.points.iter().max_by_key(|p| p.tick) {
            Some(p) if p.tick != newest => Err(format!("{:.1} ms behind the store", (newest - p.tick) as f64 * 1e-6)),
            Some(p) if (p.along - want).abs() > 0.01 => Err(format!("drawn at {} for {want}", p.along)),
            // columns: the last one holds the newest sample's point
            None if (reach - want).abs() > 1.0 => Err(format!("columns to {reach}, the newest sample at {want}")),
            _ => Ok(()),
        }
    }

    /// The events lane against the store: every item from the window's start on is in a mark.
    fn items_drawn(&self, s: &State) -> Result<(), String> {
        let Some(Body::Events(l)) = s.timeline.as_ref().and_then(|t| t.body(self.events.track)) else {
            return Err("no events lane laid out".to_owned());
        };
        if s.view.window().start().get() > 0.0 {
            // a panned window cuts the first items: only the newest is checked
            let last = l.marks.iter().map(|m| m.along1).reduce(f64::max).ok_or("nothing drawn")?;
            let want = true_along(s, self.events.track, i64::try_from(self.items).expect("a count").saturating_sub(1) * ITEM_NS);
            return if (last - want).abs() > 1.0 {
                Err(format!("marks to {last}, the newest item at {want}"))
            } else {
                Ok(())
            };
        }
        let drawn: u64 = l.marks.iter().map(|m| m.count).sum();
        if drawn == self.items as u64 {
            Ok(())
        } else {
            Err(format!("{} items behind the store", self.items as u64 - drawn))
        }
    }

    /// Fails with every late frame.
    fn check(&self) {
        let lines: Vec<String> = self
            .late
            .iter()
            .map(|l| format!("frame {} ({}), {}: {}", l.frame, l.what, l.lane, l.said))
            .collect();
        assert!(
            lines.is_empty(),
            "{} of {} frames drew a lane behind the store:\n{}",
            lines.len(),
            self.frames,
            lines.join("\n")
        );
    }
}

/// The viewport of the live lanes.
fn viewport(h: &Harness<'_, State>, track: TrackId) -> Viewport {
    let lane = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("the lane on screen");
    Viewport::new(f64::from(lane.width())).expect("a viewport")
}

/// Every frame of a live run draws each lane up to the store's newest sample, at its place in the window drawn: while
/// playing, stepping a solver step at a time, paused, panning and zooming. A frame draws once, with no wait.
#[test]
fn every_frame_of_a_live_run_draws_the_store_s_newest_sample() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let mut run = Run::new(&h);
    // the lanes of the new runs
    run.frame(&mut h, "start", 0, |_| {});
    settle(&mut h, 8);
    run.late.clear();
    let vp = viewport(&h, run.coarse.live.track);
    for _ in 0..20 {
        run.frame(&mut h, "playing", FRAME_NS, |_| {});
    }
    for _ in 0..8 {
        run.frame(&mut h, "stepping", STEP_NS, |_| {});
    }
    for _ in 0..4 {
        run.frame(&mut h, "paused", 0, |_| {});
    }
    for _ in 0..8 {
        run.frame(&mut h, "panning", FRAME_NS, |s| s.view.pan_px(12.0, vp).expect("pan"));
    }
    for k in 0..8 {
        let factor = if k < 4 { 1.1 } else { 0.9 };
        run.frame(&mut h, "zooming", FRAME_NS, |s| s.view.zoom_about_px(vp.len_px() / 2.0, factor, vp).expect("zoom"));
    }
    run.check();
    let Run { coarse, fine, events, .. } = run;
    coarse.live.close().expect("close");
    fine.live.close().expect("close");
    events.close().expect("close");
}

/// The columns the 1 kHz lane drew and the window it drew them in.
struct Drawn {
    start_s: f64,
    columns: Vec<eventfull_view::series::Column>,
}

fn drawn(h: &Harness<'_, State>, track: TrackId) -> Drawn {
    let s = h.state();
    let Some(Body::Series(l)) = s.timeline.as_ref().and_then(|t| t.body(track)) else {
        panic!("no series lane laid out")
    };
    Drawn {
        start_s: s.view.window().start().get(),
        columns: l.columns.clone(),
    }
}

/// The columns of `before` that `after` drew otherwise than moved with the window: other samples folded, other
/// values, or another place. The newest column is left out: it grows with the samples that arrive.
fn changed(h: &Harness<'_, State>, track: TrackId, before: &Drawn, after: &Drawn) -> Vec<String> {
    let lane = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("the lane on screen");
    let moved = (after.start_s - before.start_s) / h.state().view.window().span().get() * f64::from(lane.width());
    let newest = before.columns.iter().map(|c| c.last).max().unwrap_or(0);
    let mut said = Vec::new();
    for c in before.columns.iter().filter(|c| c.last < newest && c.along - moved > 1.0) {
        match after.columns.iter().find(|a| a.first == c.first) {
            None => said.push(format!("samples {}..={} start no column", c.first, c.last)),
            Some(a) if (a.last, a.min, a.max, a.mean) != (c.last, c.min, c.max, c.mean) => {
                said.push(format!("samples {}..={} folded as {}..={}", c.first, c.last, a.first, a.last));
            }
            Some(a) if (a.along - (c.along - moved)).abs() > 1e-6 => {
                said.push(format!("samples {}..={} at {} for {}", c.first, c.last, a.along, c.along - moved));
            }
            Some(_) => {}
        }
    }
    said
}

/// A window that follows the live edge moves the columns of a zoomed-out series lane and changes none of them: the
/// same samples fold into each column, with the same values, in every frame, while the run plays at 60 Hz, steps a
/// solver step at a time and stands paused, though the window moves by parts of a point (TL-184).
#[test]
fn a_followed_live_run_moves_its_columns_and_changes_none() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let mut run = Run::new(&h);
    run.frame(&mut h, "start", 0, |_| {});
    settle(&mut h, 8);
    h.state_mut().view.transport_mut().set_follow_place(0.9).expect("a place");
    h.state_mut().view.set_following(true).expect("follow");
    let track = run.fine.live.track;
    let follow = |run: &mut Run, h: &mut Harness<'_, State>, what: &'static str, by: i64| {
        let edge = Tick(run.edge.0 + by);
        run.frame(h, what, by, |s| s.view.follow_to(edge).expect("follow"));
    };
    // the run reaches past the follow place: the window moves from here on
    follow(&mut run, &mut h, "start", 2_000_000_000);
    let mut before = drawn(&h, track);
    assert!(before.columns.len() > 100, "an envelope: {} columns", before.columns.len());
    let mut jumps = Vec::new();
    let frames = std::iter::repeat_n(("playing", FRAME_NS), 24)
        .chain(std::iter::repeat_n(("paused", 0), 3))
        .chain([("stepping", STEP_NS), ("paused", 0), ("paused", 0)].into_iter().cycle().take(18));
    for (k, (what, by)) in frames.enumerate() {
        follow(&mut run, &mut h, what, by);
        let after = drawn(&h, track);
        let said = changed(&h, track, &before, &after);
        if let Some(first) = said.first() {
            jumps.push(format!("frame {k} ({what}): {} columns changed, first: {first}", said.len()));
        }
        before = after;
    }
    assert!(jumps.is_empty(), "{} frames changed columns drawn before:\n{}", jumps.len(), jumps.join("\n"));
    let Run { coarse, fine, events, .. } = run;
    coarse.live.close().expect("close");
    fine.live.close().expect("close");
    events.close().expect("close");
}

/// Each vertex of `track`'s lane that lies off its samples' true place in the window drawn: a point off its sample's
/// tick, a column off the middle of its first and last sample's.
fn misplaced(h: &Harness<'_, State>, track: TrackId, period: i64) -> Vec<String> {
    let s = h.state();
    let Some(Body::Series(l)) = s.timeline.as_ref().and_then(|t| t.body(track)) else {
        return vec!["no series lane laid out".to_owned()];
    };
    let at = |i: u64| true_along(s, track, i64::try_from(i).expect("an index") * period);
    let points = l.points.iter().map(|p| (p.index, p.index, p.along));
    let columns = l.columns.iter().map(|c| (c.first, c.last, c.along));
    let mut said = Vec::new();
    for (first, last, along) in points.chain(columns) {
        let want = f64::midpoint(at(first), at(last));
        if (along - want).abs() > 1e-3 {
            said.push(format!("samples {first}..={last} at {along:.4} for {want:.4}"));
        }
    }
    said
}

/// A window that follows the live edge, zoomed in, draws every sample of a 20 ms series and of a 1 kHz series at its
/// true place in every frame: a slow lane moves with the window exactly as a fast one does.
#[test]
fn a_followed_live_run_draws_each_sample_at_its_place() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let mut run = Run::new(&h);
    (run.coarse.open, run.fine.open) = (true, true);
    run.frame(&mut h, "start", 0, |_| {});
    settle(&mut h, 8);
    h.state_mut().view.transport_mut().set_follow_place(0.9).expect("a place");
    h.state_mut().view.set_following(true).expect("follow");
    let follow = |run: &mut Run, h: &mut Harness<'_, State>, what: &'static str, by: i64| {
        let edge = Tick(run.edge.0 + by);
        run.frame(h, what, by, |s| s.view.follow_to(edge).expect("follow"));
    };
    follow(&mut run, &mut h, "start", 2_000_000_000);
    let vp = viewport(&h, run.coarse.live.track);
    // zoomed in: the 20 ms series a line through its samples, the 1 kHz one about a sample a point
    for _ in 0..40 {
        if h.state().view.window().span().get() <= 0.6 {
            break;
        }
        h.state_mut().view.zoom_about_px(vp.len_px() * 0.9, 1.25, vp).expect("zoom");
        follow(&mut run, &mut h, "zoom", FRAME_NS);
    }
    assert!(
        h.state().view.window().span().get() <= 0.6,
        "zoomed in to {} s",
        h.state().view.window().span().get()
    );
    let mut wrong = Vec::new();
    let frames = std::iter::repeat_n(("playing", FRAME_NS), 30).chain([("stepping", STEP_NS), ("paused", 0)].into_iter().cycle().take(10));
    for (k, (what, by)) in frames.enumerate() {
        follow(&mut run, &mut h, what, by);
        for (lane, series) in [("20 ms series", &run.coarse), ("1 kHz series", &run.fine)] {
            let said = misplaced(&h, series.live.track, series.period);
            if let Some(first) = said.first() {
                wrong.push(format!("frame {k} ({what}), {lane}: {} vertices off, first: {first}", said.len()));
            }
        }
    }
    assert!(wrong.is_empty(), "{} lanes drew samples off their place:\n{}", wrong.len(), wrong.join("\n"));
    let Run { coarse, fine, events, .. } = run;
    coarse.live.close().expect("close");
    fine.live.close().expect("close");
    events.close().expect("close");
}

/// A zoomed-out events lane of a run that grows between frames, its writer ahead of the edge it says: each frame draws
/// the items up to the edge and none past it. Zoomed out, the store's segments are whole leaf blocks of 2048 items,
/// and the layer held to the frame's edge ends inside one.
#[test]
fn a_zoomed_out_run_growing_between_frames_draws_its_items_to_the_edge() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let mut events = h.state().sample.live("grow.events").expect("live run");
    let track = events.track;
    let span = eventfull_time::TickSpan::new(Tick(0), Tick(10_000_000_000_000)).expect("ordered");
    let (mut items, mut wrong) = (0_i64, Vec::new());
    for frame in 0..8 {
        // 4 s more a frame, the edge said 1.5 s behind the newest item
        events.push(4_000).expect("push");
        items += 4_000;
        let edge = (items - 1) * ITEM_NS - 1_500_000_000;
        events.cover_to(Tick(edge));
        h.state_mut().view.fit(span).expect("zoomed out");
        h.step();
        crate::glided(&mut h, |s| &s.view);
        let s = h.state();
        let Some(Body::Events(l)) = s.timeline.as_ref().and_then(|t| t.body(track)) else {
            wrong.push(format!("frame {frame}: no events lane laid out"));
            continue;
        };
        let drawn: u64 = l.marks.iter().take(l.errors_from).map(|m| m.count).sum();
        let want = u64::try_from(edge / ITEM_NS + 1).expect("a count");
        if drawn != want {
            wrong.push(format!("frame {frame}: {drawn} items drawn, {want} up to the edge"));
        }
    }
    assert!(wrong.is_empty(), "{} frames drew other items:\n{}", wrong.len(), wrong.join("\n"));
    events.close().expect("close");
}
