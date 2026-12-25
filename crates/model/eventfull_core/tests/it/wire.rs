//! Which wire versions a definition reads.

use eventfull_core::{WireVersion, reads_wire};

const W2_3: WireVersion = WireVersion::new(2, 3);

#[test]
fn its_own_and_older_revisions_of_the_line_read() {
    for revision in 0..=3 {
        assert!(reads_wire(W2_3, Some(WireVersion::new(2, revision))), "w2.{revision}");
    }
}

#[test]
fn a_newer_revision_does_not_read() {
    assert!(!reads_wire(W2_3, Some(WireVersion::new(2, 4))));
}

#[test]
fn another_line_does_not_read() {
    assert!(!reads_wire(W2_3, Some(WireVersion::new(1, 3))));
    assert!(!reads_wire(W2_3, Some(WireVersion::new(3, 0))));
}

#[test]
fn no_wire_and_the_design_line_do_not_read() {
    assert!(!reads_wire(W2_3, None));
    let design = WireVersion::new(0, 1);
    assert!(!reads_wire(design, Some(design)), "revisions mean nothing on the design line");
}
