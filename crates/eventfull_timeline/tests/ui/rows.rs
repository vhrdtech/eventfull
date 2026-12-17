//! Overlapping items in rows in the widget (TL-199): a lane of overlapping spans grows to its rows and folds the rest,
//! hover takes the row under the pointer, a click on the fold's head opens it, and a keyed decoder names each row.

use egui::{Pos2, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::surface::Body;
use eventfull_view::events::{EventLane, Focus, Glyph, Mark, PICK_MIN_PX_DEFAULT, ROW_PX};
use eventfull_view::{ROWS_SHOWN_DEFAULT, ViewState, Window};

use crate::widget::{State, harness_of, last_focus, settle, state_of, until};

/// The window: the first minute, where every span is a mark of its own.
const WINDOW_S: (f64, f64) = (0.0, 60.0);

/// The harness over the pieces' store, its view on [WINDOW_S]; its keyed and its packed track.
fn pieces() -> (Harness<'static, State>, TrackId, TrackId) {
    pieces_over(WINDOW_S)
}

/// [pieces] with the view on `start_s` and `span_s`.
fn pieces_over((start_s, span_s): (f64, f64)) -> (Harness<'static, State>, TrackId, TrackId) {
    let mut state = state_of(SampleStore::with_pieces(3).expect("sample store"));
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("window");
    state.view = ViewState::new(clock, window).expect("view");
    let [keyed, packed] = [state.sample.more[0], state.sample.more[1]];
    let mut h = harness_of(state);
    settle(&mut h, 8);
    (h, keyed, packed)
}

fn lane(s: &State, track: TrackId) -> Option<&EventLane> {
    match s.timeline.as_ref()?.body(track)? {
        Body::Events(lane) => Some(lane),
        _ => None,
    }
}

/// Steps until `track`'s lane is laid out in `rows` rows.
fn rows_of(h: &mut Harness<'_, State>, track: TrackId, rows: usize) {
    until(h, "the lane in rows", |s| lane(s, track).is_some_and(|l| l.rows.len() == rows));
}

/// The point on screen of `along` points into `track`'s body, in the middle of row `row` across.
fn at(h: &Harness<'_, State>, track: TrackId, (along, row): (f64, usize)) -> Pos2 {
    let s = h.state();
    let body = s.timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("the lane on screen");
    let r = &lane(s, track).expect("laid out").rows[row];
    let across = f64::midpoint(r.across.0, r.across.1);
    #[expect(clippy::cast_possible_truncation, reason = "points on screen")]
    pos2(body.min.x + along as f32, body.min.y + across as f32)
}

/// Two items of `lane` lasting at the same point in different rows: the point, and each one's row and first ordinal.
fn crossing(lane: &EventLane) -> (f64, [(usize, u64); 2]) {
    let single = |m: &&eventfull_view::events::Mark| matches!(m.glyph, Glyph::Span);
    let marks: Vec<_> = lane.marks.iter().filter(single).collect();
    for a in &marks {
        for b in &marks {
            let (from, to) = (a.along0.max(b.along0), a.along1.min(b.along1));
            if a.row != b.row && to - from > 8.0 {
                return (
                    f64::midpoint(from, to),
                    [(usize::from(a.row), a.ordinals.start), (usize::from(b.row), b.ordinals.start)],
                );
            }
        }
    }
    panic!("no two spans at once in different rows")
}

/// The ordinals under the pointer at `p`, once the hover read them.
fn hovered_at(h: &mut Harness<'_, State>, track: TrackId, p: Pos2) -> core::ops::Range<u64> {
    h.hover_at(p);
    until(h, "the item under the pointer", |s| {
        s.timeline.as_ref().and_then(|t| t.hovered()).is_some_and(|(t, ..)| t == LaneTrack::of(track))
    });
    let (_, ordinals, _) = h.state().timeline.as_ref().and_then(|t| t.hovered()).expect("hovered");
    ordinals
}

/// The packed lane grows to the rows it shows, its last row folded with a head that names what it holds; the
/// pointer in a row takes that row's item, not one drawn over it.
#[test]
fn a_lane_of_overlapping_spans_shows_them_in_rows() {
    let (mut h, _, packed) = pieces();
    rows_of(&mut h, packed, usize::from(ROWS_SHOWN_DEFAULT));
    let s = h.state();
    let l = lane(s, packed).expect("laid out");
    let fold = l.rows.last().expect("a last row");
    assert!(fold.folded(), "the rows past the setting fold into the last");
    assert!(
        l.head(fold).starts_with(&format!("rows {ROWS_SHOWN_DEFAULT} to ")),
        "the fold names its rows: {}",
        l.head(fold)
    );
    let height = s.timeline.as_ref().and_then(|t| t.lane_rect(packed)).expect("on screen").height();
    let rows_px = f32::from(ROWS_SHOWN_DEFAULT) * ROW_PX as f32;
    assert!(height >= rows_px - 0.5, "the lane grew to its rows: {height} for {rows_px}");
    let (along, [(ra, oa), (rb, ob)]) = crossing(l);
    let pa = at(&h, packed, (along, ra));
    let pb = at(&h, packed, (along, rb));
    assert!(hovered_at(&mut h, packed, pa).contains(&oa), "row {ra}'s item under the pointer in row {ra}");
    assert!(hovered_at(&mut h, packed, pb).contains(&ob), "row {rb}'s item under the pointer in row {rb}");
}

/// A click on the fold's head shows every row, and the lane grows to them.
#[test]
fn a_click_on_the_fold_shows_every_row() {
    let (mut h, _, packed) = pieces();
    rows_of(&mut h, packed, usize::from(ROWS_SHOWN_DEFAULT));
    let fold = lane(h.state(), packed).and_then(|l| l.rows.last().cloned()).expect("a fold");
    let all = usize::from(fold.rows.end);
    h.get_by_label("Show all rows of layout.span").click();
    rows_of(&mut h, packed, all);
    let s = h.state();
    assert!(s.layout.lane(packed).is_some_and(|d| d.rows_open), "the layout keeps the fold open");
    assert!(lane(s, packed).expect("laid out").rows.iter().all(|r| !r.folded()), "no row folded");
    assert!(h.query_by_label("Show all rows of layout.span").is_none(), "no fold left to open");
}

/// With the samples' decoders a keyed lane gives each piece its row, the piece's name in the row's head.
#[test]
fn a_keyed_decoder_names_each_row() {
    let (mut h, keyed, _) = pieces();
    let decoders = std::sync::Arc::new(eventfull_sample_decoders::decoders());
    h.state_mut().timeline.as_mut().expect("timeline").set_decoders(decoders);
    rows_of(&mut h, keyed, usize::from(ROWS_SHOWN_DEFAULT));
    let l = lane(h.state(), keyed).expect("laid out");
    let (open, fold) = l.rows.split_at(l.rows.len() - 1);
    for r in open {
        assert!(l.head(r).starts_with("piece "), "a row named by its piece: {:?}", l.head(r));
    }
    let fold = &fold[0];
    assert!(l.head(fold).ends_with(" more keys"), "the fold names its keys: {}", l.head(fold));
    let names: Vec<&str> = open.iter().map(|r| l.head(r)).collect();
    let mut unique = names.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), names.len(), "each piece its own row: {names:?}");
}

