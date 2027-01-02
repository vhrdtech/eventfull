//! Windows over links that break, end and take long.

use std::sync::Arc;

use eventfull_home::{Grant, HomeLimits, PeerId};
use eventfull_marks_api::limits::HEAD_BYTES;
use eventfull_marks_api::{AskOwned, Bye, ItemsAskOwned, May, RunsAskOwned, ViewId};
use eventfull_source::{CallGot, Edit, EditId, FarSource, Here, Laid, LinkState, NotTaken, Question, QuestionGot, ViewSource};
use eventfull_source_testkit::{World, all_lists, items, lane, marker, runs, user, user_rows};
use exact_units::Count;

use crate::rig::{CALM, Joined, WILD};

const PEER: PeerId = PeerId(3);

fn summary() -> Question {
    Question {
        text: r#"{"question":"summary"}"#.into(),
        items: Count::new(1000),
        values: Count::new(1000),
    }
}

fn joined(world: &World) -> (Joined, Arc<FarSource>) {
    let joined = Joined::new(&world.store, HomeLimits::default());
    let window = joined.window(PEER, Grant::everything(), WILD);
    joined.settle();
    (joined, window)
}

#[test]
fn what_was_looked_at_stays_while_the_link_is_lost() {
    let world = World::new();
    world.closed(1, 2, 0..5);
    let (joined, window) = joined(&world);
    let asks = [
        Arc::new(AskOwned::Items(items(&[lane(1)]))),
        Arc::new(AskOwned::Items(items(&[lane(2)]))),
    ];
    window.want(ViewId(1), &asks);
    joined.settle();
    let before = asks.each_ref().map(|a| window.get(a));
    assert!(before.iter().all(|g| g.here == Here::Whole));
    joined.lose(PEER);
    assert_eq!(window.link(), LinkState::Away);
    for (ask, before) in asks.iter().zip(&before) {
        let got = window.get(ask);
        assert_eq!((got.here, got.at), (Here::Away, before.at));
        assert!(Arc::ptr_eq(&got.answer.expect("kept"), before.answer.as_ref().expect("whole")));
    }
    assert_eq!(window.question(&summary()), Err(NotTaken::Away), "nothing is queued while away");
    assert_eq!(window.call(b"cut"), Err(NotTaken::Away));
    let other = world.unshown(2, 2, 0..3);
    world.show_one(other, 1);
    let went = joined.went();
    joined.link(PEER);
    joined.settle();
    let after = asks.each_ref().map(|a| window.get(a));
    assert!(after.iter().all(|g| g.here == Here::Whole));
    let same = |n: usize| Arc::ptr_eq(before[n].answer.as_ref().expect("whole"), after[n].answer.as_ref().expect("whole"));
    assert!(!same(0), "its lane moved meanwhile");
    assert!(same(1), "asked for with its stamp, it is not sent again");
    assert!(joined.went().down_bytes - went.down_bytes < 2000, "only what moved is sent");
}

#[test]
fn what_was_sent_when_the_link_broke_is_not_sent_again() {
    let world = World::new();
    let (joined, window) = joined(&world);
    let call = window.call(b"cut").expect("taken");
    let question = window.question(&summary()).expect("taken");
    // they are on their way
    joined.tick();
    let due = window.call(b"burn").expect("taken");
    joined.lose(PEER);
    assert_eq!(window.called(call), CallGot::Unknown);
    assert_eq!(window.called(due), CallGot::NotTaken(NotTaken::Away), "it never left");
    assert_eq!(window.answered(question), QuestionGot::Lost);
    joined.link(PEER);
    joined.settle();
    assert_eq!(joined.home(|h| h.call_came()), None);
    assert!(!joined.work());
}

#[test]
fn an_own_edit_shows_over_a_slow_answer_and_a_broken_link() {
    let world = World::new();
    world.closed(1, 1, 0..3);
    let (joined, window) = joined(&world);
    let laid = Laid::new(Arc::clone(&window), None);
    let ask = Arc::new(AskOwned::User(user()));
    laid.want(ViewId(1), std::slice::from_ref(&ask));
    joined.settle();
    let texts = || {
        let rows = user_rows(&laid.get(&ask).answer.expect("an answer"));
        rows.into_iter()
            .map(|(_, item)| String::from_utf8(item.payload.value).expect("text"))
            .collect::<Vec<_>>()
    };
    laid.lay(EditId(1), Edit::New(marker(world.item_id(1), Some(1), 2, "mine"))).expect("laid");
    assert_eq!(texts(), ["mine"], "at once, nothing came or went");
    joined.lose(PEER);
    assert_eq!(texts(), ["mine"]);
    joined.link(PEER);
    joined.settle();
    assert_eq!(texts(), ["mine"]);
    laid.refused(EditId(1));
    assert_eq!(texts().len(), 0);
}

