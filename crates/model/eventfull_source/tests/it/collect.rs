//! What [Collect] takes, and everything it refuses from a side that breaks the contract.

use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_marks_api::limits::{ANSWER_MAX, ROW_BYTES_MAX, ROWS_MAX};
use eventfull_marks_api::{
    AskId, AskOwned, At, BundleHeldOwned, BundleNameOwned, BundleRowOwned, ItemRowOwned, ItemsAskOwned, LaneEnd, LanePartOwned, LanesOwned,
    PageEnd, PageOwned, PartOwned, RangesOwned, RecordHeldOwned, Refusal, RunRowOwned, RunStage, RunsAskOwned, RunsOfOwned, SessionId,
    Stamp, TracksAskOwned, TypesAskOwned,
};
use eventfull_source::{Answer, Collect, Held, Wrong};
use eventfull_time::{ClockKey, Tick};
use exact_units::{Bytes, Count};

const AT: At = At { session: SessionId([1; 16]), version: 5 };
const NONE: Bytes<u64> = Bytes::new(0);

fn page(end: PageEnd, part: PartOwned) -> PageOwned {
    let stamp = (end != PageEnd::More).then_some(Stamp([9; 16]));
    PageOwned { ask: AskId(1), at: AT, end, stamp, part }
}

fn id(n: u8) -> RunId {
    RunId { record: [n; 16], nonce: 0 }
}

fn run(n: u8) -> RunRowOwned {
    RunRowOwned {
        id: id(n),
        stage: RunStage::Closed,
        hidden: false,
        removed: false,
        shows: vec![],
        more_shows: Count::new(0),
        record: RecordHeldOwned::None,
    }
}

fn runs(rows: u32, after: Option<RunId>) -> Arc<AskOwned> {
    let (runs, lanes) = (RunsOfOwned::All, LanesOwned::All);
    let rows = Count::new(rows);
    Arc::new(AskOwned::Runs(RunsAskOwned {
        runs,
        lanes,
        apart: vec![],
        ranges: RangesOwned::All,
        after,
        rows,
        with_records: false,
    }))
}

fn item(run: u32, start: i64, head: &[u8]) -> ItemRowOwned {
    let at = Tick(start);
    let run = shrink_wrap::prelude::UNib32(run);
    let len = Bytes::new(u32::try_from(head.len()).expect("fits"));
    ItemRowOwned {
        run,
        layer: run,
        ordinal: 0,
        open: false,
        start: at,
        end: at,
        flags: 0,
        suspect: false,
        len,
        head: head.to_vec(),
    }
}

fn lane(lane: u32, runs: &[u8], items: Vec<ItemRowOwned>, end: LaneEnd) -> LanePartOwned {
    LanePartOwned {
        lane,
        clock: Some(ClockKey(1)),
        runs: runs.iter().map(|n| id(*n)).collect(),
        items,
        holes: vec![],
        end,
    }
}

fn items(lanes: u64, most: u32) -> Arc<AskOwned> {
    let lanes = (0..lanes).map(|n| TrackId(n).into()).collect();
    Arc::new(AskOwned::Items(ItemsAskOwned {
        lanes,
        apart: vec![],
        ranges: RangesOwned::All,
        head: Some(Bytes::new(4)),
        items: Count::new(most),
    }))
}

/// Gives `pages` to the answer to `ask`, the last of which ends it or is refused.
fn take(ask: &Arc<AskOwned>, before: Option<&Arc<Answer>>, pages: Vec<PageOwned>) -> Result<Arc<Answer>, Wrong> {
    let mut collect = Collect::new(Arc::clone(ask), before.cloned());
    let count = pages.len();
    for (n, page) in pages.into_iter().enumerate() {
        if let Some((at, answer)) = collect.take(page, NONE)? {
            assert_eq!((n + 1, at), (count, AT));
            return Ok(answer);
        }
    }
    panic!("the last page ends it")
}

#[test]
fn rows_of_all_pages_are_one_list() {
    let pages = vec![
        page(PageEnd::More, PartOwned::Runs(vec![run(3), run(1)])),
        page(PageEnd::Cut, PartOwned::Runs(vec![run(2)])),
    ];
    let answer = take(&runs(3, None), None, pages).expect("whole");
    assert_eq!(answer.held, Held::Runs(vec![run(3), run(1), run(2)]));
    assert!(answer.cut);
    let same = take(&runs(3, None), Some(&answer), vec![page(PageEnd::Whole, PartOwned::Same)]).expect("whole");
    assert!(Arc::ptr_eq(&same, &answer));
    let refused = take(&runs(3, None), Some(&answer), vec![page(PageEnd::Whole, PartOwned::Refused(Refusal::Moving))]);
    assert_eq!(refused.expect("an answer too").refused(), Some(Refusal::Moving));
}

