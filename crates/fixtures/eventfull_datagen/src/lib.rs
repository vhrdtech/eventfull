//! Seeded synthetic event workloads for tests, UI demos and benches; sampled signals in [series], power spectra in
//! [spectrum], video frames in [video], a robot's pose driving a figure-eight in [pose]. A type and its API bundle in
//! [bundled], a later revision of it in [revised], one whose fields the producer names in [named].
//!
//! Each generator returns a [Workload]: non-decreasing start ticks and, for spans, end ticks. The same arguments
//! always give the same ticks. Ticks are on a 1 ns clock unless a generator says otherwise.
//!
//! ```
//! let w = eventfull_datagen::bursty(100_000, 1);
//! assert_eq!(w.starts.len(), 100_000);
//! assert!(w.starts.is_sorted());
//! ```

use core::time::Duration;

use eventfull_time::Ticks;

pub mod attitude;
pub mod bundled;
pub mod can;
pub mod named;
pub mod pose;
pub mod revised;
pub mod series;
pub mod spectrum;
pub mod video;

/// A small seeded pseudo-random generator (splitmix64), so workloads need no dependency and never change
/// between versions of one.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    /// A generator starting from `seed`.
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform in `lo..=hi`.
    ///
    /// # Panics
    ///
    /// When `hi < lo`.
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        assert!(hi >= lo, "empty range {lo}..={hi}");
        let width = hi.abs_diff(lo).wrapping_add(1);
        if width == 0 {
            return self.next_u64().cast_signed();
        }
        lo.wrapping_add((self.next_u64() % width).cast_signed())
    }

    /// Log-uniform in `[lo, hi)`, truncated to an integer: as many values per decade.
    pub fn log_uniform(&mut self, lo: f64, hi: f64) -> i64 {
        libm::exp(libm::log(lo) + self.unit() * (libm::log(hi) - libm::log(lo))) as i64
    }

    /// A power law of density exponent `alpha` above `lo`: `p(x)` proportional to `x^-alpha` for `x >= lo`, by the
    /// inverse of its distribution. The sizes of crackling noise follow one.
    ///
    /// # Panics
    ///
    /// When `alpha <= 1` (no such distribution) or `lo <= 0`.
    pub fn power_law(&mut self, lo: f64, alpha: f64) -> f64 {
        assert!(alpha > 1.0, "a power law's exponent above 1, not {alpha}");
        assert!(lo > 0.0, "a power law's lower bound above 0, not {lo}");
        lo * libm::pow(1.0 - self.unit(), -1.0 / (alpha - 1.0))
    }

    /// Exponential with the given mean, truncated to an integer (Poisson process gaps).
    pub fn exponential(&mut self, mean: f64) -> i64 {
        (-libm::log(1.0 - self.unit()) * mean) as i64
    }
}

/// Start ticks (non-decreasing) and, for spans, end ticks of one generated track.
#[derive(Clone, Debug)]
pub struct Workload {
    /// Short name of the generator.
    pub name: &'static str,
    /// What was generated, with its parameters.
    pub source: String,
    /// Start ticks, non-decreasing.
    pub starts: Vec<i64>,
    /// End ticks for spans, one per start and never before it; `None` for instants.
    pub ends: Option<Vec<i64>>,
}

/// Ticks of the 1 ns clock per microsecond and per millisecond.
const NS_PER_US: i64 = 1_000;
const NS_PER_MS: i64 = 1_000_000;

/// Bursty protocol traffic: bursts of exponential length (mean 32), packets 1..20 µs apart inside a burst
/// (uniform), bursts 1 ms..2 s apart (log-uniform).
pub fn bursty(n: usize, seed: u64) -> Workload {
    bursty_impl(n, seed, false)
}

/// [bursty] as spans: each packet lasts from 0.5 µs up to the next packet's start.
pub fn bursty_spans(n: usize, seed: u64) -> Workload {
    bursty_impl(n, seed, true)
}

fn bursty_impl(n: usize, seed: u64, spans: bool) -> Workload {
    let mut r = Rng::new(seed);
    let mut s = Vec::with_capacity(n);
    let mut e = Vec::with_capacity(if spans { n } else { 0 });
    let mut t = 0i64;
    while s.len() < n {
        let burst = 1 + r.exponential(31.0) as usize;
        for _ in 0..burst.min(n - s.len()) {
            let gap = r.range(NS_PER_US, 20 * NS_PER_US);
            s.push(t);
            if spans {
                e.push(t + r.range(500, gap));
            }
            t += gap;
        }
        t += r.log_uniform(NS_PER_MS as f64, 2e9);
    }
    Workload {
        name: if spans { "bursty-spans" } else { "bursty" },
        source: format!("{n} events, seed {seed}, bursts mean 32, 1-20 us apart inside, 1 ms-2 s between"),
        starts: s,
        ends: spans.then_some(e),
    }
}

