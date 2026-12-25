//! A single-pass kernel for the level-0 summary nodes of a series, against ww_tape's `SeriesSummaries::push`.
//!
//! A prototype for ww_tape (time-storage.md, *Ingest path of a high-rate series*): the writer keeps cheap summaries of
//! the samples while they are in cache, and at 500 MB/s of complex i16 that must cost a small part of one core. The
//! kernel here takes one node of interleaved complex i16 frames (one channel) and gives every statistic of
//! `SeriesStats::all`: per component min, max, sum and sum of squares, the clipped count, and the mean and max of
//! `I² + Q²`, in one pass with no branch per sample. Integer sums stay exact: values sum in i32 over a block of
//! [BLOCK_FRAMES] frames, squares (under 2^30) in i64, and the block's sums go to the node's i64 totals; a power is at
//! most 2^31, a u32.
//!
//! What it measures: GB/s of sample bytes through the kernel alone and through ww_tape's `SeriesSummaries::push` on
//! the same data, nodes of 1024 frames. Measured on build-1 (Genoa, load 1.3, 16 Nov 2026): the kernel 3.1 GB/s in the
//! default x86-64 build and 9.9 GB/s with `-C target-cpu=x86-64-v3` (AVX2), ww_tape's push 0.48 and 0.67 GB/s.

use std::hint::black_box;
use std::time::{Duration, Instant};

use exact_units::{Magnitude, Ratio64};
use ww_tape::{Element, SampleShape, SeriesGrid};
use ww_tape_summary::{SeriesStart, SeriesStats, SeriesSummaries, SeriesSummarySpec};

/// Frames a block sums in narrow lanes before the block's sums go to the node totals.
const BLOCK_FRAMES: usize = 64;

/// The statistics of one node of complex i16 frames, one channel: index 0 is I, 1 is Q.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct CI16Node {
    pub(crate) min: [i16; 2],
    pub(crate) max: [i16; 2],
    pub(crate) sum: [i64; 2],
    pub(crate) sum_sq: [i64; 2],
    /// Frames with a component at or past `lo` or `hi`.
    pub(crate) clipped: u64,
    /// The sum of `I² + Q²` over the node, exact.
    pub(crate) power_sum: i64,
    pub(crate) power_max: u32,
}

/// The statistics of `xs` (interleaved I, Q; whole frames), a component clipped at or below `lo` or at or above `hi`.
///
/// One pass: each block of [BLOCK_FRAMES] frames keeps its lanes in registers the compiler vectorises (i16 min and max,
/// i32 sums, i64 squares), then adds them to the node's totals.
pub(crate) fn ci16_node(xs: &[i16], lo: i16, hi: i16) -> CI16Node {
    debug_assert!(xs.len().is_multiple_of(2), "whole frames");
    let mut n = CI16Node { min: [i16::MAX; 2], max: [i16::MIN; 2], ..CI16Node::default() };
    let (blocks, rest) = xs.as_chunks::<{ 2 * BLOCK_FRAMES }>();
    for b in blocks {
        block(b, lo, hi, &mut n);
    }
    block(rest, lo, hi, &mut n);
    n
}

#[inline(always)]
fn block(b: &[i16], lo: i16, hi: i16, n: &mut CI16Node) {
    let (mut mn_i, mut mn_q, mut mx_i, mut mx_q) = (i16::MAX, i16::MAX, i16::MIN, i16::MIN);
    // BLOCK_FRAMES · 2^15 fits an i32
    let (mut s_i, mut s_q) = (0i32, 0i32);
    let (mut q_i, mut q_q) = (0i64, 0i64);
    let mut pmax = 0u32;
    let mut clipped = 0u32;
    for &[i, q] in b.as_chunks::<2>().0 {
        mn_i = mn_i.min(i);
        mx_i = mx_i.max(i);
        mn_q = mn_q.min(q);
        mx_q = mx_q.max(q);
        s_i += i32::from(i);
        s_q += i32::from(q);
        let (ii, qq) = (i32::from(i) * i32::from(i), i32::from(q) * i32::from(q));
        q_i += i64::from(ii);
        q_q += i64::from(qq);
        // at most 2^31: (-2^15)² twice
        let p = (ii as u32) + (qq as u32);
        pmax = pmax.max(p);
        clipped += u32::from((i <= lo) || (i >= hi) || (q <= lo) || (q >= hi));
    }
    n.min = [n.min[0].min(mn_i), n.min[1].min(mn_q)];
    n.max = [n.max[0].max(mx_i), n.max[1].max(mx_q)];
    n.sum[0] += i64::from(s_i);
    n.sum[1] += i64::from(s_q);
    n.sum_sq[0] += q_i;
    n.sum_sq[1] += q_q;
    n.power_sum += q_i + q_q;
    n.power_max = n.power_max.max(pmax);
    n.clipped += u64::from(clipped);
}

