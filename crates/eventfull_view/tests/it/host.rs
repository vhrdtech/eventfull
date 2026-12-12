//! A host's own items laid out as an event lane (TL-213): nothing left out at any zoom, rows kept by key whatever the
//! window, the host's ids back from pointing, and nothing written again for a revision held.

use eventfull_samples::ns_clock;
use eventfull_time::Tick;
use eventfull_view::events::{CountScale, EventLane, FlagTable, GroupGlyph, HostEvents, HostItem, HostLaneInput, HostRows};
use eventfull_view::{Orientation, Texts};

use crate::events::{LINE_PX, axis, width};

/// Items of the lane: one every second.
const ITEMS: u64 = 600;
/// The rows' heads, in order across.
const HEADS: [&str; 3] = ["chat", "game", "cam"];
/// The lane's length.
const PANEL_PX: f64 = 1200.0;
/// The lane's thickness.
const LANE_PX: f64 = 90.0;
const S: i64 = 1_000_000_000;

/// The row the host gives item `id`: its key's, by the id.
fn row_of(id: u64) -> u16 {
    [2, 0, 1, 0, 2].get(usize::try_from(id % 5).expect("small")).copied().expect("five")
}

/// Item `id`, its host id far from its ordinal: the host's own numbering.
fn item(id: u64) -> HostItem {
    let start = Tick(i64::try_from(id).expect("small") * S);
    HostItem {
        start,
        end: Tick(start.0 + S / 2),
        flags: 0,
        id: 1000 + id,
        row: row_of(id),
    }
}

fn lane(host: &mut HostEvents, window: (f64, f64)) -> EventLane {
    lane_in(host, window, (8, true))
}

/// The lane over `start_s`, `span_s`, at most `rows_max` rows unless `rows_open`.
fn lane_in(host: &mut HostEvents, (start_s, span_s): (f64, f64), (rows_max, rows_open): (u16, bool)) -> EventLane {
    let clock = ns_clock().expect("a clock");
    let ax = axis(&clock, start_s, span_s, PANEL_PX);
    let flags = FlagTable::default();
    let look = |id: u64, _: u32, out: &mut Texts| out.list_str(&format!("w{id}"));
    let input = HostLaneInput {
        axis: &ax,
        orientation: Orientation::Horizontal,
        across_px: LANE_PX,
        flags: &flags,
        glyph: GroupGlyph::default(),
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: LINE_PX,
        look: &look,
        rows_max,
        rows_open,
    };
    host.layout(&input).expect("a lane");
    host.lane().clone()
}

fn given() -> HostEvents {
    let mut host = HostEvents::new(ns_clock().expect("a clock"));
    // in no order: the lane sorts them
    let items = (0..ITEMS).rev().map(item);
    host.set(1, HostRows::Given(HEADS.map(str::to_owned).to_vec()), items).expect("held");
    host
}

#[test]
fn every_item_is_drawn_at_every_zoom_in_the_row_its_host_gave_it() {
    let mut host = given();
    assert_eq!(host.rows(), 3);
    for span_s in [600.0, 120.0, 20.0, 4.0] {
        for start_s in [0.0, 37.0, 300.5] {
            let lane = lane(&mut host, (start_s, span_s));
            assert!(!lane.marks.is_empty(), "{span_s} s from {start_s}: marks");
            for m in &lane.marks {
                let ids = host.ids(m.ordinals.clone());
                assert_eq!(ids.len() as u64, m.ordinals.end - m.ordinals.start);
                for id in ids {
                    assert_eq!(m.row, row_of(id - 1000), "{span_s} s from {start_s}: item {id} keeps its row");
                }
            }
            let heads: Vec<&str> = lane.rows.iter().map(|r| lane.head(r)).collect();
            assert_eq!(heads, HEADS, "{span_s} s from {start_s}: the heads in the host's order");
        }
    }
    let whole = lane(&mut host, (0.0, 600.0));
    assert_eq!(whole.marks.iter().map(|m| m.count).sum::<u64>(), ITEMS, "zoomed out, nothing is left out");
}

/// Items of every row every 50 ms: zoomed out, groups merge each row's items alone, drawn in that row.
fn dense() -> HostEvents {
    let mut host = HostEvents::new(ns_clock().expect("a clock"));
    let items = (0..DENSE).map(|id| HostItem {
        start: Tick(i64::try_from(id).expect("small") * S / 20),
        end: Tick(i64::try_from(id).expect("small") * S / 20 + S / 40),
        flags: 0,
        id: 1000 + id,
        row: row_of(id),
    });
    host.set(1, HostRows::Given(HEADS.map(str::to_owned).to_vec()), items).expect("held");
    host
}

