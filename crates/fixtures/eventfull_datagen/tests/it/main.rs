//! Every generator: deterministic per seed, sorted starts, ends never before their start, stated count.

use std::time::Duration;

use eventfull_datagen::*;
use eventfull_time::{FloatSecs, Ticks};

fn all(seed: u64) -> Vec<Workload> {
    vec![
        bursty(20_000, seed),
        bursty_spans(20_000, seed),
        periodic_jitter(20_000, seed, Ticks(1_000_000), Ticks(300)),
        periodic_gaps(20_000, seed, Ticks(1_000_000), 1000),
        frames(20_000, 60_000, 1001, 1_000_000_000),
        frames(20_000, 60_000, 1001, 60_000),
        sparse(seed, 3.0, Duration::from_hours(2)),
        spans_back_to_back(20_000, seed),
        spans_gaps(20_000, seed),
        spans_nested(20_000, seed),
        small_track(100, seed),
    ]
}

#[test]
fn same_seed_same_ticks() {
    for (a, b) in all(7).iter().zip(all(7)) {
        assert_eq!(a.starts, b.starts, "{}", a.name);
        assert_eq!(a.ends, b.ends, "{}", a.name);
    }
}

#[test]
fn other_seed_other_ticks() {
    for (a, b) in all(7).iter().zip(all(8)) {
        if a.name != "frames" {
            assert_ne!(a.starts, b.starts, "{}", a.name);
        }
    }
}

#[test]
fn starts_sorted_and_ends_after_starts() {
    for w in all(1) {
        assert!(!w.starts.is_empty(), "{}", w.name);
        assert!(w.starts.is_sorted(), "{} starts not sorted", w.name);
        if let Some(e) = &w.ends {
            assert_eq!(e.len(), w.starts.len(), "{}", w.name);
            assert!(w.starts.iter().zip(e).all(|(s, e)| e >= s), "{} end before start", w.name);
        }
    }
}

#[test]
fn counts_as_asked() {
    for w in all(1) {
        match w.name {
            "sparse" => assert!((300..420).contains(&w.starts.len()), "sparse: {}", w.starts.len()),
            "small-track" => assert_eq!(w.starts.len(), 100),
            _ => assert_eq!(w.starts.len(), 20_000, "{}", w.name),
        }
    }
}

#[test]
fn back_to_back_ends_are_next_starts() {
    let w = spans_back_to_back(1000, 3);
    let e = w.ends.expect("spans have ends");
    assert!(w.starts.iter().skip(1).zip(&e).all(|(s, e)| s == e));
}

#[test]
fn frames_on_their_own_time_base_are_exact() {
    let w = frames(1000, 60_000, 1001, 60_000);
    assert!(w.starts.windows(2).all(|p| matches!(p, [a, b] if b - a == 1001)));
}

#[test]
fn jitter_stays_within_bounds() {
    let w = periodic_jitter(10_000, 5, Ticks(1_000_000), Ticks(300));
    assert!(w.starts.iter().zip(0i64..).all(|(&s, i)| (s - i * 1_000_000).abs() <= 300));
}

/// Frame 2's CAN run, about 84 000 frames: sorted, the same per seed, its count pinned, 4 errors and the heartbeat in the idle stretch.
#[test]
fn can_traffic_of_frame_2() {
    use eventfull_datagen::can::{Fault, HEARTBEAT_ID, traffic};
    let v = traffic(2);
    assert_eq!(v, traffic(2));
    assert!(v.is_sorted_by_key(|f| f.start));
    assert!(v.iter().all(|f| f.end > f.start && f.data.len() <= 8));
    let errors = v.iter().filter(|f| matches!(f.fault, Fault::Crc { .. } | Fault::Form)).count();
    assert_eq!(errors, 4);
    let idle: Vec<_> = v.iter().filter(|f| f.start > 41_000_000_000 && f.start < 74_000_000_000).collect();
    assert_eq!(idle.len(), 33);
    assert!(idle.iter().all(|f| f.id == HEARTBEAT_ID));
    assert_eq!(v.len(), 83_671);
}

/// A busy bus streamed: the same per seed, sorted across its stretches, errors near their share.
#[test]
fn can_busy_streams_in_order() {
    use eventfull_datagen::can::{Fault, busy};
    let take = |seed| busy(seed, FloatSecs::of(0.002), 12.0, 0.001).take(200_000).collect::<Vec<_>>();
    let v = take(5);
    assert_eq!(v, take(5));
    assert!(v.is_sorted_by_key(|f| f.start), "starts in order across stretches");
    assert!(v.last().is_some_and(|f| f.start > 20_000_000_000), "more than two stretches");
    let errors = v.iter().filter(|f| matches!(f.fault, Fault::Crc { .. })).count();
    assert!((150..250).contains(&errors), "{errors} errors of 200 000 at 0.1 %");
}

/// Frame 4's phase currents: two stretches around the restart, any block of a long run equal to the same samples made whole.
#[test]
fn phase_currents_stream_and_restart() {
    use eventfull_datagen::series::{PHASE_CHANNELS, frame4_phase, phase_currents};
    let s = frame4_phase(4);
    assert_eq!(s.len(), 2);
    assert_eq!(s.iter().map(|x| x.counts.len() / PHASE_CHANNELS).collect::<Vec<_>>(), [513_600, 388_800]);
    let peak = |v: &[i16]| v.iter().map(|c| c.unsigned_abs()).max().unwrap_or(0);
    let first = &s.first().expect("a stretch").counts;
    let rest = first.get(..48_000 * PHASE_CHANNELS).expect("1 s");
    let step = first.get(48_000 * 3 * PHASE_CHANNELS..48_000 * 33 / 10 * PHASE_CHANNELS).expect("a load step");
    assert!((4_500..5_000).contains(&peak(rest)), "{}", peak(rest));
    assert!((11_000..11_500).contains(&peak(step)), "{}", peak(step));
    let (mut whole, mut parts) = (Vec::new(), Vec::new());
    phase_currents(4, 1_000, 3_000, &mut whole);
    phase_currents(4, 1_000, 1_234, &mut parts);
    phase_currents(4, 2_234, 1_766, &mut parts);
    assert_eq!(whole, parts);
}
