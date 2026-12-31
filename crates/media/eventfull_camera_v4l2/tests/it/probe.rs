//! What a camera offers, from its driver's answers, honest and not.

use eventfull_camera_in::{
    Ask, ControlKind, ControlLock, ControlRangeOwned, ControlSettingOwned, FourCc, Interval, ProbeOwned, RefusalOwned,
};
use eventfull_camera_v4l2::{CONTROLS_MAX, Errno, FORMATS_MAX, INTERVALS_MAX, OFFERS_MAX, probe, set_control};
use exact_units::Nanos;

use crate::{camera, webcam};

fn probed(first: &str) -> ProbeOwned {
    probe(&webcam(first, ""), camera()).expect("a camera")
}

#[test]
fn a_webcam_s_formats_are_read() {
    let probe = probed("");
    let shown: Vec<_> = probe
        .offers
        .iter()
        .map(|offer| (offer.pixels.to_string(), offer.width.max.get(), offer.compressed))
        .collect();
    let expected = [
        ("MJPG", 1920, true),
        ("MJPG", 1280, true),
        ("YUYV", 640, false),
        ("GREY", 640, false),
    ];
    assert_eq!(shown, expected.map(|(pixels, width, compressed)| (pixels.to_owned(), width, compressed)));
    assert_eq!(probe.offers[1].intervals.len(), 2);
    let takes = |ask| probe.offers.iter().any(|offer| offer.takes(&ask));
    assert!(takes(Ask::new(FourCc::YUYV, 640, 480, 30)), "0.0333333 s is 30 a second");
    assert!(takes(Ask::new(FourCc::GREY, 336, 128, 25)), "a size on the steps, a rate in the range");
    assert!(!takes(Ask::new(FourCc::GREY, 330, 128, 25)));
    let driver = probe.camera.driver.expect("told by the open device");
    assert_eq!((driver.name.as_str(), driver.version.as_str()), ("uvcvideo", "6.12.7"));
    assert_eq!(probe.camera.bus, "usb-0000:00:14.0-1");
}

#[test]
fn a_webcam_s_controls_are_read() {
    let probe = probed("");
    let kinds: Vec<_> = probe.controls.iter().map(|control| control.value.kind).collect();
    use ControlKind::{AutoExposure, Exposure, Focus, Gain, MaySlowDown, PowerLine};
    assert_eq!(kinds, [Gain, PowerLine, AutoExposure, Exposure, MaySlowDown, Focus]);
    let [gain, line, _, exposure, slow, focus] = probe.controls.as_slice() else {
        panic!("six: {:?}", probe.controls)
    };
    assert_eq!(gain.value.setting, ControlSettingOwned::Int { value: 20 });
    assert_eq!(line.value.setting, ControlSettingOwned::Choice { index: 1, name: "50 Hz".to_owned() });
    assert!(matches!(&line.range, ControlRangeOwned::Choice { items } if items.len() == 3));
    assert_eq!(exposure.value.setting, ControlSettingOwned::Time { time: Nanos::new(10_000_000) });
    assert_eq!(exposure.locked, Some(ControlLock::Inactive));
    assert_eq!(slow.value.setting, ControlSettingOwned::Switch { on: true });
    assert_eq!(focus.value.setting, ControlSettingOwned::Int { value: -5 });
    assert_eq!(focus.default, None, "99 lies outside -20 to 20");
    assert_eq!(probe.left_out, ["A Button: a control of a kind that is not carried (4)"]);
}

#[test]
fn a_device_that_gives_no_frames_is_no_camera() {
    let refusal = |first: &str| probe(&webcam(first, ""), camera()).expect_err("no camera");
    // the second device of a webcam: metadata only
    assert!(matches!(
        refusal("VIDIOC_QUERYCAP -> @84=0x84a00001 @88=0x04a00000"),
        RefusalOwned::NotACamera { .. }
    ));
    assert!(
        matches!(refusal("VIDIOC_QUERYCAP -> @84=0x80000001 @88=1"), RefusalOwned::NotACamera { .. }),
        "no mapped buffers"
    );
    assert!(matches!(refusal("VIDIOC_QUERYCAP -> error 25"), RefusalOwned::NotACamera { .. }));
    assert_eq!(refusal("VIDIOC_QUERYCAP -> error 19"), RefusalOwned::Gone);
    assert_eq!(refusal("VIDIOC_QUERYCAP -> error 13"), RefusalOwned::Denied);
}

#[test]
fn sizes_and_intervals_that_cannot_be_are_left_out_with_a_note() {
    let zero = probed("VIDIOC_ENUM_FRAMESIZES @0=0 @4=MJPG -> @8=1 @12=0 @16=1080");
    let huge = probed("VIDIOC_ENUM_FRAMESIZES @0=0 @4=MJPG -> @8=1 @12=4294967295 @16=1080");
    let turned = probed("VIDIOC_ENUM_FRAMESIZES @0=0 @4=GREY -> @8=3 @12=640 @16=160 @20=16 @24=120 @28=480 @32=8");
    for probe in [zero, huge, turned] {
        assert_eq!((probe.offers.len(), probe.left_out.len()), (3, 2), "{:?}", probe.left_out);
    }
    let never = probed("VIDIOC_ENUM_FRAMEINTERVALS @0=0 @4=YUYV -> @16=1 @20=1 @24=0");
    assert_eq!(never.offers[2].intervals, []);
    assert_eq!(never.left_out.len(), 2);
    let step_of_zero = probed("VIDIOC_ENUM_FRAMESIZES @0=0 @4=GREY -> @8=3 @12=160 @16=640 @20=0 @24=120 @28=480 @32=0");
    assert_eq!(step_of_zero.offers[3].width.step.get(), 1);
}