/// Nearly periodic events: every `period` with uniform jitter of `±jitter`.
///
/// # Panics
///
/// When `jitter` is not below half the period, since starts would then not be sorted.
pub fn periodic_jitter(n: usize, seed: u64, period: Ticks, jitter: Ticks) -> Workload {
    let (period, jitter) = (period.0, jitter.0);
    assert!(jitter >= 0, "jitter {jitter} must not be negative");
    assert!(2 * jitter < period, "jitter {jitter} must be below half the period {period}");
    let mut r = Rng::new(seed);
    let starts = (0..i64::try_from(n).expect("a count of items fits i64"))
        .map(|i| i * period + r.range(-jitter, jitter))
        .collect();
    Workload {
        name: "periodic-jitter",
        source: format!("{n} events, seed {seed}, every {period} +-{jitter} ticks"),
        starts,
        ends: None,
    }
}

/// Exactly periodic events with rare gaps: every `period`, with 1..10 events missing after about every `gap_every`
/// events.
pub fn periodic_gaps(n: usize, seed: u64, period: Ticks, gap_every: u64) -> Workload {
    let period = period.0;
    let mut r = Rng::new(seed);
    let mut starts = Vec::with_capacity(n);
    let mut k = 0i64;
    while starts.len() < n {
        starts.push(k * period);
        k += 1;
        if gap_every > 0 && r.next_u64().is_multiple_of(gap_every) {
            k += r.range(1, 10);
        }
    }
    Workload {
        name: "periodic-gaps",
        source: format!("{n} events, seed {seed}, every {period} ticks, a gap every ~{gap_every}"),
        starts,
        ends: None,
    }
}

/// Video frames at `num/den` frames per second: on the stream's own time base (`ticks_per_second = num`, a
/// period of `den` ticks) they are exact; on a faster clock the times are floored.
///
/// # Panics
///
/// When `num` or `den` is 0.
pub fn frames(n: usize, num: u64, den: u64, ticks_per_second: u64) -> Workload {
    assert!(num > 0, "frame rate {num}/{den} must be positive");
    assert!(den > 0, "frame rate {num}/{den} must have a positive denominator");
    let starts = (0..n as u64)
        .map(|i| (i as u128 * den as u128 * ticks_per_second as u128 / num as u128) as i64)
        .collect();
    Workload {
        name: "frames",
        source: format!("{n} frames at {num}/{den} fps on a {ticks_per_second} Hz clock"),
        starts,
        ends: None,
    }
}

/// Sparse events: a Poisson process with `per_minute` events per minute over `span`, whole hours in its description.
pub fn sparse(seed: u64, per_minute: f64, span: Duration) -> Workload {
    let mut r = Rng::new(seed);
    let end = i64::try_from(span.as_nanos()).unwrap_or(i64::MAX);
    let hours = span.as_secs() / 3600;
    let mean = 60e9 / per_minute;
    let mut starts = vec![];
    let mut t = 0;
    while t < end {
        starts.push(t);
        t += r.exponential(mean).max(1);
    }
    Workload {
        name: "sparse",
        source: format!("{} events, seed {seed}, Poisson {per_minute}/min over {hours} h", starts.len()),
        starts,
        ends: None,
    }
}

/// Spans back to back: durations 1 µs..1 ms (log-uniform), each ending where the next starts.
pub fn spans_back_to_back(n: usize, seed: u64) -> Workload {
    let mut r = Rng::new(seed);
    let mut edges = Vec::with_capacity(n + 1);
    let mut t = 0;
    for _ in 0..=n {
        edges.push(t);
        t += r.log_uniform(1e3, 1e6);
    }
    let ends = edges.iter().skip(1).copied().collect();
    edges.truncate(n);
    Workload {
        name: "spans-back-to-back",
        source: format!("{n} spans, seed {seed}, 1 us-1 ms log-uniform, end = next start"),
        starts: edges,
        ends: Some(ends),
    }
}

