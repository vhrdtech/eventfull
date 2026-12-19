//! eventfull-audio-check's tests: the binary run as a person runs it, on the fake backend, without cargo's variables.

use std::process::{Command, Output};

/// The binary with `args` on the fake backend, cargo's `CARGO_*` variables taken out.
fn check(args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_eventfull-audio-check"));
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("CARGO") {
            c.env_remove(k);
        }
    }
    c.env("NO_COLOR", "1").arg("--backend").arg("fake").args(args).output().expect("the binary ran")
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
    assert!(stdout(&o).contains("usb 1397:0507"), "{}", stdout(&o));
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
    let o = check(&["wav", out]);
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
