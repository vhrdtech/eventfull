//! Every count that a message names, at its limit and one past it.

use eventfull_core::{ANCHORS_MAX, ProjectId, RunId, TrackId};
use eventfull_marks_api::limits::{
    APART_MAX, ASKS_MAX, BUNDLES_MAX, CALL_MAX, CALLED_MAX, CLOCKS_MAX, CONTRACTS_MAX, HASH_MAX, ITEMS_MAX, LANES_MAX, MOVED_MAX, NAME_MAX,
    PAGE_ROWS_MAX, QUESTION_MAX, RANGES_MAX, ROWS_MAX, RUNS_MAX, SHOWS_MAX,
};
use eventfull_marks_api::*;
use eventfull_time::ClockKey;
use exact_units::Count;
use shrink_wrap::prelude::*;

use crate::samples::{self, CLOCK, LANE, span};

/// Checks that `make` of `max` passes and of one more is refused for `what`.
fn holds(what: What, max: usize, make: impl Fn(usize) -> Result<(), Bad>) {
    assert_eq!(make(max), Ok(()), "{what}: {max} pass");
    assert_eq!(make(max + 1), Err(Bad::TooMuch { what, has: max + 1, max }));
}

fn count(n: usize) -> u32 {
    u32::try_from(n).expect("fits")
}

fn up(body: UpBodyOwned) -> Result<(), Bad> {
    UpOwned::read(&UpOwned { number: 1, taken: 0, body }.to_ww_bytes_owned().expect("encodes")).map(drop)
}

fn down(body: DownBodyOwned) -> Result<(), Bad> {
    DownOwned::read(&DownOwned { number: 1, taken: 0, body }.to_ww_bytes_owned().expect("encodes")).map(drop)
}

fn page(part: PartOwned) -> Result<(), Bad> {
    down(DownBodyOwned::Page(PageOwned {
        ask: AskId(1),
        at: samples::AT,
        end: PageEnd::Whole,
        stamp: None,
        part,
    }))
}

fn lanes(n: usize) -> Vec<LaneKey> {
    (0..).take(n).map(|t| LaneKey::from(TrackId(t))).collect()
}

fn projects(n: usize) -> Vec<ProjectId> {
    (0_u128..).take(n).map(|p| ProjectId(p.to_le_bytes())).collect()
}

fn clocks(n: usize) -> Vec<ClockKey> {
    (0..).take(n).map(ClockKey).collect()
}

fn items(lanes: Vec<LaneKey>, apart: Vec<ProjectId>, ranges: RangesOwned, most: u32) -> Result<(), Bad> {
    AskOwned::Items(ItemsAskOwned { lanes, apart, ranges, head: None, items: Count::new(most) }).check()
}

