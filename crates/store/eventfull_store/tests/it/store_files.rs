//! A store over files that are not the file system's (CORE-246): every read goes through them, and what it gives is what
//! the file system gives. The files are a folder shown at a path where nothing is, so a read past them finds nothing.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_store::check::{Verdict, check};
use eventfull_store::{
    Aborted, Follow, MEASURE_OPEN_MAX_DEFAULT, Measure, MemoryBound, MovedFiles, ProjectFile, ProjectLayout, ProjectOptions, ReadMode,
    Refused, RunReader, Store, StoreError, StoreFiles, StoreOptions,
};

use crate::live::track_id;
use crate::open_reads::add_run;
use crate::overlay::{starts_and_runs, write};
use crate::references::{own_id, project_with};
use crate::{common, prune};

/// Folder `real` of `root`, where projects are written, and where its files are shown: nothing is there.
struct Moved {
    root: tempfile::TempDir,
    files: Arc<MovedFiles>,
}

impl Moved {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("scratch");
        std::fs::create_dir(root.path().join("real")).expect("the real folder");
        let files = MovedFiles::new(&root.path().join("shown"), &root.path().join("real"), 1);
        Self { root, files }
    }

    fn real(&self) -> PathBuf {
        self.root.path().join("real")
    }

    fn shown(&self) -> PathBuf {
        self.root.path().join("shown")
    }

    /// Where `path`, a file as shown, is.
    fn real_of(&self, path: &Path) -> PathBuf {
        self.real().join(path.strip_prefix(self.shown()).expect("a path as shown"))
    }

    /// `options` over the files shown.
    fn over(&self, options: StoreOptions) -> StoreOptions {
        StoreOptions { files: self.files.clone(), ..options }
    }

    /// The project at `name`, opened to read through the files shown.
    fn open(&self, name: &str) -> Store {
        let options = self.over(StoreOptions::deterministic());
        Store::open_read(&self.shown().join(name), options, Follow::OnRefresh).expect("open over the files shown")
    }
}

fn open_here(path: &Path) -> Store {
    Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh).expect("open over the file system")
}

crate::common::on_both_layouts! {
fn a_run_and_its_stream_files_read_the_same_through_other_files() {
    let moved = Moved::new();
    let project = common::project_path(&moved.real());
    let store = Store::open(&project, StoreOptions::deterministic()).expect("create");
    let run = prune::write(&store, 3);
    store.close().expect("close");

    let there = moved.open("p.wwt");
    assert_eq!(prune::reads(&there, run), prune::reads(&open_here(&project), run), "every track of the run");
    let read = moved.files.read();
    assert!(read.contains(&moved.shown().join("p.wwt")), "the project file: {read:?}");
    let stream = prune::stream_file(&moved.shown(), run, prune::id(&prune::packets()));
    assert!(read.contains(&stream), "the packets' stream file: {read:?}");
    assert!(!moved.shown().exists(), "nothing was made where the files are shown");
}
}

crate::common::on_both_layouts! {
fn a_run_read_alone_through_other_files_reads_the_same() {
    let moved = Moved::new();
    let project = common::project_path(&moved.real());
    let store = Store::open(&project, StoreOptions::deterministic()).expect("create");
    let run = prune::write(&store, 4);
    store.close().expect("close");

    let there = moved.open("p.wwt");
    let caches = (there.files(), &eventfull_store::ChunkCache::new(1 << 20, Arc::clone(there.files())));
    let path = moved.shown().join("p.wwt");
    let alone = RunReader::open_project(&path, run, ReadMode::Prefix, caches, there.verdicts(), false).expect("the run");
    assert!(alone.missing.is_empty(), "every stream file is there: {:?}", alone.missing);
    let here = RunReader::open(&project, run, ReadMode::Prefix).expect("the run on the file system");
    assert_eq!(prune::reads_of(&alone), prune::reads_of(&here), "every track of the run");
}
}

#[test]
fn a_store_over_other_files_follows_the_project_as_it_grows() {
    let moved = Moved::new();
    let writer = Store::open(&common::project_path(&moved.real()), StoreOptions::deterministic()).expect("create");
    let first = write(&writer, 1, &[0, 1]);
    writer.project().flush().expect("flush");
    let reader = moved.open("p.wwt");
    assert_eq!(reader.snapshot().expect("snapshot").closed, BTreeSet::from([first]), "the run there at the open");

    let second = write(&writer, 2, &[5, 6]);
    writer.put(second, &[track_id()], None, Aborted::Refuse).expect("put");
    writer.project().flush().expect("flush");
    assert!(reader.refresh().expect("refresh"), "the run written since");
    let read = starts_and_runs(&reader.timeline().expect("timeline"));
    assert_eq!(read, [(5, second), (6, second)], "its items");
    writer.close().expect("close");
}

