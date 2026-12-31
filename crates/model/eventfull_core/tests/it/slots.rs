//! A model as its slots (CORE-165): a model made from another's slots holds its state, takes the next calls as it
//! does, and refuses to undo an entry before the slots with [Missing::BeforeSnapshot].

use eventfull_core::*;
use std::collections::BTreeMap;

use proptest::prelude::*;
use shrink_wrap::prelude::*;
use shrink_wrap::{DeserializeShrinkWrap, DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};

use crate::entries::ACTOR;
use crate::keeps::keep_call_of;
use crate::model::{assert_same, begun, call_of};
use crate::thread::comment;

/// Every slot of `m` through its wire bytes and back.
fn through_bytes(m: &ProjectModel) -> Vec<(SlotKey, SlotOwned)> {
    let slots = m.slots();
    for (key, value) in &slots {
        let k = key.to_ww_bytes_owned().expect("a key encodes");
        let v = value.to_ww_bytes_owned().expect("a slot encodes");
        assert_eq!(SlotKey::from_ww_bytes(&k).expect("a key decodes"), *key, "a key reads back");
        assert_eq!(&SlotOwned::from_ww_bytes_owned(&v).expect("a slot decodes"), value, "a slot reads back");
    }
    slots
}

/// A clock of run `run`, as an entry keeps it.
pub(crate) fn kept_clock(run: RunId) -> KeptClock {
    KeptClock {
        run,
        key: ClockKey(1),
        rate: Rate::new(exact_units::Magnitude::pow10(9)),
        origin: ClockOrigin::Boot,
        by_module: false,
        places: false,
    }
}

/// What two models must agree on beyond their state: layers, the next entry of each track, each item's version, who
/// took it away and its credit.
fn assert_alike(a: &ProjectModel, b: &ProjectModel, what: &str) {
    assert_same(&a.state, &b.state, what);
    for t in 5..=7 {
        assert_eq!(a.layers(TrackId(t)), b.layers(TrackId(t)), "{what}: layers of track {t}");
    }
    let tracks = (1..=3).map(|r| EntryTrack::Facts(crate::round_trip::run(r))).chain([EntryTrack::Project]);
    for t in tracks {
        assert_eq!(a.next_ref(t), b.next_ref(t), "{what}: next entry of {t:?}");
    }
    for id in a.state.items.keys().chain(b.state.items.keys()) {
        assert_eq!(a.item_version(*id), b.item_version(*id), "{what}: version of {id:?}");
        assert_eq!(a.credit_of(*id), b.credit_of(*id), "{what}: credit of {id:?}");
    }
    for r in 1..=3 {
        let run = crate::round_trip::run(r);
        assert_eq!(a.was_ever_shown(run), b.was_ever_shown(run), "{what}: run {r} ever shown");
    }
    for path in ["files/a", "data/a", "scripts/a", "settings/a"] {
        assert!(a.path_versions(path).eq(b.path_versions(path)), "{what}: versions of {path}");
    }
}