#[test]
fn asks_hold_their_limits() {
    let all = || RangesOwned::All;
    holds(What::Lanes, LANES_MAX, |n| items(lanes(n), vec![], all(), 1));
    holds(What::Apart, APART_MAX, |n| items(vec![LANE], projects(n), all(), 1));
    let most = usize::try_from(ITEMS_MAX.get()).expect("fits");
    holds(What::Items, most, |n| items(vec![LANE], vec![], all(), count(n)));
    let one = |clock| ClockRangesOwned { clock, ranges: vec![] };
    holds(What::Clocks, CLOCKS_MAX, |n| {
        items(vec![LANE], vec![], RangesOwned::Of(clocks(n).into_iter().map(one).collect()), 1)
    });
    holds(What::Ranges, RANGES_MAX, |n| {
        let half = |clock, n| ClockRangesOwned { clock, ranges: vec![span(0, 1); n] };
        items(vec![LANE], vec![], RangesOwned::Of(vec![half(CLOCK, 1), half(ClockKey(1), n - 1)]), 1)
    });
    let rows = usize::try_from(ROWS_MAX.get()).expect("fits");
    let tracks = |lanes, rows| AskOwned::Tracks(TracksAskOwned { lanes, apart: vec![], after: None, rows: Count::new(rows) }).check();
    holds(What::Rows, rows, |n| tracks(LanesOwned::All, count(n)));
    holds(What::Lanes, LANES_MAX, |n| tracks(LanesOwned::Of(lanes(n)), 1));
    let named = |clocks, rows| AskOwned::Clocks(ClocksAskOwned { clocks, rows: Count::new(rows) }).check();
    holds(What::Clocks, CLOCKS_MAX, |n| named(ClocksOfOwned::Of(clocks(n)), 1));
    holds(What::Rows, rows, |n| named(ClocksOfOwned::All, count(n)));
    holds(What::Runs, RUNS_MAX, |n| runs(RunsOfOwned::Of((0..).take(n).map(run).collect()), 1));
    holds(What::Rows, rows, |n| runs(RunsOfOwned::All, count(n)));
    holds(What::Rows, rows, |n| {
        let lanes = LanesOwned::All;
        AskOwned::User(UserAskOwned {
            lanes,
            with_trackless: false,
            ranges: all(),
            after: None,
            rows: Count::new(count(n)),
        })
        .check()
    });
    let types = |bundles| AskOwned::Types(TypesAskOwned { bundles }).check();
    holds(What::Types, BUNDLES_MAX, |n| {
        types((0_u64..).take(n).map(|h| BundleNameOwned { hash: h.to_le_bytes().to_vec() }).collect())
    });
    holds(What::Hash, HASH_MAX, |n| types(vec![BundleNameOwned { hash: vec![0; n] }]));
}

fn run(nonce: u64) -> RunId {
    RunId { record: [0; 16], nonce }
}

fn runs(runs: RunsOfOwned, rows: u32) -> Result<(), Bad> {
    let (lanes, ranges, apart) = (LanesOwned::All, RangesOwned::All, vec![]);
    AskOwned::Runs(RunsAskOwned {
        runs,
        lanes,
        apart,
        ranges,
        after: None,
        rows: Count::new(rows),
        with_records: false,
    })
    .check()
}

#[test]
fn what_is_named_twice_is_refused_by_name() {
    assert_eq!(items(vec![LANE, LANE], vec![], RangesOwned::All, 1), Err(Bad::Twice(What::Lanes)));
    let twice = vec![ClockRangesOwned { clock: CLOCK, ranges: vec![] }; 2];
    assert_eq!(items(vec![LANE], vec![], RangesOwned::Of(twice), 1), Err(Bad::Twice(What::Clocks)));
    assert_eq!(Bad::Twice(What::Lanes).refusal(), Refusal::Malformed);
    assert_eq!(Bad::TooMuch { what: What::Lanes, has: 2, max: 1 }.refusal(), Refusal::TooMuch);
    let want = |keep, id| WantOwned {
        view: ViewId(1),
        keep,
        asks: vec![NewAskOwned { id, held: vec![], ask: AskOwned::Project }],
    };
    assert_eq!(up(UpBodyOwned::Want(want(vec![AskId(3)], AskId(3)))), Err(Bad::Twice(What::Asks)));
}

#[test]
fn messages_of_a_window_hold_their_limits() {
    holds(What::Asks, ASKS_MAX, |n| {
        up(UpBodyOwned::Want(WantOwned {
            view: ViewId(1),
            keep: (0..).take(n).map(AskId).collect(),
            asks: vec![],
        }))
    });
    holds(What::Stamps, 1, |n| {
        let ask = NewAskOwned { id: AskId(1), held: vec![None; n], ask: AskOwned::Project };
        up(UpBodyOwned::Want(WantOwned { view: ViewId(1), keep: vec![], asks: vec![ask] }))
    });
    holds(What::Question, QUESTION_MAX, |n| {
        let (items, values) = (Count::new(1), Count::new(1));
        up(UpBodyOwned::Question(QuestionAskOwned {
            id: QuestionId(1),
            question: "a".repeat(n),
            items,
            values,
        }))
    });
    holds(What::Call, CALL_MAX, |n| up(UpBodyOwned::Call(CallAskOwned { id: CallId(1), bytes: vec![0; n] })));
    let hello = |names: Vec<String>| {
        let contract = |name| ContractOwned { name, wire: VERSION, hash: None };
        up(UpBodyOwned::Hello(HelloOwned {
            contracts: names.into_iter().map(contract).collect(),
            message: limits::MESSAGE_MAX,
            on_the_way: limits::ON_THE_WAY_MAX,
            session: None,
            may: May::default(),
        }))
    };
    holds(What::Contracts, CONTRACTS_MAX, |n| hello((0..n).map(|c| c.to_string()).collect()));
    holds(What::Name, NAME_MAX, |n| hello(vec!["a".repeat(n)]));
}