/// Spans with gaps: durations 1 µs..1 ms and gaps 1 µs..10 ms, both log-uniform.
pub fn spans_gaps(n: usize, seed: u64) -> Workload {
    let mut r = Rng::new(seed);
    let mut s = Vec::with_capacity(n);
    let mut e = Vec::with_capacity(n);
    let mut t = 0;
    for _ in 0..n {
        let d = r.log_uniform(1e3, 1e6);
        s.push(t);
        e.push(t + d);
        t += d + r.log_uniform(1e3, 1e7);
    }
    Workload {
        name: "spans-gaps",
        source: format!("{n} spans, seed {seed}, 1 us-1 ms long, 1 us-10 ms gaps"),
        starts: s,
        ends: Some(e),
    }
}

fn nest(r: &mut Rng, span: (i64, i64), depth: u32, s: &mut Vec<i64>, e: &mut Vec<i64>) {
    let (t0, t1) = span;
    s.push(t0);
    e.push(t1);
    if depth == 0 {
        return;
    }
    let k = r.range(2, 10);
    let w = (t1 - t0) / k;
    for c in 0..k {
        let a = t0 + c * w + r.range(0, w / 8);
        let b = t0 + (c + 1) * w - r.range(0, w / 8);
        nest(r, (a, b), depth - 1, s, e);
    }
}

/// Nested spans in start order: a top span of 10..100 ms with three levels below it, 2..10 children per span;
/// top spans are 1..10 ms apart.
pub fn spans_nested(n: usize, seed: u64) -> Workload {
    let mut r = Rng::new(seed);
    let mut s = Vec::with_capacity(n + 2000);
    let mut e = Vec::with_capacity(n + 2000);
    let mut t = 0;
    while s.len() < n {
        let d = r.log_uniform(1e7, 1e8);
        nest(&mut r, (t, t + d), 3, &mut s, &mut e);
        t += d + r.log_uniform(1e6, 1e7);
    }
    s.truncate(n);
    e.truncate(n);
    Workload {
        name: "spans-nested",
        source: format!("{n} spans, seed {seed}, depth 4, top 10-100 ms, 2-10 children"),
        starts: s,
        ends: Some(e),
    }
}

/// A track of `n` events with gaps of 1 µs..1 s (log-uniform), starting at a random tick below 2^40: one of the
/// "many tracks with few events" set.
pub fn small_track(n: usize, seed: u64) -> Workload {
    let mut r = Rng::new(seed);
    let mut t = r.range(0, 1 << 40);
    let starts = (0..n)
        .map(|_| {
            let x = t;
            t += r.log_uniform(1e3, 1e9);
            x
        })
        .collect();
    Workload {
        name: "small-track",
        source: format!("{n} events, seed {seed}, gaps 1 us-1 s log-uniform"),
        starts,
        ends: None,
    }
}

/// Overlapping spans with a key each (TL-199): what [spans_keyed] gives.
#[derive(Clone, Debug)]
pub struct KeyedSpans {
    /// The spans, in start order.
    pub work: Workload,
    /// Each span's key, 0 to the keys asked for.
    pub keys: Vec<u32>,
}

/// Pieces of a screen that come and go, `keys` keys, as spans.
///
/// Each key is present for 0.5..20 s, then away for 0.2..8 s (both log-uniform), first coming within 5 s. A key's
/// spans never overlap each other; about 70 % of the keys last at any moment, so spans overlap by dozens with 24 keys
/// or more.
///
/// # Panics
///
/// When `keys` is 0.
pub fn spans_keyed(n: usize, seed: u64, keys: u32) -> KeyedSpans {
    assert!(keys > 0, "spans need at least one key");
    let mut r = Rng::new(seed);
    let mut next: Vec<i64> = (0..keys).map(|_| r.range(0, 5_000 * NS_PER_MS)).collect();
    let mut s = Vec::with_capacity(n);
    let mut e = Vec::with_capacity(n);
    let mut k = Vec::with_capacity(n);
    while s.len() < n {
        let (key, &t) = next.iter().enumerate().min_by_key(|&(_, t)| *t).expect("at least one key");
        let d = r.log_uniform(5e8, 2e10);
        s.push(t);
        e.push(t + d);
        k.push(u32::try_from(key).expect("a key below keys"));
        if let Some(t) = next.get_mut(key) {
            *t += d + r.log_uniform(2e8, 8e9);
        }
    }
    KeyedSpans {
        work: Workload {
            name: "spans-keyed",
            source: format!("{n} spans, seed {seed}, {keys} keys, present 0.5-20 s, away 0.2-8 s"),
            starts: s,
            ends: Some(e),
        },
        keys: k,
    }
}
