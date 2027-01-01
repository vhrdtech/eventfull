//! Marks on a run's clock after its run left, came back or was defined otherwise: each means the clock it was put on, or
//! none, and never another one (CORE-235).

use std::convert::Infallible;
use std::path::Path;

use eventfull_core::{
    Actor, ActorId, AnchorOwned, CallOwned, ClockRef, DeleteItem, EntryRef, EventsDef, InputReadOwned, OnOwned, Place, RunId,
    TypedItemOwned, UserItemOwned,
};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, ProjectLayout, ProjectOptions, Refused, Storage, Store, StoreError, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use ww_tape::Magnitude;

use crate::common;
use crate::live::options;
use crate::references::own_id;

const DEVICE: ClockKey = ClockKey(0xd1);
const HOST: ClockKey = ClockKey(0xd2);
/// A key that no run defines at first, as that of the wall time.
const NOBODYS: ClockKey = ClockKey(0xee);

/// A run to write: closed, with a track on the clock `on`, others defined for no track.
struct Writes<'a> {
    seed: u64,
    on: (ClockKey, i8),
    idle: &'a [(ClockKey, i8)],
    storage: Storage,
    module: bool,
    inputs: &'a [RunId],
    cut: bool,
}

impl Writes<'_> {
    fn on(seed: u64, key: ClockKey, exponent: i8) -> Self {
        Self {
            seed,
            on: (key, exponent),
            idle: &[],
            storage: Storage::default(),
            module: false,
            inputs: &[],
            cut: false,
        }
    }

    fn write(&self, store: &Store) -> RunId {
        let options = eventfull_store::RunOptions { storage: self.storage, ..options(1, 0) };
        let mut record = common::run_record(self.seed);
        record.inputs = self
            .inputs
            .iter()
            .map(|run| InputReadOwned { run: *run, tracks: vec![], last_close: None })
            .collect();
        let mut w = store.begin_run(&record, options).expect("begin");
        if self.module {
            w.mark_by_module().expect("marks");
        }
        let number = w.add_clock(&clock(self.on.0, self.on.1)).expect("the clock");
        for (key, exponent) in self.idle {
            w.add_clock(&clock(*key, *exponent)).expect("a clock without a track");
        }
        let def = common::track(1, number, "track", "a", EventsDef::INSTANTS);
        let mut items = w.add_events_track(&def).expect("a track");
        items.push(Tick(10), Tick(10), 0, b"x").expect("an item");
        if self.cut {
            store.cut().expect("cut");
            items.push(Tick(20), Tick(20), 0, b"y").expect("an item");
        }
        drop(items);
        let run = w.id();
        w.close(CloseAs::Closed).expect("closes");
        run
    }
}

fn clock(key: ClockKey, exponent: i8) -> Clock {
    let rate = Rate::new(Magnitude::pow10(exponent));
    Clock::with_tick_resolution(key, ClockOrigin::Boot, rate, "device".into()).expect("a clock")
}

fn put_track() -> eventfull_core::TrackId {
    track_def_id(&common::track(1, 1, "track", "a", EventsDef::INSTANTS))
}

fn comment(store: &Store, clock: ClockKey) -> EntryRef {
    let actor = Actor { id: ActorId(7), session: 1 };
    let made = store.call_made_as(actor, |_, id| {
        Ok::<_, Infallible>(CallOwned::PutItem(UserItemOwned {
            id,
            anchors: vec![AnchorOwned { clock, place: Place::At(Tick(10)), on: OnOwned::Time, run: None }],
            parent: None,
            payload: TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: Vec::new() },
            based_on: None,
            attachments: Vec::new(),
        }))
    });
    made.expect("a comment")
}

/// The clock that comment `mark` names, and the name it has now.
fn mark_on(store: &Store, mark: EntryRef) -> (ClockRef, Option<ClockKey>) {
    let state = store.project().state();
    let saved = state.items.get(&mark).expect("the comment").anchors[0].clock_ref();
    (saved, store.clock_names().resolve(saved))
}

/// The rate of the clock that comment `mark` is on; None when it is not known.
fn rate_of(store: &Store, mark: EntryRef) -> Option<Rate> {
    store.clock_names().said(mark_on(store, mark).0).and_then(|(rate, _)| rate)
}

fn open(path: &Path) -> Store {
    Store::open(path, own_id()).expect("open")
}

fn open_folder(path: &Path) -> Store {
    let project = ProjectOptions { layout: ProjectLayout::Pieces, ..own_id().project };
    Store::open(path, StoreOptions::new(project)).expect("open")
}

