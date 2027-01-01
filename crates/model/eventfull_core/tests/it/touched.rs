//! The tracks an entry touched (CORE-286): exactly those of each call, of its undo and of its redo, and after any calls none
//! left out of which the project says something else.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::*;
use proptest::prelude::*;

use crate::entries::{ACTOR, PROJECT};
use crate::keeps::{hold, keep_by, keep_call_of, rule, set_on};
use crate::model::{begun, call_of, reach};
use crate::paths::{edit, put as put_path, remove};
use crate::round_trip::{anchor, item_at, run, segment};

const TRACKS: [u64; 3] = [5, 6, 7];

fn named(tracks: &[u64]) -> TouchedTracks {
    tracks.iter().copied().map(TrackId).collect()
}

fn item_id(n: u64) -> EntryRef {
    EntryRef::Project(ProjectRef { project: PROJECT, ordinal: 2000 + n })
}

/// The id of a new item that the project's entry `ordinal` puts first of its edits.
fn new_item_id(ordinal: u64) -> EntryRef {
    let at = EntryRef::Project(ProjectRef { project: PROJECT, ordinal });
    at.item_id(0).expect("an early entry's first edit")
}

/// Item `n`, anchored at tick 1 on each of `on`; a reply when it has a `parent`.
fn item(n: u64, on: &[OnOwned], parent: Option<u64>) -> UserItemOwned {
    UserItemOwned {
        id: item_id(n),
        anchors: on.iter().map(|on| AnchorOwned { place: Place::At(Tick(1)), on: on.clone(), ..anchor() }).collect(),
        parent: parent.map(item_id),
        ..item_at(Place::At(Tick(1)))
    }
}

fn on_track(track: u64) -> OnOwned {
    OnOwned::Track(TrackId(track))
}

/// Items of `track` that run 1 recorded.
fn on_items(track: u64) -> OnOwned {
    let first = ItemRef { run: run(1), track: TrackId(track), ordinal: 3 };
    OnOwned::Items { first, count: 2, field: String::new() }
}

fn apply(m: &mut ProjectModel, call: &CallOwned) -> (EntryRef, Vec<CallOwned>, Touched) {
    let (at, inverse) = m.apply(Tick(0), ACTOR, call).unwrap_or_else(|r| panic!("{call:?} refused: {r:?}"));
    let touched = m.touched(at, call, &inverse);
    (at, inverse, touched)
}

/// `call` after the calls of `m`, its undo and its redo each touch `want`. Returns the entry, `m` as the call left it.
fn touches(m: &mut ProjectModel, call: &CallOwned, want: &TouchedTracks) -> EntryRef {
    let (at, inverse, touched) = apply(m, call);
    assert_eq!(touched.tracks, *want, "{call:?}");
    if !inverse.is_empty() {
        let mut turned = m.clone();
        let (undo, _, touched) = apply(&mut turned, &CallOwned::Undo(Undo { of: at }));
        assert_eq!(touched.tracks, *want, "{call:?} undone");
        let (_, _, touched) = apply(&mut turned, &CallOwned::Redo(Redo { of: undo }));
        assert_eq!(touched.tracks, *want, "{call:?} redone");
    }
    at
}

fn put_of(r: u8, tracks: &[u64], withheld: bool) -> CallOwned {
    CallOwned::Put(PutOwned {
        run: run(r),
        tracks: tracks.iter().copied().map(TrackId).collect(),
        range: None,
        over: Vec::new(),
        from: None,
        withheld,
    })
}

fn fact_of(at: EntryRef) -> FactRef {
    match at {
        EntryRef::Fact(at) => at,
        EntryRef::Project(_) => panic!("it goes on its run's facts track"),
    }
}

fn show(show: Vec<FactRef>, hide: Vec<FactRef>) -> ShowPutsOwned {
    ShowPutsOwned { show, hide, items: Vec::new(), paths: Vec::new() }
}