#[test]
fn lists_without_an_end_stop_at_their_limits() {
    let formats = probed("VIDIOC_ENUM_FMT -> @12=\"Again\" @44=GREY");
    assert_eq!(formats.offers.len(), FORMATS_MAX.get() as usize);
    let sizes = probed("VIDIOC_ENUM_FMT -> @44=MJPG\nVIDIOC_ENUM_FRAMESIZES -> @8=1 @12=8 @16=8");
    assert_eq!(sizes.offers.len(), OFFERS_MAX.get() as usize);
    let intervals = probed("VIDIOC_ENUM_FRAMEINTERVALS -> @16=1 @20=1 @24=30");
    assert!(intervals.offers.iter().all(|offer| offer.intervals.len() == INTERVALS_MAX.get() as usize));
    for probe in [formats, sizes, intervals] {
        assert!(probe.left_out.iter().any(|note| note.contains("past the first")), "{:?}", probe.left_out);
    }
}

#[test]
fn a_list_of_controls_that_turns_back_ends() {
    let probe = probed("VIDIOC_QUERY_EXT_CTRL @0=0x80980913 -> @0=0x00980913 @4=1 @8=\"Gain\" @48=255q @56=1q");
    assert_eq!(probe.controls.len(), 1);
    assert!(probe.controls.len() <= CONTROLS_MAX.get() as usize);
    assert!(probe.left_out.iter().any(|note| note.contains("does not go on")), "{:?}", probe.left_out);
}

#[test]
fn controls_that_cannot_be_are_left_out_with_a_note() {
    let turned = probed("VIDIOC_QUERY_EXT_CTRL @0=0x80980001 -> @0=0x00980913 @4=1 @8=\"Gain\" @40=9q @48=1q");
    let negative = probed("VIDIOC_G_CTRL @0=0x009a0902 -> @4=-1");
    let mute = probed("VIDIOC_G_CTRL @0=0x009a0902 -> error 5");
    for probe in [turned, negative, mute] {
        assert_eq!((probe.controls.len(), probe.left_out.len()), (5, 2), "{:?}", probe.left_out);
    }
    let long = probed(
        "VIDIOC_QUERY_EXT_CTRL @0=0x80980913 -> @0=0x00980918 @4=3 @8=\"Line\" @40=0q @48=2147483647q\nVIDIOC_QUERYMENU -> @8=\"Again\"",
    );
    let ControlRangeOwned::Choice { items } = &long.controls[1].range else {
        panic!("a list")
    };
    assert_eq!(items.len(), 64);
    let names = probed("VIDIOC_ENUM_FMT @0=0 -> @8=1 @12=\"Mo\u{7}tion\" @44=MJPG");
    assert_eq!(names.offers[0].name, "Motion", "control characters stay out of a name");
}

#[test]
fn a_control_is_set_checked_and_read_back() {
    let camera = webcam("", "");
    let gain = |value| ControlSettingOwned::Int { value };
    let set = set_control(&camera, 0x0098_0913, &gain(40)).expect("sets");
    assert_eq!(set.setting, gain(20), "what the driver says it is now");
    let asked = camera.asked();
    let (_, bytes) = asked.iter().find(|(call, _)| call.name() == "VIDIOC_S_CTRL").expect("set once");
    assert_eq!(bytes[4..], 40_i32.to_ne_bytes());

    let refused = |id, setting| match set_control(&camera, id, &setting) {
        Err(RefusalOwned::ControlRefused { id: named, why }) => {
            assert_eq!(named, id);
            why
        }
        other => panic!("refused: {other:?}"),
    };
    assert!(refused(0x0098_0913, gain(256)).contains("0 to 255"));
    assert!(refused(0x0098_0913, ControlSettingOwned::Switch { on: true }).contains("another kind"));
    assert!(refused(0x009a_0902, ControlSettingOwned::Time { time: Nanos::new(200_000) }).contains("automatic"));
    assert!(refused(0x1234, gain(1)).contains("no such control"));
    assert!(
        refused(0x8098_0913, gain(1)).contains("no such control"),
        "the kernel's mark for the next one is no number"
    );
    assert_eq!(camera.asked().iter().filter(|(call, _)| call.name() == "VIDIOC_S_CTRL").count(), 1);

    let busy = webcam("VIDIOC_S_CTRL -> error 16", "");
    let why = set_control(&busy, 0x0098_0913, &gain(40)).expect_err("fixed");
    assert!(matches!(why, RefusalOwned::ControlRefused { .. }), "{why:?}");
}

#[test]
fn a_camera_that_goes_while_it_is_asked_is_gone() {
    for call in [
        "VIDIOC_ENUM_FMT @0=1",
        "VIDIOC_ENUM_FRAMESIZES",
        "VIDIOC_ENUM_FRAMEINTERVALS",
        "VIDIOC_G_CTRL",
        "VIDIOC_QUERY_EXT_CTRL",
    ] {
        let refusal = probe(&webcam(&format!("{call} -> error {}", Errno::NODEV.0), ""), camera()).expect_err("gone");
        assert_eq!(refusal, RefusalOwned::Gone, "{call}");
    }
    assert_eq!(Interval::new(1, 30).map(|interval| interval.to_string()).as_deref(), Some("30/s"));
}
