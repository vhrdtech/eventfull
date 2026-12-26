//! Rows of overlapping items (TL-199): packing, keys, the fold, summaries, and a track without overlaps, over runs
//! written to the real store.

use std::sync::OnceLock;

use eventfull_samples::{EventsRun, Item, events_run, ns_clock, pieces};
use eventfull_store::StoreError;
use eventfull_time::Tick;
use eventfull_view::events::{self, CountScale, EventLane, EventLaneInput, EventLayers, FlagTable, GroupGlyph, Keyed, LaneRows, RowIndex};
use eventfull_view::{Orientation, Texts};

use crate::events::{LINE_PX, axis, width};

/// Items of the pieces' run.
const PIECE_ITEMS: usize = 4000;
/// The lane's thickness: room for every row of the pieces at a few points each.
const LANE_PX: f64 = 240.0;
/// The lane's length.
const PANEL_PX: f64 = 1200.0;

fn run() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| pieces::run(PIECE_ITEMS, 7).expect("the pieces' run"))
}

fn items() -> &'static [Item] {
    static ITEMS: OnceLock<Vec<Item>> = OnceLock::new();
    ITEMS.get_or_init(|| pieces::items(PIECE_ITEMS, 7))
}

/// The index of `run`'s rows, keyed by piece or packed, walked to its end `budget` items at a time.
fn index(run: &EventsRun, keyed: bool, budget: u64) -> RowIndex {
    let reads = run.reads().expect("reads");
    let key = |o: u64, _: u32, out: &mut String| -> Result<Keyed, StoreError> {
        let has = reads.with_payload(o, |p| pieces::key_of(p).map(|k| out.push_str(k)).is_some())?;
        Ok(Keyed::from(has.unwrap_or(false)))
    };
    let mut ix = RowIndex::default();
    ix.set_budget(budget);
    ix.want();
    let mut calls = 0;
    while !ix.walk(EventLayers::One(&reads), keyed.then_some(&key as events::KeyOf<'_>)).expect("a walk") {
        calls += 1;
        assert!(calls < 100_000, "the walk ends");
    }
    ix
}

/// The lane of `run` from `start_s` for `span_s` seconds, `o` its orientation, in the rows of `rows` when given.
fn lane(run: &EventsRun, (start_s, span_s): (f64, f64), o: Orientation, rows: Option<LaneRows<'_>>) -> EventLane {
    let reads = run.reads().expect("reads");
    let ax = axis(run.clock(), start_s, span_s, PANEL_PX);
    let flags = FlagTable::default();
    let look = |ordinal: u64, _: u32, out: &mut Texts| {
        reads
            .with_payload(ordinal, |p| out.list_str(pieces::key_of(p).unwrap_or_default()))
            .expect("a payload read");
    };
    let input = EventLaneInput {
        axis: &ax,
        clock: run.clock(),
        map: None,
        orientation: o,
        across_px: LANE_PX,
        flags: &flags,
        glyph: GroupGlyph::default(),
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: LINE_PX,
        look: &look,
        shown_at: None,
        explain: false,
        rows,
    };
    events::layout(&reads, &input).expect("a lane")
}

/// The most items lasting at once, an item ending where another starts not lasting with it.
fn most_at_once(items: &[Item]) -> u16 {
    let mut edges: Vec<(i64, i32)> = items.iter().flat_map(|i| [(i.start.0, 1), (i.end.0, -1)]).collect();
    // an end before a start at the same tick
    edges.sort_unstable();
    let (mut now, mut most) = (0i32, 0i32);
    for (_, d) in edges {
        now += d;
        most = most.max(now);
    }
    u16::try_from(most).expect("a few rows")
}

#[test]
fn packed_rows_never_overlap_and_are_as_few_as_items_at_once() {
    let ix = index(run(), false, u64::MAX);
    assert!(ix.ready(), "the pieces overlap: the lane draws rows");
    assert_eq!(
        ix.rows(),
        most_at_once(items()),
        "greedy packing in start order needs no more rows than items at once"
    );
    let mut ends = vec![i64::MIN; usize::from(ix.rows())];
    for (o, it) in items().iter().enumerate() {
        let row = usize::from(ix.row(o as u64));
        let end = ends.get_mut(row).expect("a row given");
        assert!(*end <= it.start.0, "item {o} starts in row {row} before the item before it there ends");
        *end = it.end.0;
    }
}

#[test]
fn rows_do_not_depend_on_the_walk_budget() {
    let whole = index(run(), false, u64::MAX);
    let bit_by_bit = index(run(), false, 7);
    for o in 0..PIECE_ITEMS as u64 {
        assert_eq!(whole.row(o), bit_by_bit.row(o), "item {o}'s row");
    }
}

#[test]
fn rows_hold_under_pan_and_zoom() {
    let ix = index(run(), false, u64::MAX);
    let rows = LaneRows { index: &ix, max: u16::MAX, open: true };
    let per_row = LANE_PX / f64::from(ix.rows());
    let windows = [(100.0, 60.0), (110.0, 60.0), (130.0, 60.0), (120.0, 20.0), (100.0, 240.0)];
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        for w in windows {
            let lane = lane(run(), w, o, Some(rows));
            assert_eq!(lane.rows.len(), usize::from(ix.rows()), "every row shows at {w:?}");
            let lone: Vec<_> = lane.marks.iter().filter(|m| m.count == 1).collect();
            assert!(!lone.is_empty(), "items drawn alone at {w:?}");
            for m in lone {
                let row = ix.row(m.ordinals.start);
                assert_eq!(m.row, row, "item {} keeps its row at {w:?}", m.ordinals.start);
                let top = f64::from(row) * per_row;
                assert!(m.band.0 >= top - 1e-9, "item {}'s glyph lies in its row at {w:?}", m.ordinals.start);
                assert!(m.band.1 <= top + per_row + 1e-9, "item {}'s glyph ends in its row at {w:?}", m.ordinals.start);
            }
        }
    }
}

