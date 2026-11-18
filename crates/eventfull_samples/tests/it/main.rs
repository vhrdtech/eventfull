//! Sample runs read back through the store as written; the CAN decoder's labels.

use eventfull_samples::can::{FLAG_ERROR, frame2_run, name};
use eventfull_time::{Tick, TickSpan};

/// Frame 2's run holds every frame, its 4 errors in the flags, and each payload names its frame.
#[test]
fn frame2_run_reads_back() {
    let run = frame2_run(2).expect("a run");
    assert_eq!(run.len(), 83_671);
    let reads = run.reads().expect("reads");
    let all = TickSpan::new(Tick(0), Tick(130_000_000_000)).expect("a span");
    let segs: Vec<_> = reads.segments(all, 0).expect("segments").collect::<Result<_, _>>().expect("segments");
    assert_eq!(segs.len(), 83_671);
    assert_eq!(segs.iter().filter(|s| s.flags().is_some_and(|f| f & FLAG_ERROR != 0)).count(), 4);
    let first = segs.first().expect("a frame").ordinals().start;
    let p = reads.payload(first).expect("read").expect("a payload");
    assert!(name(&p).labels.first().expect("a label").starts_with("0x"));
}

/// Labels from longest to shortest, per fault.
#[test]
fn can_labels() {
    let n = name(&[0x23, 0x01, 0, 0, 0x11, 0x22, 0x33]);
    assert_eq!(n.labels, ["0x123 [3] 11 22 ..", "0x123 [3]", "123"]);
    assert_eq!(n.category, 0);
    assert_eq!(name(&[0x7d, 0x00, 0, 0, 0x11]).labels, ["0x07D [1] 11", "0x07D [1]", "07D"]);
    assert_eq!(name(&[0xc4, 0x00, 2, 41]).labels, ["0x0C4 CRC error, stuff bit 41", "0x0C4 CRC error", "CRC", "!"]);
    assert_eq!(name(&[0x8f, 0x01, 3, 0]).labels, ["0x18F form error", "form err", "!"]);
    assert_eq!(name(&[1]).labels, ["?"]);
}
