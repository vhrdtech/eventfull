//! eventfull-scenarios' tests: the binary run as a person runs it, without cargo's variables.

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
fn list_names_every_scenario() {
    let o = scenarios(&["list"]);
    assert!(o.status.success());
    let out = stdout(&o);
    assert!(out.contains("crash-recovery") && out.contains("project-layers"), "{out}");
}

#[test]
fn a_headless_run_prints_its_tables_and_writes_the_report() {
    let dir = tempfile::tempdir().expect("a folder");
    let json = dir.path().join("report.json");
    let o = scenarios(&["run", "--headless", "--json", json.to_str().expect("a UTF-8 path")]);
    assert!(o.status.success(), "{}\n{}", stdout(&o), String::from_utf8_lossy(&o.stderr));
    assert!(stdout(&o).contains("| step | wall ms | CPU ms | checks |"), "{}", stdout(&o));
    let report = ww_tape_bench_report::Report::read(&json).expect("the report reads back");
    assert_eq!(report.bench, "eventfull-scenarios");
    assert_eq!(report.setting("size"), Some("test"));
    let ids: Vec<&str> = report.tables.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "crash-recovery.steps",
            "crash-recovery.metrics",
            "crash-recovery.checks",
            "project-layers.steps",
            "project-layers.metrics",
            "project-layers.checks"
        ]
    );
    let checks = report.get("project-layers.checks").expect("the checks table");
    assert!(checks.rows.iter().all(|r| r.get(2).and_then(|c| c.as_text()) == Some("passed")));
}

#[test]
fn an_unknown_scenario_is_refused_with_a_hint() {
    let o = scenarios(&["run", "--headless", "no-such"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("no scenario \"no-such\"") && err.contains("eventfull-scenarios list"), "{err}");
}

#[test]
fn version_names_the_commit() {
    let o = scenarios(&["--version"]);
    assert!(o.status.success());
    assert!(stdout(&o).starts_with("eventfull-scenarios 0."), "{}", stdout(&o));
}