proptest! {
    // the seed and failure persistence are the workspace's (BUILD-12, justfile); more cases through PROPTEST_CASES
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    /// After any calls, a model made from the slots holds the same state, and the next calls change both alike;
    /// only an undo, a redo or a revert of an entry before the slots is refused, with its reason.
    #[test]
    fn a_model_from_slots_takes_the_next_calls_alike(
        before in prop::collection::vec(any::<(u8, u8, u8, u8, i8, i8)>(), 0..50),
        after in prop::collection::vec(any::<(u8, u8, u8, u8, i8, i8)>(), 1..50),
    ) {
        let mut full = begun();
        for raw in before {
            _ = full.apply(Tick(1), ACTOR, &call_of(raw));
        }
        let mut carried = ProjectModel::from_slots(full.project, through_bytes(&full)).expect("own slots read");
        assert_alike(&full, &carried, "from slots");
        for raw in after {
            let call = call_of(raw);
            let c = carried.apply(Tick(2), ACTOR, &call);
            if let Err(Refusal::Missing(Missing::BeforeSnapshot(_))) = c {
                continue;
            }
            let f = full.apply(Tick(2), ACTOR, &call);
            prop_assert_eq!(&c, &f, "{:?}", call);
            assert_alike(&full, &carried, &format!("after {call:?}"));
        }
        assert_alike(&full, &full.compacted(), "compacted");
    }

    /// A writer that puts after each entry only the slots it changed, deleting those gone with every slot of a run
    /// gone, holds every slot of the model.
    #[test]
    fn the_slots_an_entry_changed_keep_them_all(
        calls in prop::collection::vec(any::<(u8, u8, u8, u8, i8, i8)>(), 1..80),
    ) {
        let mut w = Writer::new();
        for raw in calls {
            // and the run's own calls the shared ones lack
            let run = || crate::round_trip::run(raw.1 % 3 + 1);
            let call = match raw.0 % 38 {
                27 => CallOwned::Recovered(RunOnly { run: run() }),
                28 => CallOwned::Reopened(RunOnly { run: run() }),
                29 => CallOwned::Prune(PruneOwned {
                    pieces: vec![0],
                    runs: Some(vec![run()]),
                    forgets: w.m.kept_unneeded(&[run()]),
                }),
                30.. => keep_call_of(&w.m, raw),
                _ => call_of(raw),
            };
            let clocks = if raw.2 % 4 == 0 { vec![kept_clock(run())] } else { Vec::new() };
            if let Ok(at) = w.apply(&call, &clocks) {
                prop_assert_eq!(&w.written, &w.all(), "after {:?} at {:?}", call, at);
            }
        }
    }
}

/// The writer of [the_slots_an_entry_changed_keep_them_all]: the slots it put after each entry of its model.
struct Writer {
    m: ProjectModel,
    written: BTreeMap<SlotKey, SlotOwned>,
}

impl Writer {
    fn new() -> Self {
        let m = begun();
        let written = m.slots().into_iter().collect();
        Self { m, written }
    }

    /// Apply `call` and put the slots it changed; the entry, or the refusal.
    fn apply(&mut self, call: &CallOwned, clocks: &[KeptClock]) -> Result<EntryRef, Refusal> {
        let (at, _) = self.m.apply_keeping(Tick(1), ACTOR, call, clocks)?;
        for k in self.m.changed_slots(at) {
            if let Some(v) = self.m.slot(k) {
                self.written.insert(k, v);
            } else {
                self.written.remove(&k);
                if let SlotKey::Run(run) = k {
                    self.written.retain(|k, _| k.run() != Some(run));
                }
            }
        }
        Ok(at)
    }

    /// Every slot of the model.
    fn all(&self) -> BTreeMap<SlotKey, SlotOwned> {
        self.m.slots().into_iter().collect()
    }
}

/// A redo of an undone cut makes the cut whole again: its slot is among those the redo changed (CORE-179).
#[test]
fn a_redo_of_an_undone_cut_names_its_cut_among_the_changed_slots() {
    let mut w = Writer::new();
    let stretch = Stretch {
        track: TrackId(5),
        reach: Reach { start: Tick(0), end: None },
        frontier: None,
    };
    let cut = CallOwned::Cut(CutOwned {
        run: crate::round_trip::run(2),
        stretches: vec![stretch],
        why: None,
    });
    let at = w.apply(&cut, &[]).expect("cut");
    let undone = w.apply(&CallOwned::Undo(Undo { of: at }), &[]).expect("undone");
    let redone = w.apply(&CallOwned::Redo(Redo { of: undone }), &[]).expect("redone");
    let (EntryRef::Fact(first), EntryRef::Fact(again)) = (at, redone) else {
        panic!("a cut and its redo go on its run's facts track")
    };
    assert_eq!(w.m.state.cuts.get(&first).map(|c| c.keeps.len()), Some(0), "nothing of the cut is kept");
    assert!(!w.m.state.cuts.contains_key(&again), "the redo makes no cut of its own");
    assert_eq!(w.written, w.all(), "the slots written hold the cut made again");
}

