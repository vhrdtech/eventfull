//! Paths that go along with a copy, a save, a compact and a trim (CORE-236): every value, every older version, the tables
//! and the bytes they name. Paths of a project beneath another are read from that project, never merged.

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{
    BlobRef, EventsDef, Missing, PathContentOwned, PathValueOwned, Refusal, RunId, TrackId, WIRE_OF_OWNED_CLOCKS, reads_wire,
};
use eventfull_store::check::{Verdict, check};
use eventfull_store::{
    CloseAs, EventsOptions, Follow, MEMORY_BYTES_MIN, MemoryBound, PathPage, ProjectLayout, ProjectOptions, ReferenceError, Refused,
    RunRefused, Store, StoreError, StoreOptions, StoredPathVersion,
};
use eventfull_time::{Clock, ClockKey, Tick};
use exact_units::Count;
use ww_tape::TrackDefOwned;

use crate::common::{self, project_path};
use crate::common_paths::{FILE, SETTING, TABLE, file, open, put, read, remove, value};
use crate::live::options;
use crate::paths::renamed_in_file;
use crate::prune::id;
use crate::references::own_id;

/// The clock that counts a table's rows.
const ROWS: ClockKey = ClockKey(0x0de5);
/// Rows of each table.
const ROWS_LEN: u8 = 40;
/// A path that was removed.
const GONE: &str = "scripts/gone";
/// A bound no test comes near.
const BOUND: MemoryBound = MemoryBound::keeping(1 << 30, 1 << 29);

/// Where a table's columns lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Columns {
    InProject,
    InStream,
    Both,
}

fn gain() -> TrackDefOwned {
    common::track(1, 1, "table.gain", "a", EventsDef::INSTANTS)
}

fn phase() -> TrackDefOwned {
    common::track(2, 1, "table.phase", "a", EventsDef::INSTANTS)
}

