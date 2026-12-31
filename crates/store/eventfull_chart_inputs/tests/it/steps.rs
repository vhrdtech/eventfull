//! Reads in steps: the same rows as one read of all, and a run that grows between two steps.

use eventfull_chart_inputs::{
    Bus, BusRead, BusSource, Digits, EdgesRead, Exchange, ExchangeRead, FRAMES_MAX, MESSAGES_MAX, Receiver, Source, Step, When, Words,
    read_bus, read_edges, read_exchange,
};
use eventfull_core::TrackId;
use eventfull_edges::Direction;
use eventfull_store::{CloseAs, RunOptions, Store, StoreOptions};
use eventfull_time::{Tick, TickSpan};
use ww_self::signature::no_resolve;
use ww_tape::Ends;

use crate::{Item, Made, clock, item_type, number, push, record, track_def};

fn owner() -> Words {
    Words::Field { path: "id".into(), digits: Digits::Hex, names: Vec::new() }
}

/// Seven frames of 100 us, one every 500 us from `from` on.
fn frames(from: i64) -> Vec<Item> {
    (0..7)
        .map(|k| ([from + k * 500, from + 100 + k * 500], vec![("id", number((k % 3) as u32))]))
        .collect()
}

/// A question on one track, its answer on the other.
fn sources(tracks: &[TrackId]) -> [Source; 2] {
    let party = |name: &str| Words::Always(name.to_owned());
    let source = |track, from: &str, to: &str, asks, answers| Source {
        track,
        from: party(from),
        to: Receiver::One(party(to)),
        name: party(from),
        id: None,
        asks,
        answers,
        fault: None,
    };
    [
        source(tracks[0], "host", "board", When::Always, When::Never),
        source(tracks[1], "board", "host", When::Never, When::Always),
    ]
}

/// Reads with `step` cut once after `first` items, then to the end.
fn cut(first: usize, mut step: impl FnMut(usize) -> Step) {
    let before = step(first);
    let after = step(MESSAGES_MAX);
    assert_eq!((before.ahead, after.ahead), (after.read, 0), "cut after {first}");
}

#[test]
fn a_read_cut_at_any_place_is_the_whole_read() {
    let made = Made::new(Ends::Spans, &[frames(1_000), frames(1_200)]);
    let run = made.joined();
    let track = made.tracks[0];
    let source = BusSource { track, owner: owner() };
    let sources = sources(&made.tracks);
    // all of it, a part that starts and ends between frames, and a part before the first one
    for span in [None, Some([1_050, 3_100]), Some([0, 900])] {
        let span = span.map(|[from, to]| TickSpan::new(Tick(from), Tick(to)).expect("a span"));
        let of = (Direction::Both, span);
        let edges = read_edges(&run, track, of, &no_resolve).expect("edges");
        let bus = read_bus(&run, &source, span, &no_resolve).expect("a bus");
        for first in 0..=8 {
            let mut read = EdgesRead::new(&run, track, of, &no_resolve).expect("edges");
            cut(first, |items| read.step(&run, items).expect("a step"));
            assert_eq!(read.edges(), edges, "edges cut after {first} in {span:?}");
            let mut read = BusRead::new(&run, &source, span, &no_resolve).expect("a bus");
            cut(first, |items| read.step(&run, items).expect("a step"));
            assert_eq!(read.bus(), bus, "a bus cut after {first} in {span:?}");
        }
        for max in [MESSAGES_MAX, 5] {
            let whole = read_exchange(&run, &sources, (span, max), &no_resolve).expect("an exchange");
            for first in 0..=8 {
                let mut read = ExchangeRead::new(&run, &sources, (span, max), &no_resolve).expect("an exchange");
                cut(first, |items| read.step(&run, items).expect("a step"));
                assert_eq!(read.exchange().expect("messages"), whole, "{max} messages cut after {first} in {span:?}");
            }
        }
    }
}

#[test]
fn a_view_shows_what_it_has_between_two_steps() {
    let made = Made::new(Ends::Spans, &[frames(1_000)]);
    let run = made.joined();
    let mut edges = EdgesRead::new(&run, made.tracks[0], (Direction::Both, None), &no_resolve).expect("edges");
    let mut held = Vec::new();
    loop {
        let step = edges.step(&run, 3).expect("a step");
        held.push(edges.edges().items.len());
        if step.ahead == 0 {
            break;
        }
    }
    assert_eq!(held, [3, 6, 7]);
}

/// The waits of the answers, in microseconds.
fn waits(exchange: &Exchange) -> Vec<f64> {
    exchange.answer_times().map(|time| (time.wait * 1e6).round()).collect()
}

