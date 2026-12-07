//! `dhat-top FILE [N]`: the allocation sites of a dhat heap profile ranked by allocations and by bytes.
//!
//! A site is the innermost frame of a stack outside the standard library, the allocator and the profiler, with its
//! caller: the line that asked for the memory through a `Vec`, a `Box` or a map, and where it was called from (a derived
//! `clone` says little alone). Stacks that share both are summed. Each site prints
//! with its callers from the stack that allocated most there, [CALLERS_MAX] frames deep.

use std::collections::BTreeMap;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Sites each ranking prints unless the command line asks for another count.
const SITES_DEFAULT: usize = 25;
/// Caller frames printed under a site.
const CALLERS_MAX: usize = 6;

/// A frame of the standard library, the allocator or the profiler: never a site.
///
/// dhat writes a frame as `0xADDR: function (file:line:col)`. A crate's file reads with its path or, inlined, from its
/// `src/` folder on; the standard library's the same way (`alloc/src/...`, `src/vec/mod.rs`) or from below `src/`
/// (`iter/traits/iterator.rs`). A file under `src/` is the standard library's when its module is one of [STD_MODULES].
fn is_plumbing(frame: &str) -> bool {
    const FILES: [&str; 6] = [
        "alloc/src/",
        "core/src/",
        "std/src/",
        "dhat-",
        "hashbrown-",
        "eventfull_benchmarks/src/allocs.rs",
    ];
    let text = frame.split_once(": ").map_or(frame, |(_, rest)| rest);
    let file = text.rsplit_once(" (").map_or("", |(_, f)| f);
    if let Some(inner) = file.strip_prefix("src/") {
        return STD_MODULES.iter().any(|m| inner.starts_with(m));
    }
    !file.contains("/src/") || FILES.iter().any(|f| file.starts_with(f))
}

/// The standard library's modules as a frame's file names them below `src/`.
const STD_MODULES: [&str; 22] = [
    "alloc.rs",
    "borrow.rs",
    "boxed",
    "collections",
    "ffi",
    "fmt",
    "hash",
    "io",
    "iter",
    "macros",
    "num",
    "ops",
    "option.rs",
    "ptr",
    "raw_vec",
    "rc.rs",
    "result.rs",
    "slice",
    "str",
    "string",
    "sync",
    "vec",
];

/// A frame without its address, its file shortened to the crate's folder onwards.
fn short(frame: &str) -> String {
    let text = frame.split_once(": ").map_or(frame, |(_, rest)| rest);
    let Some((function, file)) = text.rsplit_once(" (") else {
        return text.to_owned();
    };
    let file = file.trim_end_matches(')');
    let file = ["/crates/", "/checkouts/", "/registry/src/"]
        .iter()
        .find_map(|m| file.find(m).map(|i| file.get(i + m.len()..).unwrap_or(file)))
        .unwrap_or(file);
    format!("{function} ({file})")
}

/// Allocations and bytes at one site, and the heaviest stack through it.
#[derive(Default)]
struct Site {
    blocks: u64,
    bytes: u64,
    heaviest: u64,
    callers: Vec<String>,
}

pub(crate) fn run(file: &str, n: Option<usize>) -> Res<()> {
    let n = n.unwrap_or(SITES_DEFAULT);
    let json: serde_json::Value = serde_json::from_reader(std::io::BufReader::new(std::fs::File::open(file)?))?;
    let frames: Vec<&str> = json["ftbl"].as_array().ok_or("no frame table")?.iter().map(|f| f.as_str().unwrap_or("?")).collect();
    let mut sites: BTreeMap<String, Site> = BTreeMap::new();
    let (mut blocks, mut bytes) = (0u64, 0u64);
    for pp in json["pps"].as_array().ok_or("no program points")? {
        let (tbk, tb) = (pp["tbk"].as_u64().unwrap_or(0), pp["tb"].as_u64().unwrap_or(0));
        blocks += tbk;
        bytes += tb;
        let stack: Vec<&str> = pp["fs"]
            .as_array()
            .ok_or("a program point without frames")?
            .iter()
            .filter_map(|i| i.as_u64().and_then(|i| frames.get(usize::try_from(i).ok()?).copied()))
            .collect();
        // the crates' own frames, innermost first; an inlined frame can repeat under two addresses
        let mut own: Vec<String> = stack.iter().filter(|f| !is_plumbing(f)).map(|f| short(f)).collect();
        own.dedup();
        let key = match own.as_slice() {
            [site, caller, ..] => format!("{site} <- {caller}"),
            [site] => site.clone(),
            [] => "(standard library only)".to_owned(),
        };
        let site = sites.entry(key).or_default();
        site.blocks += tbk;
        site.bytes += tb;
        if tbk > site.heaviest {
            site.heaviest = tbk;
            site.callers = own.into_iter().skip(2).take(CALLERS_MAX).collect();
        }
    }
    println!("{file}: {blocks} allocations, {bytes} bytes, {} sites", sites.len());
    let mut ranked: Vec<(&String, &Site)> = sites.iter().collect();
    for (by, key) in [("allocations", 0), ("bytes", 1)] {
        ranked.sort_by_key(|(_, s)| std::cmp::Reverse(if key == 0 { s.blocks } else { s.bytes }));
        println!("\n== top {n} sites by {by}");
        for (site, s) in ranked.iter().take(n) {
            println!(
                "{:>9} allocs {:5.1}%  {:>12} B {:5.1}%  {site}",
                s.blocks,
                100.0 * s.blocks as f64 / blocks.max(1) as f64,
                s.bytes,
                100.0 * s.bytes as f64 / bytes.max(1) as f64
            );
            for c in &s.callers {
                println!("{:>46}<- {c}", "");
            }
        }
    }
    Ok(())
}
