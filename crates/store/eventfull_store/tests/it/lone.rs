//! A lone tape: one piece a bare `TapeWriter` wrote, without a piece head, read like a chain of one piece.

use crate::common;
use eventfull_store::ReadMode;
use eventfull_store::describe::track_def_id;
use example_capture::rf::Rf;

#[test]
fn a_lone_tape_reads_by_its_index() {
    let rf = Rf::scaled(1000).expect("a scaled capture");
    let captured = example_rf::record(&rf).expect("recorded");
    let r = common::from_bytes(vec![captured.bytes.clone()], ReadMode::Prefix).expect("open");
    assert_eq!(r.pieces().len(), 1, "the tape is one piece");
    assert!(r.damage().is_empty(), "no damage: {:?}", r.damage());
    let d = r.described();
    assert!(
        d.clocks.values().find(|c| c.key().0 == example_capture::rf::clock().key.get()).is_some(),
        "the capture's clock is defined"
    );
    let id = d
        .tracks
        .values()
        .find(|t| t.key == example_capture::rf::iq_key())
        .map(track_def_id)
        .expect("the track iq is defined");
    assert_eq!(r.chunks(id).unwrap().len() as u64, captured.chunks, "every chunk is found by the index");

    let salvaged = common::from_bytes(vec![captured.bytes], ReadMode::Salvage).expect("open");
    assert_eq!(salvaged.chunks(id).unwrap().len(), r.chunks(id).unwrap().len(), "a walk finds the same chunks");
}