#[test]
fn lanes_go_on_over_pages_with_their_runs_numbered_anew() {
    let first = lane(0, &[1, 2], vec![item(1, 1, b"a"), item(0, 2, b"b")], LaneEnd::More);
    let rest = lane(0, &[3, 1], vec![item(0, 2, b"c"), item(1, 3, b"d")], LaneEnd::Whole(Stamp([1; 16])));
    let other = lane(1, &[], vec![], LaneEnd::Whole(Stamp([2; 16])));
    let pages = vec![
        page(PageEnd::More, PartOwned::Items(vec![first])),
        page(PageEnd::Whole, PartOwned::Items(vec![rest, other.clone()])),
    ];
    let answer = take(&items(2, 4), None, pages).expect("whole");
    let Held::Items(lanes) = &answer.held else { panic!("items") };
    assert_eq!(lanes[0].runs, [1, 2, 3].map(id));
    assert_eq!(lanes[0].items.iter().map(|i| i.run.0).collect::<Vec<_>>(), [1, 0, 2, 0]);
    assert_eq!(answer.stamps(), [Some(Stamp([1; 16])), Some(Stamp([2; 16]))]);

    // one lane stands, the other is read again: what stands counts against no limit
    let same = lane(0, &[], vec![], LaneEnd::Same(Stamp([1; 16])));
    let more = lane(1, &[1], vec![item(0, 1, b"x")], LaneEnd::Whole(Stamp([3; 16])));
    let after = take(&items(2, 1), Some(&answer), vec![page(PageEnd::Whole, PartOwned::Items(vec![same, more]))]).expect("whole");
    let Held::Items(now) = &after.held else { panic!("items") };
    assert!(Arc::ptr_eq(&now[0], &lanes[0]));
}

#[test]
fn a_page_that_is_not_what_was_asked_for_is_refused() {
    let whole = |part| vec![page(PageEnd::Whole, part)];
    let of_runs = |rows: Vec<RunRowOwned>| take(&runs(2, Some(id(9))), None, whole(PartOwned::Runs(rows))).map(drop);
    assert_eq!(of_runs(vec![run(1), run(2), run(3)]), Err(Wrong::TooMuch));
    assert_eq!(of_runs(vec![run(1), run(1)]), Err(Wrong::Row), "one twice");
    assert_eq!(of_runs(vec![run(9)]), Err(Wrong::Row), "the one it was to come after");
    assert_eq!(take(&runs(2, None), None, whole(PartOwned::Tracks(vec![]))), Err(Wrong::OtherKind));
    assert_eq!(take(&runs(2, None), None, whole(PartOwned::Items(vec![]))), Err(Wrong::OtherKind));
    assert_eq!(take(&runs(2, None), None, whole(PartOwned::Same)), Err(Wrong::NothingHeld));
    let more_of_same = vec![page(PageEnd::More, PartOwned::Same)];
    assert_eq!(take(&runs(2, None), None, more_of_same), Err(Wrong::OtherKind));

    let tracks = TracksAskOwned {
        lanes: LanesOwned::All,
        apart: vec![],
        after: None,
        rows: ROWS_MAX,
    };
    let two_kinds = vec![
        page(PageEnd::More, PartOwned::Tracks(vec![])),
        page(PageEnd::Whole, PartOwned::Runs(vec![])),
    ];
    assert_eq!(take(&Arc::new(AskOwned::Tracks(tracks)), None, two_kinds), Err(Wrong::OtherKind));
}

#[test]
fn a_lane_that_is_not_what_was_asked_for_is_refused() {
    let end = LaneEnd::Whole(Stamp([1; 16]));
    let of = |parts| take(&items(1, 2), None, vec![page(PageEnd::Whole, PartOwned::Items(parts))]).map(drop);
    assert_eq!(of(vec![lane(0, &[1], vec![item(0, 1, b""), item(0, 1, b"")], end)]), Ok(()));
    assert_eq!(of(vec![lane(1, &[], vec![], end)]), Err(Wrong::Row), "a lane past the last");
    assert_eq!(of(vec![lane(0, &[], vec![], end), lane(0, &[], vec![], end)]), Err(Wrong::Row), "one that ended");
    assert_eq!(
        of(vec![lane(0, &[1], vec![item(0, 2, b""), item(0, 1, b"")], end)]),
        Err(Wrong::Row),
        "back in time"
    );
    assert_eq!(of(vec![lane(0, &[1], vec![item(1, 1, b"")], end)]), Err(Wrong::Row), "a run it does not name");
    assert_eq!(of(vec![lane(0, &[1], (0..3).map(|n| item(0, n, b"")).collect(), end)]), Err(Wrong::TooMuch));
    assert_eq!(of(vec![lane(0, &[1], vec![item(0, 1, b"12345")], end)]), Err(Wrong::TooMuch), "a longer head");
    assert_eq!(of(vec![lane(0, &[], vec![], LaneEnd::More)]), Err(Wrong::Missing), "no end");
    assert_eq!(of(vec![]), Err(Wrong::Missing));
    assert_eq!(of(vec![lane(0, &[], vec![], LaneEnd::Same(Stamp([1; 16])))]), Err(Wrong::NothingHeld));
}

