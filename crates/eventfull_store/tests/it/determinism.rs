//! Deterministic mode: the same input gives the same folder and the same bytes.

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
    let mut options = eventfull_store::ResultOptions::deterministic();
    options.chunk_items = 300;
    options.cut.chunks = 7;
    let (done_a, _) = common::write(a.path(), 4000, 5, options.clone());
    let (done_b, _) = common::write(b.path(), 4000, 5, options);
    assert_eq!(done_a.dir.id(), done_b.dir.id());
    assert_eq!(done_a.dir.id().nonce, 0);
    assert!(done_a.events.len() > 3, "several pieces");
    let (fa, fb) = (files(a.path()), files(b.path()));
    assert!(!fa.is_empty());
    assert_eq!(fa.len(), fb.len());
    for ((na, ba), (nb, bb)) in fa.iter().zip(&fb) {
        assert_eq!(na, nb);
        assert!(ba == bb, "{na} differs");
    }
}

#[test]
fn a_live_writer_makes_its_own_id() {
    let (a, b) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let (done_a, _) = common::write(a.path(), 10, 5, eventfull_store::ResultOptions::live());
    let (done_b, _) = common::write(b.path(), 10, 5, eventfull_store::ResultOptions::live());
    assert_eq!(done_a.dir.id().record, done_b.dir.id().record);
    assert_ne!(done_a.dir.id().nonce, done_b.dir.id().nonce);
}
