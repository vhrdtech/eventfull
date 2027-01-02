//! Each limit of a home, reached. A window here is made of messages by hand: it does what no honest one does.

use std::sync::Arc;

use eventfull_home::{CallCame, Grant, Home, HomeLimits, NotEnded, PeerId};
use eventfull_marks_api::limits::{
    ASKS_BYTES_MAX, CALL_MAX, CALLED_MAX, CALLS_MAX, MESSAGE_MAX, ON_THE_WAY_MAX, QUESTION_MAX, QUESTIONS_MAX, RANGES_MAX, VIEWS_MAX,
};
use eventfull_marks_api::{
    AskId, AskOwned, Bye, CallAskOwned, CallEndOwned, CallId, CalledOwned, ClockRangesOwned, ContractOwned, DownBodyOwned, DownOwned,
    ItemsAskOwned, May, NewAskOwned, PageOwned, PartOwned, QuestionAskOwned, QuestionEnd, QuestionId, RangesOwned, Refusal, SessionId,
    UpBodyOwned, UpOwned, ViewId, WantOwned,
};
use eventfull_source::CallGot;
use eventfull_source::link::hello;
use eventfull_source_testkit::{HOST, World, items, lane, marker};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Count, Nanos};
use shrink_wrap::SerializeShrinkWrapOwned;

const PEER: PeerId = PeerId(9);
const SECOND: u64 = 1_000_000_000;

struct Raw {
    home: Home,
    number: u64,
    taken: u64,
    now: u64,
}

impl Raw {
    fn new(world: &World, limits: HomeLimits) -> Self {
        let home = Home::new(Arc::clone(&world.store), SessionId([1; 16]), limits, Arc::new(|_| Arc::new(Grant::everything())));
        Self { home, number: 0, taken: 0, now: 0 }
    }

    /// One that said its hello, and took the home's.
    fn begun(world: &World, limits: HomeLimits) -> Self {
        let mut raw = Self::new(world, limits);
        raw.home.connect(PEER).expect("room");
        raw.send(UpBodyOwned::Hello(hello(None, May::default())));
        assert!(matches!(raw.come()[..], [DownBodyOwned::Hello(_)]));
        raw
    }

    fn send(&mut self, body: UpBodyOwned) {
        self.number += 1;
        let up = UpOwned { number: self.number, taken: self.taken, body };
        self.home.message_came(PEER, &up.to_ww_bytes_owned().expect("made"));
    }

    fn next(&mut self) -> Option<(DownOwned, usize)> {
        let out = self.home.next_message(Nanos::new(self.now), |_| true)?;
        Some((DownOwned::read(&out.bytes).expect("reads"), out.bytes.len()))
    }

    /// All that is sent, each message taken.
    fn come(&mut self) -> Vec<DownBodyOwned> {
        let mut all = vec![];
        loop {
            while let Some((down, _)) = self.next() {
                self.taken = down.number;
                all.push(down.body);
            }
            let before = all.len();
            if self.home.peers().next().is_none() {
                return all;
            }
            self.send(UpBodyOwned::Taken);
            while let Some((down, _)) = self.next() {
                self.taken = down.number;
                all.push(down.body);
            }
            if all.len() == before {
                return all;
            }
        }
    }

    fn want(&mut self, view: u32, ids: std::ops::Range<u64>, ask: &AskOwned) {
        let asks = ids.map(|id| NewAskOwned { id: AskId(id), held: vec![], ask: ask.clone() }).collect();
        self.send(UpBodyOwned::Want(WantOwned { view: ViewId(view), keep: vec![], asks }));
    }

    fn ask_question(&mut self, id: u64, text: &str) {
        self.send(UpBodyOwned::Question(QuestionAskOwned {
            id: QuestionId(id),
            question: text.into(),
            items: Count::new(1000),
            values: Count::new(1000),
        }));
    }
}

fn is_broken(all: &[DownBodyOwned]) -> bool {
    matches!(all, [.., DownBodyOwned::Bye(Bye::Broken)])
}

fn pages(all: &[DownBodyOwned]) -> Vec<&PageOwned> {
    all.iter().filter_map(|b| if let DownBodyOwned::Page(p) = b { Some(p) } else { None }).collect()
}