#[test]
fn a_put_a_withdrawal_showing_and_hiding_name_the_tracks_of_their_puts() {
    let mut m = begun();
    let old = fact_of(touches(&mut m, &put_of(1, &[5, 6], false), &named(&[5, 6])));
    let new = fact_of(touches(&mut m, &put_of(2, &[6, 7], true), &named(&[6, 7])));
    let turned = [
        (show(vec![new], Vec::new()), named(&[6, 7])),
        (show(Vec::new(), vec![old]), named(&[5, 6])),
        (show(vec![new], vec![old]), named(&[5, 6, 7])),
        (
            ShowPutsOwned {
                // the project's first entry
                items: vec![ItemEditOwned::Put(UserItemOwned {
                    id: new_item_id(0),
                    ..item(1, &[on_track(9)], None)
                })],
                paths: vec![put_path("data/a", 1)],
                ..show(vec![new], Vec::new())
            },
            named(&[6, 7, 9]),
        ),
    ];
    for (call, want) in turned {
        touches(&mut m.clone(), &CallOwned::ShowPuts(call), &want);
    }
    let withdraw = |put, track| CallOwned::Withdraw(WithdrawOwned { put, tracks: vec![TrackId(track)] });
    touches(&mut m.clone(), &withdraw(old, 5), &named(&[5]));
    touches(&mut m, &withdraw(new, 7), &named(&[7]));
}

#[test]
fn what_changes_a_run_names_its_tracks_and_the_run() {
    let mut m = begun();
    touches(&mut m, &CallOwned::DeleteRun(RunOnly { run: run(1) }), &named(&TRACKS));
    let (_, _, touched) = apply(&mut m, &CallOwned::RestoreRun(RunOnly { run: run(1) }));
    let runs = BTreeSet::from([run(1)]);
    assert_eq!(touched, Touched { tracks: named(&TRACKS), runs: runs.clone() });
    let (_, _, touched) = apply(&mut m, &put_of(1, &[5], false));
    assert_eq!(touched, Touched { tracks: named(&[5]), runs }, "its tracks no entry names show with it");
    touches(&mut m, &CallOwned::Closed(RunOnly { run: run(3) }), &named(&TRACKS));
    touches(&mut m, &CallOwned::Pin(Pin { track: TrackId(7), run: run(1), range: None }), &named(&[7]));
    let stretch = Stretch { track: TrackId(6), reach: reach(1, 1), frontier: None };
    touches(&mut m, &CallOwned::Cut(CutOwned { run: run(1), stretches: vec![stretch], why: None }), &named(&[6]));
}

#[test]
fn keep_rules_and_kept_stretches_name_their_tracks() {
    let mut m = begun();
    touches(&mut m, &set_on(TrackId(5), Some(rule(1))), &named(&[5]));
    let kept = keep_by(NamedByOwned::Hand, &[(TrackId(5), 0, 5), (TrackId(6), 2, 3)]);
    let of = fact_of(touches(&mut m, &kept, &named(&[5, 6])));
    touches(&mut m, &hold(of, false), &named(&[5, 6]));
    touches(&mut m, &set_on(TrackId(5), None), &named(&[5]));
}

#[test]
fn a_user_item_names_the_tracks_it_was_on_and_is_on() {
    let mut m = begun();
    let put = |n, on: &[OnOwned], parent| CallOwned::PutItem(item(n, on, parent));
    touches(&mut m, &put(1, &[on_track(5)], None), &named(&[5]));
    touches(&mut m, &put(2, &[], Some(1)), &named(&[5]));
    touches(&mut m, &put(3, &[on_items(7), OnOwned::User(item_id(1))], None), &named(&[5, 7]));
    touches(&mut m, &put(4, &[OnOwned::Time], None), &TouchedTracks::NONE);
    touches(&mut m.clone(), &put(1, &[on_track(6)], None), &named(&[5, 6]));
    touches(&mut m.clone(), &put(4, &[on_track(6)], None), &named(&[6]));
    touches(&mut m.clone(), &CallOwned::DeleteItem(DeleteItem { id: item_id(1) }), &named(&[5]));
    touches(&mut m.clone(), &CallOwned::DeleteItem(DeleteItem { id: item_id(4) }), &TouchedTracks::NONE);
    // the project's entry after the four above
    let edits = vec![
        ItemEditOwned::Put(UserItemOwned { id: new_item_id(4), ..item(5, &[on_track(8)], None) }),
        ItemEditOwned::Delete(DeleteItem { id: item_id(3) }),
    ];
    touches(&mut m, &CallOwned::EditItems(EditItemsOwned { edits }), &named(&[5, 7, 8]));
}