/// A trim took the run out of the project, which kept its clock for a comment. A copy of the run in another project shows it
/// here again.
#[test]
fn a_trimmed_run_shown_again_from_a_copy_keeps_its_clock() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open_folder(&dir.path().join("pieces"));
    let first = Writes::on(1, DEVICE, 9).write(&store);
    let mark = comment(&store, DEVICE);
    let library = dir.path().join("lib.wwt");
    {
        let lib = open(&library);
        assert_eq!(Writes::on(1, DEVICE, 9).write(&lib), first, "the same run");
        lib.close().expect("closes");
    }
    store.cut().expect("cut");
    Writes::on(2, DEVICE, 9).write(&store);
    store.cut().expect("cut");
    assert_eq!(store.project().trim(1).expect("trims").removed, 1);
    assert_eq!(rate_of(&store, mark), clock(DEVICE, 9).rate(), "trimmed");
    let id = eventfull_store::ProjectFile::read_id(&library).expect("an id");
    store.refer(id, "../lib.wwt", false).expect("refers");
    store.put_from(id, first, &[put_track()], None, Aborted::Refuse).expect("shown again");
    assert_eq!(rate_of(&store, mark), clock(DEVICE, 9).rate(), "shown again");
}

/// As the last one: the project opens again.
#[test]
fn a_project_with_a_trimmed_run_shown_again_opens() {
    let dir = tempfile::tempdir().expect("scratch");
    let folder = dir.path().join("pieces");
    let store = open_folder(&folder);
    let first = Writes::on(1, DEVICE, 9).write(&store);
    comment(&store, DEVICE);
    let library = dir.path().join("lib.wwt");
    let lib = open(&library);
    Writes::on(1, DEVICE, 9).write(&lib);
    let id = lib.project().id();
    lib.close().expect("closes");
    store.cut().expect("cut");
    Writes::on(2, DEVICE, 9).write(&store);
    store.cut().expect("cut");
    assert_eq!(store.project().trim(1).expect("trims").removed, 1);
    store.refer(id, "../lib.wwt", false).expect("refers");
    // nobody asks for the names before the close
    store.put_from(id, first, &[put_track()], None, Aborted::Refuse).expect("shown again");
    store.close().expect("closes");
    open_folder(&folder).close().expect("closes");
}

/// A comment deleted before a trim comes back with an undo after it.
#[test]
fn a_comment_brought_back_after_a_trim_knows_its_clock() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open_folder(&dir.path().join("pieces"));
    Writes::on(1, DEVICE, 9).write(&store);
    store.cut().expect("cut");
    let mark = comment(&store, DEVICE);
    let deleted = store.call(CallOwned::DeleteItem(DeleteItem { id: mark })).expect("deletes");
    assert_eq!(store.project().trim(1).expect("trims").removed, 1);
    store.undo_entry(deleted).expect("undoes");
    Writes::on(2, DEVICE, 9).write(&store);
    assert_eq!(rate_of(&store, mark), clock(DEVICE, 9).rate());
}

/// A run over two pieces goes with the second trim.
#[test]
fn a_run_trimmed_in_two_steps_leaves_its_clock() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open_folder(&dir.path().join("pieces"));
    let run = Writes { cut: true, ..Writes::on(1, DEVICE, 9) }.write(&store);
    let mark = comment(&store, DEVICE);
    store.cut().expect("cut");
    Writes::on(2, DEVICE, 6).write(&store);
    store.cut().expect("cut");
    for seq in 1..3 {
        assert_eq!(store.project().trim(seq).expect("trims").removed, 1, "in steps");
    }
    assert!(!store.project().state().runs.contains_key(&run), "it left");
    assert_eq!(rate_of(&store, mark), clock(DEVICE, 9).rate());
}

/// A comment on the clock of an unsaved run that is discarded, while a recording made later defines the same clock.
#[test]
fn a_comment_on_a_discarded_runs_clock_knows_it() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(&dir.path().join("p.wwt"));
    let run = Writes { storage: Storage::unsaved(), ..Writes::on(1, DEVICE, 9) }.write(&store);
    let mark = comment(&store, DEVICE);
    store.discard_run(run).expect("discards");
    Writes::on(2, DEVICE, 9).write(&store);
    assert_eq!(rate_of(&store, mark), clock(DEVICE, 9).rate());
}