/// A closed run of the rows of a table told apart by `n`.
fn table(store: &Store, n: u8, columns: Columns) -> RunId {
    let begun = store.begin_run(&common::run_record(u64::from(n)), options(4, 0)).expect("begin");
    let mut w = common::W::new(begun);
    assert_eq!(w.add_clock(&Clock::places(ROWS, "rows".into())).expect("the rows"), 1);
    if columns != Columns::InStream {
        w.add_events_track(&gain()).expect("a column");
        for row in 0..ROWS_LEN {
            w.push(1, Tick(row.into()), Tick(row.into()), 0, &[n, row]).expect("a cell");
        }
    }
    if columns != Columns::InProject {
        let own = EventsOptions { window: None, chain: crate::common::own_events() };
        let mut cells = w.add_events_track_with(&phase(), own).expect("a column in its own file");
        for row in 0..ROWS_LEN {
            cells.push(Tick(row.into()), Tick(row.into()), 0, &[row, n]).expect("a cell");
        }
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

/// The row and the bytes of each cell of a column of run `run`.
fn cells(store: &Store, run: RunId, column: TrackId) -> Vec<(i64, Vec<u8>)> {
    let r = store.read_run(run).expect("the run");
    let read = r.chain_of(column).items(column, None).expect("the cells");
    assert_eq!(read.stopped, None, "every cell reads");
    common::starts_payloads(&read.items)
}

fn stored(store: &Store, bytes: &[u8]) -> BlobRef {
    let mut writer = store.blob_writer();
    writer.write(bytes).expect("a part");
    writer.finish().expect("stored")
}

/// The value `n` that names run `run`.
fn of_run(n: u8, run: RunId) -> PathValueOwned {
    PathValueOwned { runs: vec![run], ..value(n) }
}

/// What [fill] put into a project.
#[derive(Debug, Clone, Copy)]
struct Filled {
    columns: Columns,
    /// The runs of the table: the one only its older version names, the one it names now
    runs: [RunId; 2],
    /// The bytes of the file, likewise
    blobs: [BlobRef; 2],
}

/// A table and a file with two versions each, a path removed, and one put and undone.
fn fill(store: &Store, columns: Columns) -> Filled {
    let runs = [table(store, 1, columns), table(store, 2, columns)];
    let blobs = [stored(store, b"first"), stored(store, b"second")];
    let [old, new] = [0, 1].map(|k| vec![put(TABLE, of_run(1, runs[k])), put(FILE, file(blobs[k]))]);
    store.edit_paths([old, vec![put(GONE, value(1))]].concat()).expect("the first versions");
    store.edit_paths([new, vec![remove(GONE)]].concat()).expect("the second versions");
    store.edit_paths(vec![put(SETTING, value(9))]).expect("put");
    store.undo().expect("undone");
    Filled { columns, runs, blobs }
}

/// All that a project says of the paths of [fill].
#[derive(Debug, PartialEq)]
struct Told {
    below: Vec<PathPage>,
    now: Vec<Option<PathValueOwned>>,
    versions: Vec<Vec<StoredPathVersion>>,
    cells: Vec<Vec<(i64, Vec<u8>)>>,
    bytes: Vec<Vec<u8>>,
}

impl Told {
    fn by(store: &Store, filled: &Filled) -> Self {
        let paths = [TABLE, FILE, GONE, SETTING];
        let gain = (filled.columns != Columns::InStream).then(|| id(&gain()));
        let phase = (filled.columns != Columns::InProject).then(|| id(&phase()));
        let columns: Vec<TrackId> = gain.into_iter().chain(phase).collect();
        let told = Self {
            below: ["files", "data", "scripts", "settings"].map(|f| store.paths_below(f, None, Count::new(100))).into(),
            now: paths.map(|p| store.path_value(p)).into(),
            versions: paths.map(|p| store.path_versions(p)).into(),
            cells: filled.runs.iter().flat_map(|run| columns.iter().map(|c| cells(store, *run, *c))).collect(),
            bytes: filled.blobs.iter().map(|b| read(store, b)).collect(),
        };
        assert_eq!(told.versions.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2, 2, 0], "every version is told");
        assert!(told.cells.iter().all(|c| c.len() == usize::from(ROWS_LEN)), "every row is there");
        assert_eq!(told.bytes, [&b"first"[..], b"second"]);
        told
    }
}

/// Whether the build before paths reads the file `path`.
fn older_reads(path: &Path) -> bool {
    let bytes = std::fs::read(path).expect("the file");
    reads_wire(WIRE_OF_OWNED_CLOCKS, crate::format::wire_of(&bytes))
}

fn assert_whole(path: &Path) {
    let checked = check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(checked.verdict(), Verdict::Whole, "{checked:?}");
}

crate::common::on_both_layouts! {
fn a_copy_sent_elsewhere_holds_every_path_version_table_and_file() {
    let (here, there) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let store = open(&project_path(here.path()));
    let filled = fill(&store, Columns::Both);
    let told = Told::by(&store, &filled);
    let (sent, runs) = (there.path().join("sent.wwt"), there.path().join("runs.wwt"));
    store.transfer(&sent).expect("sent");
    store.copy_runs(store.project().id(), &filled.runs.into(), &runs).expect("copied with its runs");
    drop(store);
    drop(here);
    for path in [&sent, &runs] {
        assert_whole(path);
        assert!(!older_reads(path), "a build without paths refuses it");
        let store = open(path);
        assert_eq!(Told::by(&store, &filled), told, "{}", path.display());
        store.edit_paths(vec![put(GONE, value(4))]).expect("written on");
    }
}
}

#[test]
fn a_memory_project_saved_holds_every_path_version_table_and_file() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::memory(StoreOptions::deterministic(), BOUND).expect("memory");
    let filled = fill(&store, Columns::InProject);
    let told = Told::by(&store, &filled);
    let mut bytes = Vec::new();
    store.write_file_bytes(&mut bytes).expect("saved as bytes");
    let loaded = Store::from_file_bytes(&bytes, StoreOptions::deterministic(), BOUND).expect("loaded");
    assert_eq!(Told::by(&loaded, &filled), told, "from bytes");
    let path = root.path().join("saved.wwt");
    store.spill(&path).expect("saved");
    assert_eq!(Told::by(&store, &filled), told, "read on after the save");
    store.close().expect("close");
    drop(store);
    assert_whole(&path);
    assert!(!older_reads(&path), "a build without paths refuses it");
    assert_eq!(Told::by(&open(&path), &filled), told, "opened from the file");
}