#[test]
fn a_read_goes_on_as_the_run_grows() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("store");
    let mut options = RunOptions::deterministic();
    options.bundles.push((item_type().bundle, eventfull_datagen::named::bundle()));
    let mut writer = store.begin_run(&record(), options).expect("a run");
    writer.add_clock(&clock()).expect("clock");
    let defs = [track_def(1, Ends::Spans), track_def(2, Ends::Spans)];
    let [mut asks, mut answers] = defs.each_ref().map(|def| writer.add_events_track(def).expect("events"));
    let tracks = defs.each_ref().map(eventfull_store::describe::track_def_id);
    let id = writer.id();
    let read_run = || store.read_joined(id).expect("the run so far");

    push(&mut asks, &frames(1_000)[..4]);
    asks.seal().expect("sealed");
    let run = read_run();
    let mut bus = BusRead::new(&run, &BusSource { track: tracks[0], owner: owner() }, None, &no_resolve).expect("a bus");
    let mut exchange = ExchangeRead::new(&run, &sources(&tracks), (None, MESSAGES_MAX), &no_resolve).expect("an exchange");
    assert_eq!(bus.step(&run, FRAMES_MAX).expect("a step"), Step { read: 4, ahead: 0 });
    assert_eq!(exchange.step(&run, MESSAGES_MAX).expect("a step").read, 4);
    assert!(waits(&exchange.exchange().expect("messages")).is_empty(), "no answer is there yet");

    // the answers come after later questions were read
    push(&mut answers, &frames(1_200)[..4]);
    push(&mut asks, &frames(1_000)[4..]);
    asks.seal().expect("sealed");
    answers.seal().expect("sealed");
    let run = read_run();
    assert_eq!(bus.step(&run, FRAMES_MAX).expect("a step"), Step { read: 3, ahead: 0 });
    let ordinals: Vec<_> = bus.bus().frames.iter().map(|frame| frame.item.ordinal).collect();
    assert_eq!(ordinals, [0, 1, 2, 3, 4, 5, 6], "each frame once");
    exchange.step(&run, MESSAGES_MAX).expect("a step");
    let whole = exchange.exchange().expect("messages");
    assert_eq!(waits(&whole), [100.0; 4], "each answer went to the question before it");
    assert_eq!(whole.unanswered(), 3);
    drop((asks, answers));
    writer.close(CloseAs::Closed).expect("closed");
}

/// The items by the tick each stands for: those of `items` at the places `late` last, past the reorder window.
fn come_late(items: &[Item], late: &[usize]) -> Vec<Item> {
    let part = |of: bool| {
        items
            .iter()
            .enumerate()
            .filter(move |(at, _)| late.contains(at) == of)
            .map(|(_, item)| item.clone())
    };
    part(false).chain(part(true)).collect()
}

/// Late items lie where their time puts them, each with the run and the number it has, however the read is cut.
#[test]
fn late_items_are_read_in_their_place() {
    let (asks, answers) = (frames(1_000), frames(1_200));
    let whole = Made::new(Ends::Spans, &[asks.clone(), answers.clone()]);
    // the first of all, one in the middle and the last but one
    let made = Made::new(Ends::Spans, &[come_late(&asks, &[0, 3, 5]), come_late(&answers, &[2])]);
    let (run, all) = (made.joined(), whole.joined());
    let track = made.tracks[0];
    let source = BusSource { track, owner: owner() };
    let sources = sources(&made.tracks);
    for span in [None, Some([1_050, 3_100]), Some([0, 900])] {
        let span = span.map(|[from, to]| TickSpan::new(Tick(from), Tick(to)).expect("a span"));
        let of = (Direction::Both, span);
        let edges = read_edges(&run, track, of, &no_resolve).expect("edges");
        let want = read_edges(&all, track, of, &no_resolve).expect("edges");
        assert_eq!((edges.origin, &edges.times, edges.left), (want.origin, &want.times, 0), "{span:?}");
        let bus = read_bus(&run, &source, span, &no_resolve).expect("a bus");
        let want = read_bus(&all, &source, span, &no_resolve).expect("a bus");
        assert_eq!((bus.origin, bus.span), (want.origin, want.span), "{span:?}");
        let named = |bus: &Bus| -> Vec<_> { bus.frames.iter().map(|f| (f.span, bus.owners[f.owner].clone())).collect() };
        assert_eq!(named(&bus), named(&want), "{span:?}");
        for max in [MESSAGES_MAX, 5] {
            let exchange = read_exchange(&run, &sources, (span, max), &no_resolve).expect("an exchange");
            let want = read_exchange(&all, &sources, (span, max), &no_resolve).expect("an exchange");
            assert_eq!(waits(&exchange), waits(&want), "{max} messages in {span:?}");
            assert_eq!(
                (exchange.messages.len(), exchange.left),
                (want.messages.len(), want.left),
                "{max} messages in {span:?}"
            );
        }
        for first in 0..=8 {
            let mut read = EdgesRead::new(&run, track, of, &no_resolve).expect("edges");
            cut(first, |items| read.step(&run, items).expect("a step"));
            assert_eq!(read.edges(), edges, "edges cut after {first} in {span:?}");
            let mut read = BusRead::new(&run, &source, span, &no_resolve).expect("a bus");
            cut(first, |items| read.step(&run, items).expect("a step"));
            assert_eq!(read.bus().frames.len(), bus.frames.len(), "a bus cut after {first} in {span:?}");
        }
    }
    let edges = read_edges(&run, track, (Direction::Both, None), &no_resolve).expect("edges");
    let named: Vec<_> = edges.items.iter().map(|item| (item.run == made.run, item.ordinal)).collect();
    assert_eq!(named, [(false, 0), (true, 0), (true, 1), (false, 1), (true, 2), (false, 2), (true, 3)]);
}
