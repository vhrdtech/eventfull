//! What is asked of a host, when, and what is shown until it answers.

use std::collections::VecDeque;
use std::sync::atomic::AtomicUsize;

use eventfull_show_api::{Colour, DetailRowOwned, ITEM_BYTES_MAX, ITEMS_MAX, ShownItemOwned, ShownValueOwned};

use super::*;
use crate::card::Mark;
use crate::decode::{Decoders, GroupItems, SummaryRow, Tooltip};
use crate::texts::Texts;

/// Keeps what it is asked, for the test to answer.
#[derive(Default)]
struct Held(Mutex<VecDeque<(ShowAsk, ShowReply)>>);

impl ShowHost for Held {
    fn ask(&self, ask: ShowAsk, reply: ShowReply) {
        self.0.lock().expect("held").push_back((ask, reply));
    }
}

impl Held {
    /// The one question that waits for its answer.
    fn next(&self) -> (ShowAsk, ShowReply) {
        let mut asks = self.0.lock().expect("held");
        assert_eq!(asks.len(), 1, "one question at a time");
        asks.pop_front().expect("one")
    }

    fn is_idle(&self) -> bool {
        self.0.lock().expect("held").is_empty()
    }

    /// Answers the question that waits with `shown` of each item. Gives how many items it was.
    fn answer(&self, shown: impl Fn(&[u8]) -> ShownItemOwned) -> usize {
        let (ask, reply) = self.next();
        let ShowWhat::Items(batch) = ask.what else { panic!("{ask:?}") };
        reply.items(ShownBatchOwned {
            items: batch.items.iter().map(|item| shown(&item.payload)).collect(),
        });
        batch.items.len()
    }
}

/// A host with the items of a track without a type, and how often it woke the app.
fn track() -> (Arc<Held>, ShownBy, Arc<dyn Decoder>, Arc<AtomicUsize>) {
    let (host, woken) = (Arc::new(Held::default()), Arc::new(AtomicUsize::new(0)));
    let by = ShownBy::new(Arc::clone(&host) as Arc<dyn ShowHost>, {
        let woken = Arc::clone(&woken);
        move || {
            woken.fetch_add(1, Ordering::Relaxed);
        }
    });
    let decoder = by.decoder(None, None, Decoders::default().for_type(None));
    (host, by, decoder, woken)
}

fn labels(d: &dyn Decoder, payload: &[u8]) -> Vec<String> {
    let mut texts = Texts::default();
    d.labels(payload, 0, 6, &mut texts);
    texts.list(texts.list_since(0)).map(str::to_owned).collect()
}

/// `payload` in upper case, in a row and a colour.
fn loud(payload: &[u8]) -> ShownItemOwned {
    ShownItemOwned {
        colour: Some(Colour::Green),
        row: Some("loud".to_owned()),
        ..ShownItemOwned::of(String::from_utf8_lossy(payload).to_uppercase())
    }
}

#[test]
fn plain_fields_show_until_the_answer_is_there() {
    let (host, by, d, woken) = track();
    assert!(!d.ready(b"stop", 0), "asked for");
    assert_eq!(labels(&*d, b"stop"), ["stop"], "its plain text");
    assert!(!d.keyed(), "no row is known");
    assert_eq!(by.answered(), 0);
    assert_eq!(host.answer(loud), 1);
    assert_eq!((by.answered(), woken.load(Ordering::Relaxed)), (1, 1));
    assert!(d.ready(b"stop", 0));
    assert_eq!(labels(&*d, b"stop"), ["STOP"]);
    assert_eq!(d.category(b"stop", 0), Colour::Green.category());
    assert!(d.keyed(), "an answer named a row");
    let mut row = String::new();
    assert!(d.key(b"stop", 0, &mut row));
    assert_eq!(row, "loud");
    assert!(host.is_idle(), "an answer is kept, nothing is asked twice");
}

#[test]
fn it_is_asking_until_the_answer_or_a_failure_is_there() {
    let (host, by, decoder, _) = track();
    assert!(!by.is_asking(), "nothing is wanted");
    labels(&*decoder, b"a");
    assert!(by.is_asking());
    host.answer(loud);
    assert!(!by.is_asking());
    labels(&*decoder, b"b");
    host.next().1.failed("no");
    assert!(!by.is_asking());
}

#[test]
fn what_is_wanted_meanwhile_goes_in_one_batch() {
    let (host, _by, d, _) = track();
    let items: Vec<Vec<u8>> = (0..ITEMS_MAX + 10).map(|n| format!("item {n}").into_bytes()).collect();
    for _ in 0..3 {
        for item in &items {
            assert!(!d.ready(item, 0));
        }
    }
    assert_eq!(host.answer(loud), 1, "the first at once");
    assert_eq!(host.answer(loud), ITEMS_MAX, "then as many as fit");
    assert_eq!(host.answer(loud), 9, "then the rest");
    assert!(host.is_idle());
    assert!(items.iter().all(|item| d.ready(item, 0)));
}

#[test]
fn no_more_waits_than_the_limit() {
    let (host, _by, d, _) = track();
    let items: Vec<Vec<u8>> = (0..WANTED_MAX * 2).map(|n| format!("item {n}").into_bytes()).collect();
    for item in &items {
        d.ready(item, 0);
    }
    let mut answered = 0;
    while !host.is_idle() {
        answered += host.answer(loud);
    }
    assert_eq!(answered, WANTED_MAX + 1, "those that wait, and the one asked at once");
    assert!(!d.ready(items.last().expect("an item"), 0), "asked for once there is room");
    assert_eq!(host.answer(loud), 1);
}