crate::common::on_both_layouts! {
/// The run and the bytes only an older version names stay, so the version can be put back; a hidden run no version names
/// goes.
fn a_compact_keeps_what_an_older_version_names() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let filled = fill(&store, Columns::Both);
    let spare = table(&store, 3, Columns::Both);
    let undone = table(&store, 4, Columns::Both);
    store.edit_paths(vec![put(SETTING, of_run(4, undone))]).expect("put");
    store.undo().expect("undone");
    let told = Told::by(&store, &filled);
    let [old, new] = filled.runs;
    for run in [old, spare, undone] {
        store.delete_run(run).expect("hidden");
    }
    let in_use = store.delete_run(new);
    assert!(matches!(in_use, Err(StoreError::Project(Refusal::Shown { run })) if run == new), "{in_use:?}");

    let done = store.compact().expect("compact");
    let mut gone = vec![spare, undone];
    gone.sort();
    assert_eq!((done.runs, done.kept, done.attachments), (gone, vec![old], Vec::new()));
    assert_eq!(Told::by(&store, &filled), told, "after the compact");
    drop(store);
    assert_whole(&path);
    assert!(!older_reads(&path), "a build without paths refuses it");

    let store = open(&path);
    assert_eq!(Told::by(&store, &filled), told, "opened again");
    let again = store.compact().expect("nothing to remove");
    assert_eq!((again.bytes_freed(), again.runs, again.kept), (0, Vec::new(), vec![old]));
    store.restore_run(old).expect("the run comes back");
    store.edit_paths(vec![put(TABLE, of_run(1, old))]).expect("the older version put back");
    assert_eq!(store.path_value(TABLE), Some(of_run(1, old)));
}
}

/// Before the rename the project is the old file beside a part of the new one; after it, the new file.
#[test]
fn a_compact_killed_at_any_step_leaves_every_path() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let filled = fill(&store, Columns::InProject);
    let spare = table(&store, 3, Columns::InProject);
    let told = Told::by(&store, &filled);
    store.delete_run(filled.runs[0]).expect("hidden");
    store.delete_run(spare).expect("hidden");
    store.project().flush().expect("flush");
    let before = std::fs::read(&path).expect("the file");
    assert_eq!(store.compact().expect("compact").runs, [spare]);
    drop(store);
    let after = std::fs::read(&path).expect("the compacted file");

    let boundaries = crate::recover::boundaries(&after);
    assert!(boundaries.len() > 8, "the copy takes blocks: {boundaries:?}");
    for cut in boundaries.into_iter().flat_map(|at| [at, at + 7]).filter(|at| *at <= after.len()) {
        let killed = tempfile::tempdir().expect("scratch");
        let path = project_path(killed.path());
        std::fs::write(&path, &before).expect("the old file");
        std::fs::write(eventfull_store::layout::compact_part(&path), &after[..cut]).expect("a part of the new one");
        let store = open(&path);
        assert_eq!(Told::by(&store, &filled), told, "cut at {cut} of {}", after.len());
        assert!(!store.project().state().runs[&spare].removed, "cut at {cut}: not compacted");
    }
    assert_eq!(Told::by(&open(&path), &filled), told, "renamed");
}

fn in_pieces() -> StoreOptions {
    let project = ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() };
    StoreOptions { project, ..StoreOptions::deterministic() }
}

fn open_pieces(path: &Path) -> Store {
    Store::open(path, in_pieces()).expect("open")
}

/// Copy the piece files in `from` that `to` lacks.
fn copy_pieces(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a folder");
    for f in ww_tape_fs::chain::piece_files(from).expect("the pieces") {
        let to = to.join(f.path.file_name().expect("a name"));
        if !to.exists() {
            std::fs::copy(&f.path, to).expect("copied");
        }
    }
}

