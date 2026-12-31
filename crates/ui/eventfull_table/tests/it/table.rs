//! The instance table (AX-1): an events track's rows linked to the timeline's view through a context, sorted by a click
//! on a column's sort control, a row selected by a click and zoomed to by a double-click, the hover shared, 100 000
//! rows laid out a screen at a time.

use egui::{Pos2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::{Burst, ItemRef, RunId, TrackId};
use eventfull_headless::cpu_harness;
use eventfull_samples::store::SampleStore;
use eventfull_table::{EventTableView, PATH_ROWS_MAX, TablePath};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_view::decode::{Cells, Decoders};
use eventfull_view::shape::ShapeKind;
use eventfull_view::table::{Column, EventTable, EventTableBuilder, read_table};
use eventfull_view::{Selection, ViewContext, ViewState, Window};
use exact_units::Fixed;

const MS: i64 = 1_000_000;
const SIZE: [f32; 2] = [640.0, 240.0];

struct State {
    ctx: ViewContext,
    table: EventTableView,
    /// The timeline's view, linked to the same context.
    view: ViewState,
}

fn burst(peak: f32, centroid: f32, cut: bool) -> Burst {
    Burst {
        peak: Fixed::try_new(peak).unwrap_or_default(),
        rise: Fixed::try_new(0.0004).unwrap_or_default(),
        energy: Fixed::try_new(peak * peak * 0.002).unwrap_or_default(),
        centroid: Fixed::try_new(centroid).unwrap_or_default(),
        ratio: Fixed::try_new(3.5).unwrap_or_default(),
        cut,
    }
}

/// Five cracks of a microphone: (start ms, end ms, peak, centroid Hz, cut).
const CRACKS: [(i64, i64, f32, f32, bool); 5] = [
    (100, 104, 0.42, 3100.0, false),
    (250, 262, 0.91, 1800.0, true),
    (300, 301, 0.08, 5200.0, false),
    (520, 527, 0.66, 2400.0, false),
    (900, 902, 0.25, 4100.0, false),
];

/// The table of [CRACKS], read from a store through the default decoders.
fn cracks() -> EventTable {
    let s = SampleStore::new(11).expect("a store");
    let items: Vec<_> = CRACKS.iter().map(|&(a, b, p, c, cut)| (a * MS, b * MS, burst(p, c, cut))).collect();
    let track = s.bursts("mic bursts", &items).expect("the bursts track");
    let snap = s.store.snapshot().expect("a snapshot");
    let run = *snap
        .closed
        .iter()
        .find(|r| s.store.described(**r).is_ok_and(|d| d.track_by_id(track).is_some()))
        .expect("the run of the track");
    read_table(&s.store, run, track, &Decoders::default(), &eventfull_samples::ns_clock().expect("a clock")).expect("the table")
}

fn harness(table: EventTable) -> Harness<'static, State> {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let ctx = ViewContext::new(clock.key());
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(1.0)).expect("window");
    let mut view = ViewState::new(clock, window).expect("view");
    view.link(&ctx).expect("same clock");
    let mut t = EventTableView::new(&ctx);
    t.set_table(Some(table));
    let state = State { ctx, table: t, view };
    let mut h = cpu_harness().with_size(vec2(SIZE[0], SIZE[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        |ui, s: &mut State| {
            s.table.show(ui);
            s.view.sync();
        },
        state,
    );
    h.run_steps(3);
    h
}

/// The text of row `r`'s start: what the table shows of it.
fn start_text(h: &Harness<'_, State>, r: usize) -> String {
    let mut s = String::new();
    h.state().table.table().expect("a table").cell(r, Column::Start, &mut s);
    s
}

/// The middle of the cell that shows row `r`'s start.
fn row_at(h: &Harness<'_, State>, r: usize) -> Pos2 {
    h.get_by_label(&start_text(h, r)).rect().center()
}

/// Rests the pointer on the head of column `name` until its tooltip has had time to show.
fn rest_on_head(h: &mut Harness<'_, State>, name: &str) {
    let at = h.get_by_label(name).rect().center();
    h.event(egui::Event::PointerMoved(at));
    h.run_steps(90);
}

#[test]
fn the_pointer_on_a_column_head_shows_what_the_column_measures() {
    let mut h = harness(cracks());
    for name in ["duration", "energy"] {
        let about = {
            let t = h.state().table.table().expect("a table");
            let head = t.columns().filter_map(|c| t.head(c)).find(|head| head.name == name).expect("the column");
            head.about.to_owned()
        };
        assert!(!about.is_empty() && h.query_by_label(&about).is_none(), "{name} hidden at first");
        rest_on_head(&mut h, name);
        assert!(h.query_by_label(&about).is_some(), "{name} described under the pointer");
    }
}

/// The ordinals of the rows in the order shown.
fn order(h: &Harness<'_, State>) -> Vec<u64> {
    let t = h.state().table.table().expect("a table");
    h.state().table.order().into_iter().map(|r| t.row(r).expect("a row").item.ordinal).collect()
}

fn item(h: &Harness<'_, State>, ordinal: u64) -> ItemRef {
    let t = h.state().table.table().expect("a table");
    ItemRef { run: t.run(), track: t.track(), ordinal }
}

/// `n` clicks of the primary button at `at`, a frame apart.
fn click(h: &mut Harness<'_, State>, at: Pos2, n: usize) {
    h.event(egui::Event::PointerMoved(at));
    h.step();
    for _ in 0..n {
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.step();
    }
    h.run_steps(2);
}

#[test]
fn a_click_on_a_sort_control_sorts_by_its_column_and_again_turns_it() {
    let mut h = harness(cracks());
    h.get_by_label("Sort by peak").click();
    h.run_steps(2);
    assert_eq!(h.state().table.sort().len(), 1);
    assert_eq!(order(&h), [2, 4, 0, 3, 1], "smallest peak first");
    h.get_by_label("Sort by peak").click();
    h.run_steps(2);
    assert_eq!(order(&h), [1, 3, 0, 4, 2], "the same control again turns the order");
    h.get_by_label("Sort by peak").click();
    h.run_steps(2);
    assert_eq!(order(&h), [0, 1, 2, 3, 4], "a third time: time order");
    h.get_by_label("Sort by gap").click();
    h.run_steps(2);
    assert_eq!(order(&h), [2, 1, 3, 4, 0], "the first event has no gap: last");
}

#[test]
fn a_click_on_a_row_selects_its_event_and_the_timeline_follows() {
    let mut h = harness(cracks());
    let at = row_at(&h, 3);
    click(&mut h, at, 1);
    let want = item(&h, 3);
    let shared = h.state().ctx.get().1;
    assert_eq!(shared.selection.items(), [want]);
    assert_eq!(shared.cursor, Some(Tick(520 * MS)), "the cursor at the event's start");
    assert_eq!(h.state().view.cursor(), Some(Tick(520 * MS)), "the timeline's view takes it");
    assert_eq!(h.state().view.selection().items(), [want]);
}

#[test]
fn a_double_click_on_a_row_zooms_the_timeline_to_its_span() {
    let mut h = harness(cracks());
    let at = row_at(&h, 1);
    click(&mut h, at, 2);
    let clock = eventfull_samples::ns_clock().expect("clock");
    let w = h.state().view.window();
    let span = TickSpan::new(Tick(250 * MS), Tick(262 * MS)).expect("a span");
    let (start, end) = (
        w.offset_of(&clock, span.start()).expect("on the clock"),
        w.offset_of(&clock, span.end()).expect("on the clock"),
    );
    assert!(start.get() > w.start().get() && end.get() < w.end().get(), "the span inside the window: {w:?}");
    let shown = w.span().get();
    assert!((shown - 0.012 * 1.1).abs() < 1e-9, "the span and a margin either side: {shown}");
}

#[test]
fn the_row_under_the_pointer_is_the_shared_hover_and_its_start_the_skim() {
    let mut h = harness(cracks());
    let at = row_at(&h, 4);
    h.event(egui::Event::PointerMoved(at));
    h.run_steps(2);
    let shared = h.state().ctx.get().1;
    assert_eq!(shared.hover.map(|k| k.item), Some(item(&h, 4)));
    assert_eq!(shared.skim.map(|k| k.at), Some(Tick(900 * MS)), "the timeline draws a line at its start");
    h.event(egui::Event::PointerMoved(at + vec2(200.0, 0.0)));
    h.run_steps(2);
    let shared = h.state().ctx.get().1;
    assert_eq!(shared.hover.map(|k| k.item), Some(item(&h, 4)), "anywhere along the row");
    h.event(egui::Event::PointerGone);
    h.run_steps(2);
    let shared = h.state().ctx.get().1;
    assert_eq!((shared.hover, shared.skim), (None, None), "leaving the rows clears both");
}

/// A table of `n` instants a millisecond apart, a field each.
fn many(n: u64) -> EventTable {
    let clock = eventfull_samples::ns_clock().expect("a clock");
    let mut b = EventTableBuilder::new(RunId { record: [3; 16], nonce: 0 }, TrackId(9), "edges", clock);
    let mut c = Cells::default();
    for k in 0..n {
        c.clear();
        c.int("level", i64::try_from(k % 2).expect("small"));
        let at = Tick(i64::try_from(k).expect("small") * MS);
        b.push(k, (at, at), &c);
    }
    b.finish()
}

#[test]
fn a_hundred_thousand_rows_lay_out_those_in_view_and_scroll_to_a_selection_made_elsewhere() {
    let mut h = harness(many(100_000));
    assert!(h.query_by_label(&start_text(&h, 0)).is_some());
    assert!(h.query_by_label(&start_text(&h, 60)).is_none(), "rows out of view are not laid out");
    let far = item(&h, 73_210);
    h.state().ctx.update(|s| s.selection = Selection::item(far)).expect("same clock");
    h.run_steps(4);
    assert!(h.query_by_label(&start_text(&h, 73_210)).is_some(), "scrolled to the event selected elsewhere");
    assert!(h.query_by_label(&start_text(&h, 0)).is_none());
    h.get_by_label("Sort by level").click();
    h.run_steps(2);
    assert_eq!(order(&h).len(), 100_000);
    assert_eq!(order(&h).get(..3), Some(&[0, 2, 4][..]), "level 0 first, in time order");
}

#[test]
fn a_table_of_bursts_with_one_selected_and_sorted_matches_its_snapshot() {
    let mut h = harness(cracks());
    h.get_by_label("Sort by centroid").click();
    h.run_steps(2);
    let at = row_at(&h, 0);
    click(&mut h, at, 1);
    h.event(egui::Event::PointerGone);
    h.run_steps(3);
    h.snapshot_options("event_table", &egui_kittest::SnapshotOptions::new().threshold(1.0).max_failed_pixels(400));
}

/// What a `kind` path through `points` touches.
fn under(h: &Harness<'_, State>, kind: ShapeKind, points: &[Pos2]) -> TablePath {
    h.state().table.under_path(kind, points)
}

/// TBL-7: a stroke down the start column names that column and the rows it crosses, as the table writes them.
#[test]
fn a_stroke_names_the_rows_and_the_column_it_crosses() {
    let h = harness(cracks());
    let hit = under(&h, ShapeKind::Stroke, &[row_at(&h, 1), row_at(&h, 3)]);
    let t = h.state().table.table().expect("a table");
    assert_eq!(hit.columns, [t.head(Column::Start).expect("a head").name]);
    assert_eq!(hit.rows.iter().map(|r| r.item.ordinal).collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(hit.rows_left_out, 0);
    for (r, row) in (1..).zip(&hit.rows) {
        assert_eq!((&row.time, row.span), (&start_text(&h, r), t.row(r).expect("a row").span));
        assert_eq!(row.cells, [start_text(&h, r)]);
    }
}

/// TBL-7: a rectangle takes the cells it touches, columns from the left and rows as shown, whatever the sort.
#[test]
fn a_rectangle_names_its_columns_and_its_rows_in_the_order_shown() {
    let mut h = harness(cracks());
    h.get_by_label("Sort by peak").click();
    h.run_steps(2);
    let first = row_at(&h, 2);
    let end = pos2(h.get_by_label("duration").rect().center().x, row_at(&h, 0).y);
    let hit = under(&h, ShapeKind::Rect, &[first, pos2(0.0, 0.0), end]);
    assert_eq!(hit.columns, ["start", "duration"], "the corners are its first and last points");
    assert_eq!(hit.rows.iter().map(|r| r.item.ordinal).collect::<Vec<_>>(), [2, 4, 0], "smallest peak first");
    assert!(hit.rows.iter().all(|r| r.cells.len() == 2 && r.cells.iter().all(|c| !c.is_empty())), "{hit:?}");
}

/// TBL-7: over the heads alone, beside the table or without rows nothing is touched.
#[test]
fn a_path_off_the_cells_touches_nothing() {
    let mut h = harness(cracks());
    let head = h.get_by_label("energy").rect();
    let cell = row_at(&h, 0);
    for points in [
        vec![head.left_center(), head.right_center()],
        vec![pos2(-50.0, -50.0), pos2(-10.0, -10.0)],
        Vec::new(),
    ] {
        assert!(under(&h, ShapeKind::Stroke, &points).is_empty(), "{points:?}");
    }
    h.state_mut().table.set_table(None);
    assert_eq!(under(&h, ShapeKind::Stroke, &[cell]), TablePath::default(), "no table, no rows");
}

/// TBL-7: past the most rows named, the rest in view are counted.
#[test]
fn a_path_over_many_rows_names_the_first_and_counts_the_rest() {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let ctx = ViewContext::new(clock.key());
    let mut t = EventTableView::new(&ctx);
    t.set_table(Some(many(1000)));
    let size = vec2(400.0, 8000.0);
    // laid out and never drawn to pixels: a table tall enough to show more rows than a path names
    let mut h = cpu_harness().with_size(size).with_step_dt(1.0 / 60.0).build_ui_state(
        |ui, t: &mut EventTableView| {
            t.show(ui);
        },
        t,
    );
    h.run_steps(3);
    let hit = h.state().under_path(ShapeKind::Rect, &[Pos2::ZERO, size.to_pos2()]);
    assert_eq!(hit.rows.len(), PATH_ROWS_MAX);
    assert_eq!(hit.rows.first().map(|r| r.item.ordinal), Some(0));
    assert!(
        hit.rows_left_out > 0 && hit.rows_left_out < 1000 - PATH_ROWS_MAX,
        "those in view: {}",
        hit.rows_left_out
    );
}

/// A table that leaves late items out says how many and what shows them; one that has them says nothing.
#[test]
fn a_table_says_which_late_items_it_leaves_out() {
    for has_room in [true, false] {
        let s = if has_room {
            SampleStore::new(7)
        } else {
            SampleStore::without_late_room(7)
        }
        .expect("a store");
        let mut live = s.live("bus.live").expect("a live run");
        live.push(150).expect("pushed");
        live.push_at(Tick(MS / 2)).expect("a late item");
        let (run, track) = (live.run(), live.track);
        live.close().expect("closed");
        let clock = eventfull_samples::ns_clock().expect("a clock");
        let table = read_table(&s.store, run, track, &Decoders::default(), &clock).expect("the table");
        let h = harness(table);
        let said = if has_room {
            "151 events of bus.live"
        } else {
            "150 events of bus.live; no room to sort 1 late item here; a straightened copy of the run shows it"
        };
        assert!(h.query_by_label(said).is_some(), "not said: {said}");
    }
}
