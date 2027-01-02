//! The promises, a test each.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use eventfull_core::{EntryRef, RunId};
use eventfull_marks_api::limits::{CALL_MAX, CALLS_MAX, LANES_MAX, PAGE_ROWS_MAX, QUESTIONS_MAX};
use eventfull_marks_api::{
    AskOwned, BundleNameOwned, ClockRangesOwned, ItemsAskOwned, LaneEnd, LanesOwned, May, MovedOwned, QuestionEnd, RangesOwned,
    RecordHeldOwned, Refusal, RunMovedOwned, RunStage, TracksAskOwned, TypesAskOwned, UserAskOwned, ViewId,
};
use eventfull_source::{Answer, CallGot, Edit, EditId, EditPhase, Held, Here, Laid, NotTaken, Question, QuestionGot, Seen, ViewSource};
use eventfull_time::{ClockKey, Tick, TickSpan};
use exact_units::{Bytes, Count};

use crate::asks::{all_lists, answer, clocks, items, rows_of, runs, settled, tracks, user, user_rows};
use crate::maker::{Maker, Rig};
use crate::world::{DEVICE, HOST, World, lane, marker, reply, track};

const ALL: May = May { question: true, call: true };
const NOTHING: May = May { question: false, call: false };
const VIEW: ViewId = ViewId(1);

fn want(source: &impl ViewSource, ask: AskOwned) -> Arc<AskOwned> {
    let ask = Arc::new(ask);
    source.want(VIEW, std::slice::from_ref(&ask));
    ask
}

fn track_rows(answer: &Answer) -> &[eventfull_marks_api::TrackRowOwned] {
    if let Held::Tracks(rows) = &answer.held {
        rows
    } else {
        panic!("no tracks: {answer:?}")
    }
}

fn run_rows(answer: &Answer) -> &[eventfull_marks_api::RunRowOwned] {
    if let Held::Runs(rows) = &answer.held {
        rows
    } else {
        panic!("no runs: {answer:?}")
    }
}

/// Tracks, runs, clocks, counts and user items.
pub fn lists_have_what_the_project_has(maker: &impl Maker) {
    let world = World::new();
    let old = world.closed(1, 3, 0..10);
    let new = world.unshown(2, 1, 5..8);
    world.show_within(new, 1, 5..8);
    let device = world.on_device(3, 9, 0..4);
    let live = world.begin(4, 2, 0);
    let (first, second) = (world.item_id(1), world.item_id(2));
    world.write(marker(first, Some(1), 3, "on a track"));
    world.write(reply(second, first, "an answer"));
    let rig = maker.make(&world.store, NOTHING);

    let project = answer(&rig, AskOwned::Project);
    let Held::Project(facts) = &project.held else {
        panic!("{project:?}")
    };
    assert_eq!(facts.id, world.store.project().id());
    assert_eq!(
        (facts.lanes, facts.runs, facts.user_items),
        (Count::new(4), Some(Count::new(4)), Some(Count::new(2)))
    );

    let listed = answer(&rig, AskOwned::Tracks(tracks()));
    let rows = track_rows(&listed);
    let lanes: BTreeSet<_> = rows.iter().map(|t| t.lane).collect();
    assert_eq!(lanes, [1, 2, 3, 9].map(lane).into());
    let of = |n: u32| rows.iter().find(|t| t.lane == lane(n)).expect("listed");
    assert_eq!((of(2).run, of(2).clock, of(2).def.label.as_str()), (old, HOST, "rx[2]"));
    assert_eq!((of(1).run, of(9).run, of(9).clock), (new, device, DEVICE));

    let listed = answer(&rig, AskOwned::Runs(runs()));
    let rows = run_rows(&listed);
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [live.id(), device, new, old], "the newest first");
    assert_eq!(
        rows.iter().map(|r| r.stage).collect::<Vec<_>>(),
        [RunStage::Live, RunStage::Closed, RunStage::Closed, RunStage::Closed]
    );
    let shows = |at: usize| rows[at].shows.iter().map(|s| (s.lane, s.depth)).collect::<BTreeSet<_>>();
    assert_eq!(
        shows(3),
        [(lane(1), 1), (lane(2), 0), (lane(3), 0)].into(),
        "below the newer run on the first track"
    );
    assert_eq!(shows(0), BTreeSet::new(), "not put yet");
    let RecordHeldOwned::Here(record) = &rows[3].record else {
        panic!("{:?}", rows[3].record)
    };
    assert_eq!(*record, world.store.run_record(old).expect("its record"));

    drop(live);
}