crate::common::on_both_layouts! {
/// A table has no place in time, so it is not in the pieces a trim keeps or out of them: the trim stops before it, and
/// the pieces before it go.
fn a_trim_keeps_every_table_and_file_whole() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p");
    let store = open_pieces(&path);
    let early = stored(&store, b"in the first piece");
    store.edit_paths(vec![put("files/early", file(early))]).expect("put");
    store.edit_paths(vec![put("files/early", value(1))]).expect("put");
    store.cut().expect("cut");
    let filled = fill(&store, Columns::Both);
    store.cut().expect("cut");
    let recorded = table(&store, 5, Columns::InProject);
    store.cut().expect("cut");
    let told = Told::by(&store, &filled);
    let early_told = store.path_versions("files/early");
    store.project().flush().expect("flush");
    let whole = root.path().join("whole");
    copy_pieces(&path, &whole);

    let trimmed = store.project().trim(3).expect("trim");
    let mut runs = filled.runs.to_vec();
    runs.sort();
    assert_eq!((trimmed.removed, trimmed.held_by), (1, runs.clone()), "only the piece before the tables goes");
    let again = store.project().trim(3).expect("trim again");
    assert_eq!((again.removed, again.held_by), (0, runs));
    let assert_kept = |store: &Store, what: &str| {
        assert_eq!(Told::by(store, &filled), told, "{what}");
        assert_eq!(store.path_versions("files/early"), early_told, "{what}");
        assert_eq!(read(store, &early), b"in the first piece", "{what}: bytes only an older version names");
        assert_eq!(cells(store, recorded, id(&gain())).len(), usize::from(ROWS_LEN), "{what}");
    };
    assert_kept(&store, "after the trim");
    drop(store);
    for piece in ww_tape_fs::chain::piece_files(&path).expect("the pieces") {
        assert!(!older_reads(&piece.path), "a build without paths refuses piece {}", piece.seq);
    }
    // killed after the last write and before the first piece went
    let killed = root.path().join("killed");
    copy_pieces(&path, &killed);
    copy_pieces(&whole, &killed);
    // the tables' columns in files of their own lie beside the folder
    let streams = eventfull_store::layout::files_dir(&killed);
    crate::common::copy_tree(&eventfull_store::layout::files_dir(&path), &streams);
    assert_kept(&open_pieces(&path), "opened again");
    assert_kept(&open_pieces(&killed), "with the first piece still there");
}
}

crate::common::on_both_layouts! {
/// A put taken back is no version: its table goes with its piece. A table in stream files loses nothing to a trim.
fn a_trim_goes_on_past_a_table_no_version_names() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p");
    let store = open_pieces(&path);
    let (gone, streamed) = (table(&store, 1, Columns::InProject), table(&store, 2, Columns::InStream));
    store.edit_paths(vec![put(SETTING, of_run(2, streamed))]).expect("put");
    store.cut().expect("cut");
    // after the cut: in a folder, an entry before one is not undone
    store.edit_paths(vec![put(TABLE, of_run(1, gone))]).expect("put");
    let held = store.project().trim(1).expect("trim");
    assert_eq!((held.removed, held.held_by), (0, vec![gone]));

    store.undo().expect("undone");
    let trimmed = store.project().trim(1).expect("trim");
    assert_eq!((trimmed.removed, trimmed.held_by), (1, Vec::new()));
    let assert_left = |store: &Store, what: &str| {
        assert!(!store.project().state().runs.contains_key(&gone), "{what}");
        assert_eq!((store.path_value(TABLE), store.path_versions(TABLE)), (None, Vec::new()), "{what}");
        assert_eq!(store.path_value(SETTING), Some(of_run(2, streamed)), "{what}");
        assert_eq!(cells(store, streamed, id(&phase())).len(), usize::from(ROWS_LEN), "{what}");
    };
    assert_left(&store, "after the trim");
    drop(store);
    assert_left(&open_pieces(&path), "opened again");
}
}

/// The run of a put taken back went with its piece: a redo of the put is refused, and nothing of it is applied.
#[test]
fn a_redo_does_not_bring_back_a_table_a_trim_took() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open_pieces(&root.path().join("p"));
    let gone = table(&store, 1, Columns::InProject);
    store.cut().expect("cut");
    store.edit_paths(vec![put(SETTING, value(3)), put(TABLE, of_run(1, gone))]).expect("put");
    store.undo().expect("undone");
    assert_eq!(store.project().trim(1).expect("trim").removed, 1);
    let before = store.project().state();
    let redone = store.redo();
    assert!(
        matches!(redone, Err(StoreError::Project(Refusal::Missing(Missing::Run(run)))) if run == gone),
        "{redone:?}"
    );
    assert_eq!(store.project().state(), before, "nothing applied");
    assert_eq!((store.path_value(SETTING), store.path_value(TABLE)), (None, None));
}