#[test]
fn keyed_rows_give_each_piece_its_row() {
    let ix = index(run(), true, u64::MAX);
    assert!(ix.ready(), "keyed rows show");
    assert_eq!(u32::from(ix.rows()), pieces::PIECES, "a row per piece");
    for (o, it) in items().iter().enumerate() {
        let key = pieces::key_of(&it.payload).expect("a piece");
        assert_eq!(ix.key(ix.row(o as u64)), Some(key), "item {o} lies in its piece's row");
    }
    let lane = lane(
        run(),
        (100.0, 60.0),
        Orientation::Horizontal,
        Some(LaneRows { index: &ix, max: u16::MAX, open: true }),
    );
    let heads: Vec<&str> = lane.rows.iter().map(|r| lane.head(r)).collect();
    let keys: Vec<&str> = (0..ix.rows()).filter_map(|r| ix.key(r)).collect();
    assert_eq!(heads, keys, "each row's head is its key");
}

#[test]
fn the_fold_names_what_it_holds() {
    let keyed = index(run(), true, u64::MAX);
    let folded = lane(run(), (100.0, 60.0), Orientation::Horizontal, Some(LaneRows { index: &keyed, max: 4, open: false }));
    assert_eq!(folded.rows.len(), 4, "4 rows shown");
    let fold = folded.rows.last().expect("a last row");
    assert!(fold.folded(), "the last row holds the rest");
    assert_eq!(fold.rows, 3..keyed.rows(), "it holds rows 4 on");
    let head = folded.head(fold);
    let first: Vec<&str> = (3..9).filter_map(|r| keyed.key(r)).collect();
    assert_eq!(head, format!("{} and 15 more keys", first.join(", ")), "the fold names its keys");
    assert!(folded.marks.iter().all(|m| m.row <= 3), "no mark past the fold");
    assert!(folded.marks.iter().any(|m| m.row == 3), "the fold draws its items");

    let packed = index(run(), false, u64::MAX);
    let down = lane(run(), (100.0, 60.0), Orientation::Vertical, Some(LaneRows { index: &packed, max: 4, open: false }));
    let fold = down.rows.last().expect("a last row");
    let n = packed.rows();
    assert_eq!(down.head(fold), format!("rows 4 to {n} of {n}"), "a packed fold names its rows");
    let open = lane(run(), (100.0, 60.0), Orientation::Vertical, Some(LaneRows { index: &packed, max: 4, open: true }));
    assert_eq!(open.rows.len(), usize::from(n), "an open fold shows every row");
    assert!(open.rows.iter().all(|r| !r.folded()), "nothing folded");
}