fn question_ends(all: &[DownBodyOwned]) -> Vec<(u64, QuestionEnd)> {
    let end = |b: &DownBodyOwned| {
        if let DownBodyOwned::Question(q) = b {
            Some((q.id.0, q.end))
        } else {
            None
        }
    };
    all.iter().filter_map(end).collect()
}

const SUMMARY: &str = r#"{"question":"summary"}"#;

/// A project whose first track takes 20 pages of half a message.
fn large() -> World {
    let world = World::new();
    let mut run = world.begin(1, 1, 0);
    run.push(1, 0..200, &vec![7; 50_000]);
    world.show(run.close());
    world
}

fn long() -> World {
    let world = World::new();
    world.closed(1, 1, 0..10_000);
    world
}

#[test]
fn one_window_too_many_is_told_and_not_kept() {
    let world = World::new();
    let mut home = Raw::new(&world, HomeLimits { peers_max: Count::new(2), ..HomeLimits::default() }).home;
    home.connect(PeerId(1)).expect("room");
    home.connect(PeerId(2)).expect("room");
    let full = home.connect(PeerId(3)).expect_err("full");
    assert_eq!(DownOwned::read(&full.last_message).expect("reads").body, DownBodyOwned::Bye(Bye::Full));
    home.connect(PeerId(2)).expect("in its own place");
    assert_eq!(home.peers().collect::<Vec<_>>(), [PeerId(1), PeerId(2)]);
    home.disconnect(PeerId(1));
    home.connect(PeerId(3)).expect("room again");
}

#[test]
fn what_comes_before_a_hello_or_as_a_second_one_ends_the_link() {
    let world = World::new();
    let mut raw = Raw::new(&world, HomeLimits::default());
    raw.home.connect(PEER).expect("room");
    raw.want(1, 1..2, &AskOwned::Project);
    assert!(is_broken(&raw.come()));
    let mut raw = Raw::begun(&world, HomeLimits::default());
    raw.send(UpBodyOwned::Hello(hello(None, May::default())));
    assert!(is_broken(&raw.come()));
}

#[test]
fn another_line_or_another_design_of_the_contract_is_told_so() {
    let world = World::new();
    let others: [fn(&mut ContractOwned); 3] = [
        |c| c.wire.line = shrink_wrap::prelude::UNib32(2),
        |c| c.hash = Some([7; 8]),
        |c| c.hash = None,
    ];
    for change in others {
        let mut raw = Raw::new(&world, HomeLimits::default());
        raw.home.connect(PEER).expect("room");
        let mut other = hello(None, May::default());
        change(&mut other.contracts[0]);
        raw.send(UpBodyOwned::Hello(other));
        assert_eq!(raw.come(), [DownBodyOwned::Bye(Bye::OtherLine)]);
    }
}

#[test]
fn a_message_past_its_size_ends_the_link() {
    let world = World::new();
    let mut raw = Raw::begun(&world, HomeLimits::default());
    raw.home.message_came(PEER, &vec![0; MESSAGE_MAX.get() as usize + 1]);
    assert!(is_broken(&raw.come()));
}

#[test]
fn a_view_too_many_ends_the_link() {
    let world = World::new();
    let mut raw = Raw::begun(&world, HomeLimits::default());
    for n in 0..VIEWS_MAX as u32 {
        raw.want(n, u64::from(n) * 2 + 1..u64::from(n) * 2 + 2, &AskOwned::Project);
    }
    // views whose asks are all answered are kept no more, so these are still open
    raw.want(99, 1000..1001, &AskOwned::Project);
    assert!(is_broken(&raw.come()));
}

#[test]
fn the_number_of_an_ask_is_used_once() {
    let world = World::new();
    let mut raw = Raw::begun(&world, HomeLimits::default());
    raw.want(1, 5..6, &AskOwned::Project);
    assert_eq!(pages(&raw.come()).len(), 1);
    raw.want(1, 5..6, &AskOwned::Project);
    assert!(is_broken(&raw.come()));
}

