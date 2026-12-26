//! `paths-open [SCRATCH]`: what the paths of a project cost (CORE-236) at 10 000, 100 000 and 1 million of them. For
//! each count it fills a project by edits of [EDIT] paths, then has a process of its own open it, list one page and
//! change one path, before a cut and after it: each with its time, and the resident memory of that process. A fill that
//! takes longer than [FILL_MAX] stops, and the row says how many paths it reached. A second table has the model alone:
//! its calls, its slots, their bytes, and the model made again from them. A cost that goes with the count alone grows
//! tenfold from row to row.

use std::error::Error;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use eventfull_core::{
    Actor, ActorId, CallOwned, EditPathsOwned, PathContentOwned, PathEditOwned, PathValueOwned, ProjectId, ProjectModel, PutPathOwned,
    TypedItemOwned, type_ref_owned,
};
use eventfull_store::{Store, StoreOptions};
use eventfull_time::Tick;
use exact_units::{Count, units};
use shrink_wrap::SerializeShrinkWrapOwned;

use crate::memory_run::{mib, status_bytes};
use crate::run_file::project_path;
use crate::timing::{median, ms};

/// Paths of each project.
const COUNTS: [u64; 3] = [10_000, 100_000, 1_000_000];
/// Paths one edit of the fill puts, and paths of one folder.
const EDIT: u64 = 1_000;
/// The longest a fill takes.
const FILL_MAX: Duration = Duration::from_secs(300);
/// Paths of one page.
const PAGE: Count<units::Item, u32> = Count::new(256);
/// Pages and edits timed, the median printed.
const REPS: u64 = 21;
/// The word before the path of the project a child process opens.
const CHILD: &str = "--open";

/// The table, or with [CHILD] and a project's path the measures of one open of it.
pub(crate) fn run(args: &[String]) -> Result<(), Box<dyn Error>> {
    match args {
        [word, path] if word == CHILD => opened(Path::new(path)),
        [scratch] => tables(Path::new(scratch)),
        [] => tables(Path::new(".")),
        _ => Err("paths-open [SCRATCH]".into()),
    }
}

fn tables(scratch: &Path) -> Result<(), Box<dyn Error>> {
    println!("| paths | state | file | open (ms) | resident after open | one page (ms) | one edit (ms) | resident after edits |");
    println!("|---:|---|---:|---:|---:|---:|---:|---:|");
    let mut fills = Vec::new();
    for count in COUNTS {
        fills.push(stored(scratch, count)?);
    }
    println!();
    for fill in fills {
        println!("- {fill}");
    }
    println!();
    println!("| paths | calls (ms) | slots (ms) | slots | their bytes | from slots (ms) | resident |");
    println!("|---:|---:|---:|---:|---:|---:|---:|");
    for count in COUNTS {
        model(count)?;
    }
    Ok(())
}

/// Path `n`, in a folder of [EDIT] of them.
fn name(n: u64) -> String {
    format!("data/{:04}/{n:07}", n / EDIT)
}

/// Path `n` put with a small value.
fn put(n: u64, value: u8) -> PathEditOwned {
    let content = PathContentOwned::Typed(TypedItemOwned { ty: type_ref_owned("Marker"), value: vec![value; 16] });
    let value = PathValueOwned { content, runs: Vec::new(), blobs: Vec::new() };
    PathEditOwned::Put(PutPathOwned { path: name(n), value, moved_from: None })
}

/// Options with the most room for the state: by default a million paths are refused.
fn options() -> StoreOptions {
    let mut options = StoreOptions::deterministic();
    options.project.state_bytes_max = eventfull_store::STATE_BYTES_CEILING;
    options
}