/// A redo of an undone put shows the put again under its first entry: the slots written hold it.
#[test]
fn a_redo_of_an_undone_put_shows_it_again_in_the_slots_written() {
    let mut w = Writer::new();
    let put = CallOwned::Put(PutOwned {
        run: crate::round_trip::run(2),
        tracks: vec![TrackId(5)],
        range: None,
        over: Vec::new(),
        from: None,
        withheld: false,
    });
    let at = w.apply(&put, &[]).expect("put");
    let undone = w.apply(&CallOwned::Undo(Undo { of: at }), &[]).expect("undone");
    w.apply(&CallOwned::Redo(Redo { of: undone }), &[]).expect("redone");
    let EntryRef::Fact(first) = at else {
        panic!("a put goes on its run's facts track")
    };
    assert!(w.m.state.puts.contains_key(&first), "the put shows again as itself");
    assert_eq!(w.written, w.all(), "the slots written hold the put shown again");
}

/// An undo of an entry before the slots is refused with its reason, not as an entry unknown; an entry after them is
/// undone as before.
#[test]
fn an_undo_past_the_slots_is_refused_as_before_the_snapshot() {
    let mut full = begun();
    let (first, _) = full.apply(Tick(1), ACTOR, &CallOwned::PutItem(comment(0, None, "first"))).expect("put");
    let mut m = full.compacted();
    let (second, _) = m.apply(Tick(2), ACTOR, &CallOwned::PutItem(comment(1, None, "second"))).expect("put");
    let undo = |of| CallOwned::Undo(Undo { of });
    assert_eq!(
        m.apply(Tick(3), ACTOR, &undo(first)),
        Err(Refusal::Missing(Missing::BeforeSnapshot(first))),
        "before the slots"
    );
    assert_eq!(m.undo_next(ACTOR.id), Some(undo(second)), "the newest edit after the slots is undone next");
    m.apply(Tick(3), ACTOR, &undo(second)).expect("an entry after the slots is undone");
    assert_eq!(m.undo_next(ACTOR.id), None, "nothing before the slots to undo");
    let unknown = EntryRef::Project(ProjectRef { project: m.project, ordinal: 99 });
    assert_eq!(
        m.apply(Tick(4), ACTOR, &undo(unknown)),
        Err(Refusal::Missing(Missing::Entry(unknown))),
        "an entry never made"
    );
}

/// The versions of a comment, its author, wall time and credit survive the slots: its history reads as before.
#[test]
fn a_comment_keeps_its_history_through_the_slots() {
    let mut full = begun();
    let id = full.next_ref(EntryTrack::Project).item_id(0).expect("the first item's id");
    let made = CallOwned::PutItems(PutItemsOwned {
        items: vec![NewItemOwned {
            item: UserItemOwned { id, ..comment(0, None, "one") },
            credit: Some("ann".into()),
        }],
    });
    let (at, _) = full.apply(Tick(5), ACTOR, &made).expect("made");
    let edit = CallOwned::PutItem(UserItemOwned { id, ..comment(0, None, "two") });
    let (edited, _) = full.apply(Tick(6), ACTOR, &edit).expect("edited");
    let m = ProjectModel::from_slots(full.project, through_bytes(&full)).expect("own slots read");
    assert_eq!(m.item_entries(id), full.item_entries(id), "the entries that put it");
    for e in [at, edited] {
        assert_eq!(m.put_of(e, id), full.put_of(e, id), "the version {e:?} put");
        assert_eq!(m.wall_of(e), full.wall_of(e), "when {e:?} was written");
        assert_eq!(m.actor_of(e), full.actor_of(e), "who wrote {e:?}");
        assert!(m.in_force(e), "{e:?} is in force");
    }
    assert_eq!(m.credit_of(id), Some("ann"), "its credit");
    let delete = CallOwned::DeleteItem(DeleteItem { id });
    let (gone, _) = full.apply(Tick(7), ACTOR, &delete).expect("deleted");
    let m = full.compacted();
    assert_eq!(m.item_gone_by(id), Some(gone), "what took it away");
    assert_eq!(m.actor_of(gone), Some(ACTOR.id), "who took it away");
}