/// The lane's menu sets how many rows show before the rest fold, kept in the layout, and shows them all.
#[test]
fn the_lane_menu_sets_the_rows_before_folding() {
    let (mut h, _, packed) = pieces();
    rows_of(&mut h, packed, usize::from(ROWS_SHOWN_DEFAULT));
    crate::widget::open_menu(&mut h, packed);
    let rows = h.get_by_label("Rows before folding");
    rows.click();
    h.run_steps(2);
    // a click edits the value, its text selected: typing replaces it
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_label("Rows before folding").type_text("3");
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert_eq!(h.state().layout.lane(packed).and_then(|d| d.rows_max), Some(3), "the layout keeps the setting");
    rows_of(&mut h, packed, 3);
    h.get_by_label("Show all rows").click();
    h.run_steps(2);
    assert!(h.state().layout.lane(packed).is_some_and(|d| d.rows_open), "the menu opens the fold");
    let all = usize::from(lane(h.state(), packed).and_then(|l| l.rows.last()).expect("a fold").rows.end);
    rows_of(&mut h, packed, all);
}

/// What the pointer at `p` points at in `track`'s lane, once the hover read it and the lane was drawn with it: the
/// items `hovered` gives and the focus the body was drawn with.
fn pointed_at(h: &mut Harness<'_, State>, track: TrackId, p: Pos2) -> (core::ops::Range<u64>, Focus) {
    let ordinals = hovered_at(h, track, p);
    until(h, "the lane drawn in focus", |s| {
        s.timeline
            .as_ref()
            .and_then(|t| t.hovered())
            .is_some_and(|(t, o, _)| t == LaneTrack::of(track) && o == ordinals)
    });
    h.step();
    let focus = last_focus(h, track).expect("the lane drawn in focus");
    (ordinals, focus)
}