crate::common::on_both_layouts! {
fn a_column_of_a_table_is_not_pruned_while_a_version_names_it() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let filled = fill(&store, Columns::Both);
    let undone = table(&store, 3, Columns::InStream);
    store.edit_paths(vec![put(SETTING, of_run(3, undone))]).expect("put");
    let track = id(&phase());
    let columns = |store: &Store| [filled.runs[0], filled.runs[1], undone].map(|run| cells(store, run, track));
    let before = columns(&store);
    for (run, path) in [(filled.runs[0], TABLE), (filled.runs[1], TABLE), (undone, SETTING)] {
        let refused = store.prune_track(run, track);
        let named = RunRefused::NamedByPath { run, track, path: path.to_owned() };
        assert!(matches!(&refused, Err(StoreError::Runs(why)) if *why == named), "{refused:?}");
    }
    assert_eq!(columns(&store), before, "nothing pruned");
    store.undo().expect("undone");
    store.prune_track(undone, track).expect("no version names it");
}
}

/// The pieces of a table stay in a memory project that drops its oldest: data past the bound is refused instead. Once the
/// put is taken back, they go and data is taken again.
#[test]
fn a_dropping_memory_project_keeps_a_table_a_path_names() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let run = table(&store, 1, Columns::InProject);
    store.edit_paths(vec![put(TABLE, of_run(1, run))]).expect("put");
    let column = id(&gain());
    let whole = cells(&store, run, column);

    let mut w = common::W::new(store.begin_run(&common::run_record(2), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&gain()).expect("a track");
    let payload = [7; 1024];
    let mut tick = 0;
    let mut told = None;
    let refused = loop {
        match w.push(1, Tick(tick), Tick(tick), 0, &payload) {
            Ok(()) => tick += 1,
            Err(e) => break e,
        }
        if store.memory_held().expect("in memory").expect("held").warned {
            told = told.or(store.memory_kept().expect("read"));
        }
        assert!(tick < 100_000, "the bound refuses data");
    };
    let told = told.expect("told before data is refused");
    assert_eq!((told.run, told.path.as_str(), told.bytes_max, told.over), (run, TABLE, MEMORY_BYTES_MIN, 0));
    let StoreError::Runs(RunRefused::KeptByPath { run: of, path, over, bytes_max }) = refused else {
        panic!("not refused for the path: {refused:?}");
    };
    assert_eq!((of, path.as_str(), bytes_max), (run, TABLE, MEMORY_BYTES_MIN));
    assert!(over > 0, "the bound is passed");
    assert!(store.memory_held().expect("in memory").expect("held").full);
    assert_eq!(cells(&store, run, column), whole, "every row is there");
    assert_eq!(store.evicted(run, column), Vec::new());

    store.undo().expect("undone");
    assert!(!store.memory_held().expect("in memory").expect("held").full);
    assert_eq!(store.memory_kept().expect("read"), None);
    assert!(!store.evicted(run, column).is_empty(), "no path needs it");
    w.push(1, Tick(tick), Tick(tick), 0, &payload).expect("data is taken again");
    w.close(CloseAs::Closed).expect("close");
}

/// A path of the length of [BROKEN], which breaks a rule of names: a slot so named is left out.
const SOUND: &str = "data/ab/x";
const BROKEN: &str = "data/../x";

crate::common::on_both_layouts! {
/// The slots of a path that names a table break a rule: a trim and a prune can't tell which tables are named and remove
/// nothing, after a cut and another open too.
fn a_trim_and_a_prune_remove_nothing_while_slots_are_left_out() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p");
    let store = open_pieces(&path);
    let streamed = table(&store, 2, Columns::InStream);
    store.edit_paths(vec![put(SOUND, of_run(2, streamed))]).expect("put");
    store.cut().expect("cut");
    let stays = table(&store, 1, Columns::InProject);
    store.cut().expect("cut");
    assert_eq!(store.project().trim(1).expect("trim").removed, 1, "the slots alone hold the path from now on");
    drop(store);
    let pieces = || ww_tape_fs::chain::piece_files(&path).expect("the pieces");
    let renamed: usize = pieces().iter().map(|f| renamed_in_file(&f.path, SOUND, BROKEN)).sum();
    assert!(renamed >= 1, "its slots");

    let mut store = open_pieces(&path);
    let slots = store.project().lost().slots;
    assert!(slots > 0, "the open tells it");
    let assert_refused = |store: &Store, when: &str| {
        let trimmed = store.project().trim(2);
        let why = Refused::SlotsLeftOut { what: "a trim", slots };
        assert!(matches!(&trimmed, Err(StoreError::Refused(r)) if *r == why), "{when}: {trimmed:?}");
        let pruned = store.prune_track(streamed, id(&phase()));
        let why = Refused::SlotsLeftOut { what: "a prune", slots };
        assert!(matches!(&pruned, Err(StoreError::Refused(r)) if *r == why), "{when}: {pruned:?}");
        assert_eq!(cells(store, stays, id(&gain())).len(), usize::from(ROWS_LEN), "{when}");
        assert_eq!(cells(store, streamed, id(&phase())).len(), usize::from(ROWS_LEN), "{when}");
    };
    assert_refused(&store, "opened");
    store.cut().expect("cut");
    assert_refused(&store, "after a cut");
    drop(store);
    store = open_pieces(&path);
    assert_eq!(store.project().lost().slots, slots, "still in the file");
    assert_refused(&store, "opened again");
}
}