#[test]
fn messages_of_a_home_hold_their_limits() {
    let news = |tracks, runs| down(DownBodyOwned::News(NewsOwned { at: samples::AT, tracks, runs, lanes: false, project: false }));
    holds(What::Moved, MOVED_MAX, |n| {
        news(MovedOwned::Of((0..).take(n).map(TrackId).collect()), RunMovedOwned::Any)
    });
    holds(What::Runs, MOVED_MAX, |n| {
        news(MovedOwned::Any, RunMovedOwned::Of((0..).take(n).map(run).collect()))
    });
    holds(What::Call, CALLED_MAX, |n| {
        down(DownBodyOwned::Called(CalledOwned { id: CallId(1), end: CallEndOwned::Refused(vec![0; n]) }))
    });
    let holed = samples::lane_part();
    holds(What::Rows, PAGE_ROWS_MAX, |n| {
        let (items, holes) = (holed.items.clone(), vec![holed.holes[0]; n - 1]);
        page(PartOwned::Items(vec![LanePartOwned { items, holes, ..holed.clone() }]))
    });
    holds(What::Lanes, LANES_MAX, |n| {
        let empty = |lane| LanePartOwned {
            lane,
            clock: None,
            runs: vec![],
            items: vec![],
            holes: vec![],
            end: LaneEnd::NotKnown,
        };
        page(PartOwned::Items((0..count(n)).map(empty).collect()))
    });
    holds(What::Types, BUNDLES_MAX, |n| {
        page(PartOwned::Types(
            (0..count(n)).map(|bundle| BundleRowOwned { bundle, held: BundleHeldOwned::NotKnown }).collect(),
        ))
    });
    let shows = RunShows { lane: LANE, depth: 0, range: None, put: None, concurrent: false };
    holds(What::Lanes, SHOWS_MAX, |n| {
        let (stage, record) = (RunStage::Closed, RecordHeldOwned::None);
        let (hidden, removed, more_shows) = (false, false, Count::new(0));
        page(PartOwned::Runs(vec![RunRowOwned {
            id: run(1),
            stage,
            hidden,
            removed,
            shows: vec![shows; n],
            more_shows,
            record,
        }]))
    });
    holds(What::Anchors, ANCHORS_MAX, |n| {
        let mut row = samples::user_row();
        if let UserHeldOwned::Here(item) = &mut row.item {
            item.anchors = vec![item.anchors[0].clone(); n];
        }
        page(PartOwned::User(UserPartOwned { items: vec![row], actors: vec![] }))
    });
}

#[test]
fn a_part_that_points_nowhere_is_refused() {
    let part = samples::lane_part();
    let with = |change: fn(&mut LanePartOwned)| {
        let mut part = part.clone();
        change(&mut part);
        page(PartOwned::Items(vec![part]))
    };
    assert_eq!(with(|_| ()), Ok(()));
    assert_eq!(with(|p| p.items[0].run = UNib32(1)), Err(Bad::NoPlace(What::Runs)));
    assert_eq!(with(|p| p.holes[0].layer = UNib32(1)), Err(Bad::NoPlace(What::Runs)));
    assert_eq!(with(|p| p.items[0].end = eventfull_time::Tick(-9)), Err(Bad::NoPlace(What::Items)));
    assert_eq!(with(|p| p.items[0].head = vec![0; 9]), Err(Bad::TooMuch { what: What::Head, has: 9, max: 8 }));
    assert_eq!(page(PartOwned::Items(vec![part.clone(), part])), Err(Bad::Twice(What::Lanes)));
}