/// A run saved without having been shown is no run of the project once it opens again: its data is in the project that the
/// save referenced.
#[test]
fn a_run_saved_unshown_is_in_the_project_that_its_save_referenced() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    let run = Writes { storage: Storage::unsaved(), ..Writes::on(1, DEVICE, 9) }.write(&store);
    let saved = store.save_run(run).expect("saves").project;
    store.close().expect("closes");
    let store = open(&path);
    assert!(!store.project().state().runs.contains_key(&run), "not one of the project's");
    let held = store.referenced(saved).expect("found");
    assert_eq!(held.described(run).expect("reads").clocks.len(), 1);
    assert!(held.project().state().runs.contains_key(&run));
}

#[test]
fn a_comment_on_the_clock_of_a_run_saved_unshown_knows_it() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    let run = Writes { storage: Storage::unsaved(), ..Writes::on(1, DEVICE, 9) }.write(&store);
    let mark = comment(&store, DEVICE);
    store.save_run(run).expect("saves");
    assert_eq!(rate_of(&store, mark), clock(DEVICE, 9).rate(), "saved");
    store.close().expect("closes");
    assert_eq!(rate_of(&open(&path), mark), clock(DEVICE, 9).rate(), "opened again");
}

/// A comment here on the clock of a library's run, which the library trims away later.
#[test]
fn a_comment_on_a_library_clock_knows_it_after_the_library_trims() {
    let dir = tempfile::tempdir().expect("scratch");
    let folder = dir.path().join("lib");
    let lib = open_folder(&folder);
    let run = Writes::on(1, DEVICE, 9).write(&lib);
    lib.cut().expect("cut");
    let id = lib.project().id();
    lib.close().expect("closes");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    store.refer(id, "lib", false).expect("refers");
    store.put_from(id, run, &[put_track()], None, Aborted::Refuse).expect("shown");
    let mark = comment(&store, store.clock_names().name(run, DEVICE));
    store.close().expect("closes");
    let lib = open_folder(&folder);
    Writes::on(2, HOST, 9).write(&lib);
    lib.cut().expect("cut");
    assert_eq!(lib.project().trim(1).expect("trims").removed, 1);
    lib.close().expect("closes");
    let store = open(&path);
    // the library's data is gone; another recording has the clock
    Writes::on(3, DEVICE, 9).write(&store);
    assert_eq!(rate_of(&store, mark), clock(DEVICE, 9).rate());
}

/// A clock that no track is on is not in the file. The run taken again defines its key otherwise.
#[test]
fn a_comment_does_not_go_to_what_a_run_taken_again_defines() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    let run = Writes { idle: &[(DEVICE, 9)], ..Writes::on(1, HOST, 9) }.write(&store);
    let mark = comment(&store, DEVICE);
    store.close().expect("closes");
    let store = open(&path);
    assert_eq!(rate_of(&store, mark), clock(DEVICE, 9).rate(), "kept with the comment");
    let mut w = store.reopen(run, options(1, 0)).expect("taken again");
    let number = w.add_clock(&clock(DEVICE, 6)).expect("the key is free");
    let def = common::track(2, number, "later", "b", EventsDef::INSTANTS);
    w.add_events_track(&def).expect("a track").push(Tick(10), Tick(10), 0, b"x").expect("an item");
    w.close(CloseAs::Closed).expect("closes");
    assert_ne!(rate_of(&store, mark), clock(DEVICE, 6).rate(), "another clock");
}

/// The run of the last test is taken again. A comment on the clock it defines now can't be told from the first, as both
/// would be saved by the run and the key: it is refused with the reason, until another run defines the clock too.
#[test]
fn a_comment_on_a_key_defined_again_is_refused_with_the_reason() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    let run = Writes { idle: &[(DEVICE, 9)], ..Writes::on(1, HOST, 9) }.write(&store);
    let mark = comment(&store, DEVICE);
    let again = |store: &Store| {
        let mut w = store.reopen(run, options(1, 0)).expect("taken again");
        let number = w.add_clock(&clock(DEVICE, 6)).expect("the key is free");
        let def = common::track(2, number, "later", "b", EventsDef::INSTANTS);
        w.add_events_track(&def).expect("a track").push(Tick(10), Tick(10), 0, b"x").expect("an item");
        w.close(CloseAs::Closed).expect("closes");
    };
    again(&store);
    let name = store.clock_names().name(run, DEVICE);
    let mut item = UserItemOwned::clone(store.project().state().items.get(&mark).expect("the comment"));
    (item.anchors[0].clock, item.anchors[0].run) = (name, None);
    let count = store.project().state().items.len();
    let refused = store.call(CallOwned::PutItem(item.clone())).expect_err("not told from the first");
    assert!(
        matches!(refused, StoreError::Refused(Refused::ClockDefinedAgain { clock }) if clock == ClockRef { key: DEVICE, run: Some(run) }),
        "{refused:?}"
    );
    assert_eq!(store.project().state().items.len(), count, "nothing saved");
    assert_eq!(rate_of(&store, mark), clock(DEVICE, 9).rate(), "the first stays");
    let other = Writes::on(2, DEVICE, 6).write(&store);
    let mark = comment(&store, store.clock_names().name(run, DEVICE));
    assert_eq!(mark_on(&store, mark).0.run, Some(other), "saved with the other run");
    store.close().expect("closes");
    assert_eq!(rate_of(&open(&path), mark), clock(DEVICE, 6).rate());
}

