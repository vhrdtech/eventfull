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
    let p = reads.own().payload(first).expect("read").expect("a payload");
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

/// Frame 2's zooms centre on its CRC error; the board holds 10 136 frames, 3 of them errors.
#[test]
fn frame2_zooms_and_the_glyph_board() {
    let z = eventfull_samples::can::frame2_zooms(2);
    let te = eventfull_samples::can::frame2_error(2).get();
    assert!(z.iter().skip(1).all(|z| z.start.get() < te && te < z.start.get() + z.span.get()));
    let b = eventfull_samples::can::glyph_board();
    assert_eq!(b.len(), 1 + 10 + 100 + 10_000 + 20 + 3);
    assert!(b.is_sorted_by_key(|f| f.start));
}

/// Frame 4's phase currents read back: two stretches cut at the restart, each sample's exact tick on the 48 kHz grid,
/// summaries at every level tiling the run, and the samples as written.
#[test]
fn frame4_phase_run_reads_back() {
    use eventfull_datagen::series::{PHASE_CHANNELS, frame4_phase};
    let run = eventfull_samples::series::frame4_phase_run(4).expect("a run");
    let chain = run.chain();
    let (timeline, damage) = chain.series_timeline(run.track()).expect("a timeline");
    assert_eq!(damage, [] as [eventfull_store::read::Damage; 0]);
    let gaps = (0..timeline.stretches().len()).filter(|i| timeline.gap_before(*i)).count();
    assert_eq!(gaps, 1, "one restart");
    let n = 513_600 + 388_800;
    assert_eq!(timeline.stretches().last().map(|s| s.end_item.get()), Some(n));
    assert_eq!(timeline.tick(ww_tape::ItemNum::new(3)), Some(62_500), "3 samples at 48 kHz are 62 500 ns, exactly");
    assert_eq!(
        timeline.tick(ww_tape::ItemNum::new(513_600)),
        Some(11_900_000_000),
        "the second stretch starts at 11.9 s"
    );
    let level = chain.series_level(run.track(), 1000).expect("levels").expect("a level under 1000 samples");
    let s = chain.series_summaries(run.track(), level, 0..n).expect("summaries");
    assert!(s.uncovered.is_empty(), "{:?}", s.uncovered);
    assert_eq!(s.nodes.iter().map(|x| x.items).sum::<u64>(), n);
    let read = chain.samples::<i16>(run.track(), Some(513_590..513_610)).expect("samples");
    let all: Vec<i16> = frame4_phase(4).into_iter().flat_map(|s| s.counts).collect();
    let want = all.get(513_590 * PHASE_CHANNELS..513_610 * PHASE_CHANNELS).expect("written");
    assert_eq!(read.runs.iter().flat_map(|r| r.values.iter().copied()).collect::<Vec<_>>(), want);
}

/// A stopped run ends where its tracks reach: its series one period past its last sample, less a tick; its state
/// track alone does not say (TRK-2). The sample run's CAN frames reach far past its phase current.
#[test]
fn a_stopped_runs_end_is_where_its_tracks_reach() {
    let sample = eventfull_samples::store::SampleStore::new(9).expect("sample store");
    let mut rec = sample.live_recording("rec", 1_000).expect("a recording");
    rec.push(10).expect("samples");
    // a state halfway: the run ends where its series does
    rec.state(Tick(1_000 + 5 * eventfull_samples::store::RECORDING_PERIOD.0), b"idle").expect("a state");
    let run = rec.run();
    rec.close().expect("stopped");
    let host = eventfull_samples::ns_clock().expect("a clock").key();
    let ends = sample.store.read_run(run).expect("the run").ends().expect("its ends");
    let end = 1_000 + 10 * eventfull_samples::store::RECORDING_PERIOD.0 - 1;
    assert_eq!(ends.get(&host), Some(&Tick(end)), "one period past the tenth sample");
    let first = sample.store.read_run(sample.run).expect("the run").ends().expect("its ends");
    assert!(first.get(&host).is_some_and(|t| t.0 > 100_000_000_000), "the CAN frames' end: {first:?}");
}

mod cache;
mod references;

/// The chirp spectrogram reads back cell by cell as the generator gives it, each step's tick its window's centre.
#[test]
fn chirp_grid_reads_back() {
    use eventfull_datagen::spectrum::{SPECTRUM_BINS, spectrum_step};
    use eventfull_samples::grid::{chirp_run, spectrogram_steps};
    let run = chirp_run(3).expect("a run");
    let r = run.chain();
    let index = r.grid_index(run.track()).expect("a grid");
    assert_eq!(index.items(), 0..spectrogram_steps());
    assert_eq!(index.tick_of(0), Some(2_666_666));
    assert_eq!(index.tick_of(3), Some(2_666_666 + 8_000_000));
    // a step's tick is on the time grid, 8 000 000/3 ns a step: the step at or before a tick is found back
    for k in [1, 2, 64, 65, 1000, spectrogram_steps() - 1] {
        let tick = index.tick_of(k).expect("a tick");
        assert_eq!(index.item_at(tick), Some(k), "step {k} at its tick");
        assert_eq!(index.item_at(tick - 1), Some(k - 1), "step {k} one tick early");
    }
    assert_eq!(index.item_at(2_666_665), None, "before the first step");
    // steps 1000 to 1001 meet the chunks around them; bins 100 to 107 are two tiles
    let (from, to) = (index.tick_of(1000).expect("a tick"), index.tick_of(1001).expect("a tick"));
    let mut seen = 0;
    r.grid_cells::<f32>(&index, from..to + 1, std::slice::from_ref(&(100..108)), 0, |c| {
        let eventfull_store::GridValues::Cells(values) = c.values else {
            panic!("level 0 is cells")
        };
        let cells = c.cells.first().cloned().expect("one axis");
        for k in 0..c.count {
            let mut want = Vec::new();
            spectrum_step(3, c.first_item + k, &mut want);
            let at = k as usize * cells.len();
            assert_eq!(
                values.get(at..at + cells.len()),
                want.get(cells.start as usize..cells.end as usize),
                "step {}",
                c.first_item + k
            );
            seen += u64::from(c.first_item + k == 1000);
        }
    })
    .expect("cells");
    assert_eq!(seen, 2, "step 1000 in each of the two tiles");
    assert_eq!(index.shape().axes.first().map(|a| a.extent.0), Some(SPECTRUM_BINS));
}
