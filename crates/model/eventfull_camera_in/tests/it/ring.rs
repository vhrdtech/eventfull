//! The queue between a capture thread and the reader.

use std::time::Duration;

use eventfull_camera_in::follow::Sink;
use eventfull_camera_in::ring::{Next, RING_EVENTS_MAX, ring};
use eventfull_camera_in::{Captured, EventOwned, FrameFlags, FrameMark, StopCauseOwned};
use exact_units::{Bytes, Count, Index, Nanos};

fn mark(number: u64) -> FrameMark {
    FrameMark {
        number: Index::new(number),
        driver_time: None,
        arrival: Nanos::new(number),
        bytes: Bytes::new(4),
        flags: FrameFlags::default(),
    }
}

fn frame(number: u64, bytes: &[u8]) -> Next<'_> {
    Next::Captured(Captured::Frame { mark: mark(number), bytes })
}

const NO_WAIT: Duration = Duration::ZERO;

#[test]
fn frames_that_find_no_room_are_counted_in_their_place() {
    let (mut writer, mut reader) = ring(Bytes::new(8));
    for number in 0..5 {
        writer.frame(mark(number), &[u8::try_from(number).expect("small"); 4]);
    }
    assert_eq!(reader.next(NO_WAIT), frame(0, &[0; 4]));
    writer.frame(mark(5), &[5; 4]);
    assert_eq!(reader.next(NO_WAIT), frame(1, &[1; 4]));
    let dropped = EventOwned::Dropped { at: Index::new(2), frames: Count::new(3) };
    assert_eq!(reader.next(NO_WAIT), Next::Captured(Captured::Event(dropped)));
    assert_eq!(reader.next(NO_WAIT), frame(5, &[5; 4]));
    assert_eq!(reader.next(NO_WAIT), Next::Empty);
}

#[test]
fn drops_at_the_end_are_told_when_the_writer_goes() {
    let (mut writer, mut reader) = ring(Bytes::new(4));
    writer.frame(mark(0), &[0; 4]);
    writer.frame(mark(1), &[1; 4]);
    drop(writer);
    assert_eq!(reader.next(NO_WAIT), frame(0, &[0; 4]));
    let dropped = EventOwned::Dropped { at: Index::new(1), frames: Count::new(1) };
    assert_eq!(reader.next(NO_WAIT), Next::Captured(Captured::Event(dropped)));
    assert_eq!(reader.next(NO_WAIT), Next::Closed);
}

#[test]
fn events_past_the_limit_are_counted_and_the_last_one_comes() {
    let (mut writer, mut reader) = ring(Bytes::new(4));
    for _ in 0..RING_EVENTS_MAX.get() + 3 {
        writer.event(EventOwned::Stalled { waited: Nanos::new(1) });
    }
    writer.event(EventOwned::Stopped { cause: StopCauseOwned::Unplugged });
    drop(writer);
    let mut seen = Vec::new();
    while let Next::Captured(Captured::Event(event)) = reader.next(NO_WAIT) {
        seen.push(event);
    }
    assert_eq!(seen.len(), RING_EVENTS_MAX.get() as usize + 2);
    let last = [
        EventOwned::EventsLost { count: Count::new(3) },
        EventOwned::Stopped { cause: StopCauseOwned::Unplugged },
    ];
    assert_eq!(seen[seen.len() - 2..], last);
}

#[test]
fn a_reader_waits_for_a_thread_that_writes() {
    let (mut writer, mut reader) = ring(Bytes::new(64));
    let writes = std::thread::spawn(move || (0..100).for_each(|number| writer.event(EventOwned::Started { at: Nanos::new(number) })));
    let mut count = 0;
    while let Next::Captured(_) = reader.next(Duration::MAX) {
        count += 1;
    }
    assert_eq!(count, 100);
    writes.join().expect("writes");
}