/// A prune takes a closed run out of the project with its slots, its puts and its cuts; an open run is refused.
#[test]
fn a_prune_takes_a_closed_run_out_with_its_slots() {
    // run 3 of [begun] is the one left open
    let mut m = begun();
    let run = crate::round_trip::run(3);
    let named = CallOwned::PutItem(comment(m.next_place(), None, "on a clock of the run"));
    let (mark, _) = m.apply_keeping(Tick(1), ACTOR, &named, &[kept_clock(run)]).expect("a comment");
    assert!(m.changed_slots(mark).contains(&SlotKey::Clocks(run)), "the writer puts them");
    let prune = CallOwned::Prune(PruneOwned { pieces: vec![0, 1], runs: Some(vec![run]), forgets: vec![] });
    assert_eq!(m.apply(Tick(1), ACTOR, &prune).map(|_| ()), Err(Refusal::Open { run }), "an open run stays");
    m.apply(Tick(2), ACTOR, &CallOwned::Closed(RunOnly { run })).expect("close");
    let (at, _) = m.apply(Tick(3), ACTOR, &prune).expect("prune");
    assert!(!m.state.runs.contains_key(&run), "the run left the project");
    let kept = KeptClocks { clocks: vec![kept_clock(run)], trimmed: true };
    assert_eq!(m.state.kept, BTreeMap::from([(run, kept)]), "the clock named stays");
    assert!(m.changed_slots(at).contains(&SlotKey::Clocks(run)), "the writer puts that it was trimmed");
    assert_eq!(m.wire(), WIRE_OF_OWNED_CLOCKS, "an older reader would lose them");
    assert!(m.slots().iter().all(|(k, _)| k.run() != Some(run)), "no slot of the run is left");
    assert!(m.changed_slots(at).contains(&SlotKey::Run(run)), "the writer deletes the run's slots");
    assert_alike(&m, &ProjectModel::from_slots(m.project, through_bytes(&m)).expect("from slots"), "after the prune");
    let again = CallOwned::Closed(RunOnly { run });
    assert_eq!(
        m.apply(Tick(4), ACTOR, &again).map(|_| ()),
        Err(Refusal::Missing(Missing::Run(run))),
        "an entry of it refused"
    );
}

/// The clock of a table's rows is kept as one without a rate, and a build that would take it for a time refuses the file.
#[test]
fn a_kept_clock_of_places_is_no_time() {
    let run = crate::round_trip::run(9);
    let mut m = begun();
    let rows = KeptClock::new(run, (ClockKey(1), None, ClockOrigin::Free), false);
    let named = CallOwned::PutItem(comment(m.next_place(), None, "on a row"));
    m.apply_keeping(Tick(1), ACTOR, &named, &[rows]).expect("a comment");
    let read = ProjectModel::from_slots(m.project, through_bytes(&m)).expect("from slots");
    let clocks = &read.state.kept.get(&run).expect("kept").clocks;
    assert_eq!(clocks.iter().map(KeptClock::time_rate).collect::<Vec<_>>(), [None]);
    assert_eq!((m.wire(), read.wire()), (WIRE_OF_PATHS, WIRE_OF_PATHS));
}

/// The clock kept of a run stays while an item names it or an undo would bring one back that does, and one is kept once,
/// as the first entry said it.
#[test]
fn a_kept_clock_goes_when_nothing_names_it() {
    let run = crate::round_trip::run(9);
    let mut m = begun();
    let mut on_clock = comment(0, None, "on a clock of a run elsewhere");
    let EntryRef::Project(id) = m.next_ref(EntryTrack::Project) else {
        panic!("a project entry")
    };
    on_clock.id = EntryRef::Project(id);
    for a in &mut on_clock.anchors {
        (a.clock, a.run) = (ClockKey(1), Some(run));
    }
    assert_ne!(on_clock.anchors, []);
    m.apply_keeping(Tick(1), ACTOR, &CallOwned::PutItem(on_clock.clone()), &[kept_clock(run)])
        .expect("a comment");
    assert_eq!(m.kept_unneeded(&[]), [], "the comment names it");
    let otherwise = KeptClock { origin: ClockOrigin::UnixEpoch, ..kept_clock(run) };
    let edited = UserItemOwned { ..on_clock.clone() };
    m.apply_keeping(Tick(2), ACTOR, &CallOwned::PutItem(edited), &[otherwise]).expect("edited");
    let kept = m.state.kept.get(&run).map(|k| k.clocks.clone());
    assert_eq!(kept, Some(vec![kept_clock(run)]), "what the comment means stays");
    let delete = CallOwned::DeleteItem(DeleteItem { id: on_clock.id });
    let (deleted, _) = m.apply(Tick(3), ACTOR, &delete).expect("deleted");
    assert_eq!(m.kept_unneeded(&[]), [], "an undo brings the comment back");
    let mut cut = m.compacted();
    assert_eq!(cut.state.kept, m.state.kept, "the slots hold it");
    assert_eq!(cut.kept_unneeded(&[]), [run], "no undo reaches back over a cut");
    let prune = CallOwned::Prune(PruneOwned { pieces: vec![0], runs: None, forgets: vec![run] });
    let (at, _) = cut.apply(Tick(4), ACTOR, &prune).expect("prunes");
    assert!(cut.state.kept.is_empty(), "let go");
    assert!(cut.changed_slots(at).contains(&SlotKey::Clocks(run)), "the writer deletes its slot");
    let (again, _) = m.apply(Tick(4), ACTOR, &CallOwned::Undo(Undo { of: deleted })).expect("undone");
    assert!(m.in_force(again));
    let named = m.state.items.get(&on_clock.id).map(|i| i.anchors.clone());
    assert_eq!(named, Some(on_clock.anchors), "it names the clock again");
}

