//! A live run followed by a playing view, drawn frame by frame, holds still but for its data (TL-330): the lane heads'
//! texts and widths, the ruler's label step, and the labels of the items by the live edge.

use std::collections::BTreeMap;

use egui::{Rect, Shape};
use egui_kittest::Harness;
use eventfull_core::TrackId;
use eventfull_samples::store::{LiveSample, LiveSeries};
use eventfull_store::SeriesChain;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, Ticks};
use eventfull_timeline::surface::Body;
use eventfull_view::{Orientation, Window};
use eventfull_view::{PlaySource, Speed};

use crate::widget::{State, harness, settle};

/// Frames a live run takes until follow holds its window: the theme's glide and a little.
pub(crate) const SETTLE_FRAMES: usize = 24;
/// A 60 Hz frame, in ticks of the host clock.
const FRAME_NS: i64 = 16_666_667;
/// Ticks between two items, over and over: messages of several periods on one bus.
const GAPS_NS: [i64; 7] = [3_000_000, 400_000, 41_000_000, 7_000_000, 90_000_000, 1_000_000, 23_000_000];
/// The live series' period.
const PERIOD_NS: i64 = 1_000_000;
/// The followed window.
const SPAN_S: f64 = 0.4;
/// A lane whose head has one line: it writes its value at the cursor.
const LOW_PX: u16 = 26;

/// A bus and a series being recorded, the playhead on their live edge.
pub(crate) struct Live {
    pub(crate) bus: LiveSample,
    series: LiveSeries,
    samples: usize,
    items: usize,
    next: i64,
    /// The bus's newest item.
    last: Tick,
    edge: Tick,
}

impl Live {
    pub(crate) fn new(h: &mut Harness<'_, State>) -> Self {
        Self::over(h, SPAN_S)
    }

    /// The live run followed in a window of `span_s` seconds.
    pub(crate) fn over(h: &mut Harness<'_, State>, span_s: f64) -> Self {
        let sample = &h.state().sample;
        let bus = sample.live("live.bus").expect("live run");
        let series = sample.live_series_every("live.level", SeriesChain::Shared, Ticks(PERIOD_NS)).expect("live run");
        let mut live = Self {
            bus,
            series,
            samples: 0,
            items: 0,
            next: 0,
            last: Tick(0),
            edge: Tick(0),
        };
        live.write(1_000_000_000);
        for t in [live.bus.track, live.series.track] {
            h.state_mut().layout.lane_mut(t).set_size_px(Orientation::Horizontal, Some(LOW_PX));
        }
        settle(h, 8);
        let s = h.state_mut();
        let anchor = AxisAnchor::new(s.view.clock().key(), Tick(0));
        s.view
            .set_window(Window::new(anchor, FloatSecs::of(1.0 - span_s), FloatSecs::of(span_s)).expect("a window"))
            .expect("shown");
        let t = s.view.transport_mut();
        t.set_source(PlaySource::Host);
        t.set_follow_place(0.9).expect("a place");
        t.play(Speed::FORWARD);
        s.view.set_following(true).expect("follow");
        live
    }

    /// Writes both runs `by` further.
    fn write(&mut self, by: i64) {
        self.edge = Tick(self.edge.0 + by);
        while self.next <= self.edge.0 {
            self.last = Tick(self.next);
            self.bus.push_at(self.last).expect("push");
            self.next += GAPS_NS[self.items % GAPS_NS.len()];
            self.items += 1;
        }
        let due = usize::try_from(self.edge.0 / PERIOD_NS + 1).expect("a count");
        self.series.push(due - self.samples).expect("push");
        self.samples = due;
        self.bus.cover_to(self.edge);
        self.series.cover_to(self.edge);
    }

    /// One frame of the live run: written on, the playhead at its edge, drawn once.
    pub(crate) fn frame(&mut self, h: &mut Harness<'_, State>) {
        self.write(FRAME_NS);
        h.state_mut().view.drive(self.edge).expect("the playhead at the edge");
        h.step();
    }

    pub(crate) fn close(self) {
        self.bus.close().expect("close");
        self.series.close().expect("close");
    }
}

/// A text painted: its place, its size, both in tenths of a point, and what it says.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Said {
    pub(crate) at: [i32; 2],
    pub(crate) size: [i32; 2],
    pub(crate) text: String,
}

