//! What lies under an area of the timeline as last drawn (TL-364): the time, and per lane its items and values.

use core::ops::Range;

use egui::{Rect, pos2, vec2};
use eventfull_core::Tick;
use eventfull_store::LaneTrack;
use eventfull_time::Rounding;
use eventfull_view::events::EventLane;
use eventfull_view::icons::IconLane;
use eventfull_view::packets::{PacketLane, ROW_PX};
use eventfull_view::series::{Lane, SeriesLane};
use eventfull_view::{Orientation, Sweep, TimeAxis, Viewport};

use super::Timeline;
use crate::lane::layout::LaneBody;

/// How many items of one track [Timeline::under_area] tells, the first along time; [UnderTrack::left_out] counts the rest.
pub const UNDER_ITEMS_MAX: usize = 64;

/// What lay under an area of a timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct Under {
    /// The first and the last tick of the area on the view's clock. An area over the write point of a sweep (TL-197)
    /// holds the window's both ends, so it answers the time from one to the other.
    pub time: Option<(Tick, Tick)>,
    /// The tracks whose lanes the area touches, from the first lane on, a lane's own track before those over it.
    pub tracks: Vec<UnderTrack>,
}

/// One track under an area.
#[derive(Debug, Clone, PartialEq)]
pub struct UnderTrack {
    /// The track; for the graph of a number of its items (TRK-9) the one that holds them.
    pub track: LaneTrack,
    /// The track whose lane it is drawn in: its own, or the host of an overlay lane.
    pub lane: LaneTrack,
    /// Whether the area touches the lane's body, not only its head.
    pub body: bool,
    /// The items whose glyphs it touches, at most [UNDER_ITEMS_MAX].
    pub items: Vec<UnderItem>,
    /// Glyphs it touches past those.
    pub left_out: usize,
    /// What each channel drawn there holds.
    pub values: Vec<UnderValues>,
    /// The values at the edges across of the part of the area in the lane, on its value axis, the lower first; None in
    /// a lane without one.
    pub scale: Option<(f64, f64)>,
}

/// One glyph under an area: an item, or several drawn as one.
#[derive(Debug, Clone, PartialEq)]
pub struct UnderItem {
    /// The ordinals of its items in the track; None for an icon, which stands for a time.
    pub ordinals: Option<Range<u64>>,
    /// How many items it stands for.
    pub count: u64,
    /// Its first item's start, on the track's clock.
    pub start: Tick,
    /// Its items' latest end, on the track's clock.
    pub end: Tick,
    /// The text drawn for it; empty where there was no room for one.
    pub text: String,
}

/// What a channel holds in the time of an area.
#[derive(Debug, Clone, PartialEq)]
pub struct UnderValues {
    /// The channel's index.
    pub channel: usize,
    /// The name of its row, in a lane of rows.
    pub name: Option<String>,
    /// The lowest value, in the track's unit; a bit is 0 or 1.
    pub low: f64,
    /// The highest.
    pub high: f64,
    /// The value it starts with: of samples drawn as one column, their mean.
    pub first: f64,
    /// The value it ends with, likewise.
    pub last: f64,
}

impl UnderValues {
    fn add(&mut self, (low, high): (f64, f64), at: f64) {
        self.low = self.low.min(low);
        self.high = self.high.max(high);
        self.last = at;
    }
}

/// A stretch of an area along the axis, in the lanes' points, and what to add to it for its place on screen.
#[derive(Debug, Clone, Copy)]
struct Stretch {
    from: f64,
    to: f64,
    shift: f64,
}

impl Stretch {
    fn holds(&self, from: f64, to: f64) -> bool {
        from <= self.to && to >= self.from
    }
}

/// An area over one lane's body.
struct Over<'a> {
    stretches: &'a [Stretch],
    /// The area across the lane, in points from the body's edge.
    across: (f64, f64),
    body: Rect,
    orientation: Orientation,
    touches: &'a dyn Fn(Rect) -> bool,
}