#[test]
fn a_narrow_window_waits_for_its_own_edit_by_its_own_count() {
    let world = World::new();
    world.closed(1, 2, 0..3);
    let joined = Joined::new(&world.store, HomeLimits::default());
    let window = joined.window(PEER, crate::grants::of_lane(1), WILD);
    let laid = Laid::new(Arc::clone(&window), None);
    let ask = Arc::new(AskOwned::User(user()));
    laid.want(ViewId(1), std::slice::from_ref(&ask));
    joined.settle();
    let count = || user_rows(&laid.get(&ask).answer.expect("an answer")).len();
    let id = world.item_id(1);
    laid.lay(EditId(1), Edit::New(marker(id, Some(1), 2, "mine"))).expect("laid");
    let call = window.call(b"write it").expect("taken");
    joined.settle();
    // what it may not see goes on meanwhile, and does not count for it
    for n in 10..20 {
        world.write(marker(world.item_id(n), Some(2), 2, "hidden"));
    }
    world.write(marker(id, Some(1), 2, "mine"));
    let (peer, came) = joined.home(|h| h.call_came()).expect("it came");
    let at = joined.home(|h| h.at());
    joined.home(|h| h.end_call(peer, came.id, CallGot::Done { at, bytes: vec![] })).expect("open");
    joined.settle();
    let CallGot::Done { at: done, .. } = window.called(call) else {
        panic!("not done")
    };
    assert_ne!(done, at, "the window's own count");
    laid.done(EditId(1), done, Some(id));
    assert_eq!(count(), 1, "shown once: the edit or the item");
    assert!(laid.edits().is_empty(), "the answer has it");
    world.delete(id);
    joined.settle();
    assert_eq!(count(), 0);
}

#[test]
fn a_damaged_message_ends_the_link_and_says_so() {
    let world = World::new();
    let (joined, window) = joined(&world);
    window.message_came(b"no message of any kind");
    assert_eq!(window.link(), LinkState::Ended(Bye::Broken));
    assert_eq!(window.next_message(), None);
    joined.home(|h| h.message_came(PEER, b"no message of any kind"));
    let last = joined.home(|h| h.next_message(Default::default(), |_| true)).expect("a last one");
    assert!(last.is_last);
    window.connected();
    window.message_came(&last.bytes);
    assert_ne!(window.link(), LinkState::Connected);
    assert_eq!(joined.home(|h| h.peers().count()), 0, "forgotten");
}

#[test]
fn damaged_bytes_never_panic_on_either_side() {
    let world = World::new();
    world.closed(1, 2, 0..20);
    let (first, window) = joined(&world);
    window.want(ViewId(1), &all_lists());
    first.settle();
    let downs = first.take_kept();
    assert!(downs.len() > 3);
    let mut random = 0x9e37_79b9_u64;
    let mut next = move || {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        usize::try_from(random >> 33).expect("fits")
    };
    for round in 0..3000 {
        let far = FarSource::default();
        far.connected();
        far.want(ViewId(1), &all_lists());
        let mut ups = vec![];
        let joined = Joined::new(&world.store, HomeLimits::default());
        if round % 10 == 0 {
            joined.grant(PEER, Grant::everything());
            joined.home(|h| h.connect(PEER)).expect("room");
        }
        for down in &downs {
            let mut down = down.clone();
            if next() % 3 == 0 {
                let at = next() % down.len();
                down[at] ^= 1 << (next() % 8);
            }
            far.message_came(&down);
            ups.extend(far.next_message());
        }
        for mut up in ups {
            let at = next() % up.len();
            up[at] ^= 1 << (next() % 8);
            joined.home(|h| h.message_came(PEER, &up));
            while joined.home(|h| h.next_message(Default::default(), |_| true)).is_some() {}
        }
    }
}

/// The bytes that a window gets when it opens a project of `count` small runs: its lists, every run among them, and the
/// items of its first lanes.
fn first_answers(count: u64) -> usize {
    let world = World::new();
    for seed in 0..count {
        world.begin(seed, 1, 0).close();
    }
    world.closed(count, 3, 0..500);
    let joined = Joined::new(&world.store, HomeLimits::default());
    let window = joined.window(PEER, Grant::everything(), CALM);
    let mut asks = all_lists();
    asks.retain(|a| !matches!(**a, AskOwned::Runs(_)));
    asks.push(Arc::new(AskOwned::Runs(RunsAskOwned { with_records: false, ..runs() })));
    let heads = ItemsAskOwned { head: Some(HEAD_BYTES), ..items(&[lane(1), lane(2), lane(3)]) };
    asks.push(Arc::new(AskOwned::Items(heads)));
    window.want(ViewId(1), &asks);
    // a message takes one tick, so two trips there and back, the hello one of them, end in the fifth
    for _ in 0..5 {
        joined.tick();
    }
    for ask in &asks {
        assert_eq!(window.get(ask).here, Here::Whole, "{ask:?}");
    }
    joined.went().down_bytes
}

const FIRST_BYTES_MAX: usize = 500_000;

#[test]
fn the_first_answers_grow_slowly_with_the_runs() {
    let (some, more) = (first_answers(200), first_answers(700));
    let of_a_run = (more - some).div_ceil(500);
    assert!(more + of_a_run * 9_300 <= FIRST_BYTES_MAX, "{more}, and {of_a_run} for each run");
}

#[test]
#[ignore = "CORE-289: to close a run takes longer the more there are, 10,000 of them some minutes"]
fn the_first_answers_of_ten_thousand_runs_are_small() {
    let bytes = first_answers(10_000);
    assert!(bytes <= FIRST_BYTES_MAX, "{bytes}");
    println!("{bytes} bytes");
}

#[test]
fn a_grant_that_goes_closes_the_link() {
    let world = World::new();
    world.closed(1, 1, 0..3);
    let (joined, window) = joined(&world);
    let ask = Arc::new(AskOwned::Items(items(&[lane(1)])));
    window.want(ViewId(1), std::slice::from_ref(&ask));
    joined.grant(PEER, Grant::default());
    joined.settle();
    assert_eq!(window.link(), LinkState::Ended(Bye::Closed));
    assert_eq!(window.get(&ask).answer, None);
    assert_eq!(window.may(), May::default());
    assert_eq!(joined.home(|h| h.peers().count()), 0);
}
