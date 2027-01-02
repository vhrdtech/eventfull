//! Asks, and answers taken apart.

use std::sync::Arc;

use eventfull_core::{EntryRef, UserItemOwned};
use eventfull_marks_api::limits::{ITEMS_MAX, ROWS_MAX};
use eventfull_marks_api::{
    AskOwned, ClocksAskOwned, ClocksOfOwned, ItemsAskOwned, LaneKey, LanesOwned, RangesOwned, RunsAskOwned, RunsOfOwned, TracksAskOwned,
    UserAskOwned, UserHeldOwned, ViewId,
};
use eventfull_source::{Answer, Held, Here, LaneHeld, ViewSource};

use crate::maker::Rig;

/// Every track.
pub fn tracks() -> TracksAskOwned {
    TracksAskOwned {
        lanes: LanesOwned::All,
        apart: vec![],
        after: None,
        rows: ROWS_MAX,
    }
}

/// Every run, with its record.
pub fn runs() -> RunsAskOwned {
    RunsAskOwned {
        runs: RunsOfOwned::All,
        lanes: LanesOwned::All,
        apart: vec![],
        ranges: RangesOwned::All,
        after: None,
        rows: ROWS_MAX,
        with_records: true,
    }
}

/// Every user item.
pub fn user() -> UserAskOwned {
    UserAskOwned {
        lanes: LanesOwned::All,
        with_trackless: true,
        ranges: RangesOwned::All,
        after: None,
        rows: ROWS_MAX,
    }
}

/// Every clock and map.
pub fn clocks() -> ClocksAskOwned {
    ClocksAskOwned { clocks: ClocksOfOwned::All, rows: ROWS_MAX }
}

/// Every item of `lanes`, whole.
pub fn items(lanes: &[LaneKey]) -> ItemsAskOwned {
    ItemsAskOwned {
        lanes: lanes.to_vec(),
        apart: vec![],
        ranges: RangesOwned::All,
        head: None,
        items: ITEMS_MAX,
    }
}

/// Each list of the project, whole.
pub fn all_lists() -> Vec<Arc<AskOwned>> {
    let all = [
        AskOwned::Project,
        AskOwned::Clocks(clocks()),
        AskOwned::Tracks(tracks()),
        AskOwned::Runs(runs()),
        AskOwned::User(user()),
    ];
    all.map(Arc::new).into()
}

/// The answer to `ask` once everything arrived.
pub fn settled(rig: &impl Rig, source: &impl ViewSource, ask: &AskOwned) -> Arc<Answer> {
    rig.settle();
    let got = source.get(ask);
    assert_eq!(got.here, Here::Whole, "{ask:?}");
    got.answer.expect("one that is whole is there")
}

/// The answer to `ask`, asked by a view of its own that then goes.
pub fn answer(rig: &impl Rig, ask: AskOwned) -> Arc<Answer> {
    let (view, ask) = (ViewId(99), Arc::new(ask));
    rig.source().want(view, std::slice::from_ref(&ask));
    let answer = settled(rig, rig.source(), &ask);
    rig.source().want(view, &[]);
    answer
}

/// The lanes of an answer of items.
pub fn rows_of(answer: &Answer) -> &[Arc<LaneHeld>] {
    match &answer.held {
        Held::Items(lanes) => lanes,
        other => panic!("no items: {other:?}"),
    }
}

/// The user items of an answer.
pub fn user_rows(answer: &Answer) -> Vec<(EntryRef, UserItemOwned)> {
    let Held::User(part) = &answer.held else {
        panic!("no user items: {answer:?}")
    };
    let item = |r: &eventfull_marks_api::UserRowOwned| match &r.item {
        UserHeldOwned::Here(item) => (r.id, item.clone()),
        other => panic!("not here: {other:?}"),
    };
    part.items.iter().map(item).collect()
}
