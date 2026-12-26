//! Reads in steps: the same rows as one read of all, and a run that grows between two steps.

use eventfull_chart_inputs::{
    BusRead, BusSource, Digits, EdgesRead, Exchange, ExchangeRead, FRAMES_MAX, MESSAGES_MAX, Receiver, Source, Step, When, Words, read_bus,
    read_edges, read_exchange,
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
    let reader = made.reader();
    let chain = reader.chain_of(made.tracks[0]);
    let track = made.tracks[0];
    let source = BusSource { track, owner: owner() };
    let sources = sources(&made.tracks);
    // all of it, a part that starts and ends between frames, and a part before the first one
    for span in [None, Some([1_050, 3_100]), Some([0, 900])] {
        let span = span.map(|[from, to]| TickSpan::new(Tick(from), Tick(to)).expect("a span"));
        let of = (Direction::Both, span);
        let edges = read_edges(chain, track, of, &no_resolve).expect("edges");
        let bus = read_bus(chain, &source, span, &no_resolve).expect("a bus");
        for first in 0..=8 {
            let mut read = EdgesRead::new(chain, track, of, &no_resolve).expect("edges");
            cut(first, |items| read.step(chain, items).expect("a step"));
            assert_eq!(*read.edges(), edges, "edges cut after {first} in {span:?}");
            let mut read = BusRead::new(chain, &source, span, &no_resolve).expect("a bus");
            cut(first, |items| read.step(chain, items).expect("a step"));
            assert_eq!(read.bus(), bus, "a bus cut after {first} in {span:?}");
        }
        for max in [MESSAGES_MAX, 5] {
            let whole = read_exchange(chain, &sources, (span, max), &no_resolve).expect("an exchange");
            for first in 0..=8 {
                let mut read = ExchangeRead::new(chain, &sources, (span, max), &no_resolve).expect("an exchange");
                cut(first, |items| read.step(chain, items).expect("a step"));
                assert_eq!(read.exchange().expect("messages"), whole, "{max} messages cut after {first} in {span:?}");
            }
        }
    }
}

#[test]
fn a_view_shows_what_it_has_between_two_steps() {
    let made = Made::new(Ends::Spans, &[frames(1_000)]);
    let reader = made.reader();
    let chain = reader.chain_of(made.tracks[0]);
    let mut edges = EdgesRead::new(chain, made.tracks[0], (Direction::Both, None), &no_resolve).expect("edges");
    let mut held = Vec::new();
    loop {
        let step = edges.step(chain, 3).expect("a step");
        held.push(edges.edges().ordinals.len());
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
    let mut run = store.begin_run(&record(), options).expect("a run");
    run.add_clock(&clock()).expect("clock");
    let defs = [track_def(1, Ends::Spans), track_def(2, Ends::Spans)];
    let [mut asks, mut answers] = defs.each_ref().map(|def| run.add_events_track(def).expect("events"));
    let tracks = defs.each_ref().map(eventfull_store::describe::track_def_id);
    let id = run.id();
    let read_run = || store.read_run(id).expect("the run so far");

    push(&mut asks, &frames(1_000)[..4]);
    asks.seal().expect("sealed");
    let held = read_run();
    let chain = held.chain_of(tracks[0]);
    let mut bus = BusRead::new(chain, &BusSource { track: tracks[0], owner: owner() }, None, &no_resolve).expect("a bus");
    let mut exchange = ExchangeRead::new(chain, &sources(&tracks), (None, MESSAGES_MAX), &no_resolve).expect("an exchange");
    assert_eq!(bus.step(chain, FRAMES_MAX).expect("a step"), Step { read: 4, ahead: 0 });
    assert_eq!(exchange.step(chain, MESSAGES_MAX).expect("a step").read, 4);
    assert!(waits(&exchange.exchange().expect("messages")).is_empty(), "no answer is there yet");

    // the answers come after later questions were read
    push(&mut answers, &frames(1_200)[..4]);
    push(&mut asks, &frames(1_000)[4..]);
    asks.seal().expect("sealed");
    answers.seal().expect("sealed");
    let held = read_run();
    let chain = held.chain_of(tracks[0]);
    assert_eq!(bus.step(chain, FRAMES_MAX).expect("a step"), Step { read: 3, ahead: 0 });
    let ordinals: Vec<_> = bus.bus().frames.iter().map(|frame| frame.ordinal).collect();
    assert_eq!(ordinals, [0, 1, 2, 3, 4, 5, 6], "each frame once");
    exchange.step(chain, MESSAGES_MAX).expect("a step");
    let whole = exchange.exchange().expect("messages");
    assert_eq!(waits(&whole), [100.0; 4], "each answer went to the question before it");
    assert_eq!(whole.unanswered(), 3);
    drop((asks, answers));
    run.close(CloseAs::Closed).expect("closed");
}
