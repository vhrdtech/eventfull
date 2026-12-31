//! What is made of a driver's numbers, times and lengths.

use eventfull_camera_in::follow::{Follow, Raw, Sink};
use eventfull_camera_in::{Colour, EventOwned, FRAME_MAX, Format, FourCc, FrameMark, Interval};
use exact_units::{Bytes, Count, Index, Nanos};

const MS: u64 = 1_000_000;

#[derive(Default)]
struct Seen {
    marks: Vec<FrameMark>,
    events: Vec<EventOwned>,
}

impl Sink for Seen {
    fn frame(&mut self, mark: FrameMark, _: &[u8]) {
        self.marks.push(mark);
    }

    fn event(&mut self, event: EventOwned) {
        self.events.push(event);
    }
}

fn format() -> Format {
    Format {
        pixels: FourCc::H264,
        width: Count::new(640),
        height: Count::new(480),
        interval: Interval::new(1, 100),
        stride: None,
        colour: Colour::default(),
    }
}

/// Frames of four bytes, each a number and a stamp; they arrive 5 ms after their stamp.
fn follow(may_slow: bool, frames: impl IntoIterator<Item = (u32, u64)>) -> Seen {
    let mut follow = Follow::new(format(), may_slow);
    let mut seen = Seen::default();
    for (sequence, stamp) in frames {
        follow.take(&raw(sequence, Some(stamp), stamp + 5 * MS), &mut seen);
    }
    seen
}

fn raw(sequence: u32, stamp: Option<u64>, arrival: u64) -> Raw<'static> {
    Raw {
        sequence,
        stamp: stamp.map(Nanos::new),
        arrival: Nanos::new(arrival),
        damaged: false,
        told: Bytes::new(4),
        bytes: &[1, 2, 3, 4],
    }
}

fn numbers(seen: &Seen) -> Vec<u64> {
    seen.marks.iter().map(|mark| mark.number.get()).collect()
}

fn lost(at: u64, frames: Option<u64>) -> EventOwned {
    EventOwned::Lost { at: Index::new(at), frames: frames.map(Count::new) }
}

#[test]
fn a_gap_in_the_numbers_is_told_with_its_length() {
    let seen = follow(false, [(0, 10 * MS), (1, 20 * MS), (4, 50 * MS)]);
    assert_eq!(numbers(&seen), [0, 1, 4]);
    assert_eq!(seen.events, [lost(4, Some(2))]);
}

#[test]
fn numbers_go_on_past_the_driver_s_last() {
    let seen = follow(false, [(u32::MAX - 1, 10 * MS), (u32::MAX, 20 * MS), (0, 30 * MS), (2, 50 * MS)]);
    let last = u64::from(u32::MAX);
    assert_eq!(numbers(&seen), [last - 1, last, last + 1, last + 3]);
    assert_eq!(seen.events, [lost(last + 3, Some(1))]);
}

#[test]
fn numbers_that_cannot_be_are_a_loss_of_unknown_length() {
    for strange in [5, 3, 0, 4_000_000] {
        let seen = follow(false, [(5, 10 * MS), (strange, 20 * MS), (strange + 1, 30 * MS)]);
        assert_eq!(numbers(&seen), [5, 6, 7], "after {strange}");
        assert_eq!(seen.events, [lost(6, None)], "after {strange}");
    }
}

#[test]
fn a_time_that_cannot_be_is_refused_and_the_frame_kept() {
    let mut follow = Follow::new(format(), false);
    let mut seen = Seen::default();
    let second = 1000 * MS;
    let frames = [
        raw(0, Some(20 * second), 20 * second + MS),
        raw(1, Some(22 * second), 21 * second), // after its arrival
        raw(2, Some(9 * second), 22 * second),  // too old
        raw(3, Some(20 * second), 23 * second), // the one before again
        raw(4, None, 24 * second),
        raw(5, Some(25 * second), 25 * second),
    ];
    for frame in &frames {
        follow.take(frame, &mut seen);
    }
    let times: Vec<_> = seen.marks.iter().map(|mark| (mark.driver_time.map(Nanos::get), mark.flags.time_refused)).collect();
    assert_eq!(
        times,
        [
            (Some(20 * second), false),
            (None, true),
            (None, true),
            (None, true),
            (None, false),
            (Some(25 * second), false)
        ]
    );
    assert_eq!(seen.marks[1].time(), Nanos::new(21 * second), "its arrival stands in");
}

#[test]
fn a_length_that_cannot_be_is_refused_and_counted() {
    let mut follow = Follow::new(format(), false);
    let mut seen = Seen::default();
    for told in [u64::from(FRAME_MAX.get()) + 1, 5, 3] {
        follow.take(&Raw { told: Bytes::new(told), ..raw(0, None, MS) }, &mut seen);
    }
    assert_eq!(seen.marks, []);
    let refused = seen.events.iter().filter(|event| matches!(event, EventOwned::Refused { .. })).count();
    assert_eq!(refused, 3);
}

#[test]
fn a_rate_that_falls_is_told_once_and_again_when_it_is_back() {
    let slow = (0..70).map(|i| (i, u64::from(i) * 20 * MS + MS));
    let fast = (70..140).map(|i| (i, 70 * 20 * MS + u64::from(i - 70) * 10 * MS + MS));
    let seen = follow(true, slow.chain(fast));
    let [
        EventOwned::RateChanged { asked, measured, dark },
        ..,
        EventOwned::RateChanged { measured: back, dark: still, .. },
    ] = seen.events.as_slice()
    else {
        panic!("two changes: {:?}", seen.events);
    };
    assert_eq!((measured.nanos().get(), *dark), (20 * MS, true));
    assert!(back.same(*asked) && !still, "{back} {still}");
}

#[test]
fn a_rate_that_falls_without_the_camera_s_leave_is_not_the_dark_s() {
    let seen = follow(false, (0..40).map(|i| (i, u64::from(i) * 20 * MS + MS)));
    assert!(matches!(seen.events.as_slice(), [EventOwned::RateChanged { dark: false, .. }]), "{:?}", seen.events);
}

#[test]
fn lost_frames_do_not_change_the_rate() {
    let seen = follow(true, (0..60).map(|i| (i * 3, u64::from(i) * 30 * MS + MS)));
    assert!(seen.events.iter().all(|event| matches!(event, EventOwned::Lost { .. })), "{:?}", seen.events);
}