#[test]
fn asks_past_the_bytes_of_a_window_are_refused() {
    let world = World::new();
    world.closed(1, 1, 0..3);
    let ranges = (0..i64::try_from(RANGES_MAX).expect("fits")).map(|n| TickSpan::new(Tick(n << 50), Tick((n << 50) + 1)).expect("ordered"));
    let ranges = vec![ClockRangesOwned { clock: HOST, ranges: ranges.collect() }];
    let ask = AskOwned::Items(ItemsAskOwned { ranges: RangesOwned::Of(ranges), ..items(&[lane(1)]) });
    let new = |id| NewAskOwned { id: AskId(id), held: vec![], ask: ask.clone() };
    let one = new(1).to_ww_bytes_owned().expect("made").len();
    let count = (ASKS_BYTES_MAX / one + 2) as u64;
    assert!(count < 1000, "a view may have as many");
    let mut raw = Raw::begun(&world, HomeLimits::default());
    for id in 1..=count {
        let keep = (1..id).map(AskId).collect();
        raw.send(UpBodyOwned::Want(WantOwned { view: ViewId(1), keep, asks: vec![new(id)] }));
    }
    let all = raw.come();
    let refused = pages(&all).iter().filter(|p| p.part == PartOwned::Refused(Refusal::TooMuch)).count();
    assert!(!is_broken(&all), "told, not ended");
    assert!((1..=4).contains(&refused), "{refused} of {count}, {one} bytes each");
    assert_eq!(pages(&all).len() as u64, count);
}

#[test]
fn no_more_is_sent_than_may_be_on_the_way() {
    let world = large();
    let mut raw = Raw::begun(&world, HomeLimits::default());
    raw.want(1, 1..2, &AskOwned::Items(items(&[lane(1)])));
    let mut bytes = 0;
    while let Some((_, len)) = raw.next() {
        bytes += len;
    }
    assert!(bytes <= ON_THE_WAY_MAX.get() as usize, "{bytes}");
    assert!(bytes > ON_THE_WAY_MAX.get() as usize / 2, "{bytes}");
    raw.home.message_came(
        PEER,
        &UpOwned { number: raw.number + 1, taken: 3, body: UpBodyOwned::Taken }
            .to_ww_bytes_owned()
            .expect("made"),
    );
    assert!(raw.next().is_some(), "as much as was taken");
}

#[test]
fn an_answer_that_nobody_fetches_is_let_go() {
    let world = long();
    let ask = AskOwned::Items(items(&[lane(1)]));
    let gone = |raw: &mut Raw| {
        let all = raw.come();
        pages(&all).iter().filter(|p| p.part == PartOwned::Refused(Refusal::VersionGone)).count()
    };
    let limits = HomeLimits { answer_held: Nanos::new(SECOND), ..HomeLimits::default() };
    let mut raw = Raw::begun(&world, limits);
    raw.want(1, 1..2, &ask);
    assert!(raw.next().is_some());
    raw.now += SECOND + 1;
    assert_eq!(gone(&mut raw), 1, "by time");
    let limits = HomeLimits { answers_held_max: Count::new(1), ..HomeLimits::default() };
    let mut raw = Raw::begun(&world, limits);
    raw.want(1, 1..2, &ask);
    raw.want(2, 2..3, &ask);
    assert_eq!(gone(&mut raw), 1, "by count");
}

#[test]
fn news_wait_their_time_and_come_as_one() {
    let world = World::new();
    world.closed(1, 1, 0..3);
    let mut raw = Raw::begun(&world, HomeLimits::default());
    let news = |raw: &mut Raw, n: u64| {
        world.write(marker(world.item_id(n), Some(1), 1, "x"));
        raw.come().iter().filter(|b| matches!(b, DownBodyOwned::News(_))).count()
    };
    assert_eq!(news(&mut raw, 1), 1);
    assert_eq!((news(&mut raw, 2), news(&mut raw, 3)), (0, 0));
    let due = raw.home.due().expect("they wait");
    assert_eq!(due.get(), SECOND / 20);
    raw.now = due.get();
    assert_eq!(news(&mut raw, 4), 1);
    assert_eq!(raw.home.due(), None);
}