/// Clocks with the maps between them, user items with what answers them.
pub fn clocks_and_user_items_are_listed(maker: &impl Maker) {
    let world = World::new();
    world.closed(1, 2, 0..10);
    world.on_device(3, 9, 0..4);
    let (first, second) = (world.item_id(1), world.item_id(2));
    world.write(marker(first, Some(1), 3, "on a track"));
    world.write(reply(second, first, "an answer"));
    let rig = maker.make(&world.store, NOTHING);
    let listed = answer(&rig, AskOwned::Clocks(clocks()));
    let Held::Clocks(part) = &listed.held else { panic!("{listed:?}") };
    assert_eq!(
        part.clocks.iter().map(|c| (c.key, c.label.as_str())).collect::<Vec<_>>(),
        [(HOST, "host"), (DEVICE, "device")]
    );
    assert_eq!(part.maps.iter().map(|m| (m.map.from, m.map.to)).collect::<Vec<_>>(), [(DEVICE, HOST)]);

    let listed = user_rows(&answer(&rig, AskOwned::User(user())));
    assert_eq!(
        listed,
        [
            (first, marker(first, Some(1), 3, "on a track")),
            (second, reply(second, first, "an answer"))
        ]
    );
    let of_lane = |n| UserAskOwned {
        lanes: LanesOwned::Of(vec![lane(n)]),
        with_trackless: false,
        ..user()
    };
    assert_eq!(user_rows(&answer(&rig, AskOwned::User(of_lane(1)))), listed, "an answer goes where its item is");
    assert_eq!(user_rows(&answer(&rig, AskOwned::User(of_lane(2)))), []);
}

/// Merged layers, holes and open items as the store itself gives them.
pub fn items_are_those_of_the_timeline(maker: &impl Maker) {
    let world = World::new();
    world.closed(1, 2, 0..200);
    world.show_within(world.unshown(2, 1, 50..60), 1, 50..60);
    let mut live = world.begin(3, 2, 0);
    world.show_one(live.id(), 2);
    live.push(2, 300..310, b"open");
    let rig = maker.make(&world.store, NOTHING);
    let got = answer(&rig, AskOwned::Items(items(&[lane(2), lane(1)])));
    let timeline = world.store.timeline().expect("a timeline");
    for (held, n) in rows_of(&got).iter().zip([2, 1]) {
        let whole = timeline.track(track(n)).expect("a track").items(None).expect("read");
        assert_eq!(held.clock, Some(HOST));
        let run = |at: shrink_wrap::prelude::UNib32| held.runs[at.0 as usize];
        let rows: Vec<_> = held.items.iter().map(|i| (run(i.run), run(i.layer), i.start.0, i.end.0, i.head.clone())).collect();
        let expected: Vec<_> = whole.items.into_iter().map(|i| (i.run(), i.layer, i.start, i.end, i.payload)).collect();
        assert_eq!(rows, expected);
        let holes: Vec<_> = held.holes.iter().map(|h| (run(h.run), run(h.layer), h.span)).collect();
        assert_eq!(holes, whole.holes.iter().map(|h| (h.run, h.layer, h.span)).collect::<Vec<_>>());
    }
    let is_open = rows_of(&got)[0].items.iter().any(|i| i.open && i.head == b"open");
    assert!(is_open, "the open item of a live run is there");
    drop(live);
}

