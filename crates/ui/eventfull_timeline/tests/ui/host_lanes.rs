//! A view lane of the host's own items (TL-213), laid out by eventfull's event layout and drawn through the surface
//! provider: each item keeps the row its host gave it while time zooms in and out, pointing answers the host's ids,
//! and the head's card carries what the view adds (TL-214).

use std::sync::{Arc, Mutex};

use egui::{Pos2, Ui, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::lane_view::{LaneView, ViewAt, ViewCx, ViewHit, ViewPlace};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::Timeline;
use eventfull_view::events::{CountScale, EventLane, FlagTable, Focus, GroupGlyph, HostEvents, HostItem, HostLaneInput, HostRows};
use eventfull_view::{Orientation, Texts, ViewState, Window};

use crate::widget::{State, bodies_of, harness, settle, until};

/// The view's id.
const ID: &str = "test.pieces";
/// The rows' heads, in order across: the host's order, not the order the window first meets them.
const HEADS: [&str; 3] = ["chat", "game", "cam"];
/// Items over the run: one every 10 ms, 5 ms long.
const ITEMS: u64 = 200;
const STEP_NS: i64 = 10_000_000;
/// What the head's card adds under the lane's name.
const TIP: &str = "One row per piece: chat, game, cam";

/// The row the host gives item `id`: the window meets "cam" first, then "chat".
fn row_of(id: u64) -> u16 {
    [2, 0, 1, 0, 2].get(usize::try_from(id % 5).expect("small")).copied().expect("five")
}

/// Each item's row as the last frame drew it: the host's id, the mark's row and its band across from the lane's top.
type Drawn = Arc<Mutex<Vec<(u64, u16, (f64, f64))>>>;

/// The host's pieces, each in the row of its key.
struct Pieces {
    host: HostEvents,
    focus: Option<Focus>,
    drawn: Drawn,
}

impl Pieces {
    fn new(drawn: Drawn) -> Self {
        let mut host = HostEvents::new(eventfull_samples::ns_clock().expect("a clock"));
        let items = (0..ITEMS).map(|id| {
            let start = Tick(i64::try_from(id).expect("small") * STEP_NS);
            HostItem {
                start,
                end: Tick(start.0 + STEP_NS / 2),
                flags: 0,
                id: 7000 + id,
                row: row_of(id),
            }
        });
        host.set(1, HostRows::Given(HEADS.map(str::to_owned).to_vec()), items).expect("the items held");
        Self { host, focus: None, drawn }
    }
}

impl LaneView for Pieces {
    fn name(&self) -> &'static str {
        "Pieces"
    }

    fn place(&self) -> ViewPlace {
        ViewPlace { pinned: true, ..ViewPlace::default() }
    }

    fn across_px(&self, _theme: &Theme, _o: Orientation) -> f32 {
        72.0
    }

    fn rows(&self) -> u16 {
        self.host.rows()
    }

    fn paint(&mut self, _ui: &mut Ui, cx: &ViewCx<'_>, _view: &mut ViewState) {
        let flags = FlagTable::default();
        let width = |t: &str| t.chars().count() as f64 * 6.0;
        let look = |id: u64, _: u32, out: &mut Texts| out.list_str(&format!("p{id}"));
        let across = match cx.orientation {
            Orientation::Horizontal => cx.rect.height(),
            Orientation::Vertical => cx.rect.width(),
        };
        let input = HostLaneInput {
            axis: cx.axis,
            orientation: cx.orientation,
            across_px: f64::from(across),
            flags: &flags,
            glyph: GroupGlyph::default(),
            scale: CountScale::default(),
            labels: true,
            width: &width,
            line_px: 12.0,
            look: &look,
            rows_max: cx.rows.max(1),
            rows_open: true,
        };
        self.host.layout(&input).expect("a lane");
        let lane = self.host.lane();
        let mut drawn = self.drawn.lock().expect("not poisoned");
        drawn.clear();
        for m in &lane.marks {
            drawn.extend(self.host.ids(m.ordinals.clone()).iter().map(|id| (*id, m.row, m.band)));
        }
        self.focus = cx.pointer.and_then(|p| self.host.pointed((f64::from(p.along), f64::from(p.across)), 1.0));
    }

    fn events(&self) -> Option<(&EventLane, Option<Focus>)> {
        Some((self.host.lane(), self.focus))
    }

    fn hit(&self, _cx: &ViewCx<'_>, at: ViewAt) -> Option<ViewHit> {
        let ids = self.host.ids_at((f64::from(at.along), f64::from(at.across)), 1.0);
        let (first, last) = (ids.first()?, ids.last()?);
        let tick = |id: u64| Tick(i64::try_from(id - 7000).expect("small") * STEP_NS);
        Some(ViewHit {
            span: TickSpan::new(tick(*first), Tick(tick(*last).0 + STEP_NS / 2)),
            items: Vec::new(),
            title: format!("piece {first}"),
            lines: vec![format!("{} items", ids.len())],
        })
    }

    fn head_tip(&self, ui: &mut Ui, _theme: &Theme) {
        ui.label(TIP);
    }
}

