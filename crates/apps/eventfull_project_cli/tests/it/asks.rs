//! The commands that ask: run as a person runs them, on projects with a result.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use eventfull_samples::status::{Shown, StatusSample};
use serde_json::Value;

/// A project whose result is as `shown` says, and its file.
fn sample(shown: Shown) -> (StatusSample, PathBuf) {
    let sample = StatusSample::new(shown).expect("the sample is written");
    let path = sample.store.path().expect("the sample is a file").to_owned();
    (sample, path)
}

fn binary() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ef"));
    c.env("NO_COLOR", "1");
    c
}

/// Exit code, stdout and stderr of `command` on the project at `path`.
fn run(path: &Path, command: &str, args: &[&str]) -> (Option<i32>, String, String) {
    let o = binary().arg(command).arg(path).args(args).output().expect("the binary runs");
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (o.status.code(), text(&o.stdout), text(&o.stderr))
}

/// What the command prints; it answers.
fn shown(path: &Path, command: &str, args: &[&str]) -> String {
    let (code, out, err) = run(path, command, args);
    assert_eq!(code, Some(0), "{command}: {out}{err}");
    out
}

#[test]
fn one_command_says_what_is_stale_and_why() {
    let (_sample, path) = sample(Shown::Stale);
    let out = shown(&path, "made-from", &[]);
    assert!(out.starts_with("stale rx.derived"), "{out}");
    assert!(out.contains("rx.level was replaced in part"), "{out}");
    let one = shown(&path, "made-from", &["rx.derived"]);
    assert!(one.lines().any(|l| l.starts_with("stale") && l.ends_with("yes")), "{one}");
    let (_sample, path) = sample(Shown::Done);
    assert_eq!(shown(&path, "made-from", &[]), "nothing is stale\n");
}

#[test]
fn every_question_prints_a_text_and_the_same_answer_as_json() {
    let (_sample, path) = sample(Shown::Stale);
    for command in [
        "summary",
        "tracks",
        "runs",
        "made-from",
        "clocks",
        "track",
        "type",
        "layers",
        "storage",
        "items",
        "stats",
        "buckets",
        "histogram",
        "spectrum",
        "search",
        "compare",
    ] {
        let track: &[&str] = match command {
            "summary" | "tracks" | "runs" | "made-from" | "clocks" => &[],
            "search" => &["rx.level", "--below", "-0.9"],
            "compare" => &["rx.level", "rx.derived", "--shift", "-1ms"],
            _ => &["rx.level"],
        };
        assert!(!shown(&path, command, track).trim().is_empty(), "{command}");
        let json = shown(&path, command, &[track, &["--json"]].concat());
        let answer: Value = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{command}: {e}: {json}"));
        assert!(answer["answer"].is_string(), "{command}: {json}");
    }
}

#[test]
fn a_search_goes_on_and_its_hint_says_how() {
    let (_sample, path) = sample(Shown::Done);
    let out = shown(&path, "search", &["rx.level", "--above", "0.5", "--limit", "2"]);
    assert_eq!(out.lines().count(), 4, "a head, two stretches and the hint: {out}");
    let all = shown(&path, "search", &["rx.level", "--above", "0.5", "--all"]);
    assert_eq!(all.lines().count(), 1 + 20, "{all}");
    let none = shown(&path, "search", &["rx.level", "--above", "5"]);
    assert_eq!(none, "nothing matches in this range\n");
}

#[test]
fn a_cut_list_says_how_to_go_on_and_all_gives_the_rest() {
    let (_sample, path) = sample(Shown::Done);
    let out = shown(&path, "items", &["rx.level", "--limit", "3"]);
    assert_eq!(out.lines().count(), 5, "a head, three samples and the hint: {out}");
    let hint = out.lines().last().expect("there is a hint");
    let (_, cursor) = hint.split_once("--all, or --cursor ").expect("the hint names both ways on");
    let next = shown(&path, "items", &["rx.level", "--limit", "3", "--cursor", cursor]);
    assert_ne!(next.lines().nth(1), out.lines().nth(1));
    let all = shown(&path, "items", &["rx.level", "--all"]);
    assert_eq!(all.lines().count(), 1 + eventfull_samples::status::INPUT_SAMPLES, "one head over all pages");
}

#[test]
fn a_run_goes_by_the_first_digits_of_its_id() {
    let (_sample, path) = sample(Shown::Done);
    let runs: Value = serde_json::from_str(&shown(&path, "runs", &["--json"])).expect("the answer is JSON");
    let run = &runs["runs"]["rows"][0]["run"];
    let short = run["short"].as_str().expect("a short id");
    let out = shown(&path, "run", &[short]);
    assert!(out.contains(run["id"].as_str().expect("an id")), "{out}");
}