/// The same `Arc`, so a view may compare pointers.
pub fn an_answer_without_a_change_is_the_same_one(maker: &impl Maker) {
    let world = World::new();
    world.closed(1, 2, 0..10);
    let rig = maker.make(&world.store, NOTHING);
    let mut asks = all_lists();
    asks.push(Arc::new(AskOwned::Items(items(&[lane(1), lane(2)]))));
    rig.source().want(VIEW, &asks);
    let first: Vec<_> = asks.iter().map(|a| settled(&rig, rig.source(), a)).collect();
    // a marker on time alone is in none of these but the user items and the counts
    world.write(marker(world.item_id(1), None, 4, "here"));
    for (ask, before) in asks.iter().zip(&first) {
        let after = settled(&rig, rig.source(), ask);
        let moves = matches!(**ask, AskOwned::Project | AskOwned::User(_));
        assert_eq!(!Arc::ptr_eq(&after, before), moves, "{ask:?}");
        assert!(rig.source().get(ask).at.is_some_and(|at| at.version >= rig.at().version), "{ask:?}");
    }
}

/// Of an answer over two lanes the other one stays the same `Arc`.
pub fn only_the_lane_that_moved_is_read_again(maker: &impl Maker) {
    let world = World::new();
    world.closed(1, 2, 0..10);
    let over = world.begin(2, 2, 0).close();
    let rig = maker.make(&world.store, NOTHING);
    let ask = want(rig.source(), AskOwned::Items(items(&[lane(1), lane(2)])));
    let before = settled(&rig, rig.source(), &ask);
    world.show_one(over, 2);
    let after = settled(&rig, rig.source(), &ask);
    assert!(Arc::ptr_eq(&rows_of(&before)[0], &rows_of(&after)[0]), "a lane that did not move is kept");
    assert!(!Arc::ptr_eq(&before, &after), "another lane moved");
}

/// Without asking again: a view that wants an answer has the newest.
pub fn what_is_written_comes(maker: &impl Maker) {
    let world = World::new();
    let mut live = world.begin(1, 1, 0);
    world.show(live.id());
    let rig = maker.make(&world.store, NOTHING);
    let ask = want(rig.source(), AskOwned::Items(items(&[lane(1)])));
    let listed = Arc::new(AskOwned::Runs(runs()));
    rig.source().want(ViewId(2), std::slice::from_ref(&listed));
    let woken = Arc::new(AtomicU64::new(0));
    let count = Arc::clone(&woken);
    rig.source().on_news(Arc::new(move || _ = count.fetch_add(1, Ordering::Relaxed)));
    for n in 1..4 {
        let before = woken.load(Ordering::Relaxed);
        live.push(1, n * 100..n * 100 + 70, b"x");
        let got = settled(&rig, rig.source(), &ask);
        assert_eq!(rows_of(&got)[0].items.len() as i64, n * 70);
        assert!(woken.load(Ordering::Relaxed) > before, "the window is told");
    }
    assert_eq!(run_rows(&settled(&rig, rig.source(), &listed))[0].stage, RunStage::Live);
    live.close();
    assert_eq!(run_rows(&settled(&rig, rig.source(), &listed))[0].stage, RunStage::Closed);
    let all_ended = rows_of(&settled(&rig, rig.source(), &ask))[0].items.iter().all(|i| !i.open);
    assert!(all_ended, "no item of a closed run is open");
}

/// Each reader of the news is told once.
pub fn news_name_what_moved(maker: &impl Maker) {
    let world = World::new();
    world.closed(1, 3, 0..10);
    let mut live = world.begin(2, 3, 0);
    world.show(live.id());
    live.push(1, 20..21, b"x");
    live.push(2, 20..21, b"x");
    let rig = maker.make(&world.store, NOTHING);
    want(rig.source(), AskOwned::Items(items(&[lane(1)])));
    rig.settle();
    let mut seen = Seen::default();
    rig.source().news(&mut seen);
    assert_eq!(rig.source().news(&mut seen), None, "told already");
    live.push(2, 21..22, b"x");
    rig.settle();
    let news = rig.source().news(&mut seen).expect("one track moved");
    assert_eq!(news.tracks, MovedOwned::Of(vec![track(2)]));
    assert_eq!((news.runs, news.lanes, news.project), (RunMovedOwned::Of(vec![]), false, false));
    world.write(marker(world.item_id(1), None, 4, "here"));
    rig.settle();
    let news = rig.source().news(&mut seen).expect("an entry was made");
    assert!(news.project, "a user item was written");
    let run = live.close();
    rig.settle();
    let news = rig.source().news(&mut seen).expect("a run closed");
    let is_told = match news.runs {
        RunMovedOwned::Of(runs) => runs.contains(&run),
        _ => true,
    };
    assert!(is_told);
}