/// Two runs closed here defined a key differently for no track: a comment by the key alone would mean either.
#[test]
fn a_comment_on_one_of_two_clocks_that_no_file_holds_is_refused() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(&dir.path().join("p.wwt"));
    Writes { idle: &[(DEVICE, 9)], ..Writes::on(1, HOST, 9) }.write(&store);
    Writes { idle: &[(DEVICE, 6)], ..Writes::on(2, HOST, 9) }.write(&store);
    let mark = comment(&store, HOST);
    let mut item = UserItemOwned::clone(store.project().state().items.get(&mark).expect("the comment"));
    (item.anchors[0].clock, item.anchors[0].run) = (DEVICE, None);
    let refused = store.call(CallOwned::PutItem(item)).expect_err("either");
    assert!(matches!(refused, StoreError::Refused(Refused::NoClock { .. })), "{refused:?}");
}

/// A module chooses the key of a clock that no run defines and that a comment is on.
#[test]
#[ignore = "CORE-235: a key nobody defines goes to who defines it"]
fn a_module_takes_no_comment_from_a_clock_that_no_run_defines() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(&dir.path().join("p.wwt"));
    let mark = comment(&store, NOBODYS);
    Writes { module: true, ..Writes::on(1, NOBODYS, 3) }.write(&store);
    assert_eq!(rate_of(&store, mark), None, "the module's clock");
}

/// As the last one, with the comment taken from another project.
#[test]
fn a_comment_taken_over_goes_to_no_clock_of_a_key_that_nobody_defined() {
    let dir = tempfile::tempdir().expect("scratch");
    let from = open(&dir.path().join("from.wwt"));
    let mark = comment(&from, NOBODYS);
    let here = open(&dir.path().join("here.wwt"));
    Writes::on(1, NOBODYS, 3).write(&here);
    let saved = UserItemOwned::clone(from.project().state().items.get(&mark).expect("the comment"));
    let taken = here.clock_names().taken_item(saved, &from.clock_names()).expect("encodes");
    let clock = taken.item.anchors[0].clock_ref();
    assert!(
        !taken.unknown.is_empty() || here.clock_names().said(clock).is_none(),
        "on {clock:?}, and nothing told"
    );
}

/// A comment on a recording's clock, taken into a project where a module alone defines a clock alike.
#[test]
fn a_comment_taken_over_goes_to_no_modules_clock() {
    let dir = tempfile::tempdir().expect("scratch");
    let from = open(&dir.path().join("from.wwt"));
    Writes::on(1, DEVICE, 9).write(&from);
    let mark = comment(&from, DEVICE);
    let here = open(&dir.path().join("here.wwt"));
    let module = Writes { module: true, ..Writes::on(2, DEVICE, 9) }.write(&here);
    let saved = UserItemOwned::clone(from.project().state().items.get(&mark).expect("the comment"));
    let taken = here.clock_names().taken_item(saved, &from.clock_names()).expect("encodes");
    assert_ne!(taken.item.anchors[0].run, Some(module), "the module's clock");
}

/// Whether a run made here of a run that a module made in a library is marked as a module's.
fn made_of_a_library_module(whole: bool) -> bool {
    let dir = tempfile::tempdir().expect("scratch");
    let lib = open(&dir.path().join("lib.wwt"));
    let module = Writes { module: true, ..Writes::on(1, DEVICE, 9) }.write(&lib);
    lib.put(module, &[put_track()], None, Aborted::Refuse).expect("shown");
    let id = lib.project().id();
    lib.close().expect("closes");
    let store = open(&dir.path().join("p.wwt"));
    store.refer(id, "lib.wwt", whole).expect("refers");
    let made = Writes { inputs: &[module], ..Writes::on(2, DEVICE, 9) }.write(&store);
    store.described(made).expect("the definitions").by_module()
}

