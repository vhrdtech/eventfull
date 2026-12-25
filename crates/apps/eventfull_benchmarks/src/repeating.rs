//! The repeat finder's time (CORE-7): the two 10 M item workloads of the store's tests, timed here against
//! their budgets, since the tests bound the finder's work by its steps, not by the clock.
//!
//! - R9: a repeat of three payloads over 10 M items at depth 4, budget [R9_BUDGET].
//! - B2: 10 M random one-byte payloads at depth 64, budget [B2_BUDGET].
//!
//! Each line gives the time, ns and steps an item and the repeats found; a workload over budget fails the run.

use std::time::{Duration, Instant};

use eventfull_store::{EventItem, RepeatFinder, RepeatOptions};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Items of each workload.
const ITEMS: i64 = 10_000_000;
/// R9's budget: the test's bound before it moved here.
const R9_BUDGET: Duration = Duration::from_secs(120);
/// B2's budget: the test's bound before it moved here.
const B2_BUDGET: Duration = Duration::from_secs(60);

fn item() -> EventItem {
    EventItem {
        ordinal: 0,
        start: 0,
        end: 0,
        flags: 0,
        payload: vec![0; 8],
        suspect: false,
    }
}

pub(crate) fn run() -> Res<()> {
    println!("== repeat finder on {ITEMS} items: seconds, ns and steps an item, repeats found, against a budget");
    let mut over = 0;
    // R9: (0 1 2) repeated, one flag in the middle
    let t = Instant::now();
    let mut finder = RepeatFinder::new(RepeatOptions { propagate_flags: true, ..RepeatOptions::new(4) })?;
    let mut it = item();
    for i in 0..ITEMS {
        (it.start, it.end, it.flags) = (i, i + 2, u32::from(i == ITEMS / 2));
        if let Some(b) = it.payload.first_mut() {
            *b = (i % 3) as u8;
        }
        finder.push(&it)?;
    }
    let steps = finder.steps();
    let found = finder.finish().len();
    over += line("R9 depth 4, three payloads", t.elapsed(), steps, found, R9_BUDGET);
    // B2: xorshift bytes
    let t = Instant::now();
    let mut finder = RepeatFinder::new(RepeatOptions::new(64))?;
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut found = 0;
    for i in 0..ITEMS {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (it.start, it.end, it.flags) = (i, i, 0);
        if let Some(b) = it.payload.first_mut() {
            *b = (x % 256) as u8;
        }
        finder.push(&it)?;
        found += finder.drain().count();
    }
    let steps = finder.steps();
    found += finder.finish().len();
    over += line("B2 depth 64, random bytes", t.elapsed(), steps, found, B2_BUDGET);
    if over > 0 {
        return Err(format!("{over} workloads over budget").into());
    }
    Ok(())
}

/// Prints a workload's line; 1 when it is over its budget.
fn line(name: &str, took: Duration, steps: u64, found: usize, budget: Duration) -> usize {
    let over = took > budget;
    let (s, budget_s) = (took.as_secs_f64(), budget.as_secs_f64());
    println!(
        " {name:<28} {s:7.2} s  {:6.1} ns  {:6.1} steps an item  {found:>8} repeats  budget {budget_s} s{}",
        s * 1e9 / ITEMS as f64,
        steps as f64 / ITEMS as f64,
        if over { " OVER BUDGET" } else { "" }
    );
    usize::from(over)
}
