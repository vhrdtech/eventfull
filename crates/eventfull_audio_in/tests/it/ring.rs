use std::time::Duration;

use eventfull_audio_in::ring::{BlockMeta, Next, RingSize, ring};
use eventfull_audio_in::{BlockFlags, Captured, EventOwned};
use exact_units::{Count, Index, Nanos};

use crate::alloc;

const STARTED: EventOwned = EventOwned::Started { at: Nanos::new(7) };

fn meta(position: u64, frames: u32) -> BlockMeta {
    BlockMeta {
        position: Index::new(position),
        frames: Count::new(frames),
        host_time: Nanos::new(position),
        read_time: Nanos::new(position),
        flags: BlockFlags::default(),
        queued: None,
    }
}

fn size(slots: u16, events: u16) -> RingSize {
    RingSize {
        slots: Count::new(slots),
        slot_bytes: 64,
        events: Count::new(events),
    }
}

/// What the reader gets until it waits, as block positions and events.
fn read_all(r: &mut eventfull_audio_in::ring::RingReader) -> Vec<Result<(u64, u8), EventOwned>> {
    let mut out = Vec::new();
    loop {
        match r.next(Duration::ZERO) {
            Next::Captured(Captured::Block(b)) => out.push(Ok((b.position.get(), b.samples.as_slice()[0]))),
            Next::Captured(Captured::Event(e)) => out.push(Err(e)),
            Next::Waiting | Next::Ended => return out,
        }
    }
}

#[test]
fn blocks_and_events_keep_their_order() {
    let (mut w, mut r) = ring(size(4, 4));
    w.buffer(8).expect("fits").fill(1);
    w.commit(meta(0, 1), 8);
    assert!(w.event(STARTED));
    w.buffer(8).expect("fits").fill(2);
    w.commit(meta(1, 1), 8);
    assert_eq!(read_all(&mut r), [Ok((0, 1)), Err(STARTED), Ok((1, 2))]);
}

#[test]
fn a_full_ring_drops_blocks_into_one_overrun_before_the_next() {
    let (mut w, mut r) = ring(size(2, 2));
    for i in 0..5 {
        w.buffer(8).expect("fits").fill(i as u8);
        w.commit(meta(i * 10, 10), 8);
    }
    assert_eq!(read_all(&mut r), [Ok((0, 0)), Ok((10, 1))]);
    w.buffer(8).expect("fits").fill(9);
    w.commit(meta(50, 10), 8);
    assert_eq!(
        read_all(&mut r),
        [Err(EventOwned::Overrun { at: Index::new(20), frames: Count::new(30) }), Ok((50, 9))]
    );
}

#[test]
fn events_past_their_room_are_counted_not_dropped_silently() {
    let (mut w, mut r) = ring(size(2, 2));
    let other = w.events();
    assert!(other.send(STARTED));
    assert!(other.send(STARTED));
    assert!(!other.send(STARTED));
    assert_eq!(read_all(&mut r), [Err(STARTED), Err(STARTED)]);
    w.buffer(8).expect("fits");
    w.commit(meta(0, 1), 8);
    assert_eq!(read_all(&mut r), [Err(EventOwned::EventsLost { count: Count::new(1) }), Ok((0, 0))]);
}

#[test]
fn a_block_shorter_than_its_buffer_keeps_only_its_bytes() {
    let (mut w, mut r) = ring(size(2, 2));
    w.buffer(64).expect("fits").fill(7);
    w.commit(meta(0, 2), 16);
    let Next::Captured(Captured::Block(b)) = r.next(Duration::ZERO) else {
        panic!("a block")
    };
    assert_eq!(b.samples.as_slice(), [7; 16]);
}

#[test]
fn a_block_larger_than_a_slot_is_refused() {
    let (mut w, _r) = ring(size(1, 1));
    assert!(w.buffer(65).is_none());
}

#[test]
fn the_writer_allocates_nothing() {
    let (mut w, mut r) = ring(size(4, 4));
    let before = alloc::count();
    for i in 0..1000u64 {
        w.buffer(64).expect("fits").fill(0);
        w.commit(meta(i * 8, 8), 64);
        if i % 3 == 0 {
            while let Next::Captured(_) = r.next(Duration::ZERO) {}
        }
    }
    assert_eq!(alloc::count() - before, 0);
}

#[test]
fn the_reader_sees_the_end_once_the_writer_is_gone() {
    let (mut w, mut r) = ring(size(2, 2));
    w.buffer(8).expect("fits");
    w.commit(meta(0, 1), 8);
    drop(w);
    assert!(matches!(r.next(Duration::ZERO), Next::Captured(Captured::Block(_))));
    assert_eq!(r.next(Duration::ZERO), Next::Ended);
}