/// Items of [dense].
const DENSE: u64 = 20_000;

#[test]
fn zoomed_out_a_group_holds_one_rows_items_drawn_in_that_row() {
    let mut host = dense();
    for window in [(0.0, 1000.0), (0.0, 120.0), (400.0, 10.0)] {
        let lane = lane(&mut host, window);
        assert_eq!(lane.marks.iter().any(|m| m.count > 1), window.1 >= 120.0, "{window:?}: groups zoomed out only");
        for m in &lane.marks {
            let row = lane.rows.get(usize::from(m.row)).expect("its row");
            assert!(m.band.0 >= row.across.0 && m.band.1 <= row.across.1, "{window:?}: drawn inside its row");
            for id in host.ids(m.ordinals.clone()) {
                assert_eq!(m.row, row_of(id - 1000), "{window:?}: item {id} in its row's group");
            }
        }
        if window.1 >= 1000.0 {
            assert_eq!(lane.marks.iter().map(|m| m.count).sum::<u64>(), DENSE, "nothing left out");
        }
    }
}

#[test]
fn rows_past_the_most_drawn_fold_into_the_last() {
    let mut host = dense();
    let lane = lane_in(&mut host, (0.0, 1000.0), (2, false));
    let heads: Vec<&str> = lane.rows.iter().map(|r| lane.head(r)).collect();
    assert_eq!(heads, ["chat", "game, cam"], "the last row holds the rest");
    assert_eq!(lane.marks.iter().map(|m| m.count).sum::<u64>(), DENSE, "nothing left out");
    for m in &lane.marks {
        for id in host.ids(m.ordinals.clone()) {
            assert_eq!(m.row, row_of(id - 1000).min(1), "item {id}");
        }
    }
    let open = lane_in(&mut host, (0.0, 1000.0), (2, true));
    assert_eq!(open.rows.len(), 3, "open: every row");
}

#[test]
fn pointing_at_a_mark_answers_the_hosts_ids() {
    let mut host = given();
    let lane = lane(&mut host, (10.0, 4.0));
    let m = lane.marks.iter().find(|m| m.count == 1).expect("an item alone");
    let at = (f64::midpoint(m.along0, m.along1), f64::midpoint(m.band.0, m.band.1));
    let ids = host.ids_at(at, 1.0);
    assert_eq!(ids, host.ids(m.ordinals.clone()));
    assert_eq!(ids.len(), 1);
    let first = *ids.first().expect("one id");
    assert_eq!(Tick(i64::try_from(first - 1000).expect("small") * S), m.start, "the item under the pointer");
    assert!(host.ids_at((-500.0, 1.0), 1.0).is_empty(), "nothing off every mark");
}

#[test]
fn a_revision_held_is_not_written_again_and_a_new_one_is() {
    let mut host = given();
    assert!(host.holds(1));
    host.set(1, HostRows::Given(HEADS.map(str::to_owned).to_vec()), std::iter::empty()).expect("held");
    assert_eq!(host.ids(0..ITEMS).len() as u64, ITEMS, "the same revision keeps its items");
    host.set(2, HostRows::One, (0..10).map(item)).expect("held");
    assert_eq!(host.ids(0..ITEMS).len(), 10);
    assert!(host.holds(2) && !host.holds(1));
    let lane = lane(&mut host, (0.0, 20.0));
    assert!(lane.marks.iter().all(|m| m.row == 0), "one row");
    host.set(3, HostRows::One, std::iter::empty()).expect("held");
    assert!(lane_is_empty(&mut host));
}

fn lane_is_empty(host: &mut HostEvents) -> bool {
    lane(host, (0.0, 20.0)).marks.is_empty() && host.ids(0..u64::MAX).is_empty()
}

#[test]
fn packed_rows_come_once_items_overlap() {
    let mut host = HostEvents::new(ns_clock().expect("a clock"));
    // three at once, every ten seconds
    let items = (0..60).map(|k| HostItem {
        start: Tick(k / 3 * 10 * S),
        end: Tick((k / 3 * 10 + 5) * S),
        flags: 0,
        id: k as u64,
        row: 0,
    });
    host.set(1, HostRows::Packed, items).expect("held");
    lane(&mut host, (0.0, 200.0));
    let lane = lane(&mut host, (0.0, 200.0));
    assert_eq!(host.rows(), 3, "a row for each item lasting at once");
    assert!(lane.marks.iter().any(|m| m.row == 2));
}
