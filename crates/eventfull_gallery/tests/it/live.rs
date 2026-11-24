//! The Live page and the self-performance switch, on a manual host clock: the stream writes at its rate, Burst
//! writes its items, and with the switch on the gallery records its frames into a run it keeps in memory, and the page
//! shows the recorder's five tracks as lanes under the stream.

use std::sync::Arc;

use egui_kittest::kittest::Queryable;
use eventfull_gallery::{Gallery, Orientation, Settings};
use eventfull_selfperf::HITCH_LATE;
use eventfull_selfperf::host::ManualHost;
use eventfull_store::{ChainReader, ReadMode};
use eventfull_time::Tick;

use crate::WINDOW;
use crate::panel::{H, label};

const MS: i64 = 1_000_000;

fn status(h: &H) -> String {
    label(h, "live · ").expect("the status line")
}

/// The Live page on a host clock at 1 s that each frame moves on by 10 ms.
fn page(self_perf: bool, orientation: Orientation) -> (H, Arc<ManualHost>) {
    page_of(&Settings { self_perf, orientation, ..Settings::default() })
}

/// The Live page of `settings` on a host clock at 1 s that each frame moves on by 10 ms.
fn page_of(settings: &Settings) -> (H, Arc<ManualHost>) {
    let host = Arc::new(ManualHost::new(Tick(1000 * MS)));
    let settings = Settings { page: "Live".to_owned(), ..settings.clone() };
    let (builder, render_state) = eventfull_headless::gpu_harness();
    let gallery = Gallery::with_host(settings, host.clone(), Some(render_state));
    let clock = Arc::clone(&host);
    let mut h = builder.with_size(WINDOW).build_ui_state(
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
    let (mut h, _) = page(false, Orientation::Horizontal);
    let before = written(&h);
    assert!(before > 0, "the stream started");
    h.run_steps(10);
    assert_eq!(written(&h) - before, 10 * 20, "20 items a frame");
}

/// Burst writes its 200 000 items in one frame, besides the stream's 20 a frame.
#[test]
fn burst_writes_its_items() {
    use eventfull_selfperf::host::Host;
    let (mut h, host) = page(false, Orientation::Horizontal);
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
        let (mut h, _) = page(true, o);
        assert!(h.state().records_self_perf(), "{o:?}: recording");
        h.state_mut().flush_self_perf();
        h.run_steps(3);
        let s = status(&h);
        assert!(s.contains("self-performance 5 tracks"), "{o:?}: {s}");
        assert!(s.contains("0 points cut, 0 frames out of order"), "{o:?}: {s}");
        let run = h.state().self_perf_run().expect("a run while on");
        let r = ChainReader::open(run.chain, ReadMode::Prefix).expect("the run reads");
        let t = run.tracks;
        let ids: Vec<_> = r.tracks().map(|(id, _)| id).collect();
        for id in t.series() {
            assert!(ids.contains(&id), "{o:?}: {id:?} in {ids:?}");
        }
        assert!(r.items(t.hitch, None).is_ok(), "{o:?}: the hitch track reads before its first hitch");
        let (frames, _) = r.series_timeline(t.frame).expect("frames");
        assert_eq!(frames.stretches().len(), 1, "{o:?}: one stretch of frames");
        h.state_mut().close();
        assert!(!h.state().records_self_perf(), "closed");
    }
}

/// A frame 100 ms late after the Live page asked for it at once is a late hitch in the run, on the host clock.
#[test]
fn a_late_frame_is_a_hitch() {
    let (mut h, host) = page(true, Orientation::Horizontal);
    let run = h.state().self_perf_run().expect("on");
    host.advance(100 * MS);
    h.run_steps(1);
    h.state_mut().flush_self_perf();
    let r = ChainReader::open(run.chain, ReadMode::Prefix).expect("the run reads");
    let hitches = r.items(run.tracks.hitch, None).expect("hitches").items;
    let late: Vec<_> = hitches.iter().filter(|h| h.flags & HITCH_LATE != 0).collect();
    assert_eq!(late.len(), 1, "one late frame: {hitches:?}");
    let late = late.first().expect("one");
    assert_eq!(late.end - late.start, 110 * MS, "from the frame before's start to the late frame's end");
}

/// Off by default: nothing is recorded and the page shows the stream alone.
#[test]
fn off_by_default_records_nothing() {
    assert!(!Settings::default().self_perf, "off by default");
    let (h, _) = page(false, Orientation::Horizontal);
    assert!(!h.state().records_self_perf());
    assert!(h.state().self_perf_run().is_none());
    assert_eq!(h.state().self_perf_held(), "off");
    let s = status(&h);
    assert!(s.contains("self-performance off"), "{s}");
}

/// The switch turned off mid-run stops recording and lets the run go; on again starts a new run. The switch shows
/// what the run holds of its bound.
#[test]
fn the_switch_starts_a_new_run_each_time() {
    let (mut h, _) = page(true, Orientation::Horizontal);
    let first = h.state().self_perf_run().expect("on").run;
    h.state_mut().settings_mut().self_perf = false;
    h.run_steps(2);
    assert!(!h.state().records_self_perf(), "off");
    assert_eq!(h.state().self_perf_held(), "off");
    h.state_mut().settings_mut().self_perf = true;
    h.run_steps(2);
    let second = h.state().self_perf_run().expect("on again").run;
    assert_ne!(first, second, "a new run");
    let held = h.state().self_perf_held();
    assert!(held.starts_with("held ") && held.ends_with("of 32 MiB, 0.0 MiB dropped"), "{held}");
    h.get_by_label_contains("of 32 MiB");
}

/// A bound out of its range starts no run, and the switch says why.
#[test]
fn a_bound_out_of_range_is_refused() {
    for mib in [0, eventfull_gallery::SELF_PERF_BOUND_MIB_MAX + 1] {
        let (h, _) = page_of(&Settings {
            self_perf: true,
            self_perf_bound_mib: Some(mib),
            ..Settings::default()
        });
        assert!(!h.state().records_self_perf(), "{mib}: not recording");
        let e = h.state().self_perf_error().expect("why");
        assert!(e.contains("self_perf_bound_mib"), "{mib}: {e}");
    }
}
