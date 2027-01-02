//! What a window is told goes as far as its grant, in every byte.

use std::collections::BTreeSet;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_home::{Grant, HomeLimits, LanesGranted, PeerId, RunsGranted, UserGranted};
use eventfull_marks_api::{
    AskOwned, DownBodyOwned, DownOwned, PartOwned, QuestionEnd, Refusal, RunsAskOwned, RunsOfOwned, TypesAskOwned, ViewId,
};
use eventfull_source::{Answer, CallGot, FarSource, Held, Here, NotTaken, Question, QuestionGot, ViewSource};
use eventfull_source_testkit::{DEVICE, World, all_lists, items, lane, marker, reply, runs, track, user, user_rows};

use exact_units::{Count, Nanos};

use crate::rig::{CALM, Joined};

const PEER: PeerId = PeerId(1);

/// Lane `n` alone, with all that may be seen of it, and calls.
pub fn of_lane(n: u32) -> Grant {
    Grant {
        lanes: LanesGranted::Only(BTreeSet::from([track(n)])),
        runs: RunsGranted::WithRecords,
        user: UserGranted::OfLanes,
        questions: true,
        call: true,
    }
}

/// Whether `bytes` have `what` at any bit: numbers are not laid out by whole bytes.
fn has(bytes: &[u8], what: &[u8]) -> bool {
    (0..8).any(|shift| {
        let moved: Vec<u8> = bytes.windows(2).map(|w| (u16::from_be_bytes([w[0], w[1]]) >> (8 - shift)) as u8).collect();
        let bytes = if shift == 0 { bytes } else { &moved };
        bytes.windows(what.len()).any(|w| w == what)
    })
}

/// What a window that sees lane 1 is never told.
struct Secrets {
    tracks: Vec<TrackId>,
    runs: Vec<RunId>,
    texts: Vec<&'static str>,
}

impl Secrets {
    fn all(&self) -> Vec<(String, Vec<u8>)> {
        let mut out: Vec<(String, Vec<u8>)> = self.texts.iter().map(|t| ((*t).into(), t.as_bytes().to_vec())).collect();
        for track in &self.tracks {
            out.push((format!("{track:?}"), track.0.to_le_bytes().to_vec()));
        }
        out.extend(self.runs.iter().map(|run| (format!("{run:?}"), run.record.to_vec())));
        out
    }
}

/// Lane 1 to be seen, 2 and 3 not.
fn planted() -> (World, Secrets, RunId) {
    let world = World::new();
    let seen = world.unshown(1, 1, 0..4);
    world.show(seen);
    let mut live = world.begin(2, 3, 0);
    live.push(2, 0..3, b"PAYLOAD-HID");
    world.show_one(live.id(), 2);
    let hidden = live.close();
    let device = world.on_device(3, 3, 0..3);
    let text = "MARKER-HIDDEN";
    world.write(marker(world.item_id(1), Some(1), 1, "seen"));
    world.write(reply(world.item_id(2), world.item_id(1), "answer"));
    world.write(marker(world.item_id(3), Some(2), 1, text));
    world.write(reply(world.item_id(4), world.item_id(3), text));
    world.write(marker(world.item_id(5), None, 1, text));
    let mut both = marker(world.item_id(6), Some(1), 1, text);
    both.anchors.extend(marker(world.item_id(6), Some(2), 2, text).anchors);
    world.write(both);
    let secrets = Secrets {
        tracks: vec![track(2), track(3)],
        runs: vec![hidden, device],
        texts: vec!["PAYLOAD-HID", "MARKER-HIDDEN", "rx[2]", "rx[3]", "device"],
    };
    (world, secrets, seen)
}

/// Every ask that there is, of every lane and of each by name.
fn asks(secrets: &Secrets) -> Vec<Arc<AskOwned>> {
    let mut asks = all_lists();
    asks.push(Arc::new(AskOwned::Items(items(&[lane(1), lane(2), lane(3)]))));
    asks.push(Arc::new(AskOwned::Runs(RunsAskOwned { runs: RunsOfOwned::Shown, ..runs() })));
    asks.push(Arc::new(AskOwned::Runs(RunsAskOwned { runs: RunsOfOwned::Of(secrets.runs.clone()), ..runs() })));
    asks.push(Arc::new(AskOwned::Types(TypesAskOwned { bundles: vec![] })));
    asks
}