/// A setting at a path that a track's id names is the track's; any other path is no track's.
#[test]
fn a_path_names_the_track_whose_id_is_in_it() {
    let mut m = begun();
    let of_track = format!("settings/orientation/{:016x}", 6);
    touches(&mut m, &edit(vec![put_path(&of_track, 1)]), &named(&[6]));
    touches(&mut m, &edit(vec![put_path(&of_track, 2), put_path("data/a", 1)]), &named(&[6]));
    touches(&mut m, &edit(vec![remove(&of_track)]), &named(&[6]));
    touches(&mut m, &edit(vec![put_path("settings/look", 1)]), &TouchedTracks::NONE);
    touches(&mut m, &edit(vec![put_path(&format!("data/{:016x}", 6), 1)]), &TouchedTracks::NONE);
}

#[test]
fn what_is_no_track_s_names_none_and_what_may_be_any_track_s_all() {
    let mut m = begun();
    let actor = ActorDefOwned { id: ACTOR.id, name: "Ana".into(), kind: ActorKind::Person };
    touches(&mut m, &CallOwned::DefineActor(actor), &TouchedTracks::NONE);
    let mirror = SetMirrorOwned { path: "m".into(), tracks: Some(vec![TrackId(5)]) };
    touches(&mut m, &CallOwned::SetMirror(mirror), &TouchedTracks::NONE);
    let map = PutMapSegment {
        from: ClockKey(1),
        to: ClockKey(9),
        segment: segment(),
        one_way: false,
        from_run: None,
        to_run: None,
    };
    touches(&mut m, &CallOwned::PutMapSegment(map), &TouchedTracks::All);
}

/// An undo of a redo whose edit a revert took back meanwhile finds the state as it wants it: it changes nothing.
#[test]
fn an_undo_that_finds_nothing_to_change_names_none() {
    let mut m = begun();
    let map = PutMapSegment {
        from: ClockKey(1),
        to: ClockKey(9),
        segment: segment(),
        one_way: false,
        from_run: None,
        to_run: None,
    };
    let edit = touches(&mut m, &CallOwned::PutMapSegment(map), &TouchedTracks::All);
    let undo = touches(&mut m, &CallOwned::Undo(Undo { of: edit }), &TouchedTracks::All);
    let redo = touches(&mut m, &CallOwned::Redo(Redo { of: undo }), &TouchedTracks::All);
    touches(&mut m, &CallOwned::Revert(Revert { of: edit }), &TouchedTracks::All);
    let before = m.state.clone();
    let (_, inverse, touched) = apply(&mut m, &CallOwned::Undo(Undo { of: redo }));
    assert_eq!(inverse, [] as [CallOwned; 0]);
    assert_eq!(m.state, before);
    assert_eq!(touched, Touched::default());
}

#[test]
fn past_the_limit_every_track_is_touched() {
    let most = TOUCHED_TRACKS_MAX as u64;
    let mut tracks: TouchedTracks = (0..most).map(TrackId).collect();
    tracks.add([TrackId(0)]);
    assert!(!tracks.has(TrackId(most)), "each is named once");
    assert!(!tracks.is_none());
    tracks.join(&named(&[most]));
    assert_eq!(tracks, TouchedTracks::All);
    assert!(tracks.has(TrackId(u64::MAX)));
    tracks.join(&TouchedTracks::NONE);
    assert_eq!(tracks, TouchedTracks::All);
    assert!(TouchedTracks::default().is_none());

    let began = TracksOwned { run: run(9), tracks: (0..=most).map(TrackId).collect() };
    let (_, _, touched) = apply(&mut begun(), &CallOwned::Began(began));
    assert_eq!(touched.tracks, TouchedTracks::All);
}

/// The tracks that `item` is on: of its anchors, of the items these point at, and of the one it belongs to.
fn tracks_of_item(m: &ProjectModel, item: &UserItemOwned) -> BTreeSet<TrackId> {
    let (mut tracks, mut seen, mut due) = (BTreeSet::new(), BTreeSet::new(), vec![item]);
    while let Some(item) = due.pop() {
        if !seen.insert(item.id) {
            continue;
        }
        let pointed = item.anchors.iter().filter_map(|a| match &a.on {
            OnOwned::User(of) => Some(*of),
            _ => None,
        });
        due.extend(pointed.chain(item.parent).filter_map(|of| m.state.items.get(&of)));
        tracks.extend(item.anchors.iter().filter_map(|a| match &a.on {
            OnOwned::Track(track) => Some(*track),
            OnOwned::Items { first, .. } => Some(first.track),
            _ => None,
        }));
    }
    tracks
}

