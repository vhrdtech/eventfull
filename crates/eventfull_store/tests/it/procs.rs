//! A writer in one process, a reader in another: the reader follows within the live log's latency plus its poll, and a
//! writer killed with SIGKILL loses only what its log had not written.
//!
//! The test binary runs itself as the writer ([writer_child], ignored unless started this way): it takes commands on
//! stdin and calls [RunWriter::tick](eventfull_store::RunWriter::tick) every few milliseconds while it waits.

use std::io::{BufRead, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eventfull_core::EventsDef;
use eventfull_store::{CloseAs, FollowOthers, ReadMode, RunOptions, RunReader, Store, StoreOptions, StoreRoots};
use eventfull_time::Tick;

use crate::common::{self, HOST};
use crate::live::{cache, track_id};

const ROLE: &str = "EVENTFULL_TEST_WRITER_ROOT";
/// How often the child ticks its writer while it waits for a command.
const CHILD_TICK: Duration = Duration::from_millis(5);
/// How often the reading store polls.
const POLL: Duration = Duration::from_millis(10);

/// The writer side: `push N` pushes item N (start N), `run` pushes items from 0 on until killed, `finish` ends.
#[test]
#[ignore = "the child of the two-process tests; does nothing when run alone"]
fn writer_child() {
    let Some(root) = std::env::var_os(ROLE) else { return };
    let store = Store::open(StoreRoots::one(root), StoreOptions::default()).expect("open");
    let mut options = RunOptions::live();
    options.chunk_items = 64;
    options.window = 4;
    let mut w = common::W::new(store.begin_run(&common::run_record(31), options).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS)).expect("track");
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { return };
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    let mut out = std::io::stdout().lock();
    writeln!(out, "ready").expect("stdout");
    loop {
        let line = match rx.recv_timeout(CHILD_TICK) {
            Ok(l) => l,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                w.tick().expect("tick");
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let words: Vec<&str> = line.split_whitespace().collect();
        match words[..] {
            ["push", n] => {
                let n: i64 = n.parse().expect("a number");
                w.push(1, Tick(n), Tick(n), 0, &n.to_le_bytes()).expect("push");
                w.tick().expect("tick");
            }
            ["run"] => {
                // until killed
                for n in 0..i64::MAX {
                    w.push(1, Tick(n), Tick(n), 0, &n.to_le_bytes()).expect("push");
                    w.tick().expect("tick");
                    if n % 50 == 0 {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }
            ["finish"] => {
                w.close(CloseAs::Closed).expect("close");
                store.close().expect("close");
                writeln!(out, "done").expect("stdout");
                return;
            }
            _ => panic!("unknown command {line}"),
        }
    }
}

/// The child writer on `root`, with no `CARGO_*` variables of this test run.
fn spawn_writer(root: &std::path::Path) -> (Child, ChildStdin, std::io::Lines<std::io::BufReader<std::process::ChildStdout>>) {
    let mut cmd = Command::new(std::env::current_exe().expect("the test binary"));
    cmd.args(["procs::writer_child", "--exact", "--ignored", "--nocapture", "--test-threads=1"]);
    for (k, _) in std::env::vars_os() {
        if k.to_str().is_some_and(|k| k.starts_with("CARGO") || k.starts_with("NEXTEST")) {
            cmd.env_remove(k);
        }
    }
    cmd.env(ROLE, root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().expect("spawn the writer");
    let stdin = child.stdin.take().expect("piped");
    let mut lines = std::io::BufReader::new(child.stdout.take().expect("piped")).lines();
    // libtest prints its own lines first
    loop {
        let line = lines.next().expect("the writer starts").expect("stdout");
        if line.ends_with("ready") {
            break;
        }
    }
    (child, stdin, lines)
}

/// The folder of the one run under `root`.
fn run_dir(root: &std::path::Path) -> eventfull_store::RunDir {
    std::fs::read_dir(root)
        .expect("list")
        .find_map(|e| eventfull_store::RunDir::at(&e.expect("entry").path()))
        .expect("the run")
}

/// The items of the one run being written, as the reading store sees it now.
fn seen(store: &Store) -> Vec<i64> {
    let snap = store.snapshot().expect("snapshot");
    let Some(r) = snap.runs.values().next() else { return Vec::new() };
    let Some(t) = r.tracks.get(&track_id()) else { return Vec::new() };
    t.items(None, &cache()).expect("items").items.iter().map(|i| i.start).collect()
}

/// Wait until `pred` holds of what the store sees; the store's watcher raises the subscription at each change.
fn wait_until(store: &Store, sub: &mut eventfull_store::Subscription, pred: impl Fn(&[i64]) -> bool) -> Vec<i64> {
    loop {
        let s = seen(store);
        if pred(&s) {
            return s;
        }
        // an hour: only a change ends it
        sub.wait(Duration::from_secs(3600));
    }
}

#[test]
fn a_reader_in_another_process_follows_each_item() {
    let root = tempfile::tempdir().expect("scratch");
    let reading = Store::open(
        StoreRoots::one(root.path()),
        StoreOptions {
            follow: FollowOthers::Every(POLL),
            session: Some(2),
            ..StoreOptions::default()
        },
    )
    .expect("open");
    let mut sub = reading.subscribe();
    let (mut child, mut stdin, mut lines) = spawn_writer(root.path());
    let mut worst = Duration::ZERO;
    for n in 0..150i64 {
        let sent = Instant::now();
        writeln!(stdin, "push {n}").expect("send");
        let s = wait_until(&reading, &mut sub, |s| (s.len() as u64).cast_signed() == n + 1);
        assert_eq!(s, (0..=n).collect::<Vec<_>>());
        worst = worst.max(sent.elapsed());
    }
    writeln!(stdin, "finish").expect("send");
    assert!(lines.next().expect("done").expect("stdout").ends_with("done"));
    assert!(child.wait().expect("the writer ends").success());
    // reported, not asserted: the bound is the log's half latency, the child's tick and the poll
    eprintln!("worst latency from push to a reader in another process: {worst:?}");
    let r = RunReader::open(&run_dir(root.path()), ReadMode::Prefix).expect("open");
    assert_eq!(r.events.end(), ww_tape::piece::ChainEnd::Closed { reason: ww_tape::CloseReason::Closed });
    assert_eq!(r.events.items(track_id(), None).expect("items").items.len(), 150);
}

#[test]
fn a_writer_killed_loses_only_what_its_log_had_not_written() {
    let root = tempfile::tempdir().expect("scratch");
    let reading = Store::open(
        StoreRoots::one(root.path()),
        StoreOptions {
            follow: FollowOthers::Every(POLL),
            session: Some(2),
            ..StoreOptions::default()
        },
    )
    .expect("open");
    let mut sub = reading.subscribe();
    let (mut child, mut stdin, _lines) = spawn_writer(root.path());
    writeln!(stdin, "run").expect("send");
    let before = wait_until(&reading, &mut sub, |s| s.len() > 300).len();
    // SIGKILL: no core dump, no chance to finish
    child.kill().expect("kill");
    child.wait().expect("reaped");
    let r = RunReader::open(&run_dir(root.path()), ReadMode::Prefix).expect("open");
    let mut items: Vec<i64> = r.events.items(track_id(), None).expect("items").items.iter().map(|i| i.start).collect();
    if let Some((first, open)) = r.events.unsealed(track_id()) {
        assert_eq!(first as usize, items.len(), "the log goes on where the chunks end");
        items.extend(&open.starts);
    }
    assert!(items.len() >= before, "{} read after the kill, {before} seen before it", items.len());
    assert_eq!(
        items,
        (0..(items.len() as u64).cast_signed()).collect::<Vec<_>>(),
        "a prefix of what was pushed, nothing out of place"
    );
}