/// [TrackSlot] as wire w4.10 wrote it, before [TrackSlot::evicted].
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
struct TrackSlotBefore<'i> {
    pruned: Option<HeadRef>,
    gaps: RefVec<'i, TickSpan>,
}

/// [TrackSlot] as wire w4.14 wrote it, before [TrackSlot::open_gap].
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
struct TrackSlotUnopened<'i> {
    pruned: Option<HeadRef>,
    gaps: RefVec<'i, TickSpan>,
    evicted: RefVec<'i, Eviction>,
}

/// A track slot of wire w4.14 reads with no open gap, and one with an open gap keeps it.
#[test]
fn a_track_slot_before_open_gaps_reads_without_one() {
    let gaps = vec![crate::round_trip::span(0, 5)];
    let old = TrackSlotUnopenedOwned { pruned: None, gaps: gaps.clone(), evicted: Vec::new() };
    let read = TrackSlotOwned::from_ww_bytes_owned(&old.to_ww_bytes_owned().expect("encodes")).expect("reads");
    assert_eq!(read, TrackSlotOwned { pruned: None, gaps, evicted: Vec::new(), open_gap: None });
    let len = |s: &TrackSlotOwned| s.to_ww_bytes_owned().expect("encodes").len();
    assert!(
        len(&read) <= old.to_ww_bytes_owned().expect("encodes").len() + 1,
        "no open gap costs a byte at most"
    );
    let open = TrackSlotOwned { open_gap: Some(Tick(9)), ..read };
    let bytes = open.to_ww_bytes_owned().expect("encodes");
    assert_eq!(TrackSlotOwned::from_ww_bytes_owned(&bytes).expect("reads"), open, "reads back");
}

/// A track no memory bound dropped from writes its slot in the bytes w4.10 wrote and at most one more: an
/// empty eviction costs a track slot one byte at most.
#[test]
fn an_empty_eviction_adds_a_byte_at_most_to_a_track_slot() {
    let head = HeadRef { value: 3, len: 40, hash: [7; 32] };
    let gaps = vec![crate::round_trip::span(0, 5), crate::round_trip::span(9, 12)];
    for (pruned, gaps) in [(None, Vec::new()), (Some(head), gaps)] {
        let now = TrackSlotUnopenedOwned { pruned, gaps: gaps.clone(), evicted: Vec::new() };
        let before = TrackSlotBeforeOwned { pruned, gaps };
        let bytes = now.to_ww_bytes_owned().expect("a slot encodes");
        let old = before.to_ww_bytes_owned().expect("encodes");
        assert_eq!(bytes.get(..old.len()), Some(old.as_slice()), "{now:?}: the bytes w4.10 wrote first");
        assert!(bytes.len() <= old.len() + 1, "{now:?}: one byte more at most");
        assert_eq!(TrackSlotUnopenedOwned::from_ww_bytes_owned(&bytes).expect("reads"), now, "reads back");
    }
}
