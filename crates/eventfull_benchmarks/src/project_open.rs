//! `project-open [SCRATCH]`: what an open of a project in piece files pays for the entries before its newest piece
//! (CORE-165). For each count it writes a folder project of that many entries and cuts it, writes [LAST] more and cuts
//! again, writes [AFTER] more, then times a read of its state and an open to write and close: with every piece held,
//! and again once the pieces before the newest are trimmed. Both read from the newest piece holding entries, the slots
//! standing for those before it. The open's resume also reads the index of the newest closed piece (ww_tape's), so
//! its cost goes with [LAST], not with the count.

use std::path::Path;
use std::time::Instant;

use eventfull_core::{CallOwned, StoreTransactionOwned};
use eventfull_store::{ProjectFile, ProjectLayout, ProjectOptions};

/// Entries before the cut.
const BEFORE: [u64; 3] = [1_000, 10_000, 100_000];
/// Entries of the newest closed piece.
const LAST: u64 = 1_000;
/// Entries after the last cut.
const AFTER: u64 = 100;
/// Runs of each open, the median printed.
const REPS: usize = 5;

/// The median of [REPS] runs of `f`, in milliseconds.
fn median_ms(mut f: impl FnMut() -> Result<(), Box<dyn std::error::Error>>) -> Result<f64, Box<dyn std::error::Error>> {
    let mut ms = Vec::with_capacity(REPS);
    for _ in 0..REPS {
        let t = Instant::now();
        f()?;
        ms.push(t.elapsed().as_secs_f64() * 1e3);
    }
    ms.sort_by(f64::total_cmp);
    Ok(ms[REPS / 2])
}

fn options() -> ProjectOptions {
    ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() }
}

/// `n` entries into `p`, numbered from `from`.
fn entries(p: &ProjectFile, from: u64, n: u64) -> Result<(), Box<dyn std::error::Error>> {
    for transaction in from..from + n {
        p.call(CallOwned::StoreTransaction(StoreTransactionOwned { transaction, name: "edit".into() }))?;
    }
    Ok(())
}

/// The state read and an open to write of the project at `path`, in milliseconds.
fn opens(path: &Path) -> Result<(f64, f64), Box<dyn std::error::Error>> {
    let read = median_ms(|| ProjectFile::read_state(path).map(drop).map_err(Into::into))?;
    let open = median_ms(|| Ok(ProjectFile::open(path, options())?.close()?))?;
    Ok((read, open))
}

pub(crate) fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("| entries before the cut | read, all held (ms) | open, all held (ms) | read, trimmed (ms) | open, trimmed (ms) |");
    println!("|---:|---:|---:|---:|---:|");
    for n in BEFORE {
        let path = Path::new(scratch).join(format!("project-open-{n}"));
        if path.exists() {
            std::fs::remove_dir_all(&path)?;
        }
        let p = ProjectFile::create(&path, options())?;
        entries(&p, 0, n)?;
        p.cut_labelled(None)?;
        entries(&p, n, LAST)?;
        p.cut_labelled(None)?;
        entries(&p, n + LAST, AFTER)?;
        p.close()?;
        let (read_all, open_all) = opens(&path)?;
        let p = ProjectFile::open(&path, options())?;
        let newest = p.pieces()?.iter().map(|l| l.seq).max().unwrap_or(0);
        if let Some(left) = p.trim(newest)?.left {
            return Err(left.error.into());
        }
        p.close()?;
        let (read_trimmed, open_trimmed) = opens(&path)?;
        println!("| {n} | {read_all:.2} | {open_all:.2} | {read_trimmed:.2} | {open_trimmed:.2} |");
        std::fs::remove_dir_all(&path)?;
    }
    Ok(())
}
