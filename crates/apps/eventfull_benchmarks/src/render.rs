//! Per-pixel counts and flags for one widget lane: one lower bound per column edge, against a walk over the
//! visible ordinals that adds a whole group (128 items) or node (2048 items) when it falls inside one pixel.

use crate::codec::Lin128;
use crate::data::{self, Rng, Workload};
use crate::track::Track;
use std::hint::black_box;
use std::time::{Duration, Instant};

const P: usize = 2000;
const G: usize = 128;
const NODE: usize = 2048;

struct Lane {
    tr: Track<Lin128>,
    flags: Vec<u32>,
    g_first: Vec<i64>,
    g_last: Vec<i64>,
    g_or: Vec<u32>,
    n_first: Vec<i64>,
    n_last: Vec<i64>,
    n_or: Vec<u32>,
}

fn lane(w: &Workload) -> Lane {
    let v = &w.starts;
    let mut r = Rng::new(11);
    let flags: Vec<u32> = (0..v.len())
        .map(|_| {
            if r.next_u64().is_multiple_of(100) {
                1 << (r.next_u64() % 8)
            } else {
                0
            }
        })
        .collect();
    let or = |c: &[u32]| c.iter().fold(0, |a, &f| a | f);
    Lane {
        tr: Track::build(v, 4096),
        g_first: v.chunks(G).map(|c| c[0]).collect(),
        g_last: v.chunks(G).map(|c| c[c.len() - 1]).collect(),
        g_or: flags.chunks(G).map(or).collect(),
        n_first: v.chunks(NODE).map(|c| c[0]).collect(),
        n_last: v.chunks(NODE).map(|c| c[c.len() - 1]).collect(),
        n_or: flags.chunks(NODE).map(or).collect(),
        flags,
    }
}

struct Out {
    count: Vec<u32>,
    flags: Vec<u32>,
    decoded: usize,
    skipped: usize,
}

/// Column of tick `t`: floor((t - t0) * P / span), the same in both methods.
#[inline(always)]
fn px(t: i64, t0: i64, span: i64) -> usize {
    ((t - t0) as u64 * P as u64 / span as u64) as usize
}

/// First tick of column k: the smallest t with px(t) >= k.
fn edge(k: usize, t0: i64, span: i64) -> i64 {
    t0 + ((k as i128 * span as i128 + P as i128 - 1) / P as i128) as i64
}

fn by_edges(r: &Lane, t0: i64, t1: i64) -> Out {
    let span = t1 - t0;
    let mut o = Out { count: vec![0; P], flags: vec![0; P], decoded: 0, skipped: 0 };
    let mut prev = r.tr.lower_bound(t0);
    for k in 0..P {
        let e = if k + 1 == P {
            r.tr.lower_bound(t1)
        } else {
            r.tr.lower_bound(edge(k + 1, t0, span))
        };
        o.count[k] = (e - prev) as u32;
        let mut i = prev;
        let mut acc = 0;
        while i < e {
            if i.is_multiple_of(G) && i + G <= e {
                acc |= r.g_or[i / G];
                i += G;
            } else {
                acc |= r.flags[i];
                i += 1;
            }
        }
        o.flags[k] = acc;
        prev = e;
    }
    o
}

fn walk(r: &Lane, t0: i64, t1: i64, nodes: bool) -> Out {
    let span = t1 - t0;
    let mut o = Out { count: vec![0; P], flags: vec![0; P], decoded: 0, skipped: 0 };
    let a = r.tr.lower_bound(t0);
    let b = r.tr.lower_bound(t1);
    let mut i = a;
    while i < b {
        if nodes && i.is_multiple_of(NODE) && i + NODE <= b {
            let n = i / NODE;
            let p = px(r.n_first[n], t0, span);
            if p == px(r.n_last[n], t0, span) {
                o.count[p] += NODE as u32;
                o.flags[p] |= r.n_or[n];
                o.skipped += 1;
                i += NODE;
                continue;
            }
        }
        if i.is_multiple_of(G) && i + G <= b {
            let g = i / G;
            let p = px(r.g_first[g], t0, span);
            if p == px(r.g_last[g], t0, span) {
                o.count[p] += G as u32;
                o.flags[p] |= r.g_or[g];
                o.skipped += 1;
                i += G;
                continue;
            }
        }
        let end = ((i / G + 1) * G).min(b);
        let mut k = i;
        let (count, flags) = (&mut o.count, &mut o.flags);
        r.tr.for_each(i, end, &mut |t| {
            let p = px(t, t0, span);
            count[p] += 1;
            flags[p] |= r.flags[k];
            k += 1;
        });
        o.decoded += end - i;
        i = end;
    }
    o
}

