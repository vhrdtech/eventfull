//! eventfull-audio-check's tests: the binary run as a person runs it, on the fake backend, without cargo's variables.

use std::process::{Command, Output};

/// The binary with `args` on the fake backend.
fn check(args: &[&str]) -> Output {
    ran(&[&["--backend", "fake"], args].concat())
}

/// The binary with `args`, cargo's `CARGO_*` variables taken out.
fn ran(args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_eventfull-audio-check"));
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("CARGO") {
            c.env_remove(k);
        }
    }
    c.env("NO_COLOR", "1").args(args).output().expect("the binary ran")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn list_probe_and_state_print_the_device() {
    let o = check(&["list"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stdout(&o).contains("* "), "{}", stdout(&o));
    assert!(stdout(&o).contains("usb:1397:0507@PCIROOT"), "{}", stdout(&o));
    let o = check(&["probe", "--endpoint", "umc"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let probe = stdout(&o);
    assert!(probe.contains("2 ch int 24/32 mask 0x3: 44.1 48 88.2 96 176.4 192 kHz"), "{probe}");
    assert!(probe.contains("declared   up to 2 ch, 24 to 24 bits"), "{probe}");
    assert!(probe.contains("device fmt 44100 Hz 2 ch int 24/32 mask 0x3"), "{probe}");
    assert!(probe.contains("mix format 48000 Hz 2 ch float 32/32 mask 0x3"), "{probe}");
    assert!(
        probe.contains("USB Audio Class 2 Device (service usbaudio2, Microsoft 10.0.26100.10248)"),
        "{probe}"
    );
    let o = check(&["state"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stdout(&o).contains("consent"), "{}", stdout(&o));
    for text in [probe, stdout(&o)] {
        assert!(text.contains("same device's render endpoint Speakers (UMC202HD 192k) is not in use"), "{text}");
    }
}

#[test]
fn a_recording_reads_back_with_its_hash() {
    let dir = tempfile::tempdir().expect("a directory");
    let out = dir.path().join("r96.wav");
    let out = out.to_str().expect("a UTF-8 path");
    let o = check(&["record", "--rate", "96000", "--bits", "24/32", "--seconds", "2", "--out", out]);
    assert!(o.status.success(), "{}\n{}", stdout(&o), stderr(&o));
    let report = stdout(&o);
    assert!(report.contains("frames     192000 of 192000"), "{report}");
    assert!(report.contains("result     clean"), "{report}");
    let hash = report
        .split("hash ")
        .nth(1)
        .and_then(|s| s.split(',').next())
        .expect("the report's hash")
        .to_owned();
    let o = ran(&["wav", out]);
    assert!(o.status.success(), "{}", stderr(&o));
    let wav = stdout(&o);
    assert!(wav.contains("96000 Hz 2 ch int 24/32 mask 0x3"), "{wav}");
    assert!(wav.contains("frames     192000"), "{wav}");
    assert!(wav.contains(&format!("hash {hash}, 1536000 bytes")), "{hash} in {wav}");
}

#[test]
fn a_rate_the_device_does_not_take_names_those_it_does() {
    let dir = tempfile::tempdir().expect("a directory");
    let out = dir.path().join("x.wav");
    let o = check(&["record", "--rate", "32000", "--out", out.to_str().expect("a UTF-8 path")]);
    assert!(!o.status.success());
    assert!(stderr(&o).contains("32000 Hz; it takes:"), "{}", stderr(&o));
    assert!(stderr(&o).contains("192000 Hz 2 ch int 24/32 mask 0x3"), "{}", stderr(&o));
}

#[test]
fn a_run_gives_the_report_of_its_recording_again() {
    let dir = tempfile::tempdir().expect("a directory");
    let out = dir.path().join("takes.wwt");
    let out = out.to_str().expect("a UTF-8 path");
    let record = |rate: &str| {
        let o = check(&[
            "record",
            "--rate",
            rate,
            "--seconds",
            "2",
            "--out",
            out,
            "--note",
            "gain at 12 o'clock",
        ]);
        assert!(o.status.success(), "{}\n{}", stdout(&o), stderr(&o));
        let text = stdout(&o);
        let (_, report) = text.split_once('\n').expect("a line of what is recorded");
        report.to_owned()
    };
    let reports = [record("96000"), record("44100")];
    let o = ran(&["run", out]);
    assert!(o.status.success(), "{}", stderr(&o));
    let read = stdout(&o);
    for report in &reports {
        assert!(report.contains("result     clean"), "{report}");
        // the run's line, then all that its recording printed
        let (run, rest) = report.split_once('\n').expect("the run's line");
        assert!(read.contains(run), "{run} in {read}");
        assert!(read.contains(rest), "{rest} in {read}");
    }
    assert_eq!(read.matches("note       gain at 12 o'clock").count(), 2, "{read}");
    assert_eq!(read.matches("device     UMC202HD 192k  usb:1397:0507@").count(), 2, "{read}");
}

#[test]
fn what_cannot_be_recorded_or_read_says_why() {
    let dir = tempfile::tempdir().expect("a directory");
    let path = |name: &str| dir.path().join(name).to_str().expect("a UTF-8 path").to_owned();
    let o = check(&["record", "--rate", "96000", "--out", &path("x.wav"), "--note", "n"]);
    assert!(!o.status.success() && stderr(&o).contains("a WAV file keeps no note"), "{}", stderr(&o));
    let o = check(&["run", &path("none.wwt")]);
    assert!(!o.status.success() && stderr(&o).contains("no project at"), "{}", stderr(&o));
    assert!(!dir.path().join("none.wwt").exists(), "reading makes no project");
}

#[test]
fn live_prints_levels_and_the_clock_and_puts_the_gain_back() {
    let o = check(&["live", "--rate", "48000", "--seconds", "3", "--try-gain", "-6", "--try-mute"]);
    assert!(o.status.success(), "{}\n{}", stdout(&o), stderr(&o));
    let text = stdout(&o);
    assert_eq!(text.matches(" s  ch1 ").count(), 3, "{text}");
    assert!(text.contains("clock +0.0 ±"), "{text}");
    assert!(text.contains("set        master gain to -6 dB at frame"), "{text}");
    assert!(text.contains("restored   gain and mute as before"), "{text}");
}

#[test]
fn listen_prints_a_line_for_each_check() {
    let o = check(&["listen", "--rate", "48000", "--seconds", "1"]);
    assert!(o.status.success(), "{}\n{}", stdout(&o), stderr(&o));
    let text = stdout(&o);
    assert!(text.contains("in use     by no other program"), "{text}");
    assert_eq!(text.matches("pass  ").count(), 5, "{text}");
    assert!(text.contains("result     every check passed"), "{text}");
}

#[test]
fn follow_prints_the_first_probe_and_changes_nothing() {
    let o = check(&["follow", "--seconds", "0"]);
    assert!(o.status.success(), "{}\n{}", stdout(&o), stderr(&o));
    let text = stdout(&o);
    assert!(text.contains("following  "), "{text}");
    assert!(text.contains("probed     #1 the first"), "{text}");
}

#[test]
fn gain_and_mute_print_the_device_before_and_after() {
    let o = check(&["gain", "--channel", "2", "--", "-6"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let text = stdout(&o);
    assert!(text.contains("before     master 0 dB, channels 0 dB, 0 dB; not muted"), "{text}");
    assert!(text.contains("after      master 0 dB, channels 0 dB, -6 dB; not muted"), "{text}");
    let o = check(&["gain", "3"]);
    assert!(!o.status.success());
    assert!(stderr(&o).contains("setting the gain"), "{}", stderr(&o));
    let o = check(&["mute", "on"]);
    assert!(stdout(&o).contains("after      master 0 dB, channels 0 dB, 0 dB; muted"), "{}", stdout(&o));
}
