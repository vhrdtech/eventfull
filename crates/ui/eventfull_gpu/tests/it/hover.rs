//! The hover's veil drawn by [GpuLanes] in a lane in rows (TL-199, TL-206), read back in pixels: zoomed in, an item
//! picked alone lights its own glyph and nothing beside it, across or along; zoomed out, the beam lights a cluster.
//! The pointer is real: kittest moves it, the timeline picks what it points at and draws the lane in that focus.

use std::time::Duration;

use egui::{Color32, Pos2, Rect, pos2, vec2};
use egui_kittest::Harness;
use eventfull_core::TrackId;
use eventfull_gpu::GpuLanes;
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::{self, Motion, Theme};
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::events::{EventLane, Focus, Glyph, Mark};
use eventfull_view::{LayoutOwned, ViewState, Window};

use crate::gpu_harness;

const SIZE: [f32; 2] = [1200.0, 700.0];
/// The pieces' run.
const RUN_NS: i64 = 3_600_000_000_000;
/// How far past the item's glyph the test looks for the glyphs beside it, in points: past the room the veil once
/// left on each side.
const NEAR_PX: f32 = 10.0;
/// The pointer's arrow, as the harness draws it, from its tip down and right, in points.
const ARROW_PX: f32 = 18.0;
/// A pixel this far from its colour without the hover, in any channel, is veiled.
const VEILED_MIN: u8 = 8;

struct State {
    sample: SampleStore,
    timeline: Option<Timeline>,
    lanes: Option<GpuLanes>,
    view: ViewState,
    layout: LayoutOwned,
}

/// The pieces' store in a timeline drawn by [GpuLanes], its view on `start_s` and `span_s`; its packed track. The hover
/// card waits past every test: it would cover the pixels read.
fn harness((start_s, span_s): (f64, f64)) -> (Harness<'static, State>, TrackId) {
    let sample = SampleStore::with_pieces(3).expect("sample store");
    let packed = sample.more[1];
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("window");
    let state = State {
        sample,
        timeline: None,
        lanes: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("hover"),
    };
    let (builder, render_state) = gpu_harness();
    let theme = Theme {
        motion: Motion { card_rest: Duration::from_hours(1), ..Motion::DEFAULT },
        ..Theme::LIGHT
    };
    let h = builder.with_size(vec2(SIZE[0], SIZE[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !theme::install_fonts(ui.ctx()) {
                return;
            }
            let lanes = s
                .lanes
                .get_or_insert_with(|| GpuLanes::new(ui.ctx(), Some(&render_state)).expect("a wgpu render state"));
            let timeline = s
                .timeline
                .get_or_insert_with(|| Timeline::new(std::sync::Arc::clone(&s.sample.store), ui.ctx(), &s.view));
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(SIZE[0], SIZE[1]));
            let frame = Frame {
                title: "hover",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(RUN_NS)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, Some(lanes)).expect("a frame");
        },
        state,
    );
    (h, packed)
}

/// Steps until `done` holds.
fn until(h: &mut Harness<'_, State>, what: &str, done: impl Fn(&State) -> bool) {
    for _ in 0..100 {
        h.step();
        if done(h.state()) {
            return;
        }
    }
    panic!("{what}: not after 100 frames");
}

fn lane(s: &State, track: TrackId) -> Option<&EventLane> {
    match s.timeline.as_ref()?.body(track)? {
        Body::Events(lane) => Some(lane),
        _ => None,
    }
}

/// Steps until the timeline settled with `track`'s lane laid out in rows, and a frame more so its body is drawn.
fn in_rows(h: &mut Harness<'_, State>, track: TrackId) -> EventLane {
    until(h, "the lane in rows", |s| {
        s.timeline.as_ref().is_some_and(Timeline::settled) && lane(s, track).is_some_and(|l| l.rows.len() > 2)
    });
    h.step();
    lane(h.state(), track).expect("laid out").clone()
}

/// The marks of `lane` drawn in a row that is not folded.
fn open(lane: &EventLane) -> impl Iterator<Item = &Mark> {
    let marks = lane.marks.get(..lane.errors_from).unwrap_or_default();
    marks.iter().filter(|m| lane.rows.get(usize::from(m.row)).is_some_and(|r| !r.folded()))
}

