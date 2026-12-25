//! Workloads: the bench's fixed parameters over `eventfull_datagen`, and loaders for real captures.

use std::time::Duration;

pub(crate) use eventfull_datagen::{Rng, Workload};
use eventfull_time::Ticks;

/// Bursty traffic, 1 ns ticks (seed 1); as spans with `spans`.
pub(crate) fn bursty(n: usize, spans: bool) -> Workload {
    if spans {
        eventfull_datagen::bursty_spans(n, 1)
    } else {
        eventfull_datagen::bursty(n, 1)
    }
}

/// Every 1 ms with ±300 ns jitter (seed 2).
pub(crate) fn jitter(n: usize) -> Workload {
    eventfull_datagen::periodic_jitter(n, 2, Ticks(1_000_000), Ticks(300))
}

/// Exactly every 1 ms with a gap after about every 100 000 events (seed 3).
pub(crate) fn exact_gaps(n: usize) -> Workload {
    eventfull_datagen::periodic_gaps(n, 3, Ticks(1_000_000), 100_000)
}

/// Frames at 60000/1001 fps, on the stream's 60 000 Hz time base (`own_clock`) or floored to 1 ns.
pub(crate) fn frames(n: usize, own_clock: bool) -> Workload {
    eventfull_datagen::frames(n, 60_000, 1001, if own_clock { 60_000 } else { 1_000_000_000 })
}

/// Poisson, 3 events per minute over 24 h (seed 4).
pub(crate) fn sparse() -> Workload {
    eventfull_datagen::sparse(4, 3.0, Duration::from_hours(24))
}

/// Back-to-back spans (seed 5).
pub(crate) fn spans_back_to_back(n: usize) -> Workload {
    eventfull_datagen::spans_back_to_back(n, 5)
}

/// Spans with gaps (seed 6).
pub(crate) fn spans_gaps(n: usize) -> Workload {
    eventfull_datagen::spans_gaps(n, 6)
}

/// Nested spans (seed 7).
pub(crate) fn spans_nested(n: usize) -> Workload {
    eventfull_datagen::spans_nested(n, 7)
}

/// One track of the many-tracks set: 100 events (seed 100 + `k`).
pub(crate) fn small_track(k: u64) -> Vec<i64> {
    eventfull_datagen::small_track(100, 100 + k).starts
}

pub(crate) fn load_i64(path: &str) -> std::io::Result<Vec<i64>> {
    let b = std::fs::read(path)?;
    Ok(b.as_chunks::<8>().0.iter().map(|c| i64::from_le_bytes(*c)).collect())
}

pub(crate) fn save_i64(path: &str, v: &[i64]) -> std::io::Result<()> {
    std::fs::write(path, v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>())
}

/// Parses `sec.usec` lines into microseconds; returns the values in file order.
pub(crate) fn parse_journal(path: &str) -> std::io::Result<Vec<i64>> {
    let text = std::fs::read_to_string(path)?;
    Ok(text
        .lines()
        .filter_map(|l| {
            let (s, u) = l.split_once('.')?;
            Some(s.parse::<i64>().ok()? * 1_000_000 + u.parse::<i64>().ok()?)
        })
        .collect())
}

/// Spins to absolute 1 ms deadlines for `span`; returns the moments seen, ns since start.
pub(crate) fn capture_timer(span: std::time::Duration) -> Vec<i64> {
    let t0 = std::time::Instant::now();
    let n = span.as_secs() * 1000;
    let mut out = Vec::with_capacity(n as usize);
    for i in 1..=n {
        let deadline = std::time::Duration::from_millis(i);
        let el = t0.elapsed();
        if let Some(wait) = deadline.checked_sub(el + std::time::Duration::from_micros(80))
            && !wait.is_zero()
        {
            std::thread::sleep(wait);
        }
        loop {
            let el = t0.elapsed();
            if el >= deadline {
                out.push(el.as_nanos() as i64);
                break;
            }
        }
    }
    out
}
