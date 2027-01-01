//! An open to write that is refused leaves every file of the project as it was, its bytes and its length (CORE-273), however
//! often it is tried. What a resume repairs first, a torn end cut off, an index behind a lost end, a piece begun or ended, is
//! written once nothing refuses the open any more.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_store::{
    CloseAs, Follow, ProjectFile, ProjectLayout, ProjectOptions, Refused, RunOptions, Store, StoreError, StoreOptions, StoreWriter,
};
use eventfull_time::Tick;
use ww_tape::{BlockKind, ElementDesc, FileBlocks};

use crate::common::{self, project_path};
use crate::series::{voltage, wave_i32};

const LAYOUTS: [ProjectLayout; 2] = [ProjectLayout::File, ProjectLayout::Pieces];

fn options(layout: ProjectLayout) -> StoreOptions {
    StoreOptions::new(ProjectOptions { layout, ..ProjectOptions::deterministic() })
}

/// The bytes of every file under a folder, by its path there.
type Files = BTreeMap<PathBuf, Vec<u8>>;

fn files(dir: &Path) -> Files {
    fn take(root: &Path, dir: &Path, out: &mut Files) {
        for entry in std::fs::read_dir(dir).expect("listed") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                take(root, &path, out);
            } else {
                let name = path.strip_prefix(root).expect("within").to_path_buf();
                out.insert(name, std::fs::read(&path).expect("read"));
            }
        }
    }
    let mut out = Files::new();
    take(dir, dir, &mut out);
    out
}

/// A project of its own holding `files`; its folder and its path.
fn placed(files: &Files) -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().expect("scratch");
    for (name, bytes) in files {
        let path = root.path().join(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("made");
        std::fs::write(path, bytes).expect("written");
    }
    let path = project_path(root.path());
    (root, path)
}

/// Where each block of `bytes` lies, and its kind.
fn blocks(bytes: &[u8]) -> Vec<(Range<usize>, BlockKind)> {
    let mut out = Vec::new();
    let mut blocks = FileBlocks::new(bytes);
    while let Some(block) = blocks.next_block() {
        let (kind, len) = block.map(|b| (b.kind, b.bytes().len())).expect("good");
        let at = usize::try_from(blocks.offset()).expect("in memory");
        out.push((at..at + len, kind));
    }
    out
}

/// The ends of a file of `blocks`, each from its close to behind its tail.
fn ends(blocks: &[(Range<usize>, BlockKind)]) -> Vec<Range<usize>> {
    let pairs = blocks.windows(2).filter(|w| w[0].1 == BlockKind::Close && w[1].1 == BlockKind::Tail);
    pairs.map(|w| w[0].0.start..w[1].0.end).collect()
}