#[test]
fn questions_are_bounded_in_number_size_and_time() {
    let world = World::new();
    let mut raw = Raw::begun(&world, HomeLimits::default());
    let max = QUESTIONS_MAX as u64;
    (1..=max + 1).for_each(|id| raw.ask_question(id, SUMMARY));
    assert_eq!(question_ends(&raw.come()), [(max + 1, QuestionEnd::Busy)]);
    let work = raw.home.work(Nanos::new(raw.now)).expect("work");
    let stopper = work.stopper();
    assert_eq!(raw.home.due(), Some(Nanos::new(30 * SECOND)));
    raw.now = 30 * SECOND;
    assert_eq!(question_ends(&raw.come()), [(1, QuestionEnd::Stopped)]);
    assert!(stopper.load(std::sync::atomic::Ordering::Relaxed), "the work is told to stop");
    work.run();
    assert_eq!(question_ends(&raw.come()).len(), 0);
    raw.home.work(Nanos::new(raw.now)).expect("the next").run();
    assert!(matches!(question_ends(&raw.come())[..], [(2, QuestionEnd::Whole)]));
    // asked and stopped again and again, nothing stays
    for id in 10..2000 {
        raw.ask_question(id, SUMMARY);
        raw.send(UpBodyOwned::Stop(QuestionId(id)));
    }
    assert!(raw.home.work(Nanos::new(raw.now)).is_none());
    raw.ask_question(9999, &"x".repeat(QUESTION_MAX + 1));
    assert!(is_broken(&raw.come()), "a question past its size is no message");
}

#[test]
fn calls_are_bounded_in_number_and_size() {
    let world = World::new();
    let mut raw = Raw::begun(&world, HomeLimits::default());
    let call = |id: u64, len: usize| UpBodyOwned::Call(CallAskOwned { id: CallId(id), bytes: vec![1; len] });
    (1..=CALLS_MAX as u64 + 1).for_each(|id| raw.send(call(id, 1)));
    let busy = CalledOwned { id: CallId(CALLS_MAX as u64 + 1), end: CallEndOwned::Busy };
    assert_eq!(raw.come(), [DownBodyOwned::Called(busy)]);
    let (peer, CallCame { id, .. }) = raw.home.call_came().expect("the first");
    let refuse = |len: usize| CallGot::Refused(vec![1; len]);
    assert_eq!(raw.home.end_call(peer, id, refuse(CALLED_MAX + 1)), Err(NotEnded::TooLarge));
    assert_eq!(raw.home.end_call(peer, id, refuse(CALLED_MAX)), Ok(()), "it was still open");
    assert_eq!(raw.home.end_call(peer, id, refuse(1)), Err(NotEnded::NotOpen));
    assert_eq!(raw.home.end_call(PeerId(77), id, refuse(1)), Err(NotEnded::NotOpen));
    assert_eq!(raw.come().len(), 1);
    raw.send(call(1000, CALL_MAX + 1));
    assert!(is_broken(&raw.come()));
}

#[test]
fn a_window_that_makes_answers_and_takes_none_is_ended() {
    let world = large();
    let mut raw = Raw::begun(&world, HomeLimits::default());
    raw.want(1, 1..2, &AskOwned::Items(items(&[lane(1)])));
    while raw.next().is_some() {}
    // no room is left, and each of these is answered with a refusal
    for id in 1..=1000 {
        raw.send(UpBodyOwned::Call(CallAskOwned { id: CallId(id), bytes: vec![] }));
    }
    assert!(is_broken(&raw.come()));
}

#[test]
fn windows_and_views_take_turns() {
    let world = large();
    let mut raw = Raw::begun(&world, HomeLimits::default());
    raw.want(1, 1..2, &AskOwned::Items(items(&[lane(1)])));
    raw.want(2, 2..3, &AskOwned::Project);
    let all = raw.come();
    let pages = pages(&all);
    assert!(
        pages.iter().position(|p| p.ask == AskId(2)) <= Some(1),
        "a short answer waits for one page of a long one"
    );
    let other = PeerId(1);
    raw.want(1, 10..11, &AskOwned::Items(items(&[lane(1)])));
    raw.home.connect(other).expect("room");
    let up = UpOwned {
        number: 1,
        taken: 0,
        body: UpBodyOwned::Hello(hello(None, May::default())),
    };
    raw.home.message_came(other, &up.to_ww_bytes_owned().expect("made"));
    let to: Vec<_> = (0..2).filter_map(|_| raw.home.next_message(Nanos::new(0), |_| true)).map(|o| o.to).collect();
    assert!(to.contains(&other), "{to:?}");
    assert!(raw.home.next_message(Nanos::new(0), |p| p != PEER).is_none(), "no link takes one now");
}
