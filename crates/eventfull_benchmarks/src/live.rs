//! Live append with a reorder window and a reader beside the writer.
//!
//! The open chunk is a sorted `Vec<i64>`: an item arriving out of order moves back by insertion. When it holds a
//! chunk plus the window, the oldest chunk's items are final: they are encoded outside the lock and swapped in.

use crate::codec::{Codec, Lin128};
use crate::data::{self, Rng};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

struct Shared {
    sealed: Vec<Arc<Lin128>>,
    firsts: Vec<i64>,
    open: Vec<i64>,
}

const CHUNK: usize = 4096;

/// The shared state's guard; a lock a panic poisoned panics again.
fn held(sh: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    sh.lock().unwrap_or_else(|p| panic!("a panic poisoned the shared state: {p}"))
}

fn lower_bound(s: &Shared, t: i64) -> usize {
    let idx = s.firsts.partition_point(|&f| f < t);
    let sealed = s.sealed.len() * CHUNK;
    if idx < s.firsts.len() || s.open.first().is_none_or(|&o| o >= t) {
        if idx == 0 {
            return 0;
        }
        return (idx - 1) * CHUNK + s.sealed[idx - 1].lower_bound(t);
    }
    sealed + s.open.partition_point(|&x| x < t)
}

#[derive(Clone, Copy, PartialEq)]
enum Reader {
    None,
    /// A widget frame (2001 lower bounds, one lock each) every 16 ms.
    Frame,
    /// Lower bounds back to back.
    Hammer,
}

/// Appends `arrivals`; with `lat` the latency of every append goes into it (two clock reads each).
fn writer(arrivals: &[i64], window: usize, sh: &Mutex<Shared>, mut lat: Option<&mut Vec<u32>>) -> (f64, usize) {
    let t = Instant::now();
    let mut late = 0;
    let mut newest_sealed = i64::MIN;
    for &x in arrivals {
        if x < newest_sealed {
            late += 1;
            continue;
        }
        let t1 = lat.as_ref().map(|_| Instant::now());
        let mut g = held(sh);
        let open = &mut g.open;
        let mut i = open.len();
        open.push(x);
        while i > 0 && open[i - 1] > x {
            open.swap(i - 1, i);
            i -= 1;
        }
        let ready = open.len() >= CHUNK + window;
        drop(g);
        if ready {
            let items: Vec<i64> = held(sh).open[..CHUNK].to_vec();
            let c = Arc::new(Lin128::encode(&items));
            let mut g = held(sh);
            g.sealed.push(c);
            g.firsts.push(items[0]);
            g.open.drain(..CHUNK);
            newest_sealed = items[CHUNK - 1];
        }
        if let (Some(l), Some(t1)) = (lat.as_mut(), t1) {
            l.push(t1.elapsed().as_nanos().min(u32::MAX as u128) as u32);
        }
    }
    (t.elapsed().as_nanos() as f64 / arrivals.len() as f64, late)
}

pub(crate) fn run(window: usize) {
    let base = data::bursty(10_000_000, false).starts;
    let mut arr = base.clone();
    let mut r = Rng::new(21);
    let mut displaced = 0;
    for i in 16..arr.len() {
        if r.next_u64().is_multiple_of(100) {
            let k = r.range(1, 16) as usize;
            arr[i - k..=i].rotate_right(1);
            displaced += 1;
        }
    }
    println!("live: bursty 10M, {displaced} arrivals displaced 1..16 back, reorder window {window} items, chunk {CHUNK}");
    for (mode, timed) in [
        (Reader::None, false),
        (Reader::None, true),
        (Reader::Frame, false),
        (Reader::Hammer, false),
    ] {
        let sh = Arc::new(Mutex::new(Shared { sealed: vec![], firsts: vec![], open: vec![] }));
        let stop = Arc::new(AtomicBool::new(false));
        let reads = Arc::new(AtomicU64::new(0));
        let frame_ns = Arc::new(AtomicU64::new(0));
        let reader = (mode != Reader::None).then(|| {
            let (sh, stop, reads, frame_ns) = (sh.clone(), stop.clone(), reads.clone(), frame_ns.clone());
            let (lo, hi) = (base[0], base[base.len() - 1]);
            std::thread::spawn(move || {
                let mut r = Rng::new(5);
                let mut acc = 0usize;
                while !stop.load(Ordering::Relaxed) {
                    if mode == Reader::Frame {
                        let t = Instant::now();
                        let t0 = r.range(lo, hi);
                        for k in 0..=2000i64 {
                            let g = held(&sh);
                            acc = acc.wrapping_add(lower_bound(&g, t0 + k * 1_000_000));
                        }
                        frame_ns.fetch_max(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
                        reads.fetch_add(1, Ordering::Relaxed);
                        std::thread::sleep(std::time::Duration::from_millis(16));
                    } else {
                        let q = r.range(lo, hi);
                        let g = held(&sh);
                        acc = acc.wrapping_add(lower_bound(&g, q));
                        drop(g);
                        reads.fetch_add(1, Ordering::Relaxed);
                    }
                }
                std::hint::black_box(acc);
            })
        });
        let mut lat = Vec::new();
        let (ns, late) = writer(&arr, window, &sh, timed.then_some(&mut lat));
        stop.store(true, Ordering::Relaxed);
        if let Some(h) = reader {
            h.join().expect("reader");
        }
        let g = held(&sh);
        assert_eq!(g.sealed.len() * CHUNK + g.open.len() + late, arr.len(), "items lost");
        let mut line = format!(
            "  reader {:<6} append {ns:>6.1} ns/ev amortised, late {late}",
            match mode {
                Reader::None => "none",
                Reader::Frame => "frame",
                Reader::Hammer => "hammer",
            }
        );
        if timed {
            lat.sort_unstable();
            let p = |q: f64| lat[((lat.len() - 1) as f64 * q) as usize] as f64 / 1000.0;
            write!(
                line,
                ", latency p50 {:.3} p99 {:.3} p99.9 {:.3} p99.99 {:.1} max {:.1} us (2 clock reads included)",
                p(0.5),
                p(0.99),
                p(0.999),
                p(0.9999),
                p(1.0)
            )
            .expect("writing to a String cannot fail");
        }
        if mode == Reader::Frame {
            write!(
                line,
                ", {} frames, slowest frame {:.0} us",
                reads.load(Ordering::Relaxed),
                frame_ns.load(Ordering::Relaxed) as f64 / 1000.0
            )
            .expect("writing to a String cannot fail");
        }
        if mode == Reader::Hammer {
            write!(line, ", {} reader queries", reads.load(Ordering::Relaxed)).expect("writing to a String cannot fail");
        }
        println!("{line}");
    }
}
