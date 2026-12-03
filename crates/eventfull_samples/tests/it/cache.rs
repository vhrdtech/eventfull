//! The sample cache across processes: this test binary runs itself as the child processes, each in a cache of its
//! own temporary folder ([CHILD] names what a child does).

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use eventfull_samples::cache::{self, COMPLETE, Key};

/// The variable that makes [cache_child] a child, and what it does: `write`, `hang` (blocks inside its write), or
/// `generators` (gets every sample generator's run, see [generators]).
const CHILD: &str = "EF_SAMPLES_CACHE_CHILD";
/// Bytes a child writes into a run: several files, so two writers overlap.
const FILE_BYTES: usize = 1 << 20;
const FILES: usize = 8;

fn key() -> Key {
    Key::new("cache-test").u64(7)
}

/// What a child writes: [FILES] files of [FILE_BYTES] each, the same in every process.
fn write_files(dir: &Path) -> Result<(), eventfull_samples::SampleError> {
    for f in 0..FILES {
        let bytes: Vec<u8> = (0..FILE_BYTES).map(|i| (i * 31 + f * 7) as u8).collect();
        std::fs::write(dir.join(format!("part{f}")), bytes)?;
    }
    Ok(())
}

/// A FNV-1a digest of the files in `dir`, by name.
fn digest(dir: &Path) -> u64 {
    let mut names: Vec<PathBuf> = std::fs::read_dir(dir).expect("a folder").map(|e| e.expect("an entry").path()).collect();
    names.sort();
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for n in names {
        for b in n.file_name().expect("a name").as_encoded_bytes().iter().chain(&std::fs::read(&n).expect("a file")) {
            h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

/// The child: with [CHILD] set, gets the run of [key] from the cache and prints its folder and the digest of what it
/// reads there; `hang` writes one file and waits for its stdin to close, to be killed. Without it, nothing.
#[test]
fn cache_child() {
    let Ok(mode) = std::env::var(CHILD) else { return };
    if mode == "generators" {
        generators();
        return;
    }
    if mode == "copy" {
        // held in a static, as the tests hold their runs: nothing of it drops before the process ends
        static COPY: std::sync::OnceLock<eventfull_samples::EventsRun> = std::sync::OnceLock::new();
        let run = eventfull_samples::can::frame2_run(2).expect("frame 2's run");
        let copy = COPY.get_or_init(|| run.copied().expect("the copy"));
        println!("ITEMS {}", copy.len());
        return;
    }
    let dir = cache::folder(&key(), |dir| {
        if mode == "hang" {
            std::fs::write(dir.join("part0"), b"half")?;
            println!("WRITING");
            std::io::stdout().flush()?;
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
        }
        write_files(dir)
    })
    .expect("the cached run");
    println!("FOLDER {}", dir.display());
    println!("DIGEST {:016x}", digest(&dir));
}

/// A child in the cache under `tmp`, doing `mode`.
fn spawn(tmp: &Path, mode: &str) -> Child {
    Command::new(std::env::current_exe().expect("this test binary"))
        .args(["cache::cache_child", "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, mode)
        .env("TMPDIR", tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("a child")
}

/// The child's folder and digest, once it ends: its lines may follow the harness's `test ... ` on one line.
fn result(child: Child) -> (String, String) {
    let out = child.wait_with_output().expect("the child's output");
    assert!(out.status.success(), "the child failed: {}", String::from_utf8_lossy(&out.stdout));
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let field = |tag: &str| {
        text.lines()
            .find_map(|l| l.split_once(tag).map(|(_, v)| v))
            .map(str::to_owned)
            .unwrap_or_else(|| panic!("{tag} in {text}"))
    };
    (field("FOLDER "), field("DIGEST "))
}

/// Every entry under `dir` with its size and modification time, the generations' use marks left out.
fn listing(dir: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).expect("a folder") {
        let p = e.expect("an entry").path();
        if p.file_name().is_some_and(|n| n == cache::LAST_USED) {
            continue;
        }
        let m = std::fs::metadata(&p).expect("metadata");
        out.push((p.clone(), m.len(), m.modified().expect("a time")));
        if m.is_dir() {
            out.extend(listing(&p));
        }
    }
    out.sort();
    out
}

/// The names in generation folder `dir`, runs and temporary siblings, its use mark left out.
fn runs(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .expect("the cache")
        .map(|e| e.expect("an entry").file_name().to_string_lossy().into_owned())
        .filter(|n| n != cache::LAST_USED)
        .collect()
}

/// The generation folder under `tmp`.
fn generation(tmp: &Path) -> PathBuf {
    let name = cache::generation_dir().expect("the generation folder").file_name().expect("a name").to_owned();
    tmp.join(cache::CACHE_DIR).join(name)
}

/// Two processes racing for one key end with one folder, nothing temporary left, and read the same bytes; a third
/// process after them writes nothing.
#[test]
fn racing_processes_share_one_run_and_a_later_one_writes_nothing() {
    let tmp = tempfile::tempdir().expect("a folder");
    let (a, b) = (spawn(tmp.path(), "write"), spawn(tmp.path(), "write"));
    let (a, b) = (result(a), result(b));
    assert_eq!(a, b, "one folder, the same bytes");
    let entries = runs(&generation(tmp.path()));
    assert_eq!(entries, [key().folder_name()], "one folder and no temporary one left");
    let before = listing(tmp.path());
    let c = result(spawn(tmp.path(), "write"));
    assert_eq!(c, a, "the third reads the same");
    assert_eq!(listing(tmp.path()), before, "the third process writes nothing");
}

/// A process killed while writing leaves only its temporary sibling, never a folder under the final name; the next
/// process writes the run whole and never uses the half one.
#[test]
fn a_write_killed_halfway_is_never_used() {
    let tmp = tempfile::tempdir().expect("a folder");
    let mut hung = spawn(tmp.path(), "hang");
    let mut out = BufReader::new(hung.stdout.take().expect("stdout"));
    let mut line = String::new();
    while !line.contains("WRITING") {
        line.clear();
        assert!(out.read_line(&mut line).expect("the child's output") > 0, "the child ended before writing");
    }
    hung.kill().expect("killed");
    hung.wait().expect("ended");
    let generation = generation(tmp.path());
    let target = generation.join(key().folder_name());
    assert!(!target.exists(), "no folder under the final name");
    let names = runs(&generation);
    assert_eq!(names.len(), 1, "one entry: {names:?}");
    assert!(names.iter().all(|n| n.starts_with(".tmp-")), "only the temporary sibling: {names:?}");
    let (folder, digest) = result(spawn(tmp.path(), "write"));
    assert_eq!(PathBuf::from(folder), target, "the run under its final name");
    assert!(target.join(COMPLETE).is_file(), "whole");
    assert_eq!(std::fs::read(target.join("part0")).expect("a file").len(), FILE_BYTES, "not the half file");
    assert!(!digest.is_empty(), "read");
}

/// A folder under the final name without its mark (not written by the cache) is replaced, never read.
#[test]
fn a_folder_without_its_mark_is_replaced() {
    let tmp = tempfile::tempdir().expect("a folder");
    let target = generation(tmp.path()).join(key().folder_name());
    std::fs::create_dir_all(&target).expect("a folder");
    std::fs::write(target.join("part0"), b"damaged").expect("a file");
    let (folder, _) = result(spawn(tmp.path(), "write"));
    assert_eq!(PathBuf::from(folder), target, "the run under its final name");
    assert_eq!(std::fs::read(target.join("part0")).expect("a file").len(), FILE_BYTES, "written whole");
}

/// A generation folder of another version marked as used `age` ago, holding a run.
fn other_generation(tmp: &Path, name: &str, age: std::time::Duration) -> PathBuf {
    let dir = tmp.join(cache::CACHE_DIR).join(name);
    std::fs::create_dir_all(dir.join("frame4_phase-0000000000000000")).expect("a folder");
    let mark = std::fs::File::create(dir.join(cache::LAST_USED)).expect("a mark");
    mark.set_modified(std::time::SystemTime::now() - age).expect("the mark's time");
    dir
}

/// The first use marks this generation as used and removes another generation only when its mark is older than
/// [cache::GENERATION_STALE_S]: one a process of another version uses now stays; a recent temporary sibling stays.
#[test]
fn other_generations_are_removed_only_when_unused() {
    let tmp = tempfile::tempdir().expect("a folder");
    let day = std::time::Duration::from_secs(cache::GENERATION_STALE_S);
    let unused = other_generation(tmp.path(), "g0-v0.0.0", day * 2);
    let in_use = other_generation(tmp.path(), "g1-v0.0.1", std::time::Duration::from_secs(60));
    let fresh = generation(tmp.path()).join(".tmp-cache-test-0000000000000007-x");
    std::fs::create_dir_all(&fresh).expect("a folder");
    result(spawn(tmp.path(), "write"));
    assert!(!unused.exists(), "a generation unused for two days is removed");
    assert!(in_use.join("frame4_phase-0000000000000000").exists(), "a generation in use stays whole");
    assert!(fresh.exists(), "a recent temporary sibling stays: a live writer's");
    assert!(generation(tmp.path()).join(cache::LAST_USED).is_file(), "this generation is marked as used");
}

/// The child of `generators`: gets the runs of every generator whose cache key holds its parameters but not its
/// data (the ones a changed generator would leave stale), with the parameters the tests use, then prints each run
/// folder of this generation with its digest: "RUN name digest".
#[expect(clippy::print_stdout, reason = "the child's answer to the parent test, read from its stdout")]
fn generators() {
    use eventfull_samples::{can, series};
    can::frame2_run(2).expect("frame 2's run");
    can::busy_run(10, (0.002, 12.0, 0.0), 1_000_000).expect("the busy run");
    series::frame4_phase_run(4).expect("frame 4's phase run");
    series::frame4_mic_run().expect("frame 4's microphone run");
    series::growing_runs().expect("the growing runs");
    series::non_finite_run().expect("the run with NaN");
    let generation = cache::generation_dir().expect("the generation folder");
    for name in runs(&generation).into_iter().filter(|n| !n.starts_with(".tmp-")) {
        println!("RUN {name} {:016x}", cache::tree_digest(&generation.join(&name)).expect("a digest"));
    }
}

/// The runs a `generators` child under temporary folder `tmp` (the system's when None) prints, by name.
fn generator_runs(tmp: Option<&Path>) -> std::collections::BTreeMap<String, String> {
    let mut cmd = Command::new(std::env::current_exe().expect("this test binary"));
    cmd.args(["cache::cache_child", "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, "generators");
    if let Some(t) = tmp {
        cmd.env("TMPDIR", t);
    }
    let out = cmd.output().expect("the child's output");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "the child failed: {text}{}", String::from_utf8_lossy(&out.stderr));
    text.lines()
        .filter_map(|l| l.split_once("RUN ").map(|(_, r)| r))
        .filter_map(|r| r.split_once(' '))
        .map(|(n, d)| (n.to_owned(), d.to_owned()))
        .collect()
}

/// Each generator's run in the shared cache holds the bytes a fresh write gives now: a generator changed without a
/// [cache::GENERATION] bump keeps its old runs under the old keys, and fails here on any machine that has them.
#[test]
fn cached_runs_are_what_the_generators_write_now() {
    let fresh_dir = tempfile::tempdir().expect("a folder");
    let fresh = generator_runs(Some(fresh_dir.path()));
    assert!(fresh.len() >= 6, "a run of each generator: {fresh:?}");
    let cached = generator_runs(None);
    for (name, digest) in &fresh {
        assert_eq!(
            cached.get(name),
            Some(digest),
            "{name}: the cached run differs from a fresh write; bump cache::GENERATION when a generator changes"
        );
    }
}

/// A process that copies a run leaves nothing in the temporary folder beside the cache, and the copy is made once:
/// the next process finds it.
#[test]
fn copied_leaves_nothing_in_the_temp_dir() {
    let tmp = tempfile::tempdir().expect("a folder");
    for _ in 0..2 {
        let out = spawn(tmp.path(), "copy").wait_with_output().expect("the child's output");
        assert!(out.status.success(), "the child failed: {}", String::from_utf8_lossy(&out.stdout));
    }
    let top: Vec<String> = std::fs::read_dir(tmp.path())
        .expect("the temp dir")
        .map(|e| e.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(top, [cache::CACHE_DIR], "only the cache is in the temp dir");
    let names = runs(&generation(tmp.path()));
    let copies: Vec<&String> = names.iter().filter(|n| n.ends_with(cache::COPY_SUFFIX)).collect();
    assert_eq!(copies.len(), 1, "one copy, made once: {names:?}");
    assert!(names.iter().all(|n| !n.starts_with(".tmp-")), "no temporary sibling is left: {names:?}");
}