fn timeline<'h>(h: &'h Harness<'_, State>) -> &'h Timeline {
    h.state().timeline.as_ref().expect("shown once")
}

fn with_pieces(seed: u64) -> (Harness<'static, State>, Drawn) {
    let mut h = harness(seed);
    settle(&mut h, 8);
    let drawn = Drawn::default();
    h.state_mut()
        .timeline
        .as_mut()
        .expect("timeline")
        .set_view(ID, Some(Box::new(Pieces::new(Arc::clone(&drawn)))));
    settle(&mut h, 8);
    (h, drawn)
}

/// Shows `span_s` seconds from `start_s`.
fn show(h: &mut Harness<'_, State>, (start_s, span_s): (f64, f64)) {
    let clock = h.state().view.clock().key();
    let w = Window::new(AxisAnchor::new(clock, Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("a window");
    h.state_mut().view.set_window(w).expect("shown");
    settle(h, 8);
}

/// The point on the lane at `t` nanoseconds, across the middle of the band item `id` was drawn in.
fn at(h: &Harness<'_, State>, t: i64, (drawn, id): (&Drawn, u64)) -> Pos2 {
    let r = timeline(h).view_lane_rect(ID).expect("the lane on screen");
    let w = h.state().view.window();
    let share = (t as f64 / 1e9 - w.start().get()) / w.span().get();
    let band = drawn.lock().expect("not poisoned").iter().find(|d| d.0 == id).map(|d| d.2).expect("the item drawn");
    pos2(r.left() + r.width() * share as f32, r.top() + f64::midpoint(band.0, band.1) as f32)
}

/// Each item keeps its host's row at every zoom: zoomed out, the window's first item is a "cam" one, and the rows
/// stay in the host's order all the same.
#[test]
fn each_item_keeps_its_row_while_time_zooms() {
    let (mut h, drawn) = with_pieces(71);
    let mut seen = std::collections::BTreeSet::new();
    for window in [(0.0, 2.0), (0.4, 0.1), (1.3, 0.02), (0.0, 2.0), (0.7, 0.3), (1.95, 0.05)] {
        show(&mut h, window);
        let rows = drawn.lock().expect("not poisoned").clone();
        assert!(!rows.is_empty(), "{window:?}: items drawn");
        for (id, row, _) in rows {
            assert_eq!(row, row_of(id - 7000), "{window:?}: item {id} in its host's row");
            seen.insert(id);
        }
    }
    assert_eq!(seen.len() as u64, ITEMS, "zoomed out, every item is drawn");
    let bodies = bodies_of(&h, &[TrackId(0)]);
    assert_eq!(bodies.len(), 1, "the lane's body goes to the surface provider: {bodies:?}");
}

/// The pointer on an item shows the host's card of it; a click selects its span.
#[test]
fn pointing_at_an_item_answers_the_hosts_id() {
    let (mut h, drawn) = with_pieces(72);
    show(&mut h, (0.0, 0.1));
    // item 3, 30 ms in, in the "chat" row
    let p = at(&h, 3 * STEP_NS + STEP_NS / 4, (&drawn, 7003));
    h.hover_at(p);
    until(&mut h, "the card", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
    h.get_by_label("piece 7003");
}

/// The pointer resting on the lane's head shows its name and what the view adds.
#[test]
fn the_heads_card_carries_the_views_tip() {
    let (mut h, _) = with_pieces(73);
    let head = timeline(&h).view_head_rect(ID).expect("the head");
    h.hover_at(head.center());
    h.run_steps(40);
    assert!(h.query_by_label(TIP).is_some(), "the view's tip on the head's card");
}