#[test]
fn a_folder_of_piece_files_reads_the_same_through_other_files() {
    let moved = Moved::new();
    let project = common::project_path(&moved.real());
    let options = ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() };
    let writer = ProjectFile::create(&project, options).expect("create");
    let mut runs: Vec<RunId> = vec![add_run(&writer, 1)];
    writer.cut_labelled(Some("second")).expect("cut");
    runs.push(add_run(&writer, 2));
    writer.close().expect("close");

    let (there, here) = (moved.open("p.wwt"), open_here(&project));
    for run in runs {
        let digest = |s: &Store| s.track_digest(run, crate::series::id(&crate::series::voltage())).expect("a digest");
        assert_eq!(digest(&there), digest(&here), "run {run:?}");
    }
    let mut pieces = there.project().pieces().expect("the pieces through other files");
    assert!(pieces.len() >= 2, "a piece before the cut and one after: {}", pieces.len());
    assert_eq!(there.project().piece_written().expect("the newest").map(|p| p.seq), pieces.last().map(|p| p.seq));
    for p in &mut pieces {
        p.path = moved.real_of(&p.path);
    }
    assert_eq!(pieces, here.project().pieces().expect("the pieces"), "the same pieces, by their files");
}

#[test]
fn a_referenced_project_is_found_and_copied_through_the_same_files() {
    let moved = Moved::new();
    std::fs::create_dir(moved.real().join("lib")).expect("a folder");
    let (x, rx) = project_with(&moved.real().join("lib/x.wwt"), 1, &[0, 1, 2]);
    let q = Store::open(&moved.real().join("q.wwt"), own_id()).expect("create q");
    q.refer(x, "lib/x.wwt", false).expect("refer x");
    q.put_from(x, rx, &[track_id()], None, Aborted::Refuse).expect("put x's run");
    q.close().expect("close");

    let shown = moved.shown();
    let there = Store::open_read(&shown.join("q.wwt"), moved.over(own_id()), Follow::OnRefresh).expect("open q");
    assert_eq!(starts_and_runs(&there.timeline().expect("timeline")), [(0, rx), (1, rx), (2, rx)]);
    let found: Vec<_> = there.references().into_iter().map(|r| r.found).collect();
    assert_eq!(found, [Some(shown.join("lib/x.wwt"))], "found beside the project, as shown");

    // the copy is a file of the file system
    let copy = moved.root.path().join("away/x.wwt");
    there.copy_runs(x, &[rx].into(), &copy).expect("copied out of the files shown");
    let digest = |s: &Store| s.track_digest(rx, track_id()).expect("a digest");
    assert_eq!(digest(&open_here(&copy)), digest(&open_here(&moved.real().join("lib/x.wwt"))), "the run copied");
}

#[test]
fn an_open_to_write_over_other_files_is_refused_and_makes_nothing() {
    let moved = Moved::new();
    let refused = |r: Result<Store, StoreError>| match r {
        Err(StoreError::Refused(why)) => why,
        other => panic!("not refused: {other:?}"),
    };
    let options = || moved.over(StoreOptions::deterministic());
    let want = Refused::NotWritable { files: "moved files" };
    assert_eq!(refused(Store::open(&moved.shown().join("p.wwt"), options())), want, "a project");
    assert_eq!(
        refused(Store::memory(options(), MemoryBound::dropping(1 << 26))),
        want,
        "one in memory, to be spilled"
    );
    assert!(!moved.shown().exists(), "nothing made where the files are shown");
    assert_eq!(std::fs::read_dir(moved.real()).expect("the folder").count(), 0, "nor where they are");
}

crate::common::on_both_layouts! {
fn a_check_and_a_measure_through_other_files_say_the_same() {
    let moved = Moved::new();
    let project = common::project_path(&moved.real());
    let store = Store::open(&project, crate::check::options()).expect("create");
    prune::write(&store, 5);
    store.close().expect("close");

    let shown = moved.shown().join("p.wwt");
    let there = check(&shown, &moved.over(crate::check::options())).expect("checked through other files");
    let here = check(&project, &crate::check::options()).expect("checked");
    assert_eq!((there.verdict(), here.verdict()), (Verdict::Whole, Verdict::Whole));

    let mut measured = Measure::over(moved.files.clone(), &shown, MEASURE_OPEN_MAX_DEFAULT).measure().expect("measured");
    assert_eq!(measured.streams.len(), 2, "the stream files are listed");
    for end in measured.project.iter_mut().chain(&mut measured.streams) {
        end.path = moved.real_of(&end.path);
    }
    let want = Measure::new(&project, MEASURE_OPEN_MAX_DEFAULT).measure().expect("measured");
    assert_eq!(measured, want, "the same ends of the same files");
}
}