/// More rows than a page has, and more bytes than a message.
pub fn long_answers_come_whole(maker: &impl Maker) {
    let world = World::new();
    let count = i64::try_from(PAGE_ROWS_MAX).expect("fits") * 2 + 7;
    world.closed(1, 1, 0..count);
    let mut large = world.begin(2, 2, 0);
    large.push(2, 0..40, &vec![7; 100_000]);
    world.show_one(large.close(), 2);
    for seed in 10..22 {
        world.begin(seed, 0, 300_000).close();
    }
    let rig = maker.make(&world.store, NOTHING);
    let got = answer(&rig, AskOwned::Items(items(&[lane(1), lane(2)])));
    let lanes = rows_of(&got);
    assert!(!got.cut);
    assert_eq!(lanes[0].items.iter().map(|i| i.start.0).collect::<Vec<_>>(), (0..count).collect::<Vec<_>>());
    assert_eq!(lanes[1].items.len(), 40);
    assert!(lanes[1].items.iter().all(|i| i.head.len() == 100_000));
    let got = answer(&rig, AskOwned::Runs(runs()));
    assert_eq!(run_rows(&got).len(), 14);
    assert!(!got.cut);
}

/// By asking for what comes after it.
pub fn a_cut_list_goes_on_after_its_last_row(maker: &impl Maker) {
    let world = World::new();
    for seed in 1..8 {
        world.closed(seed, 7, 0..1);
        world.write(marker(world.item_id(seed), Some(1), 0, "x"));
    }
    let rig = maker.make(&world.store, NOTHING);
    let whole = answer(&rig, AskOwned::Tracks(tracks()));
    let mut seen = Vec::new();
    loop {
        let after = seen.last().map(|t: &eventfull_marks_api::TrackRowOwned| t.lane);
        let part = answer(&rig, AskOwned::Tracks(TracksAskOwned { after, rows: Count::new(3), ..tracks() }));
        seen.extend_from_slice(track_rows(&part));
        if !part.cut {
            break;
        }
        assert_eq!(track_rows(&part).len(), 3);
    }
    assert_eq!(seen, track_rows(&whole));

    let whole = answer(&rig, AskOwned::Runs(runs()));
    let first = answer(&rig, AskOwned::Runs(eventfull_marks_api::RunsAskOwned { rows: Count::new(4), ..runs() }));
    let after = run_rows(&first).last().map(|r| r.id);
    let rest = answer(&rig, AskOwned::Runs(eventfull_marks_api::RunsAskOwned { after, ..runs() }));
    assert_eq!((first.cut, rest.cut), (true, false));
    assert_eq!([run_rows(&first), run_rows(&rest)].concat(), run_rows(&whole));

    let whole = user_rows(&answer(&rig, AskOwned::User(user())));
    let first = answer(&rig, AskOwned::User(UserAskOwned { rows: Count::new(4), ..user() }));
    let after = user_rows(&first).last().map(|r| r.0);
    let rest = answer(&rig, AskOwned::User(UserAskOwned { after, ..user() }));
    assert_eq!((first.cut, rest.cut), (true, false));
    assert_eq!([user_rows(&first), user_rows(&rest)].concat(), whole);
}

/// The lane it is reached in has the first of its items.
pub fn lanes_past_the_limit_of_items_are_cut(maker: &impl Maker) {
    let world = World::new();
    world.closed(1, 3, 0..10);
    let rig = maker.make(&world.store, NOTHING);
    let ask = ItemsAskOwned { items: Count::new(15), ..items(&[lane(1), lane(2), lane(3)]) };
    let got = answer(&rig, AskOwned::Items(ask));
    let lanes: Vec<_> = rows_of(&got).iter().map(|l| (l.items.len(), l.end == LaneEnd::Cut)).collect();
    assert_eq!(lanes, [(10, false), (5, true), (0, true)]);
    assert!(got.cut);
}