#[test]
fn pages_are_of_one_version_and_bounded_in_bytes() {
    let ask = runs(9, None);
    let mut collect = Collect::new(Arc::clone(&ask), None);
    assert_eq!(collect.take(page(PageEnd::More, PartOwned::Runs(vec![run(1)])), NONE), Ok(None));
    let later = PageOwned {
        at: At { version: 6, ..AT },
        ..page(PageEnd::Whole, PartOwned::Runs(vec![run(2)]))
    };
    assert_eq!(collect.take(later, NONE), Err(Wrong::OtherVersion));

    // what was given so far is of a version that is gone
    let mut collect = Collect::new(Arc::clone(&ask), None);
    assert_eq!(collect.take(page(PageEnd::More, PartOwned::Runs(vec![run(1)])), NONE), Ok(None));
    let gone = PageOwned {
        at: At { version: 6, ..AT },
        ..page(PageEnd::Whole, PartOwned::Refused(Refusal::VersionGone))
    };
    let (_, answer) = collect.take(gone, NONE).expect("an answer").expect("its end");
    assert_eq!(answer.refused(), Some(Refusal::VersionGone));

    let most = Bytes::new(u64::try_from(ANSWER_MAX).expect("fits"));
    let mut collect = Collect::new(ask, None);
    assert_eq!(collect.take(page(PageEnd::More, PartOwned::Runs(vec![run(1)])), most), Ok(None));
    assert_eq!(
        collect.take(page(PageEnd::Whole, PartOwned::Runs(vec![run(2)])), Bytes::new(1)),
        Err(Wrong::TooLarge)
    );
}

#[test]
fn a_definition_has_the_hash_it_is_asked_by() {
    let bytes = b"a definition".to_vec();
    let hash = ww_self::signature::api_hash(&bytes).to_vec();
    let ask = Arc::new(AskOwned::Types(TypesAskOwned {
        bundles: vec![BundleNameOwned { hash }, BundleNameOwned { hash: vec![0; 8] }],
    }));
    let row = |bundle, held| BundleRowOwned { bundle, held };
    let of = |rows| take(&ask, None, vec![page(PageEnd::Whole, PartOwned::Types(rows))]).map(|a| a.held.clone());
    let here = BundleHeldOwned::Here(bytes);
    let none = BundleHeldOwned::NotKnown;
    assert_eq!(
        of(vec![row(1, none.clone()), row(0, here.clone())]),
        Ok(Held::Types(vec![here.clone(), none.clone()]))
    );
    assert_eq!(of(vec![row(1, here.clone()), row(0, none.clone())]), Err(Wrong::Hash));
    assert_eq!(of(vec![row(0, here.clone())]), Err(Wrong::Missing));
    assert_eq!(of(vec![row(0, here), row(0, none.clone())]), Err(Wrong::Row));
    assert_eq!(of(vec![row(2, none)]), Err(Wrong::Row));
}

#[test]
fn a_head_is_bounded_where_the_ask_wants_items_whole() {
    let AskOwned::Items(ask) = &*items(1, 1) else { panic!("items") };
    let ask = Arc::new(AskOwned::Items(ItemsAskOwned { head: None, ..ask.clone() }));
    let of = |len| {
        let item = item(0, 1, &vec![0; len]);
        take(
            &ask,
            None,
            vec![page(
                PageEnd::Whole,
                PartOwned::Items(vec![lane(0, &[1], vec![item], LaneEnd::Whole(Stamp([1; 16])))]),
            )],
        )
    };
    let most = usize::try_from(ROW_BYTES_MAX.get()).expect("fits");
    assert!(of(most).is_ok());
    assert_eq!(of(most + 1), Err(Wrong::TooMuch));
}
