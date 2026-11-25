//! Deterministic mode: the same input gives the same project file and the same bytes.

use eventfull_store::CloseAs;
use std::path::Path;

use crate::common;

pub fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).expect("read dir") {
        let p = e.expect("entry").path();
        let name = p.strip_prefix(dir).expect("inside").to_string_lossy().into_owned();
        if p.is_dir() {
            out.extend(files(&p).into_iter().map(|(n, b)| (format!("{name}/{n}"), b)));
        } else {
            out.push((name, std::fs::read(&p).expect("read")));
        }
    }
    out.sort();
    out
}

#[test]
fn the_same_input_writes_the_same_bytes() {
    let (a, b) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let mut options = eventfull_store::RunOptions::deterministic();
    options.chunk_items = 300;
    options.cut.chunks = exact_units::Count::new(7);
    let (done_a, _) = common::write(a.path(), 4000, 5, options.clone());
    let (done_b, _) = common::write(b.path(), 4000, 5, options);
    assert_eq!(done_a.id, done_b.id);
    assert_eq!(done_a.id.nonce, 0);
    assert!(common::read_run(a.path(), done_a.id).pieces().len() > 3, "several pieces");
    let (fa, fb) = (files(a.path()), files(b.path()));
    assert_ne!(fa, [] as [(std::string::String, std::vec::Vec<u8>); 0]);
    assert_eq!(fa.len(), fb.len());
    for ((name_a, bytes_a), (name_b, bytes_b)) in fa.iter().zip(&fb) {
        assert_eq!(name_a, name_b);
        assert!(bytes_a == bytes_b, "{name_a} differs");
    }
}

#[test]
fn a_live_writer_makes_its_own_id() {
    let (a, b) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let (done_a, _) = common::write(a.path(), 10, 5, eventfull_store::RunOptions::live());
    let (done_b, _) = common::write(b.path(), 10, 5, eventfull_store::RunOptions::live());
    assert_eq!(done_a.id.record, done_b.id.record);
    assert_ne!(done_a.id.nonce, done_b.id.nonce);
}

/// Three tracks written from three threads that take turns, a batch each: the order of the calls fixes the bytes,
/// whatever thread makes them.
fn write_in_turns(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut options = eventfull_store::RunOptions::deterministic();
    options.chunk_items = 50;
    options.cut.chunks = exact_units::Count::new(9);
    let project = common::project_cut(root, options.cut);
    let mut w = eventfull_store::RunWriter::begin_in(&project, &common::run_record(70), options).expect("begun");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let handles: Vec<_> = (1..=3)
        .map(|n| {
            w.add_events_track(&common::track(n, 1, "turn", &format!("t{n}"), eventfull_core::EventsDef::INSTANTS))
                .expect("track")
        })
        .collect();
    let (txs, rxs): (Vec<_>, Vec<_>) = (0..3).map(|_| std::sync::mpsc::sync_channel::<u32>(1)).unzip();
    let mut rxs: Vec<_> = rxs.into_iter().map(Some).collect();
    let threads: Vec<_> = handles
        .into_iter()
        .enumerate()
        .map(|(i, mut h)| {
            let rx = rxs[i].take().expect("one receiver each");
            let next = txs[(i + 1) % 3].clone();
            std::thread::spawn(move || {
                while let Ok(round) = rx.recv() {
                    if round == 40 {
                        // the last round: pass the end on
                        next.send(round).ok();
                        break;
                    }
                    for k in 0..37 {
                        let t = i64::from(round) * 1000 + k * 10;
                        h.push(eventfull_time::Tick(t), eventfull_time::Tick(t), 0, &[i as u8; 5]).expect("push");
                    }
                    next.send(if i == 2 { round + 1 } else { round }).ok();
                }
            })
        })
        .collect();
    txs[0].send(0).expect("start");
    drop(txs);
    for t in threads {
        t.join().expect("a writer");
    }
    w.close(CloseAs::Closed).expect("close");
    drop(w);
    project.close().expect("closed");
    files(root)
}

#[test]
fn handles_taking_turns_on_threads_write_the_same_bytes() {
    let (a, b) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let (fa, fb) = (write_in_turns(a.path()), write_in_turns(b.path()));
    assert_ne!(fa, [] as [(std::string::String, std::vec::Vec<u8>); 0]);
    assert!(fa == fb, "the same calls in the same order give the same bytes");
}