/// The middle of `m`, a mark of `track`'s lane in a row that is not folded, on screen.
fn on_mark(h: &Harness<'_, State>, track: TrackId, m: &Mark) -> Pos2 {
    at(h, track, (f64::midpoint(m.along0, m.along1), usize::from(m.row)))
}

/// Two items alone side by side in one row of `lane`, not its folded one, each drawn long enough to pick.
fn adjacent(lane: &EventLane) -> [Mark; 2] {
    let pickable = |m: &&Mark| m.count == 1 && m.along1 - m.along0 >= f64::from(PICK_MIN_PX_DEFAULT) + 2.0;
    let open = |m: &&Mark| lane.rows.get(usize::from(m.row)).is_some_and(|r| !r.folded());
    let marks: Vec<&Mark> = lane
        .marks
        .get(..lane.errors_from)
        .unwrap_or_default()
        .iter()
        .filter(pickable)
        .filter(open)
        .collect();
    marks
        .iter()
        .flat_map(|a| marks.iter().map(move |b| (a, b)))
        .filter(|(a, b)| a.row == b.row && b.along0 >= a.along1)
        .min_by(|(a, b), (c, d)| (b.along0 - a.along1).total_cmp(&(d.along0 - c.along1)))
        .map(|(a, b)| [(*a).clone(), (*b).clone()])
        .expect("two items side by side in a row")
}

/// Zoomed in, the pointer on each of two items side by side in a row gets that item alone: `hovered` names it alone,
/// and its lane lights its mark and no other (TL-206).
#[test]
fn each_of_two_adjacent_items_is_picked_alone() {
    let (mut h, _, packed) = pieces();
    rows_of(&mut h, packed, usize::from(ROWS_SHOWN_DEFAULT));
    let [a, b] = adjacent(lane(h.state(), packed).expect("laid out"));
    for m in [a, b] {
        let p = on_mark(&h, packed, &m);
        let (ordinals, focus) = pointed_at(&mut h, packed, p);
        assert_eq!(ordinals, m.ordinals, "the item under the pointer alone");
        assert!(focus.alone, "picked alone: {focus:?}");
        let l = lane(h.state(), packed).expect("laid out");
        let lit: Vec<_> = l.marks.iter().filter(|x| focus.lights(&x.ordinals)).map(|x| x.ordinals.clone()).collect();
        assert!(lit.iter().all(|o| *o == m.ordinals), "only its own mark lights: {lit:?}");
    }
}

/// Zoomed out, the pointer on a cluster of items in a row shows the beam: `hovered` names every item of the cluster
/// and the lane lights every mark holding one of them (TL-206).
#[test]
fn zoomed_out_a_cluster_shows_the_beam() {
    let (mut h, _, packed) = pieces_over((0.0, 3600.0));
    until(&mut h, "a cluster in a row", |s| {
        lane(s, packed).is_some_and(|l| !l.rows.is_empty() && cluster(l).is_some())
    });
    let m = cluster(lane(h.state(), packed).expect("laid out")).expect("a cluster");
    let p = on_mark(&h, packed, &m);
    let (ordinals, focus) = pointed_at(&mut h, packed, p);
    assert_eq!(ordinals, m.ordinals, "every item of the cluster");
    assert!(!focus.alone, "the beam: {focus:?}");
}

/// A mark of several items in a row of `lane` that is not folded, at least a few points long to point at.
fn cluster(lane: &EventLane) -> Option<Mark> {
    let open = |m: &&Mark| lane.rows.get(usize::from(m.row)).is_some_and(|r| !r.folded());
    lane.marks.iter().filter(open).find(|m| m.count > 1 && m.along1 - m.along0 >= 4.0).cloned()
}

/// The pick length is the layout's: past it, the same wide item shows the beam (TL-206).
#[test]
fn the_pick_length_is_the_layout_s() {
    let (mut h, _, packed) = pieces();
    rows_of(&mut h, packed, usize::from(ROWS_SHOWN_DEFAULT));
    let [a, _] = adjacent(lane(h.state(), packed).expect("laid out"));
    h.state_mut().layout.pick_min_px = Some(u8::MAX);
    let p = on_mark(&h, packed, &a);
    let (ordinals, focus) = pointed_at(&mut h, packed, p);
    assert_eq!(ordinals, a.ordinals, "the item under the pointer");
    assert!(!focus.alone, "shorter than the layout's pick length: the beam");
}
