//! [Laid] over a source whose answers the test gives when it likes.

use std::sync::{Arc, Mutex};

use eventfull_core::{AnchorOwned, EntryRef, OnOwned, Place, ProjectId, ProjectRef, TrackId, UserItemOwned};
use eventfull_marks_api::{
    AskOwned, At, CallId, ClockRangesOwned, LanesOwned, May, NewsOwned, QuestionId, RangesOwned, SessionId, UserAskOwned, UserHeldOwned,
    UserPartOwned, UserRowOwned, ViewId,
};
use eventfull_source::{
    Answer, CallGot, EDITS_MAX, Edit, EditId, EditPhase, Got, Held, Here, Laid, LinkState, NotLaid, NotTaken, Question, QuestionGot, Seen,
    ViewSource,
};
use eventfull_time::{ClockKey, Tick, TickSpan};
use exact_units::Count;
use ww_tape::TypedItemOwned;

/// Gives the answer that the test set last.
#[derive(Default)]
struct ByHand(Mutex<Option<(At, Arc<Answer>)>>);

impl ViewSource for ByHand {
    fn want(&self, _: ViewId, _: &[Arc<AskOwned>]) {}

    fn get(&self, _: &AskOwned) -> Got {
        let (at, answer) = self.0.lock().expect("unlocked").clone().unzip();
        Got {
            here: if answer.is_some() { Here::Whole } else { Here::Loading },
            at,
            answer,
        }
    }

    fn news(&self, _: &mut Seen) -> Option<NewsOwned> {
        None
    }

    fn on_news(&self, _: Arc<dyn Fn() + Send + Sync>) {}

    fn may(&self) -> May {
        May { question: false, call: false }
    }

    fn link(&self) -> LinkState {
        LinkState::Connected
    }

    fn question(&self, _: &Question) -> Result<QuestionId, NotTaken> {
        Err(NotTaken::NotAllowed)
    }

    fn answered(&self, _: QuestionId) -> QuestionGot {
        QuestionGot::NotOpen
    }

    fn stop(&self, _: QuestionId) {}

    fn call(&self, _: &[u8]) -> Result<CallId, NotTaken> {
        Err(NotTaken::NotAllowed)
    }

    fn called(&self, _: CallId) -> CallGot {
        CallGot::NotOpen
    }
}

const SESSION: SessionId = SessionId([1; 16]);

fn at(version: u64) -> At {
    At { session: SESSION, version }
}

fn id(n: u64) -> EntryRef {
    EntryRef::Project(ProjectRef { project: ProjectId([2; 16]), ordinal: n })
}

fn item(id: EntryRef, track: u64, tick: i64, text: &str) -> UserItemOwned {
    UserItemOwned {
        id,
        anchors: vec![AnchorOwned {
            clock: ClockKey(1),
            place: Place::At(Tick(tick)),
            on: OnOwned::Track(TrackId(track)),
            run: None,
        }],
        parent: None,
        payload: TypedItemOwned {
            ty: eventfull_core::type_ref_owned("Marker"),
            value: text.as_bytes().to_vec(),
        },
        based_on: None,
        attachments: vec![],
    }
}

fn give(laid: &Laid<ByHand>, at: At, items: Vec<UserItemOwned>) {
    let row = |item: UserItemOwned| UserRowOwned {
        id: item.id,
        changed: item.id,
        by: None,
        wall: None,
        item: UserHeldOwned::Here(item),
    };
    let held = Held::User(UserPartOwned { items: items.into_iter().map(row).collect(), actors: vec![] });
    *laid.source().0.lock().expect("unlocked") = Some((at, Arc::new(Answer { stamp: None, cut: false, held })));
}

fn ask(lanes: LanesOwned, ranges: RangesOwned) -> Arc<AskOwned> {
    Arc::new(AskOwned::User(UserAskOwned {
        lanes,
        with_trackless: true,
        ranges,
        after: None,
        rows: Count::new(100),
    }))
}

fn all() -> Arc<AskOwned> {
    ask(LanesOwned::All, RangesOwned::All)
}

fn laid() -> (Laid<ByHand>, Arc<AskOwned>) {
    let laid = Laid::new(ByHand::default(), None);
    let ask = all();
    laid.want(ViewId(1), std::slice::from_ref(&ask));
    (laid, ask)
}

fn shown(laid: &Laid<ByHand>, ask: &AskOwned) -> Vec<(EntryRef, String)> {
    let Some(answer) = laid.get(ask).answer else { return vec![] };
    let Held::User(part) = &answer.held else { panic!("user items") };
    let text = |r: &UserRowOwned| match &r.item {
        UserHeldOwned::Here(item) => (r.id, String::from_utf8(item.payload.value.clone()).expect("a text")),
        other => panic!("{other:?}"),
    };
    part.items.iter().map(text).collect()
}

#[test]
fn an_edit_done_stays_until_an_answer_has_it() {
    let (laid, ask) = laid();
    give(&laid, at(1), vec![]);
    let new = laid.lay(EditId(7), Edit::New(item(id(0), 1, 5, "mine"))).expect("laid");
    laid.done(EditId(7), at(4), Some(id(7)));
    for version in [1, 3] {
        give(&laid, at(version), vec![]);
        assert_eq!(shown(&laid, &ask), [(new, "mine".into())], "an answer of version {version}");
        assert_eq!(laid.edits(), [(EditId(7), EditPhase::Done(at(4)))]);
    }
    give(&laid, at(4), vec![item(id(7), 1, 5, "mine")]);
    assert_eq!(shown(&laid, &ask), [(id(7), "mine".into())]);
    assert_eq!(laid.edits(), []);
}

