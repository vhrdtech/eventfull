//! What a receiver refuses.

use eventfull_feed::{CutLimits, Cutter, Fault, News, Place, Receiver, TrackForm, Wrong};
use eventfull_feed_api::{BlockPartOwned, DefinePartOwned, FrameOwned, Input, Late, Limits, Mark, RunId};
use eventfull_time::Tick;
use exact_units::Fixed;
use ww_tape::ItemNum;

use crate::made::{EVENTS, IQ, made, record, track};

fn define(bytes: Vec<u8>) -> FrameOwned {
    let len = Fixed::new(u32::try_from(bytes.len()).expect("small"));
    FrameOwned::Define(DefinePartOwned { at: Fixed::new(0), len, bytes })
}

/// A receiver with the made tracks attached and defined.
fn receiver(limits: Limits) -> Receiver {
    let mut r = Receiver::new(limits);
    let run = RunId { record: [1; 16], nonce: 1 };
    r.begin_inputs(&[EVENTS, IQ].map(|n| Input { track: track(n), run, first_item: ItemNum::ZERO }));
    for d in &made().definitions {
        r.take(define(record(d))).expect("a definition that is right");
    }
    r
}

/// A block of the first `count` events as if `first` were the number of the first.
fn events(first: u64, count: usize) -> BlockPartOwned {
    let made = made();
    let form = TrackForm::read(&record(&made.definitions[1])).expect("an events track");
    let mut cutter = Cutter::new(CutLimits::of(&Limits::DEFAULT));
    let blocks = cutter.events(&form, ItemNum::new(first), &made.events.part(0..count).expect("there are as many"));
    let bytes = blocks.expect("items that cut").remove(0).bytes.to_vec();
    BlockPartOwned {
        track: track(EVENTS),
        first_item: ItemNum::new(first),
        at: Fixed::new(0),
        len: Fixed::new(u32::try_from(bytes.len()).expect("small")),
        bytes,
    }
}

fn refused(r: &mut Receiver, frame: FrameOwned) -> Fault {
    r.take(frame).expect_err("a frame that must be refused")
}

#[test]
fn a_block_with_any_byte_changed_gives_no_item() {
    let good = events(0, 40);
    for i in 0..good.bytes.len() {
        let mut bad = good.clone();
        bad.bytes[i] ^= 0x41;
        refused(&mut receiver(Limits::DEFAULT), FrameOwned::Block(bad));
    }
    let news = receiver(Limits::DEFAULT).take(FrameOwned::Block(good)).expect("the block unchanged");
    assert!(matches!(news, Some(News::Events(b)) if b.items.len() == 40), "all its items");
}

#[test]
fn items_out_of_place_are_named() {
    let fault = refused(&mut receiver(Limits::DEFAULT), FrameOwned::Block(events(3, 10)));
    assert_eq!(
        (fault.track, fault.item),
        (Some(track(EVENTS)), Some(ItemNum::ZERO)),
        "the track and the item expected"
    );
    let place = matches!(fault.why, Wrong::OutOfPlace { what: Place::Item, expected: 0, got: 3 });
    assert!(place, "{fault}");
}

#[test]
fn a_part_out_of_place_is_refused() {
    let mut part = events(0, 40);
    part.bytes.drain(..10);
    part.at = Fixed::new(10);
    let fault = refused(&mut receiver(Limits::DEFAULT), FrameOwned::Block(part));
    assert!(matches!(fault.why, Wrong::OutOfPlace { what: Place::Byte, expected: 0, got: 10 }), "{fault}");
}

#[test]
fn unfinished_blocks_are_bounded_by_what_came() {
    let limits = Limits { unfinished: Fixed::new(100), ..Limits::DEFAULT };
    let mut part = events(0, 40);
    part.bytes.truncate(90);
    let mut r = receiver(limits);
    assert_eq!(r.take(FrameOwned::Block(part.clone())).expect("within the limit"), None, "not whole yet");
    part.at = Fixed::new(90);
    part.bytes.truncate(20);
    let fault = refused(&mut r, FrameOwned::Block(part));
    assert!(matches!(fault.why, Wrong::TooMuch { at_most: 100, .. }), "{fault}");
}

#[test]
fn items_before_a_mark_are_refused() {
    let mut r = receiver(Limits::DEFAULT);
    let mark = Mark { track: track(EVENTS), until: Tick(1) };
    r.take(FrameOwned::Mark(mark)).expect("a mark before any item");
    let fault = refused(&mut r, FrameOwned::Block(events(0, 10)));
    assert!(matches!(fault.why, Wrong::Order), "{fault}");
}

#[test]
fn a_late_count_that_goes_back_is_refused() {
    let mut r = receiver(Limits::DEFAULT);
    let late = |items| Late { track: track(EVENTS), items };
    assert_eq!(r.take(FrameOwned::Late(late(3))).expect("a count"), Some(News::Late(late(3))), "it grew");
    assert_eq!(r.take(FrameOwned::Late(late(3))).expect("the same count"), None, "nothing new");
    let fault = refused(&mut r, FrameOwned::Late(late(2)));
    let back = matches!(fault.why, Wrong::OutOfPlace { what: Place::Late, expected: 3, got: 2 });
    assert!(back, "{fault}");
}

#[test]
fn a_late_count_of_a_track_not_defined_is_refused() {
    let fault = refused(&mut receiver(Limits::DEFAULT), FrameOwned::Late(Late { track: track(99), items: 1 }));
    assert!(matches!(fault.why, Wrong::NoTrack), "{fault}");
}

#[test]
fn a_track_defined_otherwise_is_refused() {
    let mut r = receiver(Limits::DEFAULT);
    let mut definitions = made().definitions;
    assert_eq!(r.take(define(record(&definitions[1]))).expect("the same again"), None, "nothing new");
    let ww_tape::DescribeOwned::Track(def) = &mut definitions[1] else {
        panic!("the events track")
    };
    def.label = "other".into();
    let fault = refused(&mut r, define(record(&definitions[1])));
    assert!(matches!(fault.why, Wrong::Redefined), "{fault}");
}

#[test]
fn a_feed_that_finishes_before_its_tracks_is_refused() {
    let fault = refused(&mut receiver(Limits::DEFAULT), FrameOwned::Finish);
    assert_eq!(fault.track, Some(track(EVENTS)), "the first track without an end");
}

#[test]
fn a_block_before_its_definition_is_refused() {
    let mut r = Receiver::new(Limits::DEFAULT);
    let run = RunId { record: [1; 16], nonce: 1 };
    r.begin_inputs(&[Input { track: track(EVENTS), run, first_item: ItemNum::ZERO }]);
    let fault = refused(&mut r, FrameOwned::Block(events(0, 10)));
    assert!(matches!(fault.why, Wrong::NoTrack), "{fault}");
}
