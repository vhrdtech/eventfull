//! Formats, offers and controls: what is taken and what is not.

use eventfull_camera_in::{
    Ask, CameraInput, Colour, ControlSettingOwned, EXPOSURE_ID, FakeCamera, FakeInput, Format, FourCc, Interval, IntervalRange, OfferOwned,
    SIDE_MAX, Side, is_cut,
};
use exact_units::{Bytes, Count, Nanos};
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};

fn format(pixels: FourCc, stride: Option<u32>) -> Format {
    Format {
        pixels,
        width: Count::new(4),
        height: Count::new(3),
        interval: Interval::new(1, 30),
        stride: stride.map(Bytes::new),
        colour: Colour::default(),
    }
}

#[test]
fn an_interval_of_zero_is_not_made_nor_read() {
    assert_eq!(Interval::new(0, 30), None);
    assert_eq!(Interval::new(1, 0), None);
    assert_eq!(Interval::of(Nanos::new(0)), None);
    let one = Interval::new(1, 30).expect("not zero");
    let bytes = one.to_ww_bytes_owned().expect("encodes");
    assert_eq!(Interval::from_ww_bytes_owned(&bytes).expect("decodes"), one);
    for at in [0..4, 4..8] {
        let mut zeroed = bytes.clone();
        zeroed[at].fill(0);
        assert!(Interval::from_ww_bytes_owned(&zeroed).is_err(), "{zeroed:?} holds a zero");
    }
}

#[test]
fn intervals_compare_as_times() {
    let of = |num, den| Interval::new(num, den).expect("not zero");
    assert!(of(1, 30).same(of(2, 60)));
    assert!(of(1, 30).same(of(333_333, 10_000_000)), "a driver that counts in 100 ns");
    assert!(!of(1, 30).same(of(1001, 30_000)));
    assert!(of(1, 60).shorter(of(1, 30)));
    assert!(!of(1, 30).shorter(of(2, 60)));
    assert_eq!(of(1001, 30_000).to_string(), "29.97/s");
    assert_eq!(of(1, 30).nanos(), Nanos::new(33_333_333));
}

#[test]
fn an_offer_takes_sizes_on_its_steps_and_rates_in_its_range() {
    let interval = |den| Interval::new(1, den).expect("not zero");
    let side = Side { min: Count::new(16), max: Count::new(64), step: Count::new(8) };
    let offer = OfferOwned {
        pixels: FourCc::YUYV,
        name: String::new(),
        compressed: false,
        width: side,
        height: side,
        intervals: vec![IntervalRange { min: interval(60), max: interval(10) }],
    };
    assert!(offer.takes(&Ask::new(FourCc::YUYV, 24, 64, 30)));
    assert!(offer.takes(&Ask::new(FourCc::YUYV, 24, 64, 0)), "any rate when none is asked");
    for (width, height, rate) in [(20, 64, 30), (8, 64, 30), (24, 72, 30), (24, 64, 61), (24, 64, 9)] {
        assert!(!offer.takes(&Ask::new(FourCc::YUYV, width, height, rate)), "{width}x{height} at {rate}");
    }
    assert!(!offer.takes(&Ask::new(FourCc::NV12, 24, 64, 30)));
}

#[test]
fn a_step_of_zero_takes_the_shortest_alone() {
    let side = Side { min: Count::new(16), max: SIDE_MAX, step: Count::new(0) };
    assert!(side.takes(Count::new(16)));
    assert!(!side.takes(Count::new(17)));
}

#[test]
fn a_jpeg_without_its_end_is_cut_and_zeros_after_it_are_no_fault() {
    let jpeg = format(FourCc::MJPG, None);
    assert!(!is_cut(&jpeg, &[0xff, 0xd8, 1, 2, 0xff, 0xd9]));
    assert!(!is_cut(&jpeg, &[0xff, 0xd8, 1, 2, 0xff, 0xd9, 0, 0, 0]));
    for cut in [&[][..], &[0, 0], &[0xff, 0xd8, 1, 2], &[1, 2, 0xff, 0xd9], &[0xff, 0xd8, 1, 0xff]] {
        assert!(is_cut(&jpeg, cut), "{cut:?}");
    }
}

#[test]
fn a_raw_picture_is_cut_when_rows_are_missing() {
    assert!(!is_cut(&format(FourCc::YUYV, Some(8)), &[0; 24]));
    assert!(is_cut(&format(FourCc::YUYV, Some(8)), &[0; 23]));
    // three rows of luma, two of chroma
    assert!(!is_cut(&format(FourCc::NV12, Some(4)), &[0; 20]));
    assert!(is_cut(&format(FourCc::NV12, Some(4)), &[0; 19]));
    assert!(!is_cut(&format(FourCc::H264, None), &[]), "its end cannot be told");
    assert!(
        is_cut(&format(FourCc::YUYV, Some(u32::MAX)), &[0; 24]),
        "a stride past any picture overflows nothing"
    );
}

#[test]
fn a_control_takes_what_its_range_holds() {
    let input = FakeInput::new([FakeCamera::webcam()]);
    let mut controls = input.probe(FakeCamera::WEBCAM_ID).expect("probes").controls;
    let exposure = controls.iter_mut().find(|control| control.value.id == EXPOSURE_ID).expect("has one");
    let time = |time| ControlSettingOwned::Time { time: Nanos::new(time) };
    assert!(exposure.check(&time(200_000)).is_err(), "the camera picks it by itself");
    exposure.locked = None;
    assert_eq!(exposure.check(&time(200_000)), Ok(()));
    for wrong in [time(0), time(150_000), time(600_000_000), ControlSettingOwned::Int { value: 3 }] {
        assert!(exposure.check(&wrong).is_err(), "{wrong}");
    }
}
