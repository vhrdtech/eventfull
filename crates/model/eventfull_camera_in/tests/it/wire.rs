//! What a recording keeps, and what crosses to another process, survives the wire.

use std::time::Duration;

use eventfull_camera_in::{
    Ask, CRATE, CameraInput, CameraStream, Captured, Delay, DelayMethod, EventOwned, FakeCamera, FakeInput, FakeStep, FourCc, FrameMark,
    ListedOwned, ProbeOwned, RefusalOwned, SNAPSHOT_API_HASH, SNAPSHOT_BUNDLE, SourceOwned, StoredOwned, VERSION,
};
use exact_units::{Count, Index, Nanos};
use shrink_wrap::{DeserializeShrinkWrap, DeserializeShrinkWrapOwned, SerializeShrinkWrap, SerializeShrinkWrapOwned};

const ID: &str = FakeCamera::WEBCAM_ID;

#[test]
fn a_source_with_its_delays_survives() {
    let input = FakeInput::new([FakeCamera::webcam()]);
    let camera = input.cameras().expect("lists").remove(0).camera;
    let stream = input.open(ID, Ask::new(FourCc::YUYV, 640, 480, 30)).expect("opens");
    let mut source = SourceOwned::new(camera, stream.info().clone(), stream.controls().to_vec(), "the board, from above");
    source.stored = StoredOwned::Encoded { codec: "mjpeg".to_owned(), quality: Some(Count::new(90)) };
    source.delays = vec![Delay {
        light_to_stamp: Nanos::new(-1_000_000),
        error: Nanos::new(2_000_000),
        row: Some(Index::new(240)),
        method: DelayMethod::Flash,
        exposure: None,
        taken: Nanos::new(1_798_675_200_000_000_000),
    }];
    let bytes = source.to_ww_bytes_owned().expect("encodes");
    assert_eq!(SourceOwned::from_ww_bytes_owned(&bytes).expect("decodes"), source);
}

#[test]
fn marks_and_events_survive() {
    let steps = [
        (1, FakeStep::Cut),
        (2, FakeStep::StampAhead),
        (3, FakeStep::Lose(Count::new(3))),
        (4, FakeStep::Drop(Count::new(2))),
        (7, FakeStep::Huge),
        (8, FakeStep::Stall(Nanos::new(1_000_000_000))),
        (9, FakeStep::Fail(5)),
    ];
    let camera = steps.into_iter().fold(FakeCamera::webcam(), |camera, (at, step)| camera.with_step(at, step));
    let mut stream = FakeInput::new([camera]).open(ID, Ask::new(FourCc::MJPG, 1280, 720, 30)).expect("opens");
    stream.start().expect("starts");
    let (mut marks, mut events) = (0, 0);
    while let Ok(Some(captured)) = stream.next(Duration::ZERO) {
        match captured {
            Captured::Frame { mark, .. } => {
                let mut buffer = [0; 64];
                let bytes = mark.to_ww_bytes(&mut buffer).expect("encodes");
                assert_eq!(FrameMark::from_ww_bytes(bytes).expect("decodes"), mark);
                marks += 1;
            }
            Captured::Event(event) => {
                let bytes = event.to_ww_bytes_owned().expect("encodes");
                assert_eq!(EventOwned::from_ww_bytes_owned(&bytes).expect("decodes"), event);
                events += 1;
            }
        }
    }
    assert_eq!((marks, events), (6, 6));
}

#[test]
fn what_is_listed_probed_and_refused_survives() {
    let input = FakeInput::new([FakeCamera::webcam().used_by(4711, "a browser")]);
    let listed = input.cameras().expect("lists").remove(0);
    let bytes = listed.to_ww_bytes_owned().expect("encodes");
    assert_eq!(ListedOwned::from_ww_bytes_owned(&bytes).expect("decodes"), listed);
    let probe = input.probe(ID).expect("probes");
    let bytes = probe.to_ww_bytes_owned().expect("encodes");
    assert_eq!(ProbeOwned::from_ww_bytes_owned(&bytes).expect("decodes"), probe);
    input.set_holder(ID, None);
    let refusal = input.open(ID, Ask::new(FourCc::NV12, 1, 1, 1)).err().expect("not offered");
    let bytes = refusal.to_ww_bytes_owned().expect("encodes");
    assert_eq!(RefusalOwned::from_ww_bytes_owned(&bytes).expect("decodes"), refusal);
}

#[test]
fn every_refusal_says_what_to_do_or_what_was_wrong() {
    let input = FakeInput::new([FakeCamera::webcam().used_by(4711, "a browser")]);
    let ask = Ask::new(FourCc::MJPG, 1920, 1080, 30);
    let busy = input.open(ID, ask).err().expect("busy");
    assert_eq!(busy.to_string(), "another program uses the camera: a browser (process 4711)");
    input.set_holder(ID, None);
    let refused = input.open(ID, Ask::new(FourCc::MJPG, 3840, 2160, 30)).err().expect("not offered");
    assert_eq!(
        refused.to_string(),
        "the camera does not take MJPG 3840x2160 at 30/s; it offers 3 sizes and formats"
    );
}

#[test]
fn the_crate_carries_its_own_snapshot() {
    assert_eq!(VERSION.to_string(), "w1.0");
    assert_eq!(CRATE.crate_id, "eventfull_camera_in");
    assert_ne!(SNAPSHOT_BUNDLE, b"");
    assert_ne!(SNAPSHOT_API_HASH, [0; 8]);
}