/// The same for a compact, in the file of a memory project that dropped its first pieces.
#[test]
fn a_compact_removes_nothing_while_slots_are_left_out() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let mut w = common::W::new(store.begin_run(&common::run_record(2), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&gain()).expect("a track");
    let mut tick = 0;
    while store.memory_held().expect("in memory").expect("held").dropped_pieces == 0 {
        assert!(tick < 100_000, "the bound drops pieces");
        w.push(1, Tick(tick), Tick(tick), 0, &[7; 1024]).expect("an item");
        tick += 1;
    }
    w.close(CloseAs::Closed).expect("close");
    let hidden = table(&store, 1, Columns::InProject);
    store.delete_run(hidden).expect("hidden");
    store.spill(&path).expect("saved");
    store.close().expect("close");
    drop(store);
    // dropped, not closed: no index states the hash of the slot
    let store = open(&path);
    store.edit_paths(vec![put(SOUND, value(1))]).expect("put");
    drop(store);
    assert!(renamed_in_file(&path, SOUND, BROKEN) >= 1, "its slots");

    let store = open(&path);
    let slots = store.project().lost().slots;
    assert!(slots > 0, "the open tells it");
    let refused = store.compact();
    let why = Refused::SlotsLeftOut { what: "a compact", slots };
    assert!(matches!(&refused, Err(StoreError::Refused(r)) if *r == why), "{refused:?}");
    store.restore_run(hidden).expect("its data is there");
    assert_eq!(cells(&store, hidden, id(&gain())).len(), usize::from(ROWS_LEN));
}

crate::common::on_both_layouts! {
/// Both sides have a table at one path: each is read from its own project, and an edit changes this side alone.
fn an_overlay_hides_no_path_of_its_base() {
    let (base, over) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let base_path = project_path(base.path());
    let store = open(&base_path);
    let filled = fill(&store, Columns::Both);
    let told = Told::by(&store, &filled);
    drop(store);
    let before = std::fs::read(&base_path).expect("the base");

    let read_base = Store::open_read(&base_path, StoreOptions::deterministic(), Follow::OnRefresh).expect("the base");
    let store = Store::open_on(&project_path(over.path()), StoreOptions::deterministic(), Arc::new(read_base)).expect("the overlay");
    let (own, beneath) = (store.project().id(), store.project().base().expect("a base"));
    assert_eq!(store.path_value(TABLE), None, "nothing of the base is merged");
    store.edit_paths(vec![put(TABLE, value(7))]).expect("put");
    let below = |s: &Store| s.paths_below("data", None, Count::new(9)).paths;
    let mine = store.store_of(own).expect("this side");
    assert_eq!(
        (mine.path_value(TABLE), mine.path_versions(TABLE).len(), below(&mine)),
        (Some(value(7)), 1, vec![TABLE.to_owned()])
    );
    let theirs = store.store_of(beneath).expect("the base's side");
    assert_eq!(Told::by(&theirs, &filled), told, "the base's side is whole");
    let refused = theirs.edit_paths(vec![remove(TABLE)]);
    assert!(matches!(refused, Err(StoreError::Refused(Refused::ReadOnly))), "{refused:?}");

    // taken over: its bytes are stored in this project first
    let blob = filled.blobs[1];
    let lost = store.edit_paths(vec![put(FILE, file(blob))]);
    assert!(
        matches!(lost, Err(StoreError::Project(Refusal::Missing(Missing::Blob(b)))) if b == blob),
        "{lost:?}"
    );
    assert_eq!(stored(&store, &read(&theirs, &blob)), blob);
    store.edit_paths(vec![put(FILE, file(blob))]).expect("taken over");
    drop((mine, theirs));
    drop(store);
    assert_eq!(std::fs::read(&base_path).expect("the base"), before, "nothing of the base was written");
}
}

