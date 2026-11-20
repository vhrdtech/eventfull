//! The Live page and the self-performance switch, on a manual host clock: the stream writes at its rate, Burst
//! writes its items, and with the switch on the gallery records its frames, the page shows the recorder's five tracks
//! as lanes under the stream, and the runs stay where the setting says.

use std::path::Path;
use std::sync::Arc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_gallery::{Gallery, Orientation, Settings};
use eventfull_selfperf::host::ManualHost;
use eventfull_selfperf::{HITCH_LATE, tracks};
use eventfull_store::{ChainReader, ReadMode};
use eventfull_time::Tick;

use crate::WINDOW;
use crate::panel::{H, label};

const MS: i64 = 1_000_000;

fn status(h: &H) -> String {
    label(h, "live · ").expect("the status line")
}

/// The Live page on a host clock at 1 s that each frame moves on by 10 ms, its runs under `root`.
fn page(self_perf: bool, orientation: Orientation, root: &Path) -> (H, Arc<ManualHost>) {
    let host = Arc::new(ManualHost::new(Tick(1000 * MS)));
    let settings = Settings {
        page: "Live".to_owned(),
        self_perf,
        self_perf_root: Some(root.to_owned()),
        orientation,
        ..Settings::default()
    };
    let gallery = Gallery::with_host(settings, host.clone());
    let clock = Arc::clone(&host);
    let mut h = Harness::builder().with_size(WINDOW).build_ui_state(
        move |ui, g: &mut Gallery| {
            clock.advance(10 * MS);
            g.ui(ui, None);
        },
        gallery,
    );
    h.run_steps(5);
    (h, host)
}

/// Items written so far, as the status line says.
fn written(h: &H) -> u64 {
    let s = status(h);
    let n = s.trim_start_matches("live · ").split(' ').next().expect("a count");
    n.parse().unwrap_or_else(|_| panic!("a count in {s}"))
}

/// The stream starts at the first frame and writes 2000 items a second of the host clock: 20 each 10 ms frame.
#[test]
fn the_stream_writes_at_its_rate() {
    let root = tempfile::tempdir().expect("scratch");
    let (mut h, _) = page(false, Orientation::Horizontal, root.path());
    let before = written(&h);
    assert!(before > 0, "the stream started");
    h.run_steps(10);
    assert_eq!(written(&h) - before, 10 * 20, "20 items a frame");
}

/// Burst writes its 200 000 items in one frame, besides the stream's 20 a frame.
#[test]
fn burst_writes_its_items() {
    use eventfull_selfperf::host::Host;
    let root = tempfile::tempdir().expect("scratch");
    let (mut h, host) = page(false, Orientation::Horizontal, root.path());
    let (before, t0) = (written(&h), host.now());
    h.get_by_label("Burst").click();
    h.run_steps(2);
    let frames = (host.now().0 - t0.0) / (10 * MS);
    assert_eq!(
        written(&h) - before,
        200_000 + 20 * frames as u64,
        "the burst once and {frames} frames of the stream"
    );
}

/// On, the frames are recorded: after a flush the page reads the run and shows its five tracks under the stream,
/// and the run's chain holds every track, in both orientations.
#[test]
fn self_perf_lanes_show_under_the_stream() {
    for o in Orientation::ALL {
        let root = tempfile::tempdir().expect("scratch");
        let (mut h, _) = page(true, o, root.path());
        assert!(h.state().records_self_perf(), "{o:?}: recording");
        h.state_mut().flush_self_perf();
        h.run_steps(3);
        let s = status(&h);
        assert!(s.contains("self-performance 5 tracks"), "{o:?}: {s}");
        assert!(s.contains("0 points cut, 0 frames out of order"), "{o:?}: {s}");
        let chain = h.state().self_perf_chain().expect("a run while on");
        let r = ChainReader::open_dir(&chain, ReadMode::Prefix).expect("the run reads");
        let labels: Vec<String> = r.tracks().filter_map(|(_, d)| d.map(|d| d.label.clone())).collect();
        for t in [tracks::FRAME, tracks::STORE, tracks::MEMORY, tracks::INGEST] {
            assert!(labels.iter().any(|l| l == t), "{o:?}: {t} in {labels:?}");
        }
        h.state_mut().close();
        assert!(!h.state().records_self_perf(), "closed");
    }
}

/// A frame 100 ms late after the Live page asked for it at once is a late hitch in the run, on the host clock.
#[test]
fn a_late_frame_is_a_hitch() {
    let root = tempfile::tempdir().expect("scratch");
    let (mut h, host) = page(true, Orientation::Horizontal, root.path());
    let chain = h.state().self_perf_chain().expect("on");
    host.advance(100 * MS);
    h.run_steps(1);
    h.state_mut().close();
    let r = ChainReader::open_dir(&chain, ReadMode::Prefix).expect("the run reads");
    let hitches = r.items(tracks::hitch_id(), None).expect("hitches").items;
    let late: Vec<_> = hitches.iter().filter(|h| h.flags & HITCH_LATE != 0).collect();
    assert_eq!(late.len(), 1, "one late frame: {hitches:?}");
    let late = late.first().expect("one");
    assert_eq!(late.end - late.start, 110 * MS, "from the frame before's start to the late frame's end");
}

/// Off by default: nothing is recorded, nothing written under the root, and the page shows the stream alone.
#[test]
fn off_by_default_records_nothing() {
    assert!(!Settings::default().self_perf, "off by default");
    let root = tempfile::tempdir().expect("scratch");
    let (h, _) = page(false, Orientation::Horizontal, root.path());
    assert!(!h.state().records_self_perf());
    assert!(h.state().self_perf_chain().is_none());
    let s = status(&h);
    assert!(s.contains("self-performance off"), "{s}");
    assert_eq!(std::fs::read_dir(root.path()).expect("root").count(), 0, "nothing under the root");
}

/// The switch turned off mid-run stops recording and keeps the run; on again starts a new run beside it. The switch
/// shows the runs' size and folder.
#[test]
fn the_switch_keeps_its_runs() {
    let root = tempfile::tempdir().expect("scratch");
    let (mut h, _) = page(true, Orientation::Horizontal, root.path());
    let first = h.state().self_perf_chain().expect("on");
    h.state_mut().settings_mut().self_perf = false;
    h.run_steps(2);
    assert!(!h.state().records_self_perf(), "off");
    assert!(first.exists(), "the run stays once off");
    h.state_mut().settings_mut().self_perf = true;
    h.run_steps(2);
    let second = h.state().self_perf_chain().expect("on again");
    assert_ne!(first, second, "a new run");
    assert!(first.exists(), "the first run stays");
    let size = h.state().self_perf_size();
    assert!(size.starts_with("run ") && size.contains(&root.path().display().to_string()), "{size}");
    h.get_by_label_contains("all runs");
}

/// A run folder removed while recording stops it at the next flush, and the switch says why.
#[test]
fn a_removed_run_stops_recording() {
    let root = tempfile::tempdir().expect("scratch");
    let (mut h, _) = page(true, Orientation::Horizontal, root.path());
    let chain = h.state().self_perf_chain().expect("on");
    std::fs::remove_dir_all(chain.parent().expect("the run folder")).expect("remove the run");
    h.state_mut().flush_self_perf();
    assert!(!h.state().records_self_perf(), "stopped");
    let e = h.state().self_perf_error().expect("why");
    assert!(e.contains("was removed"), "{e}");
}
