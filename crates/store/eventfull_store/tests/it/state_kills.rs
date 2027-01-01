//! The project's state over kills, cuts, closes and trims (CORE-165): sequences of store calls beside a list of the states they
//! made. A project killed at any byte opens with one of them, never an older one than its pieces before held, and its newest
//! piece alone says the same as all of them.
//!
//! A bounded run goes with the tests; `STATE_KILLS_LEN` sets how many acts each sequence of the exhaustive one has, and
//! `PROPTEST_CASES` how many random ones run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use eventfull_core::PathValueOwned;
use eventfull_store::{ProjectFile, ProjectLayout, ProjectOptions, Refused, Store, StoreError, StoreOptions};
use proptest::prelude::*;
use ww_tape::{BlockKind, FileBlocks, Recovery};

use crate::common_paths::{put, remove, value};

type Paths = BTreeMap<String, PathValueOwned>;

/// The path every edit changes, so that no two states are alike.
const COUNT: &str = "data/count";
const GAIN: &str = "data/gain";
const PLOT: &str = "settings/plot";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    /// One edit of one path
    Edit,
    /// One edit that changes several paths and removes one
    Several,
    Cut,
    Close,
    /// Closed, and the close's record lost on disk, the tail after it whole
    CloseLost,
    /// Closed, opened again, an edit made and closed, and the older close and its tail lost on disk
    OlderEndLost,
    /// The writer killed, all it wrote on disk
    Kill,
    /// The writer killed and the newest piece torn, this share of 65536 of what may be lost kept
    Torn(u16),
    /// Every piece before the newest removed
    Trim,
}

/// A project in piece files and what its state must be.
struct Killed {
    root: tempfile::TempDir,
    store: Option<Store>,
    /// How often the project went on in a new folder
    folders: u32,
    /// The paths after each edit held, the oldest first
    states: Vec<Paths>,
    /// The first of [Self::states] a tear may leave: those before are in older pieces, or were when these went
    kept: usize,
    /// The bytes of the newest piece no tear takes: they were synced
    synced: u64,
    /// Edits made in all
    edits: u8,
    /// An end was lost: the pieces after it say that bytes were met nothing explains
    is_end_lost: bool,
    /// An older end was lost after another end was: nothing proves that no put went with it, so the pieces from it on may not
    /// hold the state alone
    is_doubted: bool,
    /// Older pieces were removed
    is_trimmed: bool,
}

fn options() -> StoreOptions {
    StoreOptions::new(ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() })
}

fn paths(folder: &Path) -> Paths {
    ProjectFile::read_state(folder).expect("the state reads").paths.into_iter().collect()
}

fn pieces(folder: &Path) -> Vec<PathBuf> {
    ww_tape_fs::chain::piece_files(folder).expect("listed").into_iter().map(|f| f.path).collect()
}

/// The files of `pieces` copied into the new folder `to`.
fn copy(pieces: &[PathBuf], to: &Path) {
    std::fs::create_dir(to).expect("a folder");
    for p in pieces {
        std::fs::copy(p, to.join(p.file_name().expect("a name"))).expect("copied");
    }
}

/// The bytes of the last close in the piece file `piece` lost: zeros.
fn lose_close(piece: &Path) {
    let mut bytes = std::fs::read(piece).expect("the piece");
    let mut close = None;
    let mut blocks = FileBlocks::with_recovery(&bytes[..], Recovery::Resync);
    while let Some(block) = blocks.next_block() {
        let Ok(block) = block else { continue };
        let (is_close, len) = (block.kind == BlockKind::Close, block.bytes().len());
        if is_close {
            let at = usize::try_from(blocks.offset()).expect("in memory");
            close = Some(at..at + len);
        }
    }
    bytes[close.expect("a close")].fill(0);
    std::fs::write(piece, bytes).expect("written");
}

/// The bytes of the close, and of its tail, with `behind` more closes after it in the piece file `piece` lost: zeros.
fn lose_older_end(piece: &Path, behind: usize) {
    let mut bytes = std::fs::read(piece).expect("the piece");
    let mut ends = Vec::new();
    let mut blocks = FileBlocks::with_recovery(&bytes[..], Recovery::Resync);
    while let Some(block) = blocks.next_block() {
        let Ok(block) = block else { continue };
        let (kind, len) = (block.kind, block.bytes().len());
        let at = usize::try_from(blocks.offset()).expect("in memory");
        match kind {
            BlockKind::Close => ends.push(at..at + len),
            // a tail whose close is lost ends nothing
            BlockKind::Tail => {
                if let Some(end) = ends.last_mut().filter(|e: &&mut std::ops::Range<usize>| e.end == at) {
                    end.end = at + len;
                }
            }
            _ => {}
        }
    }
    let older = ends.len().checked_sub(behind + 1).expect("an older end");
    bytes[ends[older].clone()].fill(0);
    std::fs::write(piece, bytes).expect("written");
}

