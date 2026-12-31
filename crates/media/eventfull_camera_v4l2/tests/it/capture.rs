//! Frames and events of a stream, from a driver's answers.

use eventfull_camera_in::follow::Sink;
use eventfull_camera_in::{Ask, ControlSettingOwned, EventOwned, FourCc, FrameMark, StampClock, StampPoint, StopCauseOwned};
use eventfull_camera_v4l2::{Calls, Errno, Recorded, capture, listen, set, stamps};
use exact_units::{Bytes, Count, Index, Nanos};

use crate::webcam;

#[derive(Default)]
struct Seen {
    frames: Vec<(FrameMark, Vec<u8>)>,
    events: Vec<EventOwned>,
}

impl Sink for Seen {
    fn frame(&mut self, mark: FrameMark, bytes: &[u8]) {
        self.frames.push((mark, bytes.to_vec()));
    }

    fn event(&mut self, event: EventOwned) {
        self.events.push(event);
    }
}

/// Captures Motion JPEG from the webcam, which plays `then`.
fn captured(then: &str) -> Seen {
    let mut camera = webcam("", then);
    let set = set(&camera, Ask::new(FourCc::MJPG, 1920, 1080, 30)).expect("sets");
    let mut seen = Seen::default();
    capture(&mut camera, set.format, set.controls, &mut seen);
    seen
}

fn stopped(cause: StopCauseOwned) -> EventOwned {
    EventOwned::Stopped { cause }
}

fn failed(call: &str, code: i32) -> EventOwned {
    stopped(StopCauseOwned::Failed { call: call.to_owned(), code })
}

/// Monotonic stamps at the start of a frame, the times lying at 1000 s, where the written clock starts.
const FRAMES: &str = "
frame @8=6 @12=0x12000 @24=1000q @32=500q @56=0 : ff d8 01 02 ff d9 aa aa
frame @8=4 @12=0x12040 @24=1000q @32=1500q @56=1 : ff d8 01 02 ff d9
frame @8=6 @12=0x12000 @24=1000q @32=1600q @56=4 : ff d8 03 04 ff d9
";

#[test]
fn frames_come_with_the_driver_s_number_and_time() {
    let seen = captured(FRAMES);
    let marks: Vec<_> = seen.frames.iter().map(|(mark, _)| *mark).collect();
    assert_eq!(marks.iter().map(|mark| mark.number.get()).collect::<Vec<_>>(), [0, 1, 4]);
    let start = Recorded::START.get();
    let times: Vec<_> = marks.iter().map(|mark| mark.driver_time.map(|time| time.get() - start)).collect();
    assert_eq!(times, [Some(500_000), Some(1_500_000), Some(1_600_000)]);
    assert_eq!(marks[0].arrival, Nanos::new(start + 1_000_000));
    assert_eq!(
        seen.frames[0].1,
        [0xff, 0xd8, 1, 2, 0xff, 0xd9],
        "what lies past the frame in its buffer stays there"
    );
    assert_eq!((marks[1].flags.damaged, marks[1].flags.cut), (true, true));
    assert_eq!(marks[1].bytes, Bytes::new(4));
    let lost = EventOwned::Lost { at: Index::new(4), frames: Some(Count::new(2)) };
    assert_eq!(seen.events, [lost, stopped(StopCauseOwned::Caller)]);
}

#[test]
fn times_that_cannot_be_are_not_taken() {
    let seen = captured(
        "
frame @8=2 @12=0x12000 @24=2000q @56=0 : ff d8
frame @8=2 @12=0x12000 @24=-1q @56=1 : ff d8
frame @8=2 @12=0x12000 @24=1000q @32=1000000q @56=2 : ff d8
frame @8=2 @12=0x12000 @24=9223372036854775807q @56=3 : ff d8
frame @8=2 @12=0x12000 @56=4 : ff d8
frame @8=2 @12=0 @24=1000q @56=5 : ff d8
",
    );
    assert_eq!(seen.frames.len(), 6);
    assert!(seen.frames.iter().all(|(mark, _)| mark.driver_time.is_none()));
    assert!(seen.frames[0].0.flags.time_refused, "after its arrival");
}