#[test]
fn flags_and_digits_are_part_of_the_question() {
    let (host, _by, d, _) = track();
    d.ready(b"a", 0);
    host.answer(loud);
    assert!(!d.ready(b"a", 1), "other flags");
    let (ask, reply) = host.next();
    assert!(
        matches!(&ask.what, ShowWhat::Items(batch) if batch.items.first().is_some_and(|i| i.flags == 1)),
        "{ask:?}"
    );
    reply.items(ShownBatchOwned { items: vec![loud(b"a")] });
    let digits = Digits::new(5).expect("5 digits, not the default");
    let finer = d.at_digits(digits).expect("of its own digits");
    assert!(!finer.ready(b"a", 0), "other digits");
    let (ask, _reply) = host.next();
    assert!(matches!(&ask.what, ShowWhat::Items(batch) if batch.digits == 5), "{ask:?}");
}

#[test]
fn a_card_has_the_label_the_value_and_the_details() {
    let (host, _by, d, _) = track();
    d.ready(b"23.5", 0);
    host.answer(|_| ShownItemOwned {
        colour: Some(Colour::Blue),
        value: Some(ShownValueOwned { number: 23.5, unit: "\u{b0}C".to_owned() }),
        details: vec![DetailRowOwned {
            name: "Sensor".to_owned(),
            value: "inlet".to_owned(),
            unit: String::new(),
        }],
        ..ShownItemOwned::of("Inlet")
    });
    let mut tip = Tooltip::default();
    tip.item(0);
    d.tooltip(b"23.5", 0, 6, &mut tip);
    let item = tip.items().next().expect("the item");
    let card = item.quick();
    assert_eq!((card.title, card.mark), ("Inlet", Colour::Blue.category().map_or(Mark::None, Mark::Category)));
    let key = card.key.expect("the value");
    assert_eq!((key.value, key.unit), ("23.5", "\u{b0}C"));
    let rows: Vec<_> = item.lines().collect();
    assert_eq!(rows, [("value", "23.5"), ("Sensor", "inlet")]);
    assert_eq!(d.level(b"23.5", 0), Some(23.5), "the levels of a group's card");
}

#[test]
fn a_failure_ends_it_and_says_why() {
    let why = |answer: &dyn Fn(ShowReply)| {
        let (host, by, d, woken) = track();
        d.ready(b"a", 0);
        host.answer(loud);
        d.ready(b"b", 0);
        d.ready(b"c", 0);
        answer(host.next().1);
        assert_eq!(woken.load(Ordering::Relaxed), 2, "the lane is drawn again");
        assert!(host.is_idle(), "nothing more is asked");
        for item in [b"a", b"b", b"c"] {
            assert!(d.ready(item, 0));
            assert_eq!(labels(&*d, item), [String::from_utf8_lossy(item)], "all by their plain fields");
        }
        assert!(!d.keyed(), "one row again");
        assert_eq!(d.fault(), by.fault());
        by.fault().expect("why").to_string()
    };
    assert_eq!(why(&|reply| reply.failed("line 3:\u{202e} no\nsuch field")), "line 3: no such field");
    assert_eq!(why(&|reply| drop(reply)), NO_ANSWER);
    assert_eq!(why(&|reply| reply.summary(SummaryOwned::default())), OTHER_ANSWER);
    assert_eq!(why(&|reply| reply.items(ShownBatchOwned { items: Vec::new() })), "0 items were shown of 1");
}

#[test]
fn a_track_that_waits_for_a_yes_says_so() {
    let by = ShownBy::unready("it waits for its first Run");
    let d = by.decoder(None, None, Decoders::default().for_type(None));
    assert!(d.ready(b"a", 0));
    assert_eq!(labels(&*d, b"a"), ["a"]);
    assert_eq!(d.fault().as_deref(), Some("it waits for its first Run"));
}

#[test]
fn an_item_too_large_to_send_keeps_its_plain_fields() {
    let (host, by, d, _) = track();
    assert!(d.ready(&vec![b'x'; ITEM_BYTES_MAX + 1], 0));
    assert!(host.is_idle());
    assert_eq!(by.fault(), None, "the others are shown");
}

#[test]
fn a_group_is_summed_up_once_and_before_items() {
    let (host, _by, d, _) = track();
    let group = |count| GroupItems { count, first: vec![(0, b"a".to_vec())] };
    let mut rows = Vec::new();
    d.ready(b"a", 0);
    d.ready(b"b", 0);
    assert!(!d.summary(group(5), &mut rows), "asked for");
    assert!(!d.summary(group(7), &mut rows), "the pointer went on");
    host.answer(loud);
    let (ask, reply) = host.next();
    let ShowWhat::Summary(asked) = ask.what else { panic!("{ask:?}") };
    assert_eq!((asked.count, asked.first.items.len()), (7, 1), "the group under the pointer now, before more items");
    let row = DetailRowOwned {
        name: "Total".to_owned(),
        value: "12".to_owned(),
        unit: "ms".to_owned(),
    };
    reply.summary(SummaryOwned { rows: vec![row] });
    assert!(d.summary(group(7), &mut rows));
    assert_eq!(
        rows,
        [SummaryRow {
            name: "Total".to_owned(),
            value: "12".to_owned(),
            unit: "ms".to_owned()
        }]
    );
    assert_eq!(host.answer(loud), 1, "then the item");
}

#[test]
fn a_built_in_decoder_answers_at_once() {
    let plain = Decoders::default().for_type(None);
    let by = ShownBy::new(Arc::new(BuiltIn(plain.clone())), || {});
    let d = by.decoder(None, None, plain.clone());
    assert!(d.ready(b"motor on", 0));
    assert_eq!(labels(&*d, b"motor on"), ["motor on"]);
    assert_eq!(by.answered(), 1, "through the contract");
    assert!(d.ready(b"motor on", 0));
    assert_eq!(by.answered(), 1, "kept");
    assert_eq!(by.fault(), None);
}
