//! A camera set to a format: exactly the one asked, or a refusal.

use eventfull_camera_in::{Ask, ColourMatrix, ColourRange, ColourSpace, ColourTransfer, FourCc, RefusalOwned};
use eventfull_camera_v4l2::{Set, set};
use exact_units::Bytes;

use crate::webcam;

const HD: Ask = Ask::new(FourCc::MJPG, 1920, 1080, 30);
const RAW: Ask = Ask::new(FourCc::YUYV, 640, 480, 30);

fn ask(first: &str, ask: Ask) -> Result<Set, RefusalOwned> {
    set(&webcam(first, ""), ask)
}

#[test]
fn a_format_is_set_with_its_colours() {
    let format = ask("", HD).expect("sets").format;
    assert!(HD.met_by(&format), "{format}");
    assert_eq!(format.stride, None);
    let colour = format.colour;
    assert_eq!((colour.space, colour.matrix), (ColourSpace::Srgb, ColourMatrix::Bt601));
    assert_eq!((colour.range, colour.transfer), (ColourRange::Full, ColourTransfer::Srgb));

    let raw = ask("", RAW).expect("sets").format;
    assert_eq!((raw.stride, raw.colour.range), (Some(Bytes::new(1280)), ColourRange::Limited));

    let old = ask("", Ask::new(FourCc::GREY, 320, 240, 0)).expect("sets").format;
    assert_eq!(old.colour.matrix, ColourMatrix::Unstated, "a driver that fills no more than the space");
    assert_eq!(
        old.interval.map(|interval| interval.to_string()).as_deref(),
        Some("30/s"),
        "what the camera is set to"
    );
}

#[test]
fn numbers_of_colours_not_known_are_kept() {
    let line = "VIDIOC_S_FMT @16=YUYV -> @24=1280 @32=77 @36=0xfeedcafe @44=78 @48=79 @52=80";
    let colour = ask(line, RAW).expect("sets").format.colour;
    assert_eq!((colour.space, colour.matrix), (ColourSpace::Other { code: 77 }, ColourMatrix::Other { code: 78 }));
    assert_eq!(
        (colour.range, colour.transfer),
        (ColourRange::Other { code: 79 }, ColourTransfer::Other { code: 80 })
    );
}

#[test]
fn a_format_the_driver_changes_is_refused_with_what_it_would_set() {
    for asked in [Ask::new(FourCc::MJPG, 1900, 1000, 30), Ask::new(FourCc::MJPG, 1920, 1080, 60)] {
        let Err(RefusalOwned::FormatRefused { asked: again, nearest: Some(nearest), offers }) = ask("", asked) else {
            panic!("the camera has no {asked}");
        };
        assert_eq!(again, asked);
        assert!(HD.met_by(&nearest), "{nearest}");
        assert_eq!(offers.len(), 4);
    }
    let unknown = ask("", Ask::new(FourCc::H264, 1920, 1080, 30));
    assert!(matches!(unknown, Err(RefusalOwned::FormatRefused { nearest: None, .. })), "{unknown:?}");
}

#[test]
fn a_camera_that_streams_elsewhere_is_busy() {
    assert_eq!(ask("VIDIOC_S_FMT -> error 16", HD).err(), Some(RefusalOwned::Busy { holders: Vec::new() }));
    assert_eq!(ask("VIDIOC_S_PARM -> error 16", HD).err(), Some(RefusalOwned::Busy { holders: Vec::new() }));
}

#[test]
fn a_picture_that_cannot_be_is_a_bad_reply() {
    let lines = [
        "VIDIOC_S_FMT -> @8=0",
        "VIDIOC_S_FMT -> @12=8193",
        "VIDIOC_S_FMT -> @24=639",
        "VIDIOC_S_FMT -> @24=4294967295",
        "VIDIOC_S_FMT -> @24=1000000",
    ];
    for line in lines {
        assert!(matches!(ask(line, RAW), Err(RefusalOwned::BadReply { .. })), "{line}");
    }
}

#[test]
fn every_other_row_is_not_taken_for_a_picture() {
    let refusal = ask("VIDIOC_S_FMT @16=YUYV -> @20=4 @24=1280", RAW).err();
    assert!(matches!(refusal, Some(RefusalOwned::Unsupported { .. })), "{refusal:?}");
}

#[test]
fn a_driver_without_intervals_takes_none_asked() {
    let none = "VIDIOC_S_PARM -> error 25\nVIDIOC_G_PARM -> error 25";
    assert!(matches!(ask(none, HD), Err(RefusalOwned::FormatRefused { .. })));
    assert_eq!(ask(none, Ask { interval: None, ..HD }).expect("sets").format.interval, None);
}