impl Over<'_> {
    /// Whether the area touches what is drawn from `along.0` to `along.1` and `across.0` to `across.1` in the lane.
    fn touches(&self, along: (f64, f64), across: (f64, f64)) -> bool {
        across.0 <= self.across.1
            && across.1 >= self.across.0
            && self
                .stretches
                .iter()
                .filter(|s| s.holds(along.0, along.1))
                .any(|s| (self.touches)(self.on_screen((along.0.max(s.from) + s.shift, along.1.min(s.to) + s.shift), across)))
    }

    #[expect(clippy::cast_possible_truncation, reason = "points on screen")]
    fn on_screen(&self, (a0, a1): (f64, f64), (c0, c1): (f64, f64)) -> Rect {
        let (a0, a1, c0, c1) = (a0 as f32, a1 as f32, c0 as f32, c1 as f32);
        let at = self.body.min.to_vec2();
        match self.orientation {
            Orientation::Horizontal => Rect::from_min_max(pos2(a0, c0), pos2(a1, c1)),
            Orientation::Vertical => Rect::from_min_max(pos2(c0, a0), pos2(c1, a1)),
        }
        .translate(at)
    }

    /// Whether the area holds a part of the time from `from` to `to`, wherever it lies across.
    fn in_time(&self, from: f64, to: f64) -> bool {
        self.stretches.iter().any(|s| s.holds(from, to))
    }

    /// The part of the area across the body, in points from its edge; None where the whole thickness counts.
    fn in_body(&self) -> Option<(f64, f64)> {
        let (from, to) = self.across;
        let thick = f64::from(match self.orientation {
            Orientation::Horizontal => self.body.height(),
            Orientation::Vertical => self.body.width(),
        });
        from.is_finite().then(|| (from.max(0.0), to.min(thick)))
    }

    fn in_row(&self, l: &Lane) -> bool {
        l.across0 <= self.across.1 && l.across1 >= self.across.0
    }
}

impl Timeline {
    /// What lies under `area` of the screen as last drawn (TL-364): the time it spans and the tracks it touches, each
    /// with its items, its values and the values at the area's edges. `touches` narrows it to a shape inside `area`:
    /// it says whether the shape touches a glyph's rectangle. Reads nothing from the store: it tells what is drawn.
    pub fn under_area(&self, area: Rect, touches: &dyn Fn(Rect) -> bool) -> Under {
        let axis = self.drawn_axis();
        let stretches = self.stretches(area);
        let time = axis.and_then(|axis| self.time_of(&axis, &stretches));
        let mut tracks = Vec::new();
        for &(lane, body) in &self.bodies {
            let in_body = body.intersects(area) && touches(body);
            if !in_body && !self.head_rect(lane).is_some_and(|h| h.intersects(area) && touches(h)) {
                continue;
            }
            let over = Over {
                stretches: if in_body { &stretches } else { &[] },
                across: self.across(lane, body, area),
                body,
                orientation: self.request.orientation,
                touches,
            };
            let others = self.layers.get(&lane).into_iter().flatten().filter(|(t, drawn)| *drawn && *t != lane).map(|d| d.0);
            tracks.extend(core::iter::once(lane).chain(others).map(|track| self.track_under(track, lane, &over)));
        }
        Under { time, tracks }
    }

    fn track_under(&self, track: LaneTrack, lane: LaneTrack, over: &Over<'_>) -> UnderTrack {
        let mut out = UnderTrack {
            track: self.shown.tracks.track_of(track),
            lane,
            body: !over.stretches.is_empty(),
            items: Vec::new(),
            left_out: 0,
            values: Vec::new(),
            scale: None,
        };
        if !out.body {
            return out;
        }
        match self.shown.lanes.get(&track) {
            Some(LaneBody::Events(l)) => out.events(l, over),
            Some(LaneBody::Packets(l)) => out.packets(l, over),
            Some(LaneBody::Icons(l)) => out.icons(l, over),
            Some(LaneBody::Series(l)) => out.series(l, over),
            Some(LaneBody::Heatmap(_) | LaneBody::Pictures(_) | LaneBody::Clips(_) | LaneBody::Empty | LaneBody::Failed(_)) | None => {}
        }
        out
    }