#[test]
fn zoomed_out_groups_span_their_rows_and_hide_nothing() {
    let ix = index(run(), false, u64::MAX);
    let span = (0.0, 20_000.0);
    let alone = lane(run(), span, Orientation::Horizontal, None);
    let rowed = lane(run(), span, Orientation::Horizontal, Some(LaneRows { index: &ix, max: u16::MAX, open: true }));
    let count = |l: &EventLane| l.marks.iter().take(l.errors_from).map(|m| m.count).sum::<u64>();
    assert_eq!(count(&rowed), count(&alone), "every item counted once, in rows as in one row");
    let per_row = LANE_PX / f64::from(ix.rows());
    let wide = rowed.marks.iter().filter(|m| m.count > 1 && m.band.1 - m.band.0 > per_row * 1.5).count();
    assert!(wide > 0, "groups of overlapping items span the rows they hold");
}

#[test]
fn a_track_without_overlaps_draws_as_before() {
    let w = eventfull_datagen::spans_back_to_back(3000, 3);
    let ends = w.ends.clone().unwrap_or_default();
    let items = w
        .starts
        .iter()
        .zip(ends)
        .map(|(&s, e)| Item { start: Tick(s), end: Tick(e), flags: 0, payload: Vec::new() });
    let run = events_run(ns_clock().expect("a clock"), "back.to.back", items).expect("a run");
    let ix = index(&run, false, u64::MAX);
    assert!(!ix.ready(), "no overlap, no rows");
    assert_eq!(ix.rows(), 1, "one row");
    for w in [(0.0, 0.05), (0.2, 0.01), (0.0, 2.0)] {
        let before = lane(&run, w, Orientation::Horizontal, None);
        let after = lane(&run, w, Orientation::Horizontal, Some(LaneRows { index: &ix, max: 8, open: false }));
        assert!(!before.overlaps, "items that touch do not overlap at {w:?}");
        assert_eq!(after.marks, before.marks, "the same marks at {w:?}");
        assert_eq!(after.labels, before.labels, "the same labels at {w:?}");
        assert!(after.rows.is_empty(), "no rows at {w:?}");
    }
}

#[test]
fn a_live_track_walks_on_as_items_come() {
    let mut live = eventfull_samples::LiveEvents::new(ns_clock().expect("a clock"), pieces::LABEL).expect("a live run");
    let all = items();
    let mut ix = RowIndex::default();
    ix.want();
    for (k, it) in all.iter().take(1500).enumerate() {
        live.push(it).expect("a push");
        if k % 97 == 0 {
            let reads = live.reads().expect("reads");
            ix.walk(EventLayers::One(&reads), None).expect("a walk");
        }
    }
    let reads = live.reads().expect("reads");
    assert!(ix.walk(EventLayers::One(&reads), None).expect("a walk"), "every item walked");
    let mut whole = RowIndex::default();
    whole.want();
    assert!(whole.walk(EventLayers::One(&reads), None).expect("a walk"), "every item walked at once");
    assert_eq!(ix.rows(), whole.rows(), "as many rows walked on as at once");
    for o in 0..1500 {
        assert_eq!(ix.row(o), whole.row(o), "item {o}'s row walked on as at once");
    }
}

#[test]
fn keyed_rows_wait_for_a_key_to_come() {
    let reads = run().reads().expect("reads");
    let known = std::cell::Cell::new(100_u64);
    let key = |o: u64, _: u32, out: &mut String| -> Result<Keyed, StoreError> {
        if o >= known.get() {
            return Ok(Keyed::Later);
        }
        let has = reads.with_payload(o, |p| pieces::key_of(p).map(|k| out.push_str(k)).is_some())?;
        Ok(Keyed::from(has.unwrap_or(false)))
    };
    let mut ix = RowIndex::default();
    ix.set_budget(u64::MAX);
    let walk = |ix: &mut RowIndex| ix.walk(EventLayers::One(&reads), Some(&key as events::KeyOf<'_>)).expect("a walk");
    assert!(!walk(&mut ix), "it stops before the first unknown key");
    assert!(ix.waits(), "it says that it waits");
    assert!(!ix.ready(), "no rows are drawn before all are known");
    known.set(u64::MAX);
    assert!(walk(&mut ix), "it goes on to the end");
    assert!(!ix.waits(), "all are known");
    assert!(ix.ready(), "and the rows drawn");
    let whole = index(run(), true, u64::MAX);
    for o in 0..PIECE_ITEMS as u64 {
        assert_eq!(ix.row(o), whole.row(o), "item {o}'s row");
    }
}