#[test]
fn a_run_made_of_a_module_of_a_library_beneath_is_a_modules() {
    assert!(made_of_a_library_module(true));
}

#[test]
#[ignore = "CORE-235: the names miss a library run not shown"]
fn a_run_made_of_a_library_module_is_a_modules_before_it_is_shown() {
    assert!(made_of_a_library_module(false));
}

/// Whether the clock that a recording had for no track is still what a comment on it means, put after the writer of the
/// recording ended with `end`.
fn on_idle_after(end: impl FnOnce(eventfull_store::StoreWriter)) -> Option<Rate> {
    let dir = tempfile::tempdir().expect("scratch");
    let store = open(&dir.path().join("p.wwt"));
    let mut w = store.begin_run(&common::run_record(1), options(1, 0)).expect("begin");
    let host = w.add_clock(&clock(HOST, 9)).expect("the clock");
    let def = common::track(1, host, "track", "a", EventsDef::INSTANTS);
    w.add_events_track(&def).expect("a track").push(Tick(10), Tick(10), 0, b"x").expect("an item");
    w.add_clock(&clock(DEVICE, 9)).expect("a clock without a track");
    end(w);
    let mark = comment(&store, DEVICE);
    Writes { module: true, ..Writes::on(2, DEVICE, 3) }.write(&store);
    rate_of(&store, mark)
}

/// A view may show a clock that is on no track while its recording ends. A module that defines the key later does not get
/// the comment.
#[test]
#[ignore = "CORE-235: only a close remembers a clock without a track"]
fn a_comment_on_an_idle_clock_is_no_modules_however_the_recording_ended() {
    let nine = clock(DEVICE, 9).rate();
    assert_eq!(on_idle_after(|mut w| _ = w.close(CloseAs::Closed).expect("closes")), nine, "closed");
    assert_eq!(
        on_idle_after(|mut w| _ = w.close(CloseAs::Aborted { why: "test" }).expect("closes")),
        nine,
        "aborted"
    );
    assert_eq!(on_idle_after(drop), nine, "left");
}

/// A compact lets go what is kept of a run that is not here. An undo that the project still takes brings the comment back; one
/// that would bring it back on a clock nothing knows any more is not offered, also not after the next open.
#[test]
fn a_comment_brought_back_after_a_compact_knows_its_clock() {
    for ends in [false, true] {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("p.wwt");
        let store = open(&path);
        let gone = Writes { storage: Storage::unsaved(), ..Writes::on(1, DEVICE, 9) }.write(&store);
        let mark = comment(&store, DEVICE);
        store.discard_run(gone).expect("discarded");
        let hidden = Writes::on(2, HOST, 9).write(&store);
        store.delete_run(hidden).expect("hidden");
        store.call(CallOwned::DeleteItem(DeleteItem { id: mark })).expect("deleted");
        store.cut().expect("cut");
        if ends {
            store.end_undo().expect("ended");
        }
        store.compact().expect("compacts");
        assert_eq!(store.undo().is_ok(), !ends);
        if !ends {
            assert_eq!(rate_of(&store, mark), clock(DEVICE, 9).rate());
        }
        store.close().expect("closes");
        let store = open(&path);
        while store.undo().is_ok() {
            if store.project().state().items.contains_key(&mark) {
                assert_eq!(rate_of(&store, mark), clock(DEVICE, 9).rate());
            }
        }
    }
}