crate::common::on_both_layouts! {
/// A project made self-contained keeps the paths of the one it references, told by that project's id: also of one
/// referenced for puts alone, no run of which it shows. A transfer of it takes them along from the copy.
fn a_referenced_projects_paths_go_along() {
    for whole in [false, true] {
        let root = tempfile::tempdir().expect("scratch");
        std::fs::create_dir(root.path().join("lib")).expect("a folder");
        let library = Store::open(&root.path().join("lib/x.wwt"), own_id()).expect("the library");
        let filled = fill(&library, Columns::Both);
        let spare = table(&library, 3, Columns::Both);
        library.delete_run(filled.runs[0]).expect("hidden, named by an older version alone");
        let (told, of) = (Told::by(&library, &filled), library.project().id());
        library.close().expect("close");
        drop(library);

        let path = project_path(root.path());
        let store = Store::open(&path, own_id()).expect("create");
        let unknown = store.store_of(of).map(|_| ());
        assert!(
            matches!(unknown, Err(StoreError::Reference(ReferenceError::Missing { project, .. })) if project == of),
            "{unknown:?}"
        );
        store.refer(of, "lib/x.wwt", whole).expect("refers");
        store.edit_paths(vec![put(TABLE, value(7))]).expect("put");
        let copied = store.self_contain().expect("copied beside it").copied;
        let runs = copied.get(&of).expect("the library is copied");
        assert!(filled.runs.iter().all(|run| runs.contains(run)), "whole {whole}: the tables' runs: {runs:?}");
        assert!(whole || !runs.contains(&spare), "a run neither shown nor named stays behind: {runs:?}");
        drop(store);
        std::fs::remove_dir_all(root.path().join("lib")).expect("the original is gone");

        let elsewhere = tempfile::tempdir().expect("scratch");
        let sent = project_path(elsewhere.path());
        let store = Store::open(&path, own_id()).expect("open");
        assert_eq!(
            Told::by(&store.store_of(of).expect("the library's side"), &filled),
            told,
            "whole {whole}: from the copy"
        );
        assert!(store.self_contain().expect("again").copied.is_empty(), "nothing more to copy");
        store.transfer(&sent).expect("sent");
        drop(store);
        drop(root);

        let store = Store::open(&sent, own_id()).expect("open");
        assert_eq!(store.path_value(TABLE), Some(value(7)));
        assert_eq!(Told::by(&store.store_of(of).expect("the library's side"), &filled), told, "whole {whole}: sent on");
        let refused = store.edit_paths(vec![remove(FILE)]);
        assert!(
            matches!(refused, Err(StoreError::Project(Refusal::User(_)))),
            "not a path of this project: {refused:?}"
        );
    }
}
}

/// A cut carries every version of every path, however many blocks of the file they take.
#[test]
fn a_cut_carries_more_paths_than_a_run_of_short_blocks_holds() {
    const PATHS: u32 = 9000;
    /// Of these, a block of 4 KiB holds one, and a run of blocks holds 4029 blocks
    const VALUE_BYTES: usize = 2500;
    let root = tempfile::tempdir().expect("scratch");
    let long = |n: u32| {
        let mut long = value(0);
        if let PathContentOwned::Typed(t) = &mut long.content {
            t.value = n.to_le_bytes().repeat(VALUE_BYTES / 4);
        }
        long
    };
    let path = |n: u32| format!("files/{n:05}");
    let all: Vec<u32> = (0..PATHS).collect();
    {
        let store = open(&project_path(root.path()));
        for some in all.chunks(500) {
            store.edit_paths(some.iter().map(|n| put(&path(*n), long(*n))).collect()).expect("put");
        }
        store.cut().expect("cut");
        store.edit_paths(vec![put(SETTING, value(1))]).expect("an edit after the cut");
    }
    let store = open(&project_path(root.path()));
    assert!(all.iter().all(|n| store.path_value(&path(*n)) == Some(long(*n))), "every value is there");
    assert_eq!(store.path_value(SETTING), Some(value(1)));
}