/// The texts the last frame painted in `within`, in order.
pub(crate) fn said(h: &Harness<'_, State>, within: Rect) -> Vec<Said> {
    fn walk(s: &Shape, within: Rect, out: &mut Vec<Said>) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, within, out)),
            Shape::Text(t) if within.contains(t.pos + t.galley.size() / 2.0) => {
                let whole = |v: egui::Vec2| [v.x, v.y].map(|x| (x * 10.0).round() as i32);
                out.push(Said {
                    at: whole(t.pos.to_vec2()),
                    size: whole(t.galley.size()),
                    text: t.galley.text().to_owned(),
                });
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    h.output().shapes.iter().for_each(|c| walk(&c.shape, within.intersect(c.clip_rect), &mut out));
    out
}

pub(crate) fn head(h: &Harness<'_, State>, track: TrackId) -> Vec<Said> {
    let rect = h.state().timeline.as_ref().and_then(|t| t.head_rect(track)).expect("the lane's head on screen");
    said(h, rect)
}

/// The heads of the lanes of a live run say the same at the same places in every frame: a bus's without the count
/// under the playhead, which rides from item to item, a series' value at one width. Paused, the count is back.
#[test]
fn a_live_run_s_heads_hold_still() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let mut live = Live::new(&mut h);
    for _ in 0..SETTLE_FRAMES {
        live.frame(&mut h);
    }
    let (bus, series) = (live.bus.track, live.series.track);
    let places = |h: &Harness<'_, State>| head(h, series).into_iter().map(|s| (s.at, s.size)).collect::<Vec<_>>();
    let (bus_said, series_at) = (head(&h, bus), places(&h));
    assert!(series_at.len() >= 2, "the series' name and value: {:?}", head(&h, series));
    let mut moved = Vec::new();
    for k in 0..90 {
        live.frame(&mut h);
        if head(&h, bus) != bus_said {
            moved.push(format!("frame {k}: the bus's head says {:?} for {bus_said:?}", head(&h, bus)));
        }
        if places(&h) != series_at {
            moved.push(format!("frame {k}: the series' head {:?} for {series_at:?}", head(&h, series)));
        }
    }
    assert!(moved.is_empty(), "{} frames moved a head:\n{}", moved.len(), moved.join("\n"));
    let s = h.state_mut();
    s.view.transport_mut().pause();
    s.view.set_cursor(Some(live.last));
    h.step();
    let texts: Vec<_> = head(&h, bus).into_iter().map(|s| s.text).collect();
    assert_eq!(texts.len(), bus_said.len() + 1, "standing, the head counts the items at the cursor: {texts:?}");
    assert!(texts.iter().any(|t| t.ends_with("item") || t.ends_with("items")), "in items: {texts:?}");
    live.close();
}

/// An item's label by the live edge appears once, inside the time written, and stays as it is until it leaves the
/// window; and the ruler keeps its label step.
#[test]
fn a_live_run_s_labels_and_ruler_step_hold() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let mut live = Live::new(&mut h);
    for _ in 0..SETTLE_FRAMES {
        live.frame(&mut h);
    }
    let mut shown: BTreeMap<u64, String> = BTreeMap::new();
    let mut said = Vec::new();
    let step = |h: &Harness<'_, State>| h.state().wall_level;
    let first = step(&h);
    assert!(first.is_some(), "the ruler labels a step");
    for k in 0..90 {
        live.frame(&mut h);
        if step(&h) != first {
            said.push(format!("frame {k}: the ruler steps by {:?} for {first:?}", step(&h)));
        }
        let s = h.state();
        let t = s.timeline.as_ref().expect("a timeline");
        let Some(Body::Events(l)) = t.body(live.bus.track) else {
            panic!("no events lane laid out")
        };
        let edge = f64::from(t.lane_rect(live.bus.track).expect("the lane").width()) * 0.9;
        let now: BTreeMap<u64, String> = l.labels.iter().map(|x| (x.ordinals.start, l.text(x).to_owned())).collect();
        for x in l.labels.iter().filter(|x| x.reach.1 > edge + 1.0) {
            said.push(format!("frame {k}: {:?} reaches {} past the edge at {edge}", l.text(x), x.reach.1));
        }
        // an item whose glyph is still in the window
        let from = l.marks.iter().filter(|m| m.along0 > 0.0).map(|m| m.ordinals.start).min().unwrap_or(0);
        for (o, text) in shown.iter().filter(|(o, _)| **o >= from) {
            if now.get(o) != Some(text) {
                said.push(format!("frame {k}: item {o} said {text:?}, now {:?}", now.get(o)));
            }
        }
        shown.extend(now);
    }
    assert!(shown.len() > 10, "labelled items: {shown:?}");
    assert!(said.is_empty(), "{} changes:\n{}", said.len(), said.join("\n"));
    live.close();
}
