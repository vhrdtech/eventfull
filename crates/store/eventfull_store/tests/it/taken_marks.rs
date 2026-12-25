//! Marks on clocks of one key stay on the clock they were put on in every copy of a project, and where a project takes them
//! over from another (CORE-235).

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::path::Path;

use eventfull_core::{
    Actor, ActorId, AnchorOwned, CallOwned, ClockRef, EntryRef, EventsDef, OnOwned, Place, RunId, TypedItemOwned, UserItemOwned,
};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, MemoryBound, ProjectLayout, ProjectOptions, Storage, Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use ww_tape::Magnitude;

use crate::common;
use crate::live::options;
use crate::references::own_id;

/// The key that the runs define at different rates.
const DEVICE: ClockKey = ClockKey(0xd1);
/// A key that no run defines.
const NOBODYS: ClockKey = ClockKey(0xee);

fn device(exponent: i8) -> Clock {
    let rate = Rate::new(Magnitude::pow10(exponent));
    Clock::with_tick_resolution(DEVICE, ClockOrigin::Boot, rate, "device".into()).expect("a clock")
}

/// Run `seed`, closed, with a track on the device's clock at ten to the `exponent` ticks a second.
fn written(store: &Store, seed: u64, exponent: i8, storage: Storage) -> RunId {
    let options = eventfull_store::RunOptions { storage, ..options(1, 0) };
    let mut w = store.begin_run(&common::run_record(seed), options).expect("begin");
    let number = w.add_clock(&device(exponent)).expect("the clock");
    let def = common::track(1, number, "track", "a", EventsDef::INSTANTS);
    let mut items = w.add_events_track(&def).expect("a track");
    items.push(Tick(10), Tick(10), 0, b"x").expect("an item");
    drop(items);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closes");
    run
}

/// A comment at tick 10 of the clock of name `clock`.
fn comment(store: &Store, clock: ClockKey) -> EntryRef {
    let actor = Actor { id: ActorId(7), session: 1 };
    let made = store.call_made_as(actor, |_, id| Ok::<_, Infallible>(CallOwned::PutItem(item(id, clock))));
    made.expect("a comment")
}

fn item(id: EntryRef, clock: ClockKey) -> UserItemOwned {
    let place = Place::At(Tick(10));
    UserItemOwned {
        id,
        anchors: vec![AnchorOwned { clock, place, on: OnOwned::Time, run: None }],
        parent: None,
        payload: TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: Vec::new() },
        based_on: None,
        attachments: Vec::new(),
    }
}

/// Two runs with the device at 9 and at 6, and a comment on each one's clock, with the exponent it is on.
struct Marked {
    runs: [RunId; 2],
    marks: [(EntryRef, i8); 2],
}

impl Marked {
    fn new(store: &Store, seed: u64) -> Self {
        let runs = [
            written(store, seed, 9, Storage::default()),
            written(store, seed + 1, 6, Storage::default()),
        ];
        Self::of(store, runs)
    }

    fn of(store: &Store, runs: [RunId; 2]) -> Self {
        let names = store.clock_names();
        let on = |run| comment(store, names.name(run, DEVICE));
        Self { runs, marks: [(on(runs[0]), 9), (on(runs[1]), 6)] }
    }

    /// Assert that each comment is on the clock it was put on in `store`.
    #[track_caller]
    fn assert_kept(&self, store: &Store, when: &str) {
        for (mark, exponent) in self.marks {
            assert_eq!(rate_of(store, mark), Some(device(exponent).rate()), "{when}: the comment at 10^{exponent}");
        }
    }
}

/// The rate of the clock that comment `mark` is on; None when it is not known.
fn rate_of(store: &Store, mark: EntryRef) -> Option<Rate> {
    let state = store.project().state();
    let anchor = state.items.get(&mark).expect("the comment").anchors[0].clock_ref();
    store.clock_names().said(anchor).map(|(rate, _)| rate)
}

fn open(path: &Path) -> Store {
    Store::open(path, own_id()).expect("open")
}

#[test]
fn marks_stay_on_their_clocks_in_a_transferred_project() {
    let dir = tempfile::tempdir().expect("scratch");
    let (lib, path) = (dir.path().join("lib.wwt"), dir.path().join("p.wwt"));
    let library = open(&lib);
    let run = written(&library, 1, 6, Storage::default());
    let id = library.project().id();
    library.close().expect("closes");

    let store = open(&path);
    let own = written(&store, 2, 9, Storage::default());
    store.refer(id, "lib.wwt", false).expect("refers");
    let track = track_def_id(&common::track(1, 1, "track", "a", EventsDef::INSTANTS));
    store.put_from(id, run, &[track], None, Aborted::Refuse).expect("shown");
    let marked = Marked::of(&store, [own, run]);
    marked.assert_kept(&store, "at first");
    store.self_contain().expect("copies the library");
    marked.assert_kept(&store, "with a copy of the library");
    std::fs::create_dir(dir.path().join("away")).expect("a folder");
    let moved = dir.path().join("away/q.wwt");
    store.transfer(&moved).expect("transfers");
    store.close().expect("closes");
    std::fs::remove_file(&lib).expect("the library goes");
    marked.assert_kept(&open(&path), "read from the copy beside it");
    marked.assert_kept(&open(&moved), "transferred");
}