crate::common::on_both_layouts! {
/// What a person sees placed after a trim, before and after the project is opened again (CORE-240): a recording's marks, the
/// module's map of the clock whose definition the trim took, and two recordings against each other.
fn a_trim_moves_no_mark_when_the_project_is_opened_again() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p");
    let store = open_folder(&path);
    let mut w = store.begin_run(&common::run_record(1), options(1, 0)).expect("begin");
    let host = w.add_clock(&clock(HOST, 9)).expect("the clock");
    let own = eventfull_store::EventsOptions { chain: crate::common::own_events(), ..Default::default() };
    let def = common::track(1, host, "track", "a", EventsDef::INSTANTS);
    w.add_events_track_with(&def, own)
        .expect("a track")
        .push(Tick(10), Tick(10), 0, b"x")
        .expect("an item");
    let device = w.add_clock(&clock(DEVICE, 9)).expect("the clock");
    let def = common::track(2, device, "more", "b", EventsDef::INSTANTS);
    w.add_events_track(&def).expect("a track").push(Tick(10), Tick(10), 0, b"x").expect("an item");
    let before = comment(&store, DEVICE);
    w.close(CloseAs::Closed).expect("closes");
    store.cut().expect("cut");
    let segment = eventfull_time::MapSegment::new(Tick(0), None, Tick(5000), eventfull_time::Ratio64::ONE, 0).expect("a segment");
    let mut m = store.begin_run(&common::run_record(2), options(1, 0)).expect("begin");
    m.mark_by_module().expect("marks");
    let n = m.add_clock(&clock(DEVICE, 9)).expect("the clock");
    m.add_clock(&clock(HOST, 9)).expect("the clock");
    m.add_map(&eventfull_time::ClockMap::new(DEVICE, HOST, vec![segment]).expect("a map"))
        .expect("a map");
    let def = common::track(3, n, "module", "c", EventsDef::INSTANTS);
    m.add_events_track(&def).expect("a track").push(Tick(10), Tick(10), 0, b"x").expect("an item");
    m.close(CloseAs::Closed).expect("closes");
    assert!(store.project().trim(1).expect("trims").removed > 0);
    let after = comment(&store, DEVICE);
    let seen = |store: &Store| {
        let of = |mark| {
            let (_, name) = mark_on(store, mark);
            (rate_of(store, mark), name.map(|n| store.clock_graph().expect("the graph").has_path(n, HOST)))
        };
        (of(before), of(after))
    };
    let was = seen(&store);
    store.close().expect("closes");
    let store = open_folder(&path);
    assert_eq!(seen(&store), was);
    assert_eq!(was.0, (clock(DEVICE, 9).rate(), Some(false)), "no module places it");
}
}

/// Comments on `clocks`, all in one call.
fn comments(store: &Store, clocks: &[ClockKey]) -> Result<EntryRef, StoreError> {
    let actor = Actor { id: ActorId(7), session: 1 };
    let made = store.call_made_as(actor, |_, id| {
        let anchor = |clock: &ClockKey| AnchorOwned {
            clock: *clock,
            place: Place::At(Tick(10)),
            on: OnOwned::Time,
            run: None,
        };
        let item = |(i, of): (usize, &[ClockKey])| {
            let item = UserItemOwned {
                id: id.item_id(i).expect("few"),
                anchors: of.iter().map(anchor).collect(),
                parent: None,
                payload: TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: Vec::new() },
                based_on: None,
                attachments: Vec::new(),
            };
            eventfull_core::NewItemOwned { item, credit: None }
        };
        let items = clocks.chunks(eventfull_core::ANCHORS_MAX).enumerate().map(item).collect();
        Ok::<_, Infallible>(CallOwned::PutItems(eventfull_core::PutItemsOwned { items }))
    });
    made.map_err(|e| match e {
        eventfull_store::CallMadeError::Store(e) => e,
        eventfull_store::CallMadeError::Maker(e) => match e {},
    })
}

/// A run keeps so many clocks for what names them ([KEPT_CLOCKS_MAX](eventfull_core::KEPT_CLOCKS_MAX)): a comment on one
/// more is refused and changes nothing, one on a clock kept already is not.
#[test]
fn a_comment_past_the_clocks_a_run_keeps_is_refused() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let store = open(&path);
    let max = eventfull_core::KEPT_CLOCKS_MAX as u64;
    let idle: Vec<(ClockKey, i8)> = (0..max).map(|i| (ClockKey(0x1000 + i), 9)).collect();
    Writes { idle: &idle, ..Writes::on(1, DEVICE, 9) }.write(&store);
    let keys: Vec<ClockKey> = idle.iter().map(|(key, _)| *key).collect();
    comments(&store, &keys).expect("as many as fit");
    let state = store.project().state();
    let full = eventfull_core::Refusal::User(eventfull_core::UserRefusal::OverLimit(eventfull_core::Limit::KeptClocks));
    let more = comments(&store, &[DEVICE]);
    assert!(matches!(&more, Err(StoreError::Project(why)) if *why == full), "{more:?}");
    assert_eq!(store.project().state(), state, "nothing changed");
    comments(&store, &keys[..1]).expect("on a clock kept already");
    store.close().expect("closes");
    let store = open(&path);
    assert!(store.project().lost().is_empty(), "the file reads whole");
    assert_eq!(store.project().state().kept.values().map(|k| k.clocks.len()).sum::<usize>(), keys.len());
}