/// All that the project says of `track`, spelled out.
fn said_of(m: &ProjectModel, track: TrackId) -> Vec<String> {
    let mut said = vec![format!("layers {:?}", m.stack(track))];
    for (run, r) in &m.state.runs {
        if r.tracks.contains(&track) {
            let ended = (&r.abort, r.aborted, r.closes, r.recovered, r.is_closed());
            said.push(format!("{run:?} ended {ended:?} hidden {} removed {}", r.hidden, r.removed));
        }
        let holes = (r.pruned.get(&track), r.gaps.get(&track), r.open_gaps.get(&track), r.evicted.get(&track));
        if holes != (None, None, None, None) {
            said.push(format!("{run:?} holes {holes:?}"));
        }
        let keep = (
            r.keep.rules.get(&track),
            r.keep.holes.get(&track),
            r.keep.not_kept.get(&track),
            r.keep.judges.get(&track),
        );
        if keep != (None, None, None, None) {
            said.push(format!("{run:?} keep {keep:?}"));
        }
        let kept = r.keep.kept.iter().filter(|(_, k)| k.spans.iter().any(|s| s.track == track));
        said.extend(kept.map(|(at, k)| format!("kept {at:?} {k:?}")));
    }
    let withheld = m.state.withheld.iter().filter(|(_, p)| p.tracks.contains(&track));
    said.extend(withheld.map(|(at, p)| format!("withheld {at:?} {:?} over {:?}", p.range, p.over)));
    for (at, cut) in &m.state.cuts {
        let of = |s: &[Stretch]| s.iter().filter(|s| s.track == track).copied().collect::<Vec<_>>();
        let keeps: Vec<_> = cut.keeps.iter().map(|k| of(k)).filter(|k| !k.is_empty()).collect();
        if !of(&cut.stretches).is_empty() {
            said.push(format!("cut {at:?} {:?} but {keeps:?}", of(&cut.stretches)));
        }
    }
    let pins = m.state.pins.iter().filter(|((t, _), _)| *t == track);
    said.extend(pins.map(|(pin, range)| format!("pin {pin:?} {range:?}")));
    said.extend(m.state.files.values().filter(|f| f.tracks.contains(&track)).map(|f| format!("{f:?}")));
    said.extend(m.state.items.values().filter(|i| tracks_of_item(m, i).contains(&track)).map(|i| format!("{i:?}")));
    let id = format!("{:016x}", track.0);
    let settings = m.state.paths.iter().filter(|(path, _)| path.starts_with("settings/") && path.contains(&id));
    said.extend(settings.map(|(path, value)| format!("{path} {value:?}")));
    said
}

/// A call about items and settings of tracks 5 to 7.
fn item_call_of((kind, a, b, c, x, _): (u8, u8, u8, u8, i8, i8)) -> CallOwned {
    let on = |n: u8| match n % 7 {
        0..=2 => on_track(u64::from(n % 7) + 5),
        3 | 4 => on_items(u64::from(n % 7) + 2),
        5 => OnOwned::Time,
        _ => OnOwned::User(item_id(u64::from(n / 7 % 6))),
    };
    let (n, other) = (u64::from(a % 6), u64::from(b % 6));
    let anchors: Vec<OnOwned> = [on(b), on(c)].into_iter().take(1 + usize::from(c % 2)).collect();
    let one = match x % 3 {
        // one of the first items, which are mostly no replies themselves
        0 => item(n, &[], Some(other % 3)),
        _ => item(n, &anchors, None),
    };
    let path = format!("settings/orientation/{:016x}", b % 3 + 5);
    match kind % 6 {
        0..=2 => CallOwned::PutItem(one),
        3 => CallOwned::DeleteItem(DeleteItem { id: item_id(n) }),
        4 => CallOwned::EditItems(EditItemsOwned {
            edits: vec![ItemEditOwned::Put(one), ItemEditOwned::Delete(DeleteItem { id: item_id(other) })],
        }),
        _ if x % 2 == 0 => edit(vec![remove(&path)]),
        _ => edit(vec![put_path(&path, c)]),
    }
}