    /// The axis the lanes were last drawn along; None before the first frame.
    fn drawn_axis(&self) -> Option<TimeAxis> {
        let r = &self.request;
        TimeAxis::new(&r.clock, r.window, Viewport::new(r.along_px)?, &r.idle.0.0, r.idle.1).ok()
    }

    /// The stretches of the lanes' points `area` covers: one, or in a sweep one per part it touches.
    fn stretches(&self, area: Rect) -> Vec<Stretch> {
        let Some(bodies) = self.bodies_rect() else {
            return Vec::new();
        };
        let (from, to) = match self.request.orientation {
            Orientation::Horizontal => (area.left() - bodies.left(), area.right() - bodies.left()),
            Orientation::Vertical => (area.top() - bodies.top(), area.bottom() - bodies.top()),
        };
        let (from, to) = (f64::from(from).max(0.0), f64::from(to).min(self.request.along_px));
        let parts = self.sweep.as_ref().map(Sweep::parts);
        let part = |(p0, p1, shift): (f64, f64, f64)| {
            let (from, to) = (from.max(p0), to.min(p1));
            (from <= to).then_some(Stretch { from: from - shift, to: to - shift, shift })
        };
        match parts {
            Some(parts) => parts
                .iter()
                .filter(|p| !p.is_empty())
                .filter_map(|p| part((p.from_px, p.to_px, p.shift_px)))
                .collect(),
            None => part((0.0, self.request.along_px, 0.0)).into_iter().collect(),
        }
    }

    fn time_of(&self, axis: &TimeAxis, stretches: &[Stretch]) -> Option<(Tick, Tick)> {
        let from = stretches.iter().map(|s| s.from).min_by(f64::total_cmp)?;
        let to = stretches.iter().map(|s| s.to).max_by(f64::total_cmp)?;
        let tick = |along: f64, r| self.request.window.tick_at(&self.request.clock, axis.offset_at(along), r).ok();
        Some((tick(from, Rounding::Floor)?, tick(to, Rounding::Ceil)?))
    }

    /// `area` across `lane`'s body. A lane of icons and data (TL-186) lays its data out in a part of the body, so there
    /// the whole thickness counts.
    fn across(&self, lane: LaneTrack, body: Rect, area: Rect) -> (f64, f64) {
        if self.shown.icon_rows.contains_key(&lane) {
            return (f64::NEG_INFINITY, f64::INFINITY);
        }
        let to = area.translate(vec2(-body.left(), -body.top()));
        let (a, b) = match self.request.orientation {
            Orientation::Horizontal => (to.top(), to.bottom()),
            Orientation::Vertical => (to.left(), to.right()),
        };
        (f64::from(a), f64::from(b))
    }
}

impl UnderTrack {
    fn push(&mut self, item: impl FnOnce() -> UnderItem) {
        if self.items.len() < UNDER_ITEMS_MAX {
            self.items.push(item());
        } else {
            self.left_out += 1;
        }
    }

    fn events(&mut self, lane: &EventLane, over: &Over<'_>) {
        for m in lane.marks.iter().filter(|m| over.touches((m.along0, m.along1), m.band)) {
            self.push(|| UnderItem {
                ordinals: Some(m.ordinals.clone()),
                count: m.count,
                start: m.start,
                end: m.end,
                text: lane
                    .labels
                    .iter()
                    .find(|l| l.ordinals == m.ordinals)
                    .map(|l| lane.text(l).to_owned())
                    .unwrap_or_default(),
            });
        }
    }

