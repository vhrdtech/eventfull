//! Every generator: deterministic per seed, sorted starts, ends never before their start, stated count.

use eventfull_datagen::*;

fn all(seed: u64) -> Vec<Workload> {
    vec![
        bursty(20_000, seed),
        bursty_spans(20_000, seed),
        periodic_jitter(20_000, seed, 1_000_000, 300),
        periodic_gaps(20_000, seed, 1_000_000, 1000),
        frames(20_000, 60_000, 1001, 1_000_000_000),
        frames(20_000, 60_000, 1001, 60_000),
        sparse(seed, 3.0, 2),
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
    let w = periodic_jitter(10_000, 5, 1_000_000, 300);
    assert!(w.starts.iter().zip(0i64..).all(|(&s, i)| (s - i * 1_000_000).abs() <= 300));
}