/// A copy of one run of two has every entry of the project: a mark on the run left out keeps its own clock, never the
/// other, as the mark's entry says what the clock is.
#[test]
fn a_mark_on_a_run_that_a_copy_leaves_out_is_on_no_other_clock() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(&dir.path().join("p.wwt"));
    let marked = Marked::new(&store, 1);
    let id = store.project().id();
    let copy = |name: &str, runs: &[RunId]| {
        let to = dir.path().join(name);
        store.copy_runs(id, &runs.iter().copied().collect::<BTreeSet<_>>(), &to).expect("copies");
        open(&to)
    };
    marked.assert_kept(&copy("both.wwt", &marked.runs), "both runs copied");
    let [first, second] = marked.marks;
    let one = copy("second.wwt", &marked.runs[1..]);
    assert_eq!(rate_of(&one, second.0), Some(device(second.1).rate()), "the run copied");
    assert_eq!(rate_of(&one, first.0), Some(device(first.1).rate()), "the run left out");
}

#[test]
fn marks_stay_on_their_clocks_in_a_memory_project_spilled_to_a_file() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = Store::memory(own_id(), MemoryBound::default()).expect("a store");
    let marked = Marked::new(&store, 1);
    store.spill(&path).expect("spills");
    marked.assert_kept(&store, "spilled");
    store.close().expect("closes");
    marked.assert_kept(&open(&path), "opened from the file");
}

/// A trim takes the first run's data away with its pieces, a join makes one file of the rest.
#[test]
fn marks_stay_on_their_clocks_in_a_folder_trimmed_and_joined() {
    let dir = tempfile::tempdir().expect("scratch");
    let folder = dir.path().join("pieces");
    let project = ProjectOptions { layout: ProjectLayout::Pieces, ..own_id().project };
    let open_folder = || Store::open(&folder, StoreOptions::new(project.clone())).expect("open");
    let store = open_folder();
    let first = written(&store, 1, 9, Storage::default());
    store.cut().expect("cut");
    let second = written(&store, 2, 6, Storage::default());
    let marked = Marked::of(&store, [first, second]);
    store.cut().expect("cut");
    assert_eq!(store.project().trim(1).expect("trims").removed, 1, "the first run's piece");
    marked.assert_kept(&store, "trimmed");
    store.close().expect("closes");
    let store = open_folder();
    marked.assert_kept(&store, "trimmed, opened again");
    // the key is free of runs that read: a later recording does not take it
    written(&store, 3, 3, Storage::default());
    marked.assert_kept(&store, "with a later run");
    let to = dir.path().join("joined.wwt");
    store.join_into(&to).expect("joins");
    marked.assert_kept(&Store::open(&to, own_id()).expect("open"), "joined");
}

#[test]
fn a_mark_stays_on_the_clock_of_an_unsaved_run_that_is_saved() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    let first = written(&store, 1, 9, Storage::default());
    let second = written(&store, 2, 6, Storage::unsaved());
    let track = track_def_id(&common::track(1, 1, "track", "a", EventsDef::INSTANTS));
    store.put(second, &[track], None, Aborted::Refuse).expect("shown");
    let marked = Marked::of(&store, [first, second]);
    marked.assert_kept(&store, "unsaved");
    store.save_run(second).expect("saves");
    marked.assert_kept(&store, "saved");
    store.close().expect("closes");
    marked.assert_kept(&open(&path), "opened again");
}

/// An app takes comments of one project into another that has none of its runs.
#[test]
fn an_item_taken_over_names_a_run_here_that_agrees_or_is_on_no_clock() {
    let dir = tempfile::tempdir().expect("scratch");
    let from = open(&dir.path().join("from.wwt"));
    let marked = Marked::new(&from, 1);
    let nobodys = comment(&from, NOBODYS);
    let here = open(&dir.path().join("here.wwt"));
    // the key alone would be the clock at 10^3 here
    written(&here, 11, 3, Storage::default());
    let agrees = written(&here, 12, 6, Storage::default());

    let (there, names) = (from.clock_names(), here.clock_names());
    let taken = |mark: EntryRef| {
        let saved = UserItemOwned::clone(from.project().state().items.get(&mark).expect("the comment"));
        let taken = names.taken_item(saved, &there).expect("encodes");
        (taken.item.anchors[0].clock_ref(), taken.unknown)
    };
    let [first, second] = marked.marks;
    let (clock, unknown) = taken(second.0);
    assert_eq!((clock, unknown), (ClockRef { key: DEVICE, run: Some(agrees) }, vec![]), "on the run that agrees");
    let (clock, unknown) = taken(first.0);
    let left = ClockRef { key: DEVICE, run: Some(marked.runs[0]) };
    assert_eq!((clock, unknown), (left, vec![left]), "no run agrees: told");
    assert_eq!(names.resolve(left), None, "and on no clock here");
    assert_eq!(taken(nobodys), (NOBODYS.into(), vec![]), "a clock that no run defines is the same everywhere");
}
