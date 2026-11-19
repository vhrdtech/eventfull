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

/// Frame 4's phase currents read back: two stretches cut at the restart, each sample's exact tick on the 48 kHz grid,
/// summaries at every level tiling the run, and the samples as written.
#[test]
fn frame4_phase_run_reads_back() {
    use eventfull_datagen::series::{PHASE_CHANNELS, frame4_phase};
    let run = eventfull_samples::series::frame4_phase_run(4).expect("a run");
    let chain = run.chain();
    let (timeline, damage) = chain.series_timeline(run.track()).expect("a timeline");
    assert!(damage.is_empty());
    let gaps = (0..timeline.stretches().len()).filter(|i| timeline.gap_before(*i)).count();
    assert_eq!(gaps, 1, "one restart");
    let n = 513_600 + 388_800;
    assert_eq!(timeline.stretches().last().map(|s| s.end_item), Some(n));
    assert_eq!(timeline.tick(3), Some(62_500), "3 samples at 48 kHz are 62 500 ns, exactly");
    assert_eq!(timeline.tick(513_600), Some(11_900_000_000), "the second stretch starts at 11.9 s");
    let level = chain.series_level(run.track(), 1000).expect("levels").expect("a level under 1000 samples");
    let s = chain.series_summaries(run.track(), level, 0..n).expect("summaries");
    assert!(s.uncovered.is_empty(), "{:?}", s.uncovered);
    assert_eq!(s.nodes.iter().map(|x| x.items).sum::<u64>(), n);
    let read = chain.samples::<i16>(run.track(), Some(513_590..513_610)).expect("samples");
    let all: Vec<i16> = frame4_phase(4).into_iter().flat_map(|s| s.counts).collect();
    let want = all.get(513_590 * PHASE_CHANNELS..513_610 * PHASE_CHANNELS).expect("written");
    assert_eq!(read.runs.iter().flat_map(|r| r.values.iter().copied()).collect::<Vec<_>>(), want);
}

/// Runs kept in statics are never dropped, so their folders outlive the process: a sweep removes the run folders of
/// processes that have ended and keeps this process's and anything not named as a run folder.
#[test]
#[cfg(target_os = "linux")]
fn a_sweep_removes_the_folders_of_ended_processes() {
    let root = tempfile::tempdir().expect("a folder");
    // past the kernel's largest process id, 2^22
    let ended = root.path().join("eventfull-samples-4294967-a1b2");
    let mine = root.path().join(format!("eventfull-samples-{}-c3d4", std::process::id()));
    let other = root.path().join("eventfull-samples-x");
    for d in [&ended, &mine, &other] {
        std::fs::create_dir_all(d.join("run")).expect("a folder");
    }
    eventfull_samples::sweep(root.path());
    assert!(!ended.exists(), "an ended process's run folder is removed");
    assert!(mine.exists(), "this process's run folder stays");
    assert!(other.exists(), "a folder not named by a process stays");
}