#[test]
fn a_length_past_the_buffer_is_refused() {
    let seen = captured("frame @8=4294967295 @12=0x12000 @56=0 : ff d8 ff d9\nframe @8=0 @12=0x12040 @56=1 :");
    let refused = EventOwned::Refused { at: Index::new(0), bytes: Bytes::new(u64::from(u32::MAX)) };
    assert_eq!(seen.events[0], refused);
    assert_eq!(seen.frames.len(), 1, "a frame of no bytes is a frame, cut");
    assert!(seen.frames[0].0.flags.cut);
}

#[test]
fn a_stream_ends_with_what_the_driver_says() {
    let last = |then: &str| captured(&format!("{FRAMES}{then}")).events.pop();
    assert_eq!(last("fail 19"), Some(stopped(StopCauseOwned::Unplugged)));
    assert_eq!(last("fail 5"), Some(failed("VIDIOC_DQBUF", 5)));
    assert_eq!(last("keep 5"), Some(failed("VIDIOC_QBUF", 5)));
    assert_eq!(last("strange 9"), Some(failed("VIDIOC_DQBUF", 0)));
    // the picture's size changed
    assert_eq!(last("event @0=5 @8=1"), Some(stopped(StopCauseOwned::FormatChanged)));
    assert_eq!(last("event @0=5 @8=0"), Some(stopped(StopCauseOwned::Caller)), "a change of something else");
}

#[test]
fn changes_of_controls_are_told() {
    let seen = captured(
        "
event @0=3 @8=1 @16=200q @96=0x009a0902
event @0=3 @8=1 @16=-7q @96=0x009a0902
event @0=3 @8=2 @16=0q @96=0x00980913
event @0=3 @8=1 @16=1q @96=0x1234
",
    );
    let [EventOwned::ControlChanged { value }, _] = seen.events.as_slice() else {
        panic!("one that can be, and the end: {:?}", seen.events);
    };
    assert_eq!(value.setting, ControlSettingOwned::Time { time: Nanos::new(20_000_000) });
}

#[test]
fn a_silence_is_told_at_longer_and_longer_steps() {
    let waited: Vec<_> = captured("quiet 10000")
        .events
        .iter()
        .filter_map(|event| match event {
            EventOwned::Stalled { waited } => Some(waited.get() / 1_000_000_000),
            _ => None,
        })
        .collect();
    assert_eq!(waited, [1, 2, 4, 8]);
}

#[test]
fn a_queue_s_flags_tell_its_clock() {
    let buffer = |flags: u32| {
        let mut bytes = [0; 88];
        bytes[12..16].copy_from_slice(&flags.to_ne_bytes());
        stamps(&bytes)
    };
    assert_eq!(buffer(0x12000), (StampClock::Monotonic, StampPoint::FrameStart));
    assert_eq!(buffer(0x2000), (StampClock::Monotonic, StampPoint::FrameEnd));
    assert_eq!(buffer(0x72000), (StampClock::Monotonic, StampPoint::Unstated));
    assert_eq!(buffer(0), (StampClock::Unstated, StampPoint::Unstated));
    assert_eq!(buffer(0x4000), (StampClock::Unstated, StampPoint::Unstated), "copied from an output");
}

#[test]
fn a_driver_without_events_is_no_error_and_one_that_is_gone_is() {
    let controls = |camera: &Recorded| set(camera, Ask::new(FourCc::MJPG, 1920, 1080, 30)).expect("sets").controls;
    let camera = webcam("", "");
    assert_eq!(listen(&camera, &controls(&camera)), Ok(()));
    let asked = camera.asked().iter().filter(|(call, _)| call.name() == "VIDIOC_SUBSCRIBE_EVENT").count();
    assert_eq!(asked, 7, "six controls and the picture's size");
    let deaf = webcam("VIDIOC_SUBSCRIBE_EVENT -> error 25", "");
    assert_eq!(listen(&deaf, &controls(&deaf)), Ok(()));
    let gone = webcam("VIDIOC_SUBSCRIBE_EVENT -> error 19", "");
    assert_eq!(listen(&gone, &controls(&gone)), Err(Errno::NODEV));
    let mut none = [0; 4];
    assert_eq!(Recorded::read("").call(eventfull_v4l2_sys::Call::GetControl, &mut none), Err(Errno::NOTTY));
}