/// [walk] where a group spans a few pixels: each pixel edge inside it is found by bisecting the group (one load
/// per probe), and the flags of each part are ORed from the flags column, instead of decoding all 128 items.
fn hybrid(r: &Lane, t0: i64, t1: i64) -> Out {
    let span = t1 - t0;
    let mut o = Out { count: vec![0; P], flags: vec![0; P], decoded: 0, skipped: 0 };
    let a = r.tr.lower_bound(t0);
    let b = r.tr.lower_bound(t1);
    let mut i = a;
    while i < b {
        if i.is_multiple_of(NODE) && i + NODE <= b {
            let n = i / NODE;
            let p = px(r.n_first[n], t0, span);
            if p == px(r.n_last[n], t0, span) {
                o.count[p] += NODE as u32;
                o.flags[p] |= r.n_or[n];
                o.skipped += 1;
                i += NODE;
                continue;
            }
        }
        let end = ((i / G + 1) * G).min(b);
        let p0 = px(r.tr.get(i), t0, span);
        let p1 = px(r.tr.get(end - 1), t0, span);
        if p0 == p1 && i.is_multiple_of(G) && end == i + G {
            o.count[p0] += G as u32;
            o.flags[p0] |= r.g_or[i / G];
            o.skipped += 1;
        } else if p1 - p0 <= 8 {
            // a few edges: bisect each, then count and OR the parts
            let mut lo = i;
            for k in p0..=p1 {
                let hi = if k == p1 {
                    end
                } else {
                    let e = edge(k + 1, t0, span);
                    let (mut l, mut h) = (lo, end);
                    while l < h {
                        let m = usize::midpoint(l, h);
                        if r.tr.get(m) < e { l = m + 1 } else { h = m }
                    }
                    l
                };
                o.count[k] += (hi - lo) as u32;
                o.flags[k] |= r.flags[lo..hi].iter().fold(0, |acc, &f| acc | f);
                lo = hi;
            }
            o.skipped += 1;
        } else {
            let mut k = i;
            let (count, flags) = (&mut o.count, &mut o.flags);
            r.tr.for_each(i, end, &mut |t| {
                let p = px(t, t0, span);
                count[p] += 1;
                flags[p] |= r.flags[k];
                k += 1;
            });
            o.decoded += end - i;
        }
        i = end;
    }
    o
}

/// The best of five runs of `f`.
fn best_of(mut f: impl FnMut() -> u64) -> Duration {
    let mut best = Duration::MAX;
    for _ in 0..5 {
        let t = Instant::now();
        black_box(f());
        best = best.min(t.elapsed());
    }
    best
}

pub(crate) fn run() {
    println!("render: {P} columns, counts and flags OR per column (1 % of items flagged), chunk 4096");
    println!("  edges: one lower bound per column edge, flags from a per-group OR; walk: groups of 128 added whole");
    println!("  when inside one pixel, else decoded; walk+nodes: also nodes of 2048");
    for w in [
        data::bursty(10_000_000, false),
        data::jitter(10_000_000),
        data::spans_back_to_back(10_000_000),
    ] {
        let r = lane(&w);
        let v = &w.starts;
        let n = v.len();
        println!("  == {} ({n} items)", w.name);
        for (label, a, b) in [
            ("all", 0, n - 1),
            ("10%", n / 2, n / 2 + n / 10),
            ("1%", n / 2, n / 2 + n / 100),
            ("0.1%", n / 2, n / 2 + n / 1000),
            ("0.01%", n / 2, n / 2 + n / 10_000),
        ] {
            let (t0, t1) = (v[a], v[b] + 1);
            let e = by_edges(&r, t0, t1);
            let g = walk(&r, t0, t1, false);
            let nodes = walk(&r, t0, t1, true);
            let hy = hybrid(&r, t0, t1);
            assert_eq!(e.count, hy.count, "{label} counts edges vs hybrid");
            assert_eq!(e.flags, hy.flags, "{label} flags hybrid");
            assert_eq!(e.count, g.count, "{label} counts edges vs walk");
            assert_eq!(e.count, nodes.count, "{label} counts edges vs nodes");
            assert_eq!(e.flags, nodes.flags, "{label} flags");
            let te = best_of(|| by_edges(&r, t0, t1).count.iter().map(|&c| c as u64).sum()).as_secs_f64() * 1e6;
            let tg = best_of(|| walk(&r, t0, t1, false).count.iter().map(|&c| c as u64).sum()).as_secs_f64() * 1e6;
            let tn = best_of(|| walk(&r, t0, t1, true).count.iter().map(|&c| c as u64).sum()).as_secs_f64() * 1e6;
            let th = best_of(|| hybrid(&r, t0, t1).count.iter().map(|&c| c as u64).sum()).as_secs_f64() * 1e6;
            println!(
                "    {label:>6} ({:>8} visible): edges {te:>7.1} us | walk {tg:>7.1} us ({} decoded, {} groups whole) | walk+nodes {tn:>7.1} us ({} decoded, {} whole) | hybrid {th:>7.1} us ({} decoded)",
                b - a,
                g.decoded,
                g.skipped,
                nodes.decoded,
                nodes.skipped,
                hy.decoded
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_methods_agree_at_every_zoom() {
        for w in [data::bursty(50_000, false), data::jitter(50_000)] {
            let r = lane(&w);
            let v = &w.starts;
            let n = v.len();
            for (a, b) in [(0, n - 1), (n / 2, n / 2 + n / 10), (n / 2, n / 2 + 500)] {
                let (t0, t1) = (v[a], v[b] + 1);
                let e = by_edges(&r, t0, t1);
                for o in [walk(&r, t0, t1, false), walk(&r, t0, t1, true), hybrid(&r, t0, t1)] {
                    assert_eq!(e.count, o.count, "{} counts {a}..{b}", w.name);
                    assert_eq!(e.flags, o.flags, "{} flags {a}..{b}", w.name);
                }
            }
        }
    }
}