#[test]
fn an_edit_on_a_new_item_follows_it_to_its_written_id() {
    let (laid, ask) = laid();
    give(&laid, at(1), vec![]);
    let new = laid.lay(EditId(1), Edit::New(item(id(0), 1, 5, "one"))).expect("laid");
    laid.lay(EditId(2), Edit::Change { of: new, item: item(new, 1, 5, "two") }).expect("laid");
    laid.lay(
        EditId(3),
        Edit::New(UserItemOwned { anchors: vec![], parent: Some(new), ..item(new, 1, 5, "reply") }),
    )
    .expect("laid");
    laid.done(EditId(1), at(2), Some(id(8)));
    give(&laid, at(2), vec![item(id(8), 1, 5, "one")]);
    let Held::User(part) = laid.get(&ask).answer.expect("an answer").held.clone() else {
        panic!("user items")
    };
    assert_eq!(part.items[0].id, id(8));
    let UserHeldOwned::Here(reply) = &part.items[1].item else {
        panic!("here")
    };
    assert_eq!(reply.parent, Some(id(8)));
    assert_eq!(shown(&laid, &ask)[0], (id(8), "two".into()));
    assert_eq!(laid.edit_of(new), Some(EditId(2)));
    assert_eq!(laid.edit_of(id(8)), Some(EditId(2)));
    // the second is refused: the item is there as it was written
    assert_eq!(laid.refused(EditId(2)), [EditId(2)]);
    assert_eq!(shown(&laid, &ask)[0], (id(8), "one".into()));
}

#[test]
fn another_opening_of_the_project_has_all_that_was_done() {
    let (laid, ask) = laid();
    give(&laid, at(9), vec![item(id(1), 1, 5, "old")]);
    laid.lay(EditId(1), Edit::Gone(id(1))).expect("laid");
    laid.done(EditId(1), at(10), None);
    assert_eq!(shown(&laid, &ask), []);
    give(&laid, At { session: SessionId([5; 16]), version: 1 }, vec![item(id(1), 1, 5, "put back")]);
    assert_eq!(shown(&laid, &ask), [(id(1), "put back".into())]);
}

#[test]
fn an_edit_shows_only_where_it_was_asked_for() {
    let laid = Laid::new(ByHand::default(), None);
    let one = ask(LanesOwned::Of(vec![TrackId(1).into()]), RangesOwned::All);
    let ranges = vec![TickSpan::new(Tick(0), Tick(10)).expect("ordered")];
    let early = ask(LanesOwned::All, RangesOwned::Of(vec![ClockRangesOwned { clock: ClockKey(1), ranges }]));
    laid.want(ViewId(1), &[Arc::clone(&one), Arc::clone(&early)]);
    give(&laid, at(1), vec![item(id(1), 1, 5, "here")]);
    laid.lay(EditId(1), Edit::New(item(id(0), 2, 5, "other lane"))).expect("laid");
    laid.lay(EditId(2), Edit::New(item(id(0), 1, 10, "later"))).expect("laid");
    let texts = |ask| shown(&laid, ask).into_iter().map(|(_, t)| t).collect::<Vec<_>>();
    assert_eq!(texts(&one), ["here", "later"]);
    assert_eq!(texts(&early), ["here", "other lane"]);
    // moved out of both
    laid.lay(EditId(3), Edit::Change { of: id(1), item: item(id(1), 3, 99, "gone") }).expect("laid");
    assert_eq!(texts(&one), ["later"]);
    assert_eq!(texts(&early), ["other lane"]);
}

#[test]
fn an_answer_with_edits_is_the_same_while_nothing_changes() {
    let (laid, ask) = laid();
    give(&laid, at(1), vec![item(id(1), 1, 5, "a")]);
    laid.lay(EditId(1), Edit::New(item(id(0), 1, 6, "b"))).expect("laid");
    let first = laid.get(&ask).answer.expect("an answer");
    assert!(Arc::ptr_eq(&first, &laid.get(&ask).answer.expect("an answer")));
    laid.lay(EditId(2), Edit::Gone(id(1))).expect("laid");
    assert!(!Arc::ptr_eq(&first, &laid.get(&ask).answer.expect("an answer")));
}

#[test]
fn edits_are_bounded_and_named_once() {
    let (laid, _) = laid();
    for n in 0..EDITS_MAX {
        laid.lay(EditId(n as u64), Edit::New(item(id(0), 1, 1, "x"))).expect("laid");
    }
    assert_eq!(laid.lay(EditId(u64::MAX), Edit::Gone(id(1))), Err(NotLaid::Full));
    assert_eq!(laid.refused(EditId(3)), [EditId(3)]);
    assert_eq!(laid.lay(EditId(4), Edit::Gone(id(1))), Err(NotLaid::Twice));
    laid.lay(EditId(u64::MAX), Edit::Gone(id(1))).expect("laid");
    laid.refused(EditId(0));
    let on_it = Edit::Change { of: id(1), item: item(id(1), 1, 1, "x") };
    assert_eq!(laid.lay(EditId(3), on_it), Err(NotLaid::Gone));
}
