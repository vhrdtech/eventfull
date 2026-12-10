//! Overlapping items in rows in the widget (TL-199): a lane of overlapping spans grows to its rows and folds the rest,
//! hover takes the row under the pointer, a click on the fold's head opens it, and a keyed decoder names each row.

use egui::{Pos2, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::surface::Body;
use eventfull_view::events::{EventLane, Glyph, ROW_PX};
use eventfull_view::{ROWS_SHOWN_DEFAULT, ViewState, Window};

use crate::widget::{State, harness_of, settle, state_of, until};

/// The window: the first minute, where every span is a mark of its own.
const WINDOW_S: (f64, f64) = (0.0, 60.0);

/// The harness over the pieces' store, its view on [WINDOW_S]; its keyed and its packed track.
fn pieces() -> (Harness<'static, State>, TrackId, TrackId) {
    let mut state = state_of(SampleStore::with_pieces(3).expect("sample store"));
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), WINDOW_S.0, WINDOW_S.1).expect("window");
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
        s.timeline.as_ref().and_then(|t| t.hovered()).is_some_and(|(t, ..)| t == track)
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
