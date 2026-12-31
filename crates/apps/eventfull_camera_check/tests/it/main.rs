//! Tests of the checks, on the fake camera.

use std::time::Duration;

use eventfull_camera_check::{Report, choose, measure, show};
use eventfull_camera_in::{Ask, CameraInput, ControlSettingOwned, FakeCamera, FakeInput, FakeStep, FourCc, RefusalOwned, StopCauseOwned};
use exact_units::{Count, Nanos};

const HD: Ask = Ask::new(FourCc::MJPG, 1280, 720, 30);

fn measured(camera: FakeCamera, seconds: u64) -> Report {
    let length = Duration::from_secs(seconds);
    measure(&FakeInput::new([camera]), FakeCamera::WEBCAM_ID, HD, length, length, |_| {}).expect("opens")
}

fn text(report: &Report) -> String {
    show::report(report, &|_, text| text.to_owned())
}

#[test]
fn a_camera_that_loses_nothing_is_clean() {
    let input = FakeInput::new([FakeCamera::webcam()]);
    let mut told = Vec::new();
    let raw = Ask::new(FourCc::YUYV, 640, 480, 30);
    let length = Duration::from_secs(10);
    let report = measure(&input, FakeCamera::WEBCAM_ID, raw, length, length / 5, |so_far| told.push(so_far.frames.get()));
    let report = report.expect("opens");
    assert!(report.clean(), "{}", text(&report));
    assert_eq!(told.len(), 5, "{told:?}");
    assert!(!input.is_open(FakeCamera::WEBCAM_ID), "closed after it");
    let fit = report.driver.expect("a rate");
    assert!((fit.rate() - 30.0).abs() < 1e-3 && fit.farthest.get() < 1.0, "{fit:?}");
    assert_eq!(report.transfer, Some([Nanos::new(5_000_000); 3]));
}

#[test]
fn what_goes_wrong_is_counted() {
    let camera = FakeCamera::webcam()
        .with_step(10, FakeStep::Lose(Count::new(4)))
        .with_step(20, FakeStep::Cut)
        .with_step(21, FakeStep::Damage)
        .with_step(22, FakeStep::StampAhead)
        .with_step(23, FakeStep::Drop(Count::new(3)))
        .with_step(30, FakeStep::Huge)
        .with_step(35, FakeStep::CountAgain)
        .with_step(40, FakeStep::Stall(Nanos::new(3_000_000_000)));
    let report = measured(camera, 5);
    let counts = [
        report.lost,
        report.dropped,
        report.refused,
        report.damaged,
        report.cut,
        report.times_refused,
    ]
    .map(Count::get);
    assert_eq!(counts, [4, 3, 1, 1, 1, 1]);
    assert_eq!(report.unknown_gaps.get(), 1);
    assert!(!report.clean());
    let text = text(&report);
    for line in [
        "lost       4",
        "gaps       1",
        "told       no frame for 3000 ms",
        "ended      at its length",
        "result     not clean",
    ] {
        assert!(text.contains(line), "{line:?} in\n{text}");
    }
}

#[test]
fn a_camera_unplugged_ends_the_measurement() {
    let report = measured(FakeCamera::webcam().with_step(50, FakeStep::Unplug), 60);
    assert_eq!((report.frames.get(), report.end.clone()), (50, Some(StopCauseOwned::Unplugged)));
    assert!(text(&report).contains("the camera went away"));
}

#[test]
fn a_camera_in_use_is_named_with_who_has_it() {
    let input = FakeInput::new([FakeCamera::webcam().used_by(4711, "a browser")]);
    let refused = measure(&input, FakeCamera::WEBCAM_ID, HD, Duration::ZERO, Duration::from_secs(1), |_| {});
    assert!(matches!(refused, Err(RefusalOwned::Busy { .. })));
    let listed = show::cameras(&input.cameras().expect("lists"), &|_, text| text.to_owned());
    assert!(listed.contains("open in    a browser (process 4711)"), "{listed}");
}

#[test]
fn cameras_and_controls_are_chosen_by_name() {
    let input = FakeInput::new([FakeCamera::webcam(), FakeCamera::webcam().named("fake:2", "Fake microscope")]);
    let cameras = input.cameras().expect("lists");
    let id = |typed| {
        choose::camera(&cameras, typed)
            .map(|listed| listed.camera.id.clone())
            .map_err(|error| error.to_string())
    };
    assert_eq!(id(Some("MICRO")), Ok("fake:2".to_owned()));
    assert_eq!(id(Some("fake:2")), Ok("fake:2".to_owned()));
    assert!(id(Some("fake")).is_err_and(|why| why.contains("more than one camera")));
    assert!(id(None).is_err(), "two, and none named");
    assert!(id(Some("none")).is_err_and(|why| why.contains("Fake microscope (fake:2)")));

    let controls = input.probe("fake:2").expect("probes").controls;
    let set = |name, typed| {
        let control = choose::control(&controls, name).map_err(|error| error.to_string())?;
        choose::setting(control, typed).map_err(|error| error.to_string())
    };
    assert_eq!(set("gain", "20"), Ok(ControlSettingOwned::Int { value: 20 }));
    assert_eq!(set("dynamic", "off"), Ok(ControlSettingOwned::Switch { on: false }));
    assert_eq!(set("power", "60 hz"), Ok(ControlSettingOwned::Choice { index: 2, name: "60 Hz".to_owned() }));
    assert_eq!(set("exposure time", "12.5ms"), Ok(ControlSettingOwned::Time { time: Nanos::new(12_500_000) }));
    assert!(set("power", "70 Hz").is_err_and(|why| why.contains("50 Hz (1)")));
    assert!(set("gain", "much").is_err_and(|why| why.contains("0 to 255")));
}