fn begin(store: &Store, seed: u8) -> common::W<StoreWriter> {
    let mut w = common::W::new(store.begin_run(&common::run_record(seed.into()), RunOptions::deterministic()).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let codec = eventfull_store::default_codec(ElementDesc::of(ww_tape::Element::I32));
    w.add_series_track(&voltage(), Tick(0), codec).expect("voltage");
    w.push_samples(10, &wave_i32(3_000, seed.into())).expect("samples");
    w
}

/// A project of a closed run and two sessions that put a note each.
fn twice_edited(layout: ProjectLayout) -> Files {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let session = |work: &dyn Fn(&Store)| {
        let store = Store::open(&path, options(layout)).expect("opened");
        work(&store);
        store.close().expect("closed");
    };
    session(&|store| {
        begin(store, 1).close(CloseAs::Closed).expect("closed");
    });
    session(&|store| {
        crate::check::marker(store, "note 1");
    });
    session(&|store| {
        crate::check::marker(store, "note 2");
    });
    files(root.path())
}

fn newest(files: &mut Files) -> &mut Vec<u8> {
    files.values_mut().next_back().expect("a piece")
}

/// The texts of the notes of the project at `path`.
fn notes(path: &Path) -> Vec<String> {
    let state = ProjectFile::read_state(path).expect("the state reads");
    let text = |i: &eventfull_core::UserItemOwned| String::from_utf8_lossy(&i.payload.value).into_owned();
    state.items.values().map(text).collect()
}

/// A project whose resume has something to write before the store knows whether it takes the project.
struct Hurt {
    what: String,
    files: Files,
    /// Nothing proves the state of its folder alone once the writer goes on: it is never opened to write
    is_hole: bool,
}

/// Every way a resume has something to write.
fn hurt(layout: ProjectLayout) -> Vec<Hurt> {
    let whole = twice_edited(layout);
    let kinds = blocks(newest(&mut whole.clone()));
    let all = ends(&kinds);
    let (last, older) = all.split_last().expect("three ends");
    assert_eq!(older.len(), 2, "{kinds:?}");
    let mut out = Vec::new();
    let mut add = |what: String, hurt: &dyn Fn(&mut Vec<u8>), is_hole| {
        let mut files = whole.clone();
        hurt(newest(&mut files));
        out.push(Hurt { what, files, is_hole });
    };
    // an older end lost, and no index that leads past it
    let is_folder = layout == ProjectLayout::Pieces;
    let tail = last.end - ww_tape::piece::TAIL_LEN;
    let torn = [last.start + 20, tail, tail + 20, last.end - 1];
    for len in torn {
        add(format!("torn at {len}"), &|b| b.truncate(len), false);
    }
    add("the last close lost".into(), &|b| b[last.start..tail].fill(0), false);
    for (n, end) in older.iter().enumerate() {
        // the second end's index leads past the first
        let is_hole = is_folder && n > 0;
        add(format!("{end:?} lost"), &|b| b[end.clone()].fill(0), false);
        for len in torn {
            let lose = |b: &mut Vec<u8>| {
                b[end.clone()].fill(0);
                b.truncate(len);
            };
            add(format!("{end:?} lost, torn at {len}"), &lose, is_hole);
        }
    }
    add(
        "both older ends lost, torn".into(),
        &|b| {
            for end in older {
                b[end.clone()].fill(0);
            }
            b.truncate(tail);
        },
        is_folder,
    );
    out.push(killed(layout));
    if layout == ProjectLayout::Pieces {
        out.extend(cut_short());
    }
    out
}

/// A project whose writer was killed with a run open, its last block torn.
fn killed(layout: ProjectLayout) -> Hurt {
    let (root, path) = placed(&twice_edited(layout));
    let store = Store::open(&path, options(layout)).expect("opened");
    let mut run = begin(&store, 2);
    run.push_samples(10, &wave_i32(60_000, 3)).expect("samples");
    store.project().flush().expect("flushed");
    let mut files = files(root.path());
    let bytes = newest(&mut files);
    bytes.truncate(bytes.len() - 7);
    Hurt { what: "killed in a run".into(), files, is_hole: false }
}

/// A folder whose writer was killed between two pieces, and one killed in the first blocks of the newest.
fn cut_short() -> Vec<Hurt> {
    let (root, path) = placed(&twice_edited(ProjectLayout::Pieces));
    let store = Store::open(&path, options(ProjectLayout::Pieces)).expect("opened");
    store.cut().expect("cut");
    store.project().flush().expect("flushed");
    let cut = files(root.path());
    assert!(cut.len() > 1, "a piece more");
    let mut out = Vec::new();
    let mut before = cut.clone();
    before.pop_last();
    out.push(Hurt {
        what: "killed before the next piece".into(),
        files: before,
        is_hole: false,
    });
    let first: Vec<_> = blocks(newest(&mut cut.clone())).into_iter().take(6).collect();
    for (at, kind) in first {
        let mut files = cut.clone();
        newest(&mut files).truncate(at.end - 3);
        out.push(Hurt {
            what: format!("the next piece torn in its {kind:?} at {}", at.start),
            files,
            is_hole: false,
        });
    }
    out
}

/// Another project, to rest on.
fn another(root: &Path) -> Arc<Store> {
    let path = project_path(root);
    let other = ProjectOptions::new(eventfull_core::Actor { id: eventfull_core::ActorId(3), session: 1 }, "other");
    Store::open(&path, StoreOptions::new(other)).expect("made").close().expect("closed");
    Arc::new(Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("read"))
}

/// `open`, refused three times over `what`, leaves the files under `root` as they were.
fn refused(root: &Path, what: &str, open: impl Fn() -> Result<Store, StoreError>, is_it: impl Fn(&StoreError) -> bool) {
    let before = files(root);
    for n in 1..=3 {
        match open() {
            Ok(_) => panic!("{what}: opened at try {n}"),
            Err(e) => assert!(is_it(&e), "{what}: {e:?}"),
        }
        let after = files(root);
        let lens = |files: &Files| files.iter().map(|(p, b)| (p.clone(), b.len())).collect::<Vec<_>>();
        assert_eq!(lens(&after), lens(&before), "{what}, try {n}");
        assert!(after == before, "{what}, try {n}: other bytes");
    }
}

/// Refused by what the project is asked to rest on, which its entries say, and by a file in the way that the open removes: nothing
/// is written. Once nothing is in the way it opens, and every note is there.
#[test]
fn an_open_refused_after_its_resume_changes_no_file() {
    let other = tempfile::tempdir().expect("scratch");
    let base = another(other.path());
    for layout in LAYOUTS {
        for Hurt { what, files, is_hole } in hurt(layout) {
            let what = format!("{layout:?}, {what}");
            let (root, path) = placed(&files);
            if is_hole {
                refused(root.path(), &what, || Store::open(&path, options(layout)), StoreError::is_damaged_end);
                continue;
            }
            let on_base = || Store::open_on(&path, options(layout), Arc::clone(&base));
            refused(root.path(), &what, on_base, |e| matches!(e, StoreError::Refused(Refused::Base { .. })));
            // a folder where a compact's part file would be: it can't be removed as one
            let part = eventfull_store::layout::compact_part(&path);
            std::fs::create_dir(&part).expect("made");
            let plain = || Store::open(&path, options(layout));
            refused(root.path(), &what, plain, |e| matches!(e, StoreError::Io { .. }));
            std::fs::remove_dir(&part).expect("removed");

            let store = plain().unwrap_or_else(|e| panic!("{what}: {e:?}"));
            assert_eq!(store.project().state().items.len(), 2, "{what}");
            crate::check::marker(&store, "note 3");
            store.close().expect("closed");
            assert_eq!(notes(&path), ["note 1", "note 2", "note 3"], "{what}");
            Store::open(&path, options(layout)).unwrap_or_else(|e| panic!("{what}, again: {e:?}"));
        }
    }
}

/// A project resting on one that isn't found, its end torn: refused, nothing written; given its base it opens.
#[test]
fn an_open_without_its_base_changes_no_file() {
    let other = tempfile::tempdir().expect("scratch");
    let base = another(other.path());
    for layout in LAYOUTS {
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let on_base = || Store::open_on(&path, options(layout), Arc::clone(&base));
        let store = on_base().expect("made");
        crate::check::marker(&store, "note 1");
        store.close().expect("closed");
        let mut torn = files(root.path());
        newest(&mut torn).pop();
        let (name, bytes) = torn.last_key_value().expect("a piece");
        std::fs::write(root.path().join(name), bytes).expect("written");
        let plain = || Store::open(&path, options(layout));
        refused(root.path(), &format!("{layout:?}"), plain, |e| matches!(e, StoreError::Reference(_)));
        assert_eq!(on_base().expect("opened").project().state().items.len(), 1);
    }
}

/// An older end lost with the entry before it, and nothing behind it that states a place: the entries can't be told apart. The
/// open is refused, nothing is written, and an open to read still reads what is before.
#[test]
fn an_open_refused_for_a_hole_changes_no_file() {
    for layout in LAYOUTS {
        let mut files = twice_edited(layout);
        let bytes = newest(&mut files);
        let kinds = blocks(bytes);
        let end = ends(&kinds)[1].clone();
        let holds = |at: &Range<usize>| bytes[at.clone()].windows(6).any(|w| w == b"note 1");
        let entry = kinds.iter().find(|(at, k)| *k == BlockKind::Records && holds(at)).expect("its entry").0.clone();
        let head = kinds.iter().find(|(at, _)| at.start == end.end).expect("an append head").0.clone();
        bytes[entry.start..end.end].fill(0);
        bytes.truncate(head.end);
        let (root, path) = placed(&files);
        let plain = || Store::open(&path, options(layout));
        refused(root.path(), &format!("{layout:?}"), plain, StoreError::is_damaged_end);
        Store::open_read(&path, options(layout), Follow::OnRefresh).expect("opened to read");
    }
}

/// An open that had nothing to repair writes nothing until something is written, as before.
#[test]
fn an_open_of_a_whole_project_changes_no_file() {
    for layout in LAYOUTS {
        let (root, path) = placed(&twice_edited(layout));
        let before = files(root.path());
        let store = Store::open(&path, options(layout)).expect("opened");
        assert!(files(root.path()) == before, "opened");
        store.close().expect("closed");
        assert!(files(root.path()) == before, "closed");
    }
}