fn got(window: &FarSource, ask: &AskOwned) -> Arc<Answer> {
    let got = window.get(ask);
    assert_eq!(got.here, Here::Whole, "{ask:?}");
    got.answer.expect("whole")
}

#[test]
fn nothing_granted_is_nothing_told() {
    let (world, secrets, seen) = planted();
    let joined = Joined::new(&world.store, HomeLimits::default());
    let window = joined.window(PEER, Grant::default(), CALM);
    let asks = asks(&secrets);
    window.want(ViewId(1), &asks);
    joined.settle();
    for ask in &asks {
        assert_eq!(got(&window, ask).refused(), Some(Refusal::NotAllowed), "{ask:?}");
    }
    world.write(marker(world.item_id(9), Some(1), 1, "more"));
    joined.settle();
    let told = joined.take_kept().concat();
    for (name, bytes) in secrets.all().into_iter().chain([("the run".into(), seen.record.to_vec())]) {
        assert!(!has(&told, &bytes), "{name}");
    }
    let pages = joined.went().down;
    world.write(marker(world.item_id(10), Some(1), 1, "more"));
    joined.settle();
    assert_eq!(joined.went().down, pages, "not even that something moved");
}

/// Checks the `answer` to `ask` of a window that has lane 1 alone, which shows run `seen`.
fn is_of_lane_one(ask: &AskOwned, answer: &Answer, seen: RunId) {
    match (ask, &answer.held) {
        (AskOwned::Project, Held::Project(facts)) => {
            let counts = (facts.lanes.get(), facts.runs.map(|n| n.get()), facts.user_items.map(|n| n.get()));
            assert_eq!(counts, (1, Some(1), Some(2)), "counts are of what it sees");
        }
        (AskOwned::Tracks(_), Held::Tracks(rows)) => {
            assert_eq!(rows.iter().map(|r| r.lane).collect::<Vec<_>>(), [lane(1)]);
        }
        (AskOwned::Runs(ask), Held::Runs(rows)) => {
            let ids: Vec<_> = rows.iter().map(|r| r.id).collect();
            let expected = if matches!(ask.runs, RunsOfOwned::Of(_)) {
                vec![]
            } else {
                vec![seen]
            };
            assert_eq!(ids, expected);
        }
        (AskOwned::User(_), _) => assert_eq!(user_rows(answer).len(), 2, "one on two lanes needs both"),
        (AskOwned::Clocks(_), Held::Clocks(part)) => assert_eq!((part.clocks.len(), part.maps.len()), (1, 0)),
        _ => {}
    }
}

#[test]
fn a_window_of_one_lane_is_told_of_no_other() {
    let (world, secrets, seen) = planted();
    let joined = Joined::new(&world.store, HomeLimits::default());
    let window = joined.window(PEER, of_lane(1), CALM);
    assert!(!window.may().question);
    let asks = asks(&secrets);
    window.want(ViewId(1), &asks);
    joined.settle();
    for ask in &asks {
        is_of_lane_one(ask, &got(&window, ask), seen);
    }
    // it is not told that what it can't see moves
    let went = joined.went();
    world.write(marker(world.item_id(9), Some(2), 1, "MARKER-HIDDEN"));
    world.write(marker(world.item_id(10), None, 1, "MARKER-HIDDEN"));
    let more = world.on_device(7, 3, 0..2);
    joined.settle();
    let after = joined.went();
    // a run that has its track may be told of as that, never by name while it shows nowhere
    let unshown = world.unshown(8, 3, 0..2);
    joined.settle();
    let told = joined.take_kept().concat();
    for (name, bytes) in secrets.all() {
        assert!(!has(&told, &bytes), "{name}");
    }
    for run in [more, unshown] {
        assert!(!has(&told, &run.record), "{run:?}");
    }
    assert!(!has(&told, &DEVICE.0.to_le_bytes()), "a clock of a hidden lane");
    assert!(has(&told, &seen.record), "the search finds what is there");
    assert_eq!(after.down, went.down, "news of hidden things");
}