impl Killed {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("scratch");
        let mut new = Self {
            root,
            store: None,
            folders: 0,
            states: vec![Paths::new()],
            kept: 0,
            synced: 0,
            edits: 0,
            is_end_lost: false,
            is_doubted: false,
            is_trimmed: false,
        };
        new.open();
        new.store().project().sync().expect("synced");
        new.synced = new.newest_len();
        new
    }

    fn folder(&self) -> PathBuf {
        self.root.path().join(self.folders.to_string())
    }

    fn store(&self) -> &Store {
        self.store.as_ref().expect("open")
    }

    fn open(&mut self) {
        self.store = Some(Store::open(&self.folder(), options()).expect("the project opens to write"));
    }

    fn edit(&mut self, several: bool) {
        self.edits += 1;
        let v = value(self.edits);
        let mut next = self.states.last().expect("a state").clone();
        let mut edits = vec![put(COUNT, v.clone())];
        next.insert(COUNT.into(), v.clone());
        if several {
            edits.push(put(GAIN, v.clone()));
            next.insert(GAIN.into(), v);
            if next.remove(PLOT).is_some() {
                edits.push(remove(PLOT));
            }
        } else {
            edits.push(put(PLOT, v.clone()));
            next.insert(PLOT.into(), v);
        }
        self.store().edit_paths(edits).expect("edited");
        self.states.push(next);
    }

    fn newest_len(&self) -> u64 {
        let newest = pieces(&self.folder()).pop().expect("a piece");
        std::fs::metadata(newest).expect("the piece").len()
    }

    /// The writer killed, the newest piece torn at `torn` of 65536 of what no sync kept; opened again to write.
    fn kill(&mut self, torn: Option<u16>) {
        self.store().project().flush().expect("flushed");
        let before = pieces(&self.folder());
        self.folders += 1;
        copy(&before, &self.folder());
        self.store = None;
        if let Some(share) = torn {
            let newest = pieces(&self.folder()).pop().expect("a piece");
            let len = self.newest_len();
            let left = self.synced + (len - self.synced) * u64::from(share) / 65536;
            let file = std::fs::OpenOptions::new().write(true).open(newest).expect("the piece");
            file.set_len(left).expect("torn");
        }
        self.open();
        self.store().project().flush().expect("flushed");
        // what the tear left is what the project goes on from
        let read = paths(&self.folder());
        let at = self.states.iter().rposition(|s| *s == read).expect("a state the project had");
        assert!(at >= self.kept, "state {at} is older than {}, which the pieces before held", self.kept);
        self.states.truncate(at + 1);
        self.synced = self.synced.min(self.newest_len());
    }

    fn act(&mut self, act: Act) {
        // after a kill the next call puts what the cut carried again, and no piece goes before it
        self.act_checked(act, !matches!(act, Act::Kill | Act::Torn(_)));
    }

    /// [Self::act], the newest piece checked alone too when `alone`.
    fn act_checked(&mut self, act: Act, alone: bool) {
        match act {
            Act::Edit => self.edit(false),
            Act::Several => self.edit(true),
            Act::Cut => {
                self.store().cut().expect("cut");
                (self.kept, self.synced) = (self.states.len() - 1, 0);
            }
            Act::Close => {
                self.store.take().expect("open").close().expect("closed");
                (self.kept, self.synced) = (self.states.len() - 1, self.newest_len());
                self.open();
            }
            Act::CloseLost => {
                self.store.take().expect("open").close().expect("closed");
                lose_close(&pieces(&self.folder()).pop().expect("a piece"));
                self.is_end_lost = true;
                let held = pieces(&self.folder()).len();
                (self.kept, self.synced) = (self.states.len() - 1, self.newest_len());
                self.open();
                if pieces(&self.folder()).len() > held {
                    // after a second lost close the open goes on in a piece of its own, which the disk holds
                    self.synced = self.newest_len();
                }
            }
            Act::OlderEndLost => {
                self.store.take().expect("open").close().expect("closed");
                self.open();
                self.edit(false);
                self.store.take().expect("open").close().expect("closed");
                lose_older_end(&pieces(&self.folder()).pop().expect("a piece"), 1);
                self.is_doubted |= core::mem::replace(&mut self.is_end_lost, true);
                match Store::open(&self.folder(), options()) {
                    Ok(store) => self.store = Some(store),
                    // the pieces that would prove the state are gone: refused at once, not after more is written
                    Err(StoreError::Refused(Refused::StateNotHeld)) if self.is_doubted && self.is_trimmed => return,
                    Err(e) => panic!("the project opens to write: {e:?}"),
                }
                // the open went on in a piece of its own, which the disk holds
                (self.kept, self.synced) = (self.states.len() - 1, self.newest_len());
            }
            Act::Kill => self.kill(None),
            Act::Torn(share) => self.kill(Some(share)),
            Act::Trim => {
                let project = self.store().project();
                let newest = project.pieces().expect("listed").last().expect("a piece").seq;
                let is_gone = match project.trim(newest) {
                    Ok(trimmed) => {
                        assert!(trimmed.left.is_none(), "every file before the newest goes");
                        true
                    }
                    // every piece stays, which the check then reads
                    Err(StoreError::Refused(Refused::StateNotHeld)) if self.is_doubted => false,
                    Err(e) => panic!("trimmed: {e:?}"),
                };
                project.sync().expect("synced");
                self.is_trimmed |= is_gone;
                (self.kept, self.synced) = (self.states.len() - 1, self.newest_len());
            }
        }
        self.check(alone);
    }

    /// The open store, a reader of every piece and, when `alone`, one of the newest alone have the last state.
    fn check(&self, alone: bool) {
        self.store().project().flush().expect("flushed");
        let want = self.states.last().expect("a state");
        let held: Paths = self.store().project().state().paths.into_iter().collect();
        assert_eq!(held, *want, "the open store");
        assert_eq!(paths(&self.folder()), *want, "every piece");
        if !alone {
            return;
        }
        let newest = pieces(&self.folder()).pop().expect("a piece");
        let alone = tempfile::tempdir_in(self.root.path()).expect("scratch");
        let folder = alone.path().join("p");
        copy(&[newest], &folder);
        match ProjectFile::read_state(&folder) {
            Ok(state) => assert_eq!(state.paths.into_iter().collect::<Paths>(), *want, "the newest piece alone"),
            Err(StoreError::Refused(Refused::StateNotHeld)) if self.is_doubted => {}
            Err(e) => panic!("the newest piece alone: {e:?}"),
        }
    }
}