    fn packets(&mut self, lane: &PacketLane, over: &Over<'_>) {
        let across = (0.0, lane.across_px);
        // a row's ticks are those of the mark it was made of
        let marks = &lane.events().marks;
        let ticks = |o: &Range<u64>| {
            marks
                .iter()
                .find(|m| m.ordinals.start <= o.start && m.ordinals.end >= o.end)
                .map(|m| (m.start, m.end))
        };
        for r in lane
            .rows
            .iter()
            .filter(|r| over.touches((r.line - ROW_PX / 2.0, r.last_line() + ROW_PX / 2.0), across))
        {
            let ordinals = r.ordinal..r.ordinal + 1;
            let Some((start, end)) = ticks(&ordinals) else { continue };
            self.push(|| UnderItem {
                ordinals: Some(ordinals),
                count: 1,
                start,
                end,
                text: lane.text(r.id).to_owned(),
            });
        }
        for g in lane.groups.iter().filter(|g| over.touches((g.along0, g.along1), across)) {
            let Some((start, end)) = ticks(&g.ordinals) else { continue };
            self.push(|| UnderItem {
                ordinals: Some(g.ordinals.clone()),
                count: g.count,
                start,
                end,
                text: String::new(),
            });
        }
    }

    fn icons(&mut self, lane: &IconLane, over: &Over<'_>) {
        let half = lane.side_px / 2.0;
        for i in lane.icons.iter().filter(|i| over.in_time(i.along - half, i.along + half)) {
            self.push(|| UnderItem {
                ordinals: None,
                count: i.folded + 1,
                start: i.tick,
                end: i.tick,
                text: String::new(),
            });
        }
    }

    fn series(&mut self, lane: &SeriesLane, over: &Over<'_>) {
        self.scale = over.in_body().and_then(|across| lane.values_at(across)).map(|(a, b)| (a.min(b), a.max(b)));
        let row = |at: usize| lane.lanes.get(at).filter(|l| over.in_row(l));
        for e in &lane.envelopes {
            let Some(l) = row(e.lane) else { continue };
            for c in lane.columns_of(e).iter().filter(|c| over.in_time(c.along - 0.5, c.along + 0.5)) {
                self.value((e.channel, lane.name(l)), (c.min, c.max), c.mean);
            }
        }
        for t in &lane.traces {
            let Some(l) = row(t.lane) else { continue };
            let points = lane.points_of(t);
            let mut any = false;
            for p in points.iter().filter(|p| over.in_time(p.along, p.along)) {
                any = true;
                self.value((t.channel, lane.name(l)), (p.value, p.value), p.value);
            }
            if !any {
                // between two samples: the line runs from one to the other
                for (a, b) in points.iter().zip(points.iter().skip(1)).filter(|(a, b)| over.in_time(a.along, b.along)) {
                    self.value((t.channel, lane.name(l)), (a.value, a.value), a.value);
                    self.value((t.channel, lane.name(l)), (b.value, b.value), b.value);
                }
            }
        }
        if lane.digital {
            self.bits(lane, over);
        }
    }

    /// The bits of each row under the area: clear where no run lies, set in one.
    fn bits(&mut self, lane: &SeriesLane, over: &Over<'_>) {
        let (Some(first), Some(last)) = (over.stretches.first(), over.stretches.last()) else {
            return;
        };
        for (at, l) in lane.lanes.iter().enumerate().filter(|(_, l)| over.in_row(l)) {
            let runs = || lane.bits.iter().filter(move |b| b.lane == at);
            let set = |along: f64| f64::from(u8::from(runs().any(|b| along >= b.along0 && along < b.along1)));
            let whole = |s: &Stretch| runs().any(|b| !b.mixed && b.along0 <= s.from && b.along1 >= s.to);
            let any = runs().any(|b| over.in_time(b.along0, b.along1));
            self.values.push(UnderValues {
                channel: l.channels.start,
                name: lane.name(l).map(str::to_owned),
                low: f64::from(u8::from(over.stretches.iter().all(whole))),
                high: f64::from(u8::from(any)),
                first: set(first.from),
                last: set(last.to),
            });
        }
    }

    fn value(&mut self, (channel, name): (usize, Option<&str>), ends: (f64, f64), at: f64) {
        match self.values.iter_mut().find(|v| v.channel == channel) {
            Some(v) => v.add(ends, at),
            None => self.values.push(UnderValues {
                channel,
                name: name.map(str::to_owned),
                low: ends.0,
                high: ends.1,
                first: at,
                last: at,
            }),
        }
    }
}