/// With how long the item is.
pub fn heads_are_the_first_bytes(maker: &impl Maker) {
    let world = World::new();
    let mut run = world.begin(1, 1, 0);
    run.push(1, 0..1, b"abcdefgh");
    world.show(run.close());
    let rig = maker.make(&world.store, NOTHING);
    let ask = ItemsAskOwned { head: Some(Bytes::new(3)), ..items(&[lane(1)]) };
    let got = answer(&rig, AskOwned::Items(ask));
    let item = &rows_of(&got)[0].items[0];
    assert_eq!((&item.head[..], item.len.get()), (&b"abc"[..], 8));
}

/// A lane, a run, a definition and a clock that there are not.
pub fn what_is_not_there_is_said(maker: &impl Maker) {
    let world = World::new();
    world.closed(1, 1, 0..3);
    world.on_device(2, 9, 0..4);
    let rig = maker.make(&world.store, NOTHING);
    let on = |clock: ClockKey, ranges: &[(i64, i64)]| {
        let ranges = ranges.iter().map(|(a, b)| TickSpan::new(Tick(*a), Tick(*b)).expect("ordered")).collect();
        RangesOwned::Of(vec![ClockRangesOwned { clock, ranges }])
    };
    let ask = ItemsAskOwned {
        ranges: on(HOST, &[(0, 1), (2, 9)]),
        ..items(&[lane(77), lane(1), lane(9)])
    };
    let got = answer(&rig, AskOwned::Items(ask));
    let lanes = rows_of(&got);
    assert_eq!(lanes[0].end, LaneEnd::NotKnown);
    assert_eq!(lanes[1].items.iter().map(|i| i.start.0).collect::<Vec<_>>(), [0, 2]);
    assert_eq!(lanes[2].end, LaneEnd::OtherClock(DEVICE));

    let some = TracksAskOwned { lanes: LanesOwned::Of(vec![lane(77), lane(1)]), ..tracks() };
    assert_eq!(track_rows(&answer(&rig, AskOwned::Tracks(some))).len(), 1);
    let no_run = eventfull_marks_api::RunsOfOwned::Of(vec![RunId { record: [1; 16], nonce: 0 }]);
    let none = answer(&rig, AskOwned::Runs(eventfull_marks_api::RunsAskOwned { runs: no_run, ..runs() }));
    assert_eq!(run_rows(&none), []);
    let types = TypesAskOwned { bundles: vec![BundleNameOwned { hash: vec![1; 8] }] };
    let types = answer(&rig, AskOwned::Types(types));
    assert_eq!(types.held, Held::Types(vec![eventfull_marks_api::BundleHeldOwned::NotKnown]));
}

/// By name, and the source goes on.
pub fn a_bad_ask_is_refused(maker: &impl Maker) {
    let world = World::new();
    world.closed(1, 1, 0..3);
    let rig = maker.make(&world.store, NOTHING);
    let many: Vec<_> = (0..=u32::try_from(LANES_MAX).expect("fits"))
        .map(|n| eventfull_core::TrackId(n.into()).into())
        .collect();
    let too_many = answer(&rig, AskOwned::Items(items(&many)));
    assert_eq!(too_many.refused(), Some(Refusal::TooMuch));
    let twice = answer(&rig, AskOwned::Items(items(&[lane(1), lane(1)])));
    assert_eq!(twice.refused(), Some(Refusal::Malformed));
    let after = Some(RunId { record: [1; 16], nonce: 0 });
    let after_none = answer(&rig, AskOwned::Runs(eventfull_marks_api::RunsAskOwned { after, ..runs() }));
    assert_eq!(after_none.refused(), Some(Refusal::Malformed));
    assert_eq!(answer(&rig, AskOwned::Items(items(&[lane(1)]))).refused(), None);
}