/// The rows of a project of `count` paths in a scratch folder: before a cut, after it. Says how long the fill and the
/// cut took.
fn stored(scratch: &Path, count: u64) -> Result<String, Box<dyn Error>> {
    let dir = tempfile::tempdir_in(scratch)?;
    let path = project_path(dir.path());
    let store = Store::open(&path, options())?;
    let start = Instant::now();
    let mut reached = 0;
    while reached < count && start.elapsed() < FILL_MAX {
        store.edit_paths((reached..reached + EDIT).map(|n| put(n, 0)).collect())?;
        reached += EDIT;
    }
    let filled = start.elapsed();
    drop(store);
    row(&path, reached, "filled")?;

    let store = Store::open(&path, options())?;
    let start = Instant::now();
    store.cut()?;
    let cut = start.elapsed();
    drop(store);
    row(&path, reached, "cut")?;
    let short = if reached < count {
        format!(", stopped before {count}")
    } else {
        String::new()
    };
    Ok(format!("{reached} paths filled in {:.0} ms{short}, cut in {:.1} ms", ms(filled), ms(cut)))
}

/// One row, measured by a process of its own: its resident memory is that of the open alone. A child that fails says so
/// in its row, and the others go on.
fn row(path: &Path, reached: u64, state: &str) -> Result<(), Box<dyn Error>> {
    let bytes = std::fs::metadata(path)?.len();
    let child = Command::new(std::env::current_exe()?).args(["paths-open", CHILD]).arg(path).output()?;
    let cells = if child.status.success() {
        String::from_utf8(child.stdout)?.trim().to_owned()
    } else {
        let why = String::from_utf8_lossy(&child.stderr);
        format!("failed: {} | | | | |", why.lines().next().unwrap_or("no reason given"))
    };
    println!("| {reached} | {state} | {} | {cells}", mib(Some(bytes)));
    Ok(())
}

/// The cells of one open of the project at `path`. Its edits change paths that are there, each to a value of its own.
fn opened(path: &Path) -> Result<(), Box<dyn Error>> {
    let start = Instant::now();
    let store = Store::open(path, options())?;
    let open = start.elapsed();
    let resident = status_bytes("VmRSS");
    let mut pages = Vec::new();
    let mut after = None;
    for _ in 0..REPS {
        let start = Instant::now();
        let page = store.paths_below("data", after.as_deref(), PAGE);
        pages.push(start.elapsed());
        after = page.paths.last().cloned();
    }
    let mut edits = Vec::new();
    for n in 0..REPS {
        let edit = vec![put(n, 1)];
        let start = Instant::now();
        store.edit_paths(edit)?;
        edits.push(start.elapsed());
    }
    println!(
        "{:.1} | {} | {:.3} | {:.3} | {} |",
        ms(open),
        mib(resident),
        ms(median(pages.into_iter())),
        ms(median(edits.into_iter())),
        mib(status_bytes("VmRSS")),
    );
    Ok(())
}

/// The model alone with `count` paths, no file. Resident memory is that of this process with both models in it.
fn model(count: u64) -> Result<(), Box<dyn Error>> {
    let project = ProjectId([1; 16]);
    let mut model = ProjectModel::new(project);
    let start = Instant::now();
    for from in (0..count).step_by(EDIT as usize) {
        let edits = (from..from + EDIT).map(|n| put(n, 0)).collect();
        let call = CallOwned::EditPaths(EditPathsOwned { edits });
        model
            .apply(Tick(0), Actor { id: ActorId(1), session: 0 }, &call)
            .map_err(|r| format!("refused: {r:?}"))?;
    }
    let calls = start.elapsed();
    let start = Instant::now();
    let slots = model.slots();
    let listed = start.elapsed();
    let len = slots.len();
    let mut bytes = 0;
    for (key, slot) in &slots {
        bytes += (key.to_ww_bytes_owned()?.len() + slot.to_ww_bytes_owned()?.len()) as u64;
    }
    let start = Instant::now();
    let again = ProjectModel::from_slots(project, slots).map_err(|key| format!("slot {key:?} does not read"))?;
    let made = start.elapsed();
    let resident = status_bytes("VmRSS");
    if again.next_ref(eventfull_core::EntryTrack::Project) != model.next_ref(eventfull_core::EntryTrack::Project) {
        return Err("the model made from slots is another".into());
    }
    println!(
        "| {count} | {:.1} | {:.1} | {len} | {} | {:.1} | {} |",
        ms(calls),
        ms(listed),
        mib(Some(bytes)),
        ms(made),
        mib(resident),
    );
    Ok(())
}