/// `acts` run on a new project, each checked; a failure names them.
fn run(acts: &[Act]) {
    struct Told<'a>(&'a [Act], usize);
    impl Drop for Told<'_> {
        #[expect(clippy::print_stderr, reason = "the acts of a failed run, shown by the test harness")]
        fn drop(&mut self) {
            if std::thread::panicking() {
                eprintln!("act {} of {:?}", self.1, self.0);
            }
        }
    }
    let mut told = Told(acts, 0);
    let mut project = Killed::new();
    for (i, act) in acts.iter().enumerate() {
        told.1 = i;
        project.act(*act);
        if project.store.is_none() {
            break;
        }
    }
}

/// Every sequence of `STATE_KILLS_LEN` acts after an edit, 4 by default, the first of them `first`.
fn every_sequence(first: Act) {
    const ACTS: [Act; 7] = [
        Act::Edit,
        Act::Cut,
        Act::Kill,
        Act::Close,
        Act::CloseLost,
        Act::OlderEndLost,
        Act::Trim,
    ];
    let len: u32 = std::env::var("STATE_KILLS_LEN").map_or(4, |n| n.parse().expect("a number of acts"));
    for n in 0..ACTS.len().pow(len - 1) {
        let mut acts = vec![Act::Edit, first];
        let mut rest = n;
        for _ in 1..len {
            acts.push(ACTS[rest % ACTS.len()]);
            rest /= ACTS.len();
        }
        run(&acts);
    }
}

#[test]
fn every_short_sequence_after_an_edit_keeps_the_state() {
    every_sequence(Act::Edit);
}

#[test]
fn every_short_sequence_after_a_cut_keeps_the_state() {
    every_sequence(Act::Cut);
}

#[test]
fn every_short_sequence_after_a_kill_keeps_the_state() {
    every_sequence(Act::Kill);
}

