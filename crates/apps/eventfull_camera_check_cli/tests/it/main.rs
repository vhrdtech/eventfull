//! eventfull-camera-check's tests: the binary run as a person runs it, on the fake camera. None gives leave to open a
//! real one.

use std::process::{Command, Output};

/// The binary with `args`, cargo's `CARGO_*` variables taken out.
fn ran(args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_eventfull-camera-check"));
    for (name, _) in std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("CARGO")) {
        command.env_remove(name);
    }
    command.env("NO_COLOR", "1").args(args).output().expect("the binary ran")
}

/// What the binary prints with `args` on the fake camera.
fn fake(args: &[&str]) -> String {
    let output = ran(&[&["--backend", "fake"], args].concat());
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn refused(args: &[&str]) -> String {
    let output = ran(args);
    assert!(!output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn list_and_formats_print_the_camera() {
    let listed = fake(&["list"]);
    assert!(listed.contains("Fake webcam") && listed.contains("fake:webcam"), "{listed}");
    let formats = fake(&["formats"]);
    for line in ["format     MJPG 1920 x 1080: 30/s, 15/s", "Exposure time = 10.000 ms", "50 Hz (1)"] {
        assert!(formats.contains(line), "{line:?} in\n{formats}");
    }
}

#[test]
fn a_measurement_prints_rate_jitter_and_losses() {
    let report = fake(&["measure", "--pixels", "YUYV", "--size", "640x480", "--seconds", "20"]);
    for line in [
        "10 of 20 s",
        "rate       30.0000 a second, jitter 0 ms rms",
        "lost       0",
        "result     clean",
    ] {
        assert!(report.contains(line), "{line:?} in\n{report}");
    }
}

#[test]
fn a_control_is_set() {
    let set = fake(&["set", "gain", "20"]);
    assert!(set.contains("before     Gain = 16") && set.contains("after      Gain = 20"), "{set}");
    let why = refused(&["--backend", "fake", "set", "exposure time", "20ms"]);
    assert!(why.contains("turn the automatic off first"), "{why}");
}

#[test]
fn a_format_the_camera_has_not_says_so() {
    let why = refused(&["--backend", "fake", "measure", "--size", "123x456"]);
    assert!(why.contains("the camera does not take MJPG 123x456 at 30/s"), "{why}");
}

#[test]
fn a_real_camera_is_not_opened_without_leave() {
    for command in [&["formats"][..], &["measure"], &["set", "gain", "1"]] {
        let why = refused(command);
        assert!(why.contains("--open-camera"), "{why}");
    }
}

#[test]
fn the_help_says_what_opens_a_camera() {
    let help = String::from_utf8(ran(&["--help"]).stdout).expect("text");
    assert!(help.contains("Every command but list opens the camera"), "{help}");
    assert!(help.contains("No command keeps, shows or sends a picture"), "{help}");
}