/// Entry `of` undone, its undo undone, or reverted.
fn turn_of(kind: u8, of: EntryRef) -> CallOwned {
    match kind % 5 {
        0 | 1 => CallOwned::Undo(Undo { of }),
        2 | 3 => CallOwned::Redo(Redo { of }),
        _ => CallOwned::Revert(Revert { of }),
    }
}

/// The run of another project, put from it: it brings the run's own state, and every track of it with it.
#[test]
fn a_put_from_another_project_names_every_track_the_run_has() {
    let other = ProjectId([8; 16]);
    let mut its = ProjectModel::new(other);
    let began = TracksOwned { run: run(4), tracks: vec![TrackId(5), TrackId(6)] };
    apply(&mut its, &CallOwned::Began(began));
    apply(&mut its, &CallOwned::Closed(RunOnly { run: run(4) }));
    let mut m = begun();
    let refers = ReferenceOwned {
        project: other,
        path: "b.wwt".into(),
        whole: false,
        extents: Vec::new(),
    };
    touches(&mut m, &CallOwned::Reference(refers), &TouchedTracks::All);
    m.offer(other, Some(Arc::new(its)));
    let before = TRACKS.map(|t| said_of(&m, TrackId(t)));
    let CallOwned::Put(put) = put_of(4, &[5], false) else {
        unreachable!("made as a put")
    };
    let call = CallOwned::Put(PutOwned { from: Some(other), ..put });
    let (_, _, touched) = apply(&mut m, &call);
    for (track, before) in TRACKS.into_iter().zip(before) {
        let track = TrackId(track);
        assert!(said_of(&m, track) == before || touched.tracks.has(track), "{track:?} of {touched:?}");
    }
    assert!(touched.tracks.has(TrackId(5)));
    assert!(!touched.tracks.has(TrackId(7)), "the run has no such track");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// After any calls, each entry names every track of which the project says something else than before it; all of
    /// them where it changed a map between clocks, and only for an entry about one.
    #[test]
    fn a_track_that_changed_is_named(
        calls in prop::collection::vec(any::<(u8, u8, u8, u8, i8, i8)>(), 1..80),
    ) {
        let mut m = begun();
        // each entry made, and whether it may touch any track
        let mut made: Vec<EntryRef> = Vec::new();
        let mut maps: BTreeMap<EntryRef, bool> = BTreeMap::new();
        for raw in calls {
            // one of the newest
            let of = made.iter().rev().nth(usize::from(raw.1) % made.len().clamp(1, 8));
            let call = match (raw.0, of) {
                (0..80, _) => call_of(raw),
                (80..130, _) => keep_call_of(&m, raw),
                (200.., Some(of)) => turn_of(raw.0, *of),
                _ => item_call_of(raw),
            };
            let before = TRACKS.map(|t| said_of(&m, TrackId(t)));
            let segments = m.state.segments.clone();
            let Ok((at, inverse)) = m.apply(Tick(0), ACTOR, &call) else {
                continue;
            };
            let touched = m.touched(at, &call, &inverse).tracks;
            for (track, before) in TRACKS.into_iter().zip(before) {
                let track = TrackId(track);
                let after = said_of(&m, track);
                prop_assert!(
                    before == after || touched.has(track),
                    "{:?} by {:?}, not in {:?}: {:?} then {:?}",
                    track,
                    call,
                    touched,
                    before,
                    after
                );
            }
            let is_map = match &call {
                CallOwned::PutMapSegment(_) | CallOwned::DropMapSegment(_) => true,
                CallOwned::Undo(Undo { of }) | CallOwned::Redo(Redo { of }) | CallOwned::Revert(Revert { of }) => {
                    maps.get(of).copied().unwrap_or(false)
                }
                _ => false,
            };
            let is_all = touched == TouchedTracks::All;
            prop_assert!(is_all || segments == m.state.segments, "{:?} moved a clock map", call);
            prop_assert!(is_map || !is_all, "{:?} is about no clock map", call);
            maps.insert(at, is_map);
            made.push(at);
        }
    }
}