#[test]
fn every_short_sequence_after_a_close_keeps_the_state() {
    every_sequence(Act::Close);
}

#[test]
fn every_short_sequence_after_a_lost_close_keeps_the_state() {
    every_sequence(Act::CloseLost);
}

#[test]
fn every_short_sequence_after_a_lost_older_end_keeps_the_state() {
    every_sequence(Act::OlderEndLost);
}

/// Older ends lost one after the other, the last close lost too, the older pieces gone.
#[test]
fn several_lost_ends_keep_the_state() {
    use Act::{Close, CloseLost, Cut, Edit, Kill, OlderEndLost, Several, Torn, Trim};
    run(&[Several, OlderEndLost, Cut, Trim, Edit, Kill]);
    run(&[Several, OlderEndLost, OlderEndLost, Several, Kill, Cut, Trim]);
    run(&[Several, OlderEndLost, CloseLost, Edit, Cut, Trim]);
    // the close after the first loss covers it, so the open that meets the second isn't told of it
    run(&[
        Cut,
        Several,
        Torn(44376),
        Trim,
        OlderEndLost,
        Kill,
        Several,
        Torn(10242),
        CloseLost,
        Close,
        Several,
        Cut,
    ]);
    run(&[Edit, Torn(34303), OlderEndLost, Edit, CloseLost, Close, Cut]);
}

/// An older end lost and the newer writer killed: the file reads up to the hole, so a write would start from an older state.
/// The open to write is refused, and an open to read gives the state as of the hole.
#[test]
fn an_older_end_lost_under_a_killed_writer_is_refused() {
    let mut project = Killed::new();
    project.act(Act::Several);
    let at_close = project.states.last().expect("a state").clone();
    project.act(Act::Close);
    project.edit(false);
    project.store().project().flush().expect("flushed");
    let folder = project.root.path().join("killed");
    copy(&pieces(&project.folder()), &folder);
    lose_older_end(&pieces(&folder).pop().expect("a piece"), 0);
    let refused = Store::open(&folder, options());
    assert!(matches!(&refused, Err(e) if e.is_damaged_end()), "{refused:?}");
    assert_eq!(paths(&folder), at_close, "it reads up to the hole");
}

/// The first blocks of the piece cut after an older end was lost, torn: the project takes edits all the same.
#[test]
fn a_piece_torn_after_a_lost_older_end_takes_edits() {
    use Act::{Close, Cut, Edit, OlderEndLost, Several, Torn, Trim};
    for share in [0, 8_000, 16_349, 28_350, 40_000] {
        run(&[OlderEndLost, Cut, Torn(share), Edit, Cut, Several, Trim]);
    }
    run(&[OlderEndLost, Cut, Torn(16349), Close, Edit, Cut, Several, Close, Trim, Edit]);
}

/// A kill in the first blocks of a piece, then a close with nothing written: the piece holds the state again before the
/// others go. They were all that held it, and the project no longer opened.
#[test]
fn a_piece_closed_after_a_kill_in_its_first_blocks_holds_the_state() {
    use Act::{Close, Cut, Edit, Torn, Trim};
    run(&[Edit, Cut, Torn(0), Close, Trim, Close, Edit]);
    run(&[Edit, Cut, Torn(0), Trim, Close, Edit]);
}

/// The orders that lost or aged keys of a tape written in groups of puts: a kill right after a cut, an edit of several
/// slots, a close, a cut, the older pieces gone.
#[test]
fn an_edit_right_after_a_cut_and_a_kill_is_the_newest_state() {
    use Act::{Close, Cut, Kill, Several, Torn, Trim};
    for acts in [
        &[Several, Cut, Kill, Several, Close, Cut, Trim, Kill][..],
        &[Close, Several, Kill, Cut, Several, Close, Cut, Trim, Close],
        &[Several, Close, Cut, Kill, Close, Several, Kill, Cut, Trim, Several, Kill],
        &[Several, Cut, Trim, Kill, Several, Cut, Trim, Kill, Several],
        &[Several, Cut, Torn(0), Several, Cut, Trim, Torn(0), Several, Close],
    ] {
        run(acts);
    }
}

/// A close lost in the piece a trim left first: the pieces before it are gone, and the next piece holds the state again.
#[test]
fn a_close_lost_after_a_trim_keeps_the_state() {
    use Act::{CloseLost, Cut, Trim};
    run(&[CloseLost, Cut, Trim, CloseLost, Cut]);
    run(&[Cut, Trim, CloseLost, Cut, Trim]);
}

