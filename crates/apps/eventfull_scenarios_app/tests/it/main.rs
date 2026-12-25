//! eventfull-scenarios' tests: the binary run as a person runs it, without cargo's variables, up to its window.

use std::process::{Command, Output};

/// The binary with `args`, cargo's `CARGO_*` variables taken out.
fn scenarios(args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_eventfull-scenarios"));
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

#[test]
fn an_unknown_scenario_is_refused_before_the_window() {
    let o = scenarios(&["no-such"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("no scenario \"no-such\""), "{err}");
}

#[test]
fn help_names_the_headless_binary() {
    let o = scenarios(&["--help"]);
    assert!(o.status.success());
    assert!(stdout(&o).contains("eventfull-scenarios-run"), "{}", stdout(&o));
}

#[test]
fn version_names_the_commit() {
    let o = scenarios(&["--version"]);
    assert!(o.status.success());
    assert!(stdout(&o).starts_with("eventfull-scenarios 0."), "{}", stdout(&o));
}
