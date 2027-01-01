//! The tracks a subscription is told of with the project's changes (CORE-286): those of every entry since its last look.

use eventfull_core::{ActorDefOwned, ActorId, ActorKind, CallOwned, EntryRef, EventsDef, FactRef, RunId, TouchedTracks, TrackId};
use eventfull_store::{Aborted, Change, CloseAs, Follow, SeriesChain, Store, StoreOptions, StoreWriter, Subscription, TOUCHED_ENTRIES_MAX};
use eventfull_time::Tick;
use proptest::prelude::*;

use crate::common::{self, HOST, on_both};
use crate::live::{options, track_id};

fn options_of_test() -> StoreOptions {
    StoreOptions::deterministic()
}

/// A run of `seed` closed in `store`, with three tracks; the tracks.
fn closed_run(store: &Store, seed: u64) -> (RunId, [TrackId; 3]) {
    let mut w: common::W<StoreWriter> = common::W::new(store.begin_run(&common::run_record(seed), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let tracks = [(1, "a"), (2, "b"), (3, "c")].map(|(number, input)| {
        let def = common::track(number, 1, "rx", input, EventsDef::INSTANTS);
        w.add_events_track(&def).expect("track");
        w.push(number, Tick(0), Tick(0), 0, b"x").expect("push");
        eventfull_store::describe::track_def_id(&def)
    });
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    (run, tracks)
}

fn named(tracks: &[TrackId]) -> TouchedTracks {
    tracks.iter().copied().collect()
}

/// The tracks of the project's change that `sub` hears of now; None where it hears of none.
fn heard(sub: &mut Subscription) -> Option<TouchedTracks> {
    let mut of_project = sub.take().into_iter().filter_map(|c| match c {
        Change::Project { tracks, .. } => Some(tracks),
        _ => None,
    });
    let tracks = of_project.next();
    assert_eq!(of_project.next(), None, "one change of the project a look");
    tracks
}

fn name_actor(store: &Store, name: &str) {
    let actor = ActorDefOwned { id: ActorId(5), name: name.into(), kind: ActorKind::Person };
    store.call(CallOwned::DefineActor(actor)).expect("an actor");
}

on_both! {
fn a_subscriber_is_told_the_tracks_of_each_entry_and_one_behind_those_of_all(b) {
    let root = common::At::new(b);
    let store = root.store(options_of_test());
    let (run, [t, u, v]) = closed_run(&store, 1);
    let (mut each, mut behind) = (store.subscribe(), store.subscribe());
    each.take();
    behind.take();

    let put = store.put(run, &[t, u], None, Aborted::Refuse).expect("put");
    assert_eq!(heard(&mut each), Some(named(&[t, u])));
    store.withdraw(put, &[u]).expect("withdrawn");
    assert_eq!(heard(&mut each), Some(named(&[u])));
    name_actor(&store, "Ana");
    assert_eq!(heard(&mut each), Some(TouchedTracks::NONE), "only the version moved");
    assert_eq!(heard(&mut behind), Some(named(&[t, u])), "each once");
    let put = store.put(run, &[v], None, Aborted::Refuse).expect("put");
    assert_eq!(heard(&mut each), Some(named(&[v])));
    let undone = store.undo_entry(EntryRef::Fact(put)).expect("undone");
    assert_eq!(heard(&mut each), Some(named(&[v])));
    store.redo_entry(undone).expect("redone");
    assert_eq!(heard(&mut each), Some(named(&[v])));
    assert_eq!(heard(&mut behind), Some(named(&[v])));
    assert_eq!((heard(&mut each), heard(&mut behind)), (None, None), "nothing since");
}
}

#[test]
fn a_subscriber_too_far_behind_is_told_all() {
    let root = common::At::new(common::Backing::Memory);
    let store = root.store(options_of_test());
    let mut sub = store.subscribe();
    sub.take();
    for n in 0..=TOUCHED_ENTRIES_MAX {
        name_actor(&store, &format!("{n}"));
    }
    assert_eq!(heard(&mut sub), Some(TouchedTracks::All), "one entry since is not known any more");
    name_actor(&store, "last");
    assert_eq!(heard(&mut sub), Some(TouchedTracks::NONE), "every entry since is");
}

/// No entry names a track kept in memory beside the file: it shows with the puts of its run, so a put of the run names it.
#[test]
fn a_put_of_a_run_names_its_memory_only_tracks_too() {
    let root = common::At::file();
    let store = root.store(options_of_test());
    let (w, series) = crate::memory_tracks::begin(&store, SeriesChain::Memory, 256);
    assert!(store.project().memory_track_held(w.id(), series).is_some(), "no entry names it");
    let mut sub = store.subscribe();
    sub.take();
    store.put(w.id(), &[track_id()], None, Aborted::Allow).expect("put");
    assert_eq!(heard(&mut sub), Some(named(&[track_id(), series])));
    w.close(CloseAs::Closed).expect("close");
}

/// A store open to read hears of the tracks once it shows the entries, not before.
#[test]
fn a_reader_of_the_file_is_told_the_tracks_when_it_shows_them() {
    let root = common::At::file();
    let store = root.store(options_of_test());
    let (run, [t, u, _]) = closed_run(&store, 1);
    store.put(run, &[u], None, Aborted::Refuse).expect("put");
    store.project().flush().expect("flushed");
    let path = common::project_path(root.path());
    let reader = Store::open_read(&path, options_of_test(), Follow::OnRefresh).expect("opens to read");
    let mut sub = reader.subscribe();
    sub.take();
    store.put(run, &[t], None, Aborted::Refuse).expect("put");
    store.project().flush().expect("flushed");
    assert_eq!(heard(&mut sub), None, "not shown yet");
    reader.refresh().expect("refreshed");
    let tracks = heard(&mut sub).expect("the put is heard");
    assert_eq!(tracks, named(&[t]));
    assert_eq!(reader.layers(t).len(), 1);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// After any puts, withdrawals, undos and redos, a subscriber that looks now and then is told of every track whose
    /// layers are others than at its last look.
    #[test]
    fn a_track_whose_layers_changed_is_told(
        steps in prop::collection::vec(any::<(u8, u8, u8, bool)>(), 1..40),
    ) {
        let root = common::At::new(common::Backing::Memory);
        let store = root.store(options_of_test());
        let (first, tracks) = closed_run(&store, 1);
        let (second, _) = closed_run(&store, 2);
        let mut sub = store.subscribe();
        sub.take();
        let (mut puts, mut undos): (Vec<FactRef>, Vec<EntryRef>) = <_>::default();
        let mut before = tracks.map(|t| store.layers(t));
        for (kind, a, b, looks) in steps {
            let run = if a % 2 == 0 { first } else { second };
            let some: Vec<TrackId> = tracks.into_iter().zip(0..).filter(|(_, n)| (b >> n) & 1 == 1).map(|(t, _)| t).collect();
            let put = puts.get(usize::from(a) % puts.len().max(1)).copied();
            // a step refused, such as a withdrawal of what is not shown, changes nothing
            match (kind % 4, put) {
                (1, Some(put)) => _ = store.withdraw(put, &some),
                (2, Some(put)) => undos.extend(store.undo_entry(EntryRef::Fact(put))),
                (3, _) => _ = undos.pop().map(|undo| store.redo_entry(undo)),
                _ if !some.is_empty() => puts.extend(store.put(run, &some, None, Aborted::Refuse)),
                _ => {}
            }
            if !looks {
                continue;
            }
            let told = heard(&mut sub).unwrap_or_default();
            let now = tracks.map(|t| store.layers(t));
            for ((track, before), now) in tracks.into_iter().zip(&before).zip(&now) {
                prop_assert!(before == now || told.has(track), "{:?} of {:?}: {:?} then {:?}", track, told, before, now);
            }
            before = now;
        }
    }
}