/// Where `m` is drawn on screen in its own row of `lane`, time across: its band along its stretch. A histogram's band
/// runs on past its row to the lane's foot.
fn on_screen(body: Rect, lane: &EventLane, m: &Mark) -> Rect {
    let row = lane.rows.get(usize::from(m.row)).map_or(m.band, |r| r.across);
    let (c0, c1) = (m.band.0.max(row.0), m.band.1.min(row.1));
    #[expect(clippy::cast_possible_truncation, reason = "points on screen")]
    let (a0, a1, c0, c1) = (m.along0 as f32, m.along1 as f32, c0 as f32, c1 as f32);
    Rect::from_min_max(body.min + vec2(a0, c0), body.min + vec2(a1, c1))
}

/// The glyphs of `lane` beside `m` within [NEAR_PX], with how much of each lies there: the item picked alone must
/// leave every one of them veiled.
fn beside(body: Rect, lane: &EventLane, m: &Mark) -> Vec<(Mark, Rect)> {
    let near = on_screen(body, lane, m).expand(NEAR_PX);
    let at = on_screen(body, lane, m);
    open(lane)
        .filter(|n| n.ordinals != m.ordinals && matches!(n.glyph, Glyph::Span | Glyph::Group(_)))
        .map(|n| (n.clone(), on_screen(body, lane, n).shrink(1.0).intersect(near)))
        .filter(|(_, r)| r.is_positive() && !r.intersects(at))
        .collect()
}

/// An item alone in `lane` with glyphs beside it in the rows above and below and in its own row, long enough to pick.
fn hemmed(body: Rect, lane: &EventLane) -> Mark {
    open(lane)
        .filter(|m| m.count == 1 && matches!(m.glyph, Glyph::Span) && m.along1 - m.along0 >= 24.0)
        .filter(|m| m.row > 0 && lane.rows.get(usize::from(m.row) + 1).is_some_and(|r| !r.folded()))
        .find(|m| {
            let near = beside(body, lane, m);
            let above = near.iter().any(|(n, _)| n.row + 1 == m.row);
            let below = near.iter().any(|(n, _)| n.row == m.row + 1);
            let along = near.iter().any(|(n, _)| n.row == m.row);
            above && below && along
        })
        .cloned()
        .expect("an item with glyphs beside it across and along")
}

/// The frame rendered, its pixels by point.
struct Shot {
    img: image::RgbaImage,
    ppp: f32,
}

impl Shot {
    fn of(h: &mut Harness<'_, State>) -> Self {
        let ppp = h.ctx.pixels_per_point();
        Self {
            img: h.render().expect("render with wgpu (software renderer is fine)"),
            ppp,
        }
    }

    /// Each pixel inside `r`, by its position in points.
    fn pixels(&self, r: Rect) -> impl Iterator<Item = (Pos2, Color32)> + '_ {
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a rect on screen")]
        let span = |a: f32, b: f32| (a * self.ppp).ceil() as u32..(b * self.ppp).floor() as u32;
        let ys = span(r.min.y, r.max.y);
        span(r.min.x, r.max.x).flat_map(move |x| {
            ys.clone().map(move |y| {
                let [r, g, b, a] = self.img.get_pixel(x, y).0;
                #[expect(clippy::cast_precision_loss, reason = "pixels on screen")]
                let at = pos2(x as f32 / self.ppp, y as f32 / self.ppp);
                (at, Color32::from_rgba_unmultiplied(r, g, b, a))
            })
        })
    }
}

/// Whether `q` is clear of what the pointer at `p` draws itself: the harness' arrow and the timeline's line at the
/// pointer's time.
fn clear_of_pointer(p: Pos2, q: Pos2) -> bool {
    let arrow = Rect::from_min_max(p - vec2(3.0, 3.0), p + vec2(ARROW_PX, ARROW_PX + 4.0));
    (q.x - p.x).abs() > 2.0 && !arrow.contains(q)
}

/// How far apart two colours are: the largest difference in a channel.
fn apart(a: Color32, b: Color32) -> u8 {
    let [ar, ag, ab, _] = a.to_array();
    let [br, bg, bb, _] = b.to_array();
    ar.abs_diff(br).max(ag.abs_diff(bg)).max(ab.abs_diff(bb))
}

/// The pointer at `p`, once the timeline picked what it points at in `track` and dimmed the lane around it in full
/// (TL-206): the items it picked.
fn point(h: &mut Harness<'_, State>, track: TrackId, p: Pos2) -> core::ops::Range<u64> {
    h.hover_at(p);
    until(h, "the item under the pointer", |s| {
        s.timeline.as_ref().and_then(|t| t.hovered()).is_some_and(|(t, ..)| t == LaneTrack::of(track))
    });
    let m = Motion::DEFAULT;
    h.run_steps(usize::try_from((m.dim_settle + m.dim_ease).as_millis() * 60 / 1000).expect("a short motion") + 3);
    let (_, ordinals, _) = h.state().timeline.as_ref().and_then(|t| t.hovered()).expect("hovered");
    ordinals
}

