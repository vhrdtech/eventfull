//! A run read with its late items in place ([JoinedReads]): the cost of a lookup and of a frame's segments by how many chunks
//! of late items overlap at each tick, what the first read of their times takes, and the same run read alone.
//!
//! The run is that of `store-overlap`: a million items of its own, late ones over all of it, 4096 to a chunk, so a tick is
//! under every chunk of late items.

use std::path::Path;
use std::time::{Duration, Instant};

use eventfull_store::{JoinedReads, LateRead};
use eventfull_time::{Tick, TickSpan};

use crate::store_overlap::{ON_TIME, open, track, write};
use crate::timing::{ms, time};

/// Chunks of late items that overlap, a case each.
const CHUNKS: [usize; 5] = [0, 1, 10, 100, 1000];
/// Columns of a frame.
const COLUMNS: u64 = 2000;
/// Lookups timed at once.
const LOOKUPS: u64 = 1000;
/// From one frame to the next while the times are read in.
const FRAME: Duration = Duration::from_millis(4);

pub(crate) fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("== a run of {ON_TIME} items with late ones over all of it, {COLUMNS} columns; median ms, lookups in ns");
    println!(
        "chunks | late items | first read ms (slowest frame) | MiB read | item  | bound | whole run | 1/1000 of it | alone, whole run"
    );
    for chunks in CHUNKS {
        case(&Path::new(scratch).join(format!("late-{chunks}")), chunks)?;
    }
    Ok(())
}

fn case(root: &Path, chunks: usize) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(root)?;
    let run = write(root, chunks * 4096)?;
    let store = open(root, eventfull_store::READ_ALLOC_BYTES_MAX_DEFAULT)?;
    let id = eventfull_store::describe::track_def_id(&track());
    let all = TickSpan::new(Tick(0), Tick(ON_TIME * 100)).ok_or("range")?;
    let part = TickSpan::new(Tick(ON_TIME * 50), Tick(ON_TIME * 50 + ON_TIME / 10)).ok_or("range")?;
    let (first, mut slowest) = (Instant::now(), Duration::ZERO);
    let late = loop {
        let frame = Instant::now();
        let late = store.late(run, id, LateRead::Frame(part))?;
        slowest = slowest.max(frame.elapsed());
        if late.as_ref().is_none_or(|l| l.unread() == 0) {
            break late;
        }
        std::thread::sleep(FRAME);
    };
    let filled = first.elapsed();
    let bytes = late.as_ref().map_or(0, |l| l.bytes_read());
    let joined = store.read_run(run)?;
    let reads = JoinedReads::new(run, joined.chain_of(id).event_reads(id)?, late);
    let alone = joined.chain_of(id).event_reads(id)?;
    let end = reads.end();
    let mut failed = None;
    let mut lookups = |f: &dyn Fn(u64) -> Result<(), eventfull_store::StoreError>| {
        let (median, _) = time(|| {
            for k in 0..LOOKUPS {
                if let Err(e) = f(k) {
                    failed = Some(e);
                }
            }
        });
        median.as_nanos() as u64 / LOOKUPS
    };
    let item = lookups(&|k| reads.item(k * 7919 % end).map(|i| _ = std::hint::black_box(i)));
    let ticks = ON_TIME.unsigned_abs() * 100;
    let bound = lookups(&|k| reads.lower_bound((k * 104_729 % ticks).cast_signed()).map(|i| _ = std::hint::black_box(i)));
    let mut frame = |span: TickSpan, f: &dyn Fn(TickSpan, u64) -> Result<usize, eventfull_store::StoreError>| {
        let ticks = span.end().0.abs_diff(span.start().0);
        time(|| match f(span, ticks / COLUMNS) {
            Ok(n) => drop(std::hint::black_box(n)),
            Err(e) => failed = Some(e),
        })
        .0
    };
    let count = |span, window| reads.segments(span, window)?.try_fold(0, |n, s| s.map(|_| n + 1));
    let whole = frame(all, &count);
    let near = frame(part, &count);
    let own = frame(all, &|span, window| alone.segments(span, window)?.try_fold(0, |n, s| s.map(|_| n + 1)));
    if let Some(e) = failed {
        return Err(e.into());
    }
    println!(
        "{chunks:>6} | {:>10} | {:>8.1} ({:>5.2}) | {:>8.2} | {item:>5} | {bound:>5} | {:>9.3} | {:>9.3} | {:>9.3}",
        chunks * 4096,
        ms(filled),
        ms(slowest),
        bytes as f64 / f64::from(1 << 20),
        ms(whole),
        ms(near),
        ms(own),
    );
    Ok(())
}