/// A block of the state damaged in the piece written on: the next piece may lack a slot. A trim either leaves a piece that
/// holds the state, or is refused with every piece kept.
#[test]
fn a_trim_after_a_damaged_slot_never_leaves_a_project_without_its_state() {
    let mut project = Killed::new();
    project.act(Act::Several);
    project.act(Act::Edit);
    let want = project.states.last().expect("a state").clone();
    project.store.take().expect("open").close().expect("closed");
    let whole = pieces(&project.folder());
    let bytes = std::fs::read(&whole[0]).expect("the piece");
    let mut slots = Vec::new();
    let mut blocks = FileBlocks::new(&bytes[..]);
    while let Some(block) = blocks.next_block() {
        let block = block.expect("good");
        let middle = (block.kind == BlockKind::KeyedPuts).then_some(block.bytes().len() / 2);
        slots.extend(middle.map(|m| usize::try_from(blocks.offset()).expect("in memory") + m));
    }
    assert_ne!(slots, [], "the piece holds slots");
    let mut refused = 0;
    for (n, at) in slots.into_iter().enumerate() {
        let folder = project.root.path().join(format!("hurt-{n}"));
        std::fs::create_dir(&folder).expect("a folder");
        let mut hurt = bytes.clone();
        hurt[at] ^= 0x55;
        std::fs::write(folder.join(whole[0].file_name().expect("a name")), hurt).expect("written");
        let store = Store::open(&folder, options()).expect("the project opens to write");
        store.cut().expect("cut");
        let newest = store.project().pieces().expect("listed").last().expect("a piece").seq;
        match store.project().trim(newest) {
            Ok(_) => {}
            Err(StoreError::Refused(Refused::StateNotHeld)) => refused += 1,
            Err(e) => panic!("block at {at}: {e:?}"),
        }
        store.close().expect("closed");
        assert_eq!(paths(&folder), want, "block at {at}");
    }
    assert!(refused > 0, "no piece lacked the state");
}

fn act() -> impl Strategy<Value = Act> {
    prop_oneof![
        3 => Just(Act::Edit),
        2 => Just(Act::Several),
        3 => Just(Act::Cut),
        1 => Just(Act::Close),
        1 => Just(Act::CloseLost),
        1 => Just(Act::OlderEndLost),
        1 => Just(Act::Kill),
        3 => any::<u16>().prop_map(Act::Torn),
        1 => Just(Act::Trim),
    ]
}

proptest! {
    /// Torn at any byte: the state is one the project had, no older than what the pieces before held.
    #[test]
    fn a_project_torn_at_any_byte_goes_on_from_a_state_it_had(acts in prop::collection::vec(act(), 1..24)) {
        run(&acts);
    }
}

/// Projects ww_tape 0.35.0 left after a kill right behind a cut: it closed the newest piece without the state, which only the
/// piece before holds. Every way to a trim keeps the state, a trim right after the open too.
#[test]
fn a_trim_keeps_the_state_an_older_writer_left_in_the_pieces_before() {
    use Act::{Close, Cut, Edit, Kill, Trim};
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/state_not_carried");
    let root = tempfile::tempdir().expect("scratch");
    for name in ["closed", "edited", "edited_twice", "closed_again"] {
        let from = pieces(&fixtures.join(name));
        let alone = root.path().join(format!("{name}-alone"));
        copy(&from[from.len() - 1..], &alone);
        assert!(ProjectFile::read_state(&alone).is_err(), "{name}: the newest piece lacks the state");
        for (n, acts) in [
            &[Trim][..],
            &[Close, Trim],
            &[Edit, Trim],
            &[Edit, Close, Trim],
            &[Cut, Trim],
            &[Kill, Trim],
        ]
        .into_iter()
        .enumerate()
        {
            let mut p = Killed::new();
            p.store = None;
            p.folders = 1;
            copy(&from, &p.folder());
            p.states = vec![paths(&p.folder())];
            (p.kept, p.synced, p.edits) = (0, p.newest_len(), 200);
            p.open();
            for act in acts.iter().chain(&[Kill, Edit, Close]) {
                // the trim gives the newest piece the state: before it only every piece together has it
                p.act_checked(*act, *act == Trim);
            }
            assert_eq!(paths(&p.folder()), *p.states.last().expect("a state"), "{name}, way {n}");
        }
    }
}
