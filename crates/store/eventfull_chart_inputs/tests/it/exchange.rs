//! Exchanges of made decoders: who asks whom, how long an answer took, tries and faults, and what is refused.

use eventfull_chart_inputs::{Digits, Error, Exchange, Fault, MESSAGES_MAX, PARTNERS_MAX, Receiver, Source, When, Words, read_exchange};
use eventfull_core::TrackId;
use eventfull_time::{Tick, TickSpan};
use ww_self::signature::no_resolve;
use ww_tape::Ends;

use crate::{Item, Made, near, number, text};

fn field(path: &str) -> Words {
    Words::Field { path: path.into(), digits: Digits::Decimal, names: Vec::new() }
}

fn named(names: &[&str]) -> When {
    When::Named(names.iter().map(|name| (*name).to_owned()).collect())
}

/// Messages with their sender and receiver in the item, as of USB PD.
fn supply(track: TrackId) -> Source {
    Source {
        track,
        from: field("from"),
        to: Receiver::One(field("to")),
        name: field("type"),
        id: None,
        asks: named(&["Capabilities", "Request"]),
        answers: named(&["Request", "Accept"]),
        fault: Some(Fault { path: "crc".into(), fine: vec!["good".into()] }),
    }
}

fn said(start: i64, [from, to]: [&str; 2], name: &str, crc: &str) -> Item {
    (
        [start, start + 500],
        vec![("from", text(from)), ("to", text(to)), ("type", text(name)), ("crc", text(crc))],
    )
}

/// A source offers twice, the sink requests 1.5 ms after the second offer, the source accepts 2 ms later.
fn negotiation() -> Vec<Item> {
    let (down, up) = (["Source", "Sink"], ["Sink", "Source"]);
    vec![
        said(1_000_000, down, "Capabilities", "bad"),
        said(1_005_000, down, "Capabilities", "good"),
        said(1_007_000, up, "Request", "good"),
        said(1_009_500, down, "Accept", "good"),
        said(1_100_000, up, "Request", ""),
    ]
}

fn read(made: &Made, sources: &[Source], span: Option<TickSpan>, max: usize) -> Result<Exchange, Error> {
    read_exchange(made.reader().chain_of(made.tracks[0]), sources, (span, max), &no_resolve)
}

#[test]
fn a_negotiation_has_its_answers_tries_and_faults() {
    let made = Made::new(Ends::Spans, &[negotiation()]);
    let exchange = read(&made, &[supply(made.tracks[0])], None, MESSAGES_MAX).expect("an exchange");
    assert_eq!(exchange.partners, ["Source", "Sink"]);
    assert_eq!((exchange.origin, exchange.left, exchange.unread), (Tick(1_000_000), 0, 0));
    let belongs: Vec<_> = exchange.messages.iter().map(|m| (m.answers, m.repeats)).collect();
    assert_eq!(belongs, [(None, None), (None, Some(0)), (Some(1), None), (Some(2), None), (None, None)]);
    let faults: Vec<_> = exchange.messages.iter().map(|m| m.fault.as_deref()).collect();
    assert_eq!(faults, [Some("bad"), None, None, None, None]);
    let times: Vec<_> = exchange.answer_times().collect();
    assert_eq!(
        times.iter().map(|t| (t.name, t.asked, t.answered)).collect::<Vec<_>>(),
        [("Capabilities", 1, 2), ("Request", 2, 3)]
    );
    near(times[0].wait, 1.5e-3);
    near(times[1].wait, 2.0e-3);
    near(times[1].at, 7.5e-3);
    assert_eq!(exchange.unanswered(), 2, "the first offer and the last request");
    let item = exchange.messages[3].item;
    assert_eq!((item.track, item.ordinal), (made.tracks[0], 3), "a click finds the item");
}

#[test]
fn a_span_and_a_limit_take_a_part_and_say_so() {
    let made = Made::new(Ends::Spans, &[negotiation()]);
    let source = [supply(made.tracks[0])];
    let span = TickSpan::new(Tick(1_004_000), Tick(1_050_000)).expect("a span");
    let part = read(&made, &source, Some(span), MESSAGES_MAX).expect("a part");
    assert_eq!((part.messages.len(), part.origin), (3, Tick(1_004_000)));
    near(part.messages[0].span[0], 1e-3);
    assert_eq!(part.messages[0].repeats, None, "the first try lies outside");
    let first = read(&made, &source, None, 2).expect("the first two");
    assert_eq!((first.messages.len(), first.left), (2, 3));
}