/// The search of these tests finds what it looks for.
#[test]
fn a_window_with_every_right_is_told_of_all() {
    let (world, secrets, _) = planted();
    let joined = Joined::new(&world.store, HomeLimits::default());
    let window = joined.window(PEER, Grant::everything(), CALM);
    window.want(ViewId(1), &asks(&secrets));
    joined.settle();
    let told = joined.take_kept().concat();
    for (name, bytes) in secrets.all() {
        assert!(has(&told, &bytes), "{name}");
    }
}

#[test]
fn a_lane_not_granted_is_refused_as_one_that_is_not_there() {
    let (world, ..) = planted();
    let joined = Joined::new(&world.store, HomeLimits::default());
    let window = joined.window(PEER, of_lane(1), CALM);
    let hidden = Arc::new(AskOwned::Items(items(&[lane(2)])));
    let missing = Arc::new(AskOwned::Items(items(&[lane(77)])));
    window.want(ViewId(1), &[Arc::clone(&hidden), Arc::clone(&missing)]);
    joined.settle();
    assert_eq!(got(&window, &hidden).held, got(&window, &missing).held);
}

#[test]
fn a_narrower_grant_holds_from_the_next_answer_on() {
    let world = World::new();
    world.closed(1, 2, 0..10_000);
    world.write(marker(world.item_id(1), Some(2), 1, "MARKER-HIDDEN"));
    let joined = Joined::new(&world.store, HomeLimits::default());
    let window = joined.window(PEER, Grant::everything(), CALM);
    joined.settle();
    let long = Arc::new(AskOwned::Items(items(&[lane(2)])));
    let list = Arc::new(AskOwned::User(user()));
    window.want(ViewId(1), &[Arc::clone(&long), Arc::clone(&list)]);
    // the wants go, then the first page alone is asked of the home
    while let Some(up) = window.next_message() {
        joined.home(|h| h.message_came(PEER, &up));
    }
    let first = joined.home(|h| h.next_message(Nanos::new(1), |_| true)).expect("a page");
    let page = DownOwned::read(&first.bytes).expect("reads");
    assert!(matches!(&page.body, DownBodyOwned::Page(p) if matches!(p.part, PartOwned::Items(_))));
    joined.grant(PEER, of_lane(1));
    window.message_came(&first.bytes);
    joined.take_kept();
    joined.settle();
    let told = joined.take_kept().concat();
    assert!(!has(&told, b"MARKER-HIDDEN"), "asked before, answered after");
    assert!(!has(&told, &track(2).0.to_le_bytes()));
    let Held::Items(lanes) = &got(&window, &long).held else {
        panic!("no items")
    };
    assert_eq!(lanes[0].items.len(), 0, "what came before is not kept either");
    assert_eq!(user_rows(&got(&window, &list)).len(), 0);
    assert!(!window.may().question);

    // and a wider one
    joined.grant(PEER, Grant::everything());
    joined.settle();
    assert_eq!(user_rows(&got(&window, &list)).len(), 1);
    assert!(window.may().question);
}

#[test]
fn calls_and_questions_end_with_their_right() {
    let world = World::new();
    world.closed(1, 1, 0..3);
    let joined = Joined::new(&world.store, HomeLimits::default());
    let window = joined.window(PEER, Grant::everything(), CALM);
    joined.settle();
    let call = window.call(b"cut").expect("taken");
    let question = Question {
        text: r#"{"question":"summary"}"#.into(),
        items: Count::new(10),
        values: Count::new(10),
    };
    let question = window.question(&question).expect("taken");
    joined.settle();
    joined.grant(PEER, Grant { call: false, questions: false, ..Grant::everything() });
    assert!(!joined.work(), "no work on what is not allowed any more");
    assert_eq!(joined.home(|h| h.call_came()), None, "the application never sees it");
    joined.settle();
    assert_eq!(window.called(call), CallGot::NotTaken(NotTaken::NotAllowed));
    assert_eq!(window.answered(question), QuestionGot::Ended(QuestionEnd::NotAllowed));
}