/// The same statistics, one sample at a time: the model the kernel is checked against.
#[cfg(test)]
fn ci16_node_naive(xs: &[i16], lo: i16, hi: i16) -> CI16Node {
    let mut n = CI16Node { min: [i16::MAX; 2], max: [i16::MIN; 2], ..CI16Node::default() };
    let mut pmax = 0u32;
    for f in xs.as_chunks::<2>().0 {
        for (c, &v) in f.iter().enumerate() {
            n.min[c] = n.min[c].min(v);
            n.max[c] = n.max[c].max(v);
            n.sum[c] += i64::from(v);
            n.sum_sq[c] += i64::from(v) * i64::from(v);
        }
        let p = i64::from(f[0]) * i64::from(f[0]) + i64::from(f[1]) * i64::from(f[1]);
        n.power_sum += p;
        pmax = pmax.max(p as u32);
        if f.iter().any(|&v| v <= lo || v >= hi) {
            n.clipped += 1;
        }
    }
    n.power_max = pmax;
    n
}

fn noise(n: usize) -> Vec<i16> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 48) as i16
        })
        .collect()
}

/// GB/s of `bytes` in `took`.
fn gbs(bytes: usize, took: Duration) -> f64 {
    bytes as f64 / took.as_secs_f64() / 1e9
}

pub(crate) fn run() {
    const NODE_FRAMES: usize = 1024;
    // 64 MiB of samples, more than the caches: the rate a seal of fresh chunks sees is between this and the in-cache one
    let xs = noise(32 << 20);
    let bytes = xs.len() * 2;
    println!("== summaries of complex i16, one channel, nodes of {NODE_FRAMES} frames, {} MiB", bytes >> 20);
    for (name, data) in [("in L2 (1 MiB, 64 passes)", &xs[..512 << 10]), ("streaming (64 MiB)", &xs[..])] {
        let reps = (bytes / (data.len() * 2)).max(1);
        let mut best = Duration::MAX;
        for _ in 0..3 {
            let t = Instant::now();
            for _ in 0..reps {
                for node in data.chunks(2 * NODE_FRAMES) {
                    black_box(ci16_node(black_box(node), i16::MIN, i16::MAX));
                }
            }
            best = best.min(t.elapsed());
        }
        println!("kernel  {name:<26} {:6.2} GB/s", gbs(data.len() * 2 * reps, best));
        let spec = SeriesSummarySpec {
            base_shift: 10,
            stats: SeriesStats::all(ww_tape::ElementDesc::of(Element::ComplexI16)),
            clip: None,
        };
        let mut best = Duration::MAX;
        for _ in 0..3 {
            let start = SeriesStart {
                track_id: ww_tape::TrackId::new(1),
                track_number: ww_tape::TrackNum::MIN,
                shape: SampleShape::scalar(ww_tape::ElementDesc::of(Element::ComplexI16)),
                first_item: ww_tape::ItemNum::ZERO,
                grid: SeriesGrid::start(0, 0, Magnitude::ONE),
                period: Ratio64::ONE,
                tile: ww_tape::TileCoords::NONE,
                tile_cells: 1,
            };
            let mut s = SeriesSummaries::<i16>::new(start, spec).expect("a valid spec");
            let t = Instant::now();
            for _ in 0..reps {
                s.push(black_box(data), 0).expect("whole frames");
                black_box(s.take_blocks());
            }
            best = best.min(t.elapsed());
        }
        println!("ww_tape {name:<26} {:6.2} GB/s", gbs(data.len() * 2 * reps, best));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_matches_the_naive_model() {
        let xs = noise(2 * 3000 + 2 * 37);
        for len in [0, 2, 2 * 63, 2 * 64, 2 * 65, 2 * 1024, xs.len()] {
            for (lo, hi) in [(i16::MIN, i16::MAX), (-1000, 1000)] {
                assert_eq!(
                    ci16_node(&xs[..len], lo, hi),
                    ci16_node_naive(&xs[..len], lo, hi),
                    "{len} frames/2, clip {lo}..{hi}"
                );
            }
        }
        // the extremes: a power of 2^31 and every sample clipped
        let edge = [i16::MIN, i16::MIN, i16::MAX, i16::MIN, 0, i16::MAX];
        assert_eq!(ci16_node(&edge, i16::MIN, i16::MAX), ci16_node_naive(&edge, i16::MIN, i16::MAX));
    }
}