/// Each partner on a track of its own, addresses with names, a sequence number to match by, a bool as the fault.
#[test]
fn two_tracks_of_a_two_wire_bus_are_one_exchange() {
    let ask = |start, to, seq| ([start, start + 100], vec![("to", number(to)), ("seq", number(seq))]);
    let answer = |start, from, seq, nack| {
        let nack = eventfull_datagen::named::HeldOwned::Flag(nack);
        ([start, start + 100], vec![("from", number(from)), ("seq", number(seq)), ("nack", nack)])
    };
    // the second question is answered before the first
    let questions = vec![ask(0, 0x48, 1), ask(200, 0x50, 2)];
    let answers = vec![answer(1_300, 0x50, 2, false), answer(2_100, 0x48, 1, true)];
    let made = Made::new(Ends::Spans, &[questions, answers]);
    let party = |path: &str| Words::Field {
        path: path.into(),
        digits: Digits::Hex,
        names: vec![("0x48".into(), "Sensor".into())],
    };
    let host = Words::Always("Host".into());
    let sources = [
        Source {
            track: made.tracks[0],
            from: host.clone(),
            to: Receiver::One(party("to")),
            name: Words::Always("read".into()),
            id: Some("seq".into()),
            asks: When::Always,
            answers: When::Never,
            fault: None,
        },
        Source {
            track: made.tracks[1],
            from: party("from"),
            to: Receiver::One(host),
            name: Words::Always("data".into()),
            id: Some("seq".into()),
            asks: When::Never,
            answers: When::Always,
            fault: Some(Fault { path: "nack".into(), fine: Vec::new() }),
        },
    ];
    let exchange = read(&made, &sources, None, MESSAGES_MAX).expect("an exchange");
    assert_eq!(exchange.partners, ["Host", "Sensor", "0x50"]);
    let waits: Vec<_> = exchange.answer_times().map(|t| (t.asked, t.wait)).collect();
    assert_eq!(waits.iter().map(|w| w.0).collect::<Vec<_>>(), [1, 0]);
    near(waits[0].1, 1e-3);
    near(waits[1].1, 2e-3);
    assert_eq!(exchange.messages[3].fault.as_deref(), Some("error"));
    assert_eq!((exchange.messages[2].item.track, exchange.messages[2].item.ordinal), (made.tracks[1], 0));
}

/// On CAN a frame goes to all: a tester asks, two units answer 0.8 and 1.2 ms later.
#[test]
fn a_question_to_all_is_answered_by_each() {
    let frame = |start, from, id| ([start, start + 200], vec![("unit", text(from)), ("id", number(id))]);
    let frames = vec![
        frame(0, "Tester", 0x7df),
        frame(1_000, "Engine", 0x7e8),
        frame(1_400, "Brakes", 0x7e9),
    ];
    let made = Made::new(Ends::Spans, &[frames]);
    let source = Source {
        track: made.tracks[0],
        from: field("unit"),
        to: Receiver::All,
        name: Words::Field { path: "id".into(), digits: Digits::Hex, names: Vec::new() },
        id: None,
        asks: named(&["0x7DF"]),
        answers: named(&["0x7E8", "0x7E9"]),
        fault: None,
    };
    let exchange = read(&made, &[source], None, MESSAGES_MAX).expect("an exchange");
    let waits: Vec<_> = exchange.answer_times().map(|t| t.wait).collect();
    assert_eq!(waits.len(), 2);
    near(waits[0], 0.8e-3);
    near(waits[1], 1.2e-3);
    assert_eq!(exchange.unanswered(), 0);
}

#[test]
fn what_makes_no_exchange_says_why() {
    let many = (0i64..=64).map(|k| said(k * 1_000, ["Host", "x"], "ping", "good"));
    let many = many.enumerate().map(|(k, (span, mut values))| {
        values[1].1 = number(k as u32);
        (span, values)
    });
    let itself = said(0, ["A", "A"], "ping", "good");
    let nameless = ([1_000, 1_100], vec![("from", text("A"))]);
    let made = Made::new(Ends::Spans, &[many.collect(), vec![itself, nameless]]);
    assert!(matches!(read(&made, &[], None, 1), Err(Error::Sources(0))));
    assert!(matches!(
        read(&made, &[supply(made.tracks[0])], None, MESSAGES_MAX),
        Err(Error::TooManyNames(PARTNERS_MAX))
    ));
    let odd = read(&made, &[supply(made.tracks[1])], None, MESSAGES_MAX).expect("an empty exchange");
    assert_eq!((odd.messages.len(), odd.unread), (0, 2));
    let wrong = Source { name: field("row.x"), ..supply(made.tracks[0]) };
    assert!(matches!(read(&made, &[wrong], None, 1), Err(Error::Field(path, _)) if path == "row.x"));
}

#[test]
fn the_first_words_an_item_holds_name_its_partner() {
    let item = |start: i64, at: &'static str, id: u32| -> Item { ([start, start + 10], vec![(at, number(id))]) };
    let made = Made::new(Ends::Spans, &[vec![item(0, "short", 0x48), item(100, "long", 0x148), item(200, "none", 1)]]);
    let hex = |path: &str| Words::Field { path: path.into(), digits: Digits::Hex, names: Vec::new() };
    let source = Source {
        from: Words::Always("host".into()),
        to: Receiver::One(Words::First(vec![hex("short"), hex("long")])),
        name: Words::Always("call".into()),
        fault: None,
        ..supply(made.tracks[0])
    };
    let exchange = read(&made, &[source], None, MESSAGES_MAX).expect("an exchange");
    assert_eq!(exchange.partners, ["host", "0x48", "0x148"]);
    assert_eq!((exchange.messages.len(), exchange.unread), (2, 1), "an item with neither names no partner");
}