/// Also once the view that wanted it went.
pub fn an_ask_that_no_view_wants_has_no_answer(maker: &impl Maker) {
    let world = World::new();
    let rig = maker.make(&world.store, NOTHING);
    let ask = Arc::new(AskOwned::Project);
    assert_eq!(rig.source().get(&ask).here, Here::NotWanted);
    for view in [1, 2] {
        rig.source().want(ViewId(view), std::slice::from_ref(&ask));
    }
    settled(&rig, rig.source(), &ask);
    rig.source().want(ViewId(1), &[]);
    settled(&rig, rig.source(), &ask);
    rig.source().want(ViewId(2), &[]);
    assert_eq!(rig.source().get(&ask).here, Here::NotWanted);
}

fn texts(source: &impl ViewSource, ask: &AskOwned) -> Vec<(EntryRef, String)> {
    let answer = source.get(ask).answer.expect("an answer");
    let text = |(id, item): (EntryRef, eventfull_core::UserItemOwned)| (id, String::from_utf8(item.payload.value).expect("a text"));
    user_rows(&answer).into_iter().map(text).collect()
}

/// Before any answer has it, and never twice.
pub fn an_edit_shows_at_once_and_once(maker: &impl Maker) {
    let world = World::new();
    world.closed(1, 1, 0..3);
    let old = world.item_id(1);
    world.write(marker(old, Some(1), 1, "before"));
    let rig = maker.make(&world.store, NOTHING);
    let laid = Laid::new(rig.shared(), None);
    let ask = want(&laid, AskOwned::User(user()));
    settled(&rig, &laid, &ask);

    let real = world.item_id(2);
    let shown = laid.lay(EditId(1), Edit::New(marker(real, Some(1), 2, "new"))).expect("laid");
    laid.lay(EditId(2), Edit::Change { of: old, item: marker(old, Some(1), 1, "after") }).expect("laid");
    assert_eq!(texts(&laid, &ask), [(old, "after".into()), (shown, "new".into())]);
    world.write(marker(real, Some(1), 2, "new"));
    laid.done(EditId(1), rig.at(), Some(real));
    world.write(marker(old, Some(1), 1, "after"));
    laid.done(EditId(2), rig.at(), None);
    for _ in 0..2 {
        let shown = texts(&laid, &ask);
        assert_eq!(shown.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(), ["after", "new"], "each once");
        rig.settle();
    }
    assert_eq!(texts(&laid, &ask), [(old, "after".into()), (real, "new".into())]);
    assert_eq!(laid.edits(), [], "the answer has them");

    laid.lay(EditId(3), Edit::Gone(old)).expect("laid");
    assert_eq!(texts(&laid, &ask), [(real, "new".into())]);
}

/// One that was on its way before the edit does not hide it.
pub fn an_edit_survives_a_slow_answer(maker: &impl Maker) {
    let world = World::new();
    world.closed(1, 1, 0..3);
    let rig = maker.make(&world.store, NOTHING);
    let laid = Laid::new(rig.shared(), None);
    let ask = want(&laid, AskOwned::User(user()));
    let shown = laid.lay(EditId(1), Edit::New(marker(world.item_id(1), Some(1), 2, "mine"))).expect("laid");
    assert_eq!(texts(&laid, &ask), [(shown, "mine".into())], "before the first answer");
    world.write(marker(world.item_id(2), Some(1), 1, "another's"));
    rig.settle();
    let now: BTreeSet<_> = texts(&laid, &ask).into_iter().map(|(_, t)| t).collect();
    assert_eq!(now, ["mine".into(), "another's".into()].into(), "an answer of before the edit was written");
    assert_eq!(laid.edits(), [(EditId(1), EditPhase::Waiting)]);
}

/// A second edit of the same item, and an answer to it.
pub fn a_refused_edit_goes_with_what_was_made_on_it(maker: &impl Maker) {
    let world = World::new();
    world.closed(1, 1, 0..3);
    let old = world.item_id(1);
    world.write(marker(old, Some(1), 1, "before"));
    let rig = maker.make(&world.store, NOTHING);
    let laid = Laid::new(rig.shared(), None);
    let ask = want(&laid, AskOwned::User(user()));
    settled(&rig, &laid, &ask);
    let new = laid.lay(EditId(1), Edit::New(marker(old, Some(1), 2, "new"))).expect("laid");
    laid.lay(EditId(2), Edit::Change { of: new, item: marker(new, Some(1), 2, "newer") }).expect("laid");
    laid.lay(EditId(3), Edit::New(reply(new, new, "an answer"))).expect("laid");
    laid.lay(EditId(4), Edit::Change { of: old, item: marker(old, Some(1), 1, "after") }).expect("laid");
    assert_eq!(texts(&laid, &ask).len(), 3);
    assert_eq!(laid.refused(EditId(1)), [EditId(1), EditId(2), EditId(3)]);
    assert_eq!(texts(&laid, &ask), [(old, "after".into())]);
    assert_eq!(laid.refused(EditId(4)), [EditId(4)]);
    assert_eq!(texts(&laid, &ask), [(old, "before".into())]);
}