#[test]
fn piece_files_are_listed_as_the_file_system_lists_them() {
    let moved = Moved::new();
    let real = moved.real().join("p");
    std::fs::create_dir(&real).expect("a folder");
    let options = ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() };
    let writer = ProjectFile::create(&real.join("chain"), options).expect("create");
    add_run(&writer, 1);
    writer.cut_labelled(Some("b")).expect("cut");
    add_run(&writer, 2);
    writer.close().expect("close");
    std::fs::write(real.join("chain/notes.txt"), b"not a piece").expect("another file");

    let shown = moved.shown().join("p/chain");
    let mut there = moved.files.pieces(&shown).expect("listed");
    for p in &mut there {
        p.path = moved.real_of(&p.path);
    }
    let here = ww_tape_fs::chain::piece_files(&real.join("chain")).expect("listed");
    assert!(here.len() >= 2, "pieces to list: {}", here.len());
    assert_eq!(there, here);
    assert_eq!(
        moved.files.pieces(&moved.shown().join("none")).expect("no folder"),
        [],
        "a folder that is not there"
    );
}

#[test]
fn verdicts_are_shared_by_the_opens_of_one_file_and_by_no_other_files() {
    let moved = Moved::new();
    let project = common::project_path(&moved.real());
    let store = Store::open(&project, StoreOptions::deterministic()).expect("create");
    write(&store, 1, &[0]);
    store.close().expect("close");

    let (a, b, here) = (moved.open("p.wwt"), moved.open("p.wwt"), open_here(&project));
    assert!(Arc::ptr_eq(a.verdicts(), b.verdicts()), "two opens through the same files");
    assert!(!Arc::ptr_eq(a.verdicts(), here.verdicts()), "the inode is the same, the volume is not");
}

/// The sources that name the file system themselves, from the crate's `src`: the seam, its files with their reads noted, and those that write.
const NAME_THE_FILE_SYSTEM: [&str; 26] = [
    "attach.rs",
    "chain.rs",
    "contain.rs",
    "files/mod.rs",
    "files/noted.rs",
    "head.rs",
    "held_open.rs",
    "held_pieces.rs",
    "join.rs",
    "op_log.rs",
    "origin.rs",
    "project/compact.rs",
    "project/judge_marks.rs",
    "project/mod.rs",
    "project/pieces.rs",
    "project/run_file.rs",
    "project/spill.rs",
    "project/torn_pieces.rs",
    "sink.rs",
    "staged.rs",
    "store.rs",
    "straighten.rs",
    "stream_place.rs",
    "syncs.rs",
    "unsaved.rs",
    "write/mod.rs",
];
/// What names it.
const DIRECT: [&str; 11] = [
    "std::fs::",
    "File::open(",
    "FileSource",
    "ChainFollower::",
    "MappedTape::",
    "chain::piece_files(",
    "path.exists()",
    "path.is_dir()",
    "path.is_file()",
    ".try_exists()",
    "path.metadata()",
];

#[test]
fn no_reader_names_the_file_system_itself() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    let mut folders = vec![src.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).expect("the sources") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let name = path.strip_prefix(&src).expect("a source").to_string_lossy().replace('\\', "/");
            if NAME_THE_FILE_SYSTEM.contains(&name.as_str()) || is_of_tests(&name) {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("a source");
            let code = text.split("\n#[cfg(test)]\nmod ").next().unwrap_or_default();
            let named = code.lines().filter(|l| !l.trim_start().starts_with("//") && DIRECT.iter().any(|d| l.contains(d)));
            found.extend(named.map(|l| format!("{name}: {}", l.trim())));
        }
    }
    assert_eq!(found, Vec::<String>::new(), "a reader asks its StoreFiles instead");
}

/// Whether source `name` is a module of unit tests.
fn is_of_tests(name: &str) -> bool {
    name.ends_with("tests.rs") || name == "clock_names/anew.rs"
}

/// A service hands its followers and measures to several threads: they stay `Send` and `Sync` over any files.
#[test]
fn followers_are_shared_between_threads() {
    const fn shared<T: Send + Sync>() {}
    const { shared::<Follow>() };
    const { shared::<Measure>() };
}