#[test]
fn what_can_not_be_answered_exits_with_1_and_a_line_that_helps() {
    let (_sample, path) = sample(Shown::Done);
    let (code, out, err) = run(&path, "track", &["rx.missing"]);
    assert_eq!((code, out.as_str()), (Some(1), ""));
    assert!(err.starts_with("ef: ") && err.contains("rx.missing") && err.lines().count() == 1, "{err}");
    let (code, _, err) = run(Path::new("none.wwt"), "summary", &[]);
    assert_eq!(code, Some(1));
    assert!(err.contains("none.wwt"), "{err}");
    assert!(!Path::new("none.wwt").exists());
    assert_eq!(run(&path, "items", &["rx.level", "--limit", "0"]).0, Some(2));
}

#[test]
fn tracks_and_commands_complete_with_their_help() {
    let (_sample, path) = sample(Shown::Done);
    let complete = |words: &[&str]| {
        let o = binary()
            .env("COMPLETE", "fish")
            .env("COMP_LINE", words.join(" "))
            .arg("--")
            .args(words)
            .output()
            .expect("the binary runs");
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let commands = complete(&["ef", "made"]);
    assert!(commands.contains("made-from\tWhat a result was made from"), "{commands}");
    let path = path.to_str().expect("the path is text");
    let tracks = complete(&["ef", "track", path, "rx."]);
    assert!(tracks.contains("rx.level") && tracks.contains("rx.derived"), "{tracks}");
}

#[test]
fn the_version_is_told() {
    let o = binary().arg("--version").output().expect("the binary runs");
    assert!(String::from_utf8_lossy(&o.stdout).starts_with("ef "));
}

#[test]
fn an_agent_is_answered_on_stdin_and_stdout() {
    let (_sample, path) = sample(Shown::Stale);
    let mut server = binary()
        .arg("mcp")
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the binary starts");
    let mut stdin = server.stdin.take().expect("stdin is piped");
    let start = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#;
    let ready = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let ask = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"ask","arguments":{"question":"made-from"}}}"#;
    writeln!(stdin, "{start}\n{ready}\n{ask}").expect("the server reads");
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(server.stdout.take().expect("stdout is piped")));
    let reply = lines
        .by_ref()
        .map(|l| l.expect("a line"))
        .find(|l| l.contains("\"id\":2"))
        .expect("the question is answered");
    assert!(reply.contains("rx.level was replaced in part") && reply.contains("<<<data "), "{reply}");
    drop(stdin);
    assert!(server.wait().expect("the server ends").success());
}

#[test]
fn an_opening_tells_what_it_reads_by_step() {
    let (sample, path) = sample(Shown::Done);
    let out = shown(&path, "reads", &["--block", "4"]);
    for part in ["blocks of 4 KiB", "\nopen ", "\ncatalogue ", "\nrun ", "index", "definitions"] {
        assert!(out.contains(part), "{part} in {out}");
    }
    let json = shown(&path, "reads", &["--json"]);
    let read: Value = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}: {json}"));
    let steps = read["steps"].as_array().expect("steps");
    let rows = read["rows"].as_array().expect("rows");
    assert_eq!(
        steps.iter().map(|s| s["step"].as_str().expect("a name")).collect::<Vec<_>>(),
        ["open", "catalogue", "run"]
    );
    let newest = eventfull_store::layout::run_name(&sample.run);
    assert_eq!(read["run"]["id"], newest, "the run begun last");
    for step in steps {
        let of_step = |name: &str| {
            rows.iter()
                .filter(|r| r["step"] == step["step"])
                .map(|r| r[name].as_u64().expect("a number"))
                .sum::<u64>()
        };
        assert_eq!(
            of_step("bytes"),
            step["bytes"].as_u64().expect("a number"),
            "every byte read is of some block: {json}"
        );
        assert!(of_step("blocks") >= step["blocks"].as_u64().expect("a number"), "{json}");
    }
    let blocks: u64 = steps.iter().map(|s| s["project_blocks"].as_u64().expect("a number")).sum();
    let len = std::fs::metadata(&path).expect("the project is there").len();
    assert!((1..=len.div_ceil(256 << 10)).contains(&blocks), "{blocks} of a file of {len} B");
    let (code, _, err) = run(&path, "reads", &["--run", "ffffffff"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("no run \"ffffffff\""), "{err}");
}