fn question(text: &str) -> Question {
    Question {
        text: text.into(),
        items: Count::new(1000),
        values: Count::new(1000),
    }
}

/// Once, then it is forgotten.
pub fn a_question_is_answered(maker: &impl Maker) {
    let world = World::new();
    world.closed(1, 2, 0..3);
    let rig = maker.make(&world.store, ALL);
    let id = rig.source().question(&question(r#"{"question":"summary"}"#)).expect("taken");
    assert_eq!(rig.source().answered(id), QuestionGot::Waiting);
    rig.settle();
    let QuestionGot::Whole(text) = rig.source().answered(id) else {
        panic!("no answer")
    };
    assert!(text.starts_with('{'), "{text}");
    assert_eq!(rig.source().answered(id), QuestionGot::NotOpen);
    let id = rig.source().question(&question("no question")).expect("taken");
    rig.settle();
    assert_eq!(rig.source().answered(id), QuestionGot::Ended(QuestionEnd::NotFound));
}

/// Which makes room for another.
pub fn a_question_can_be_stopped(maker: &impl Maker) {
    let world = World::new();
    let rig = maker.make(&world.store, ALL);
    let ask = || rig.source().question(&question(r#"{"question":"summary"}"#));
    let open: Vec<_> = (0..QUESTIONS_MAX).map(|_| ask().expect("taken")).collect();
    assert_eq!(ask(), Err(NotTaken::Busy));
    rig.source().stop(open[0]);
    assert_eq!(rig.source().answered(open[0]), QuestionGot::NotOpen);
    rig.settle_without_work();
    let next = ask().expect("there is room again");
    rig.settle();
    for id in [open[1], next] {
        assert!(matches!(rig.source().answered(id), QuestionGot::Whole(_)));
    }
}

/// With bytes of its own both ways.
pub fn calls_reach_the_application(maker: &impl Maker) {
    let world = World::new();
    let rig = maker.make(&world.store, ALL);
    let done = rig.source().call(b"cut it").expect("taken");
    let refused = rig.source().call(b"burn it").expect("taken");
    rig.settle();
    let at = rig.at();
    for end in [CallGot::Done { at, bytes: b"cut".into() }, CallGot::Refused(b"no fire".into())] {
        let (id, _) = rig.call_came().expect("it came");
        assert_eq!(rig.source().called(id), CallGot::Waiting);
        rig.end_call(id, end);
    }
    assert_eq!(rig.call_came(), None);
    rig.settle();
    assert_eq!(rig.source().called(done), CallGot::Done { at, bytes: b"cut".into() });
    assert_eq!(rig.source().called(done), CallGot::NotOpen);
    assert_eq!(rig.source().called(refused), CallGot::Refused(b"no fire".into()));
    assert_eq!(rig.source().call(&vec![0; CALL_MAX + 1]), Err(NotTaken::TooLarge));
    for _ in 0..CALLS_MAX {
        rig.source().call(b"x").expect("taken");
    }
    assert_eq!(rig.source().call(b"x"), Err(NotTaken::Busy));
}

/// No question, no call.
pub fn nothing_is_allowed_without_a_grant(maker: &impl Maker) {
    let world = World::new();
    let rig = maker.make(&world.store, NOTHING);
    rig.settle();
    assert_eq!(rig.source().may(), NOTHING);
    assert_eq!(rig.source().question(&question("{}")), Err(NotTaken::NotAllowed));
    assert_eq!(rig.source().call(b"x"), Err(NotTaken::NotAllowed));
}
