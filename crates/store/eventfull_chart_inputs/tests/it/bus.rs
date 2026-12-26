//! The frames of a made bus with a known load.

use eventfull_chart_inputs::{BusSource, Digits, Error, Words, read_bus};
use eventfull_time::{Tick, TickSpan};
use ww_self::signature::no_resolve;
use ww_tape::Ends;

use crate::{Item, Made, near, number};

/// Ten frames of 100 us, one every 500 us, of two message ids in turn.
fn frames() -> Vec<Item> {
    (0..10)
        .map(|k| ([2_000 + k * 500, 2_100 + k * 500], vec![("id", number(0x100 + (k % 2) as u32))]))
        .collect()
}

fn source(made: &Made) -> BusSource {
    BusSource {
        track: made.tracks[0],
        owner: Words::Field { path: "id".into(), digits: Digits::Hex, names: Vec::new() },
    }
}

#[test]
fn a_load_is_that_of_its_frames() {
    let made = Made::new(Ends::Spans, &[frames()]);
    let reader = made.reader();
    let bus = read_bus(reader.chain_of(made.tracks[0]), &source(&made), None, &no_resolve).expect("a bus");
    assert_eq!(bus.owners, ["0x100", "0x101"]);
    assert_eq!((bus.origin, bus.left, bus.unread), (Tick(2_000), 0, 0));
    near(bus.span[1], 4.6e-3);
    let taken: f64 = bus.frames.iter().map(|f| f.span[1] - f.span[0]).sum();
    near(taken, 1e-3);
    assert_eq!((bus.frames[3].owner, bus.frames[3].ordinal), (1, 3));
    let span = TickSpan::new(Tick(0), Tick(3_000)).expect("a span");
    let part = read_bus(reader.chain_of(made.tracks[0]), &source(&made), Some(span), &no_resolve).expect("a part");
    assert_eq!(part.frames.len(), 2);
    near(part.span[1], 3e-3);
    near(part.frames[0].span[0], 2e-3);
}

#[test]
fn instants_have_no_load() {
    let made = Made::new(Ends::Instants, &[vec![([5, 5], vec![("id", number(1))])]]);
    let reader = made.reader();
    let refused = read_bus(reader.chain_of(made.tracks[0]), &source(&made), None, &no_resolve);
    assert!(matches!(refused, Err(Error::NoLength)));
}