/// Zoomed in, the pointer on an item hemmed in by others lights that item alone: every pixel of the glyphs beside it,
/// in the rows above and below and before and after it in its row, is veiled, and its own glyph is not.
#[test]
fn zoomed_in_the_hover_lights_its_item_and_nothing_beside_it() {
    let (mut h, packed) = harness((0.0, 60.0));
    let lane = in_rows(&mut h, packed);
    let body = h.state().timeline.as_ref().and_then(|t| t.lane_rect(packed)).expect("the lane on screen");
    let m = hemmed(body, &lane);
    let plain = Shot::of(&mut h);
    let at = on_screen(body, &lane, &m);
    // off the middle, clear of the labels' text
    let p = pos2(at.left() + 4.0, at.center().y);
    assert_eq!(point(&mut h, packed, p), m.ordinals, "the item under the pointer");
    let lit = Shot::of(&mut h);
    let away = |q: Pos2| clear_of_pointer(p, q);
    for (n, near) in beside(body, &lane, &m) {
        let lit_px: Vec<Pos2> = plain
            .pixels(near)
            .zip(lit.pixels(near))
            .filter(|((q, before), (_, after))| away(*q) && apart(*before, *after) < VEILED_MIN)
            .map(|((q, _), _)| q)
            .collect();
        assert!(
            lit_px.is_empty(),
            "row {}'s item {:?} lit beside row {}'s item {:?}, at {:?}",
            n.row,
            n.ordinals,
            m.row,
            m.ordinals,
            lit_px.first()
        );
    }
    let veiled = plain
        .pixels(at.shrink(1.0))
        .zip(lit.pixels(at.shrink(1.0)))
        .filter(|((q, before), (_, after))| away(*q) && apart(*before, *after) >= VEILED_MIN)
        .count();
    assert_eq!(veiled, 0, "the item's own glyph is not veiled");
}

/// Zoomed out, the pointer on a cluster of items shows the beam: it picks every item of the cluster, and every glyph
/// holding one of them stays lit, in its row and in the others.
#[test]
fn zoomed_out_the_beam_lights_a_cluster() {
    let (mut h, packed) = harness((0.0, 600.0));
    let lane = in_rows(&mut h, packed);
    let body = h.state().timeline.as_ref().and_then(|t| t.lane_rect(packed)).expect("the lane on screen");
    let m = open(&lane)
        .find(|m| m.count > 1 && m.along1 - m.along0 >= 8.0 && m.band.1 - m.band.0 >= 4.0)
        .cloned()
        .expect("a cluster in an open row");
    let plain = Shot::of(&mut h);
    let at = on_screen(body, &lane, &m);
    let p = at.center();
    let ordinals = point(&mut h, packed, p);
    assert_eq!(ordinals, m.ordinals, "every item of the cluster");
    let lit = Shot::of(&mut h);
    let away = |q: Pos2| clear_of_pointer(p, q);
    let changed = |r: Rect| {
        plain
            .pixels(r)
            .zip(lit.pixels(r))
            .filter(|((q, before), (_, after))| away(*q) && apart(*before, *after) >= VEILED_MIN)
            .count()
    };
    // of a wide cluster the part at the pointer, else all of it (TL-55)
    let torch = lane.torch((f64::from(p.x - body.min.x), f64::from(p.y - body.min.y)), 24.0);
    #[expect(clippy::cast_possible_truncation, reason = "points on screen")]
    let held = torch.map_or(body, |(from, to)| {
        Rect::from_x_y_ranges(body.min.x + from as f32 + 1.0..=body.min.x + to as f32 - 1.0, body.y_range())
    });
    let beam = Focus::beam(&ordinals);
    let lit_marks: Vec<&Mark> = open(&lane).filter(|n| beam.lights(&n.ordinals)).collect();
    assert!(lit_marks.len() > 1, "the beam lights every glyph holding an item of the cluster");
    for n in lit_marks {
        let r = on_screen(body, &lane, n).shrink(1.0).intersect(held);
        assert_eq!(changed(r), 0, "row {}'s glyph {:?} in the beam is lit", n.row, n.ordinals);
    }
}
