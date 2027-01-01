//! The names kept against names made anew: random calls on a store, on a project it refers to and on a follower, and
//! after them each store's kept names are those of runs opened one by one, nothing kept.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use eventfull_core::{
    Actor, ActorId, AnchorOwned, CallOwned, ClockRef, DeleteItem, EntryRef, EventsDef, KeptClock, OnOwned, Place, ProjectId, RunId,
    RunRecordOwned, TrackId, TypedItemOwned, UserItemOwned,
};
use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Ratio64, Tick};
use exact_units::Magnitude;
use proptest::prelude::*;
use ww_tape::TrackDefOwned;

use super::{Came, ClockNames, RunSays, Said};
use crate::clock_graph::RunClocks;
use crate::store::Inner;
use crate::{
    Aborted, CloseAs, EventsChain, EventsOptions, Follow, ProjectLayout, ProjectOptions, RunOptions, Storage, Store, StoreError,
    StoreOptions, StoreWriter,
};

const KEYS: [ClockKey; 2] = [ClockKey(7), ClockKey(8)];
const HOST: ClockKey = ClockKey(9);
const EXPONENTS: [i8; 3] = [9, 6, 3];
/// Runs of each project.
const SEEDS: u8 = 3;

#[derive(Debug, Clone, Copy)]
enum Op {
    Begin {
        seed: u8,
        module: bool,
        unsaved: bool,
    },
    Clock {
        run: u8,
        key: bool,
        exponent: u8,
    },
    Map {
        run: u8,
        key: bool,
    },
    Track {
        run: u8,
        clock: u8,
        own_file: bool,
    },
    Close {
        run: u8,
        aborted: bool,
    },
    /// Let the writer go without a close
    Leave {
        run: u8,
    },
    Reopen {
        run: u8,
    },
    /// Reopen a run, define a clock more with a track on it, and close it: nobody asks for the names meanwhile
    Again {
        run: u8,
        key: bool,
        exponent: u8,
    },
    Show {
        run: u8,
    },
    Hide {
        run: u8,
    },
    Restore {
        run: u8,
    },
    Prune {
        run: u8,
    },
    Compact,
    Undo,
    Redo,
    Cut,
    Save {
        run: u8,
    },
    Discard {
        run: u8,
    },
    /// Put a comment on a clock that the names know, of the run and the key at these places among them
    Comment {
        run: u8,
        key: bool,
    },
    /// Delete a comment, or take the last delete of one back
    Delete {
        comment: u8,
    },
    Undelete,
    /// Cut, and remove the pieces before the one that starts so, but for `left`: their runs leave the project
    Trim {
        left: u8,
    },
    /// Begin a run, define a clock with a track on it, put a comment on it, and close the run
    Marked {
        seed: u8,
        key: bool,
        exponent: u8,
    },
    /// Delete a comment, trim, and take the delete back
    UndoPastTrim {
        comment: u8,
    },
    /// Take a run again and put a comment on a clock that no track is on; then again, and define its key otherwise
    Redefined {
        run: u8,
        key: bool,
        exponent: u8,
    },
    Straighten {
        run: u8,
    },
    /// Refer to the other project, or let it go
    Refer(bool),
    /// Show a run of the other project
    PutFrom {
        run: u8,
    },
    /// Read on what the other project's writer wrote
    RefreshReferences,
    /// The same through the other project's own store, which this one is not told of
    RefreshOther,
    /// Read on in the store that follows this one
    Follow,
    Reload,
}

/// An operation on this project, or on the one it refers to, and whether the names are asked for after it.
type Step = (Op, bool, bool);

fn op() -> impl Strategy<Value = Op> {
    let run = 0..SEEDS;
    prop_oneof![
        5 => (run.clone(), prop::bool::weighted(0.2), prop::bool::weighted(0.2))
            .prop_map(|(seed, module, unsaved)| Op::Begin { seed, module, unsaved }),
        8 => (run.clone(), any::<bool>(), 0..3u8).prop_map(|(run, key, exponent)| Op::Clock { run, key, exponent }),
        2 => (run.clone(), any::<bool>()).prop_map(|(run, key)| Op::Map { run, key }),
        6 => (run.clone(), 1..3u8, any::<bool>()).prop_map(|(run, clock, own_file)| Op::Track { run, clock, own_file }),
        6 => (run.clone(), prop::bool::weighted(0.2)).prop_map(|(run, aborted)| Op::Close { run, aborted }),
        1 => run.clone().prop_map(|run| Op::Leave { run }),
        3 => run.clone().prop_map(|run| Op::Reopen { run }),
        4 => (run.clone(), any::<bool>(), 0..3u8).prop_map(|(run, key, exponent)| Op::Again { run, key, exponent }),
        3 => run.clone().prop_map(|run| Op::Show { run }),
        2 => run.clone().prop_map(|run| Op::Hide { run }),
        1 => run.clone().prop_map(|run| Op::Restore { run }),
        1 => run.clone().prop_map(|run| Op::Prune { run }),
        2 => Just(Op::Compact),
        1 => Just(Op::Undo),
        1 => Just(Op::Redo),
        1 => Just(Op::Cut),
        1 => run.clone().prop_map(|run| Op::Save { run }),
        1 => run.clone().prop_map(|run| Op::Discard { run }),
        8 => (0..6u8, any::<bool>()).prop_map(|(run, key)| Op::Comment { run, key }),
        2 => any::<u8>().prop_map(|comment| Op::Delete { comment }),
        2 => Just(Op::Undelete),
        4 => (0..2u8).prop_map(|left| Op::Trim { left }),
        4 => (run.clone(), any::<bool>(), 0..3u8).prop_map(|(seed, key, exponent)| Op::Marked { seed, key, exponent }),
        2 => any::<u8>().prop_map(|comment| Op::UndoPastTrim { comment }),
        2 => (run.clone(), any::<bool>(), 0..3u8).prop_map(|(run, key, exponent)| Op::Redefined { run, key, exponent }),
        1 => run.clone().prop_map(|run| Op::Straighten { run }),
        2 => prop::bool::weighted(0.8).prop_map(Op::Refer),
        3 => run.prop_map(|run| Op::PutFrom { run }),
        5 => Just(Op::RefreshReferences),
        3 => Just(Op::RefreshOther),
        6 => Just(Op::Follow),
        1 => Just(Op::Reload),
    ]
}

fn record(seed: u8) -> RunRecordOwned {
    RunRecordOwned {
        producer: eventfull_core::ProducerOwned {
            id: "names".into(),
            version: ww_version::FullVersionOwned::new("eventfull_store".into(), ww_version::VersionOwned::new(0, 1, 0)),
            git_sha: format!("{seed:x}"),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

fn clock(key: ClockKey, exponent: i8) -> Clock {
    Clock::with_tick_resolution(key, ClockOrigin::Boot, Rate::new(Magnitude::pow10(exponent)), "c".into()).expect("a clock")
}

fn track(clock: u8) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(u32::from(clock)),
        key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name(&format!("t{clock}"))]),
        clock: ww_tape::ClockNum::new(u32::from(clock)),
        dimensions: vec![],
        items: ww_tape::ItemsOwned::WireWeaver {
            api: ww_version::FullVersionOwned::new("test_api".into(), ww_version::VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: vec![],
            keys: vec![],
            item: None,
            wire: Some(ww_tape::WireVersion::new(1, 0)),
        },
        label: "t".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: ww_tape::TrackKindOwned::Events(EventsDef::INSTANTS),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

fn options() -> StoreOptions {
    options_in(ProjectLayout::default())
}

fn options_in(layout: ProjectLayout) -> StoreOptions {
    StoreOptions::new(ProjectOptions { deterministic: false, layout, ..ProjectOptions::deterministic() })
}

/// The options of the run of `seed`: one has a live log, whose clock is in the file too.
fn run_options(seed: u8) -> RunOptions {
    let live_log = (seed == 2).then(crate::livelog::LiveLog::default);
    RunOptions { embed_bundles: false, live_log, ..RunOptions::deterministic() }
}

/// The names of `inner`'s project by every run opened now, none of what the store keeps asked.
fn names_anew(inner: &Inner) -> ClockNames {
    let state = inner.project.state();
    let mut runs: BTreeSet<RunId> = inner.lock_runs().keys().copied().collect();
    runs.extend(state.runs.keys());
    let unsaved: BTreeMap<RunId, u64> = inner.unsaved_now().into_iter().map(|(run, begun, _)| (run, begun)).collect();
    let said = |kept: &[KeptClock]| kept.iter().map(|c| (c.key, c.time_rate(), c.origin)).collect::<Vec<_>>();
    let of_module = |kept: &[KeptClock]| kept.iter().any(|c| c.by_module);
    let kept = inner.project.inner().kept_clocks();
    runs.retain(|run| {
        !kept
            .iter()
            .any(|(of, k, _)| of == run && k.trimmed && !state.runs.contains_key(run) && !unsaved.contains_key(run))
    });
    let known = runs.clone();
    let gone = kept.iter().filter(|(run, ..)| !known.contains(run)).map(|(run, k, put)| RunSays {
        run: *run,
        by_module: of_module(&k.clocks),
        elsewhere: true,
        came: match put {
            _ if k.trimmed => Came::Before,
            Some(put) => Came::With(*put),
            None => Came::New,
        },
        clocks: Some(Arc::default()),
        kept: said(&k.clocks),
    });
    let says = runs.iter().filter_map(|&run| {
        let of_run = inner.with_run_state(run, |r| (r.began, r.removed.then(|| r.clocks.clone())));
        let elsewhere = inner.project.data_in(run).filter(|p| *p != inner.project.id());
        let (began, removed) = of_run.unwrap_or((u64::MAX, None));
        let kept_here = kept.iter().find(|(of, ..)| *of == run).map_or(&[][..], |(_, k, _)| &k.clocks);
        let (by_module, clocks): (bool, Option<Arc<[Said]>>) = match removed {
            Some(removed) => (of_module(&removed), Some(said(&removed).into())),
            None => match says_opened(inner, run, elsewhere) {
                Ok(Some(of)) => (of.by_module, Some(Arc::clone(&of.said))),
                Ok(None) if !kept_here.is_empty() => (of_module(kept_here), Some(Arc::default())),
                Ok(None) => return None,
                Err(_) => (of_module(kept_here), None),
            },
        };
        let came = match (unsaved.get(&run), elsewhere) {
            (Some(begun), _) => Came::Unsaved(*begun),
            (None, _) if !state.runs.contains_key(&run) => Came::New,
            (None, None) => Came::With(began),
            (None, Some(_)) => inner.project.inner().with_model(|m| m.first_put(run)).map_or(Came::Below(began), Came::With),
        };
        let elsewhere = elsewhere.is_some() || unsaved.contains_key(&run);
        let mut kept = said(kept_here);
        kept.retain(|c| !clocks.as_deref().unwrap_or_default().contains(c));
        Some(RunSays { run, by_module, elsewhere, came, clocks, kept })
    });
    let mut names = ClockNames::of(&says.chain(gone).collect::<Vec<_>>());
    names.idle = Arc::clone(&inner.lock_idle_clocks());
    names
}

/// What run `run` says as it is written, or as it opens.
fn says_opened(inner: &Inner, run: RunId, elsewhere: Option<ProjectId>) -> Result<Option<RunClocks>, StoreError> {
    if let Some(d) = inner.described_held(run) {
        return Ok(Some(RunClocks::of(d?.as_ref())));
    }
    // a run this store writes or holds unsaved is its own, whatever other project has one of that id
    let elsewhere = elsewhere.filter(|_| inner.unsaved_store(run).is_none());
    let source = elsewhere.map(|p| inner.referenced_store(p)).transpose()?;
    let inner = source.as_ref().map_or(inner, |s| &s.inner);
    if let Some(d) = inner.described_held(run) {
        return Ok(Some(RunClocks::of(d?.as_ref())));
    }
    if inner.with_run_state(run, |r| r.removed) != Some(false) {
        return Ok(None);
    }
    let mut d = crate::parts::described_of(&inner.open_run(run, crate::read::OpenStreams::All)?)?;
    // what the project file defines beside of the run's stream files, read by no index kept
    if let Some(path) = inner.project.inner().path().filter(|p| p.is_file()) {
        let files: Arc<dyn crate::files::StoreFiles> = crate::files::FileSystem::shared();
        let beside = crate::project::stream_tracks::described(
            &crate::stream_place::StreamPlace::File(path.to_path_buf()),
            &crate::sources::open_files_over(&files),
            crate::project::stream_tracks::owner_of(run),
        )?;
        let streams: Vec<TrackId> = beside.tracks.values().map(crate::describe::track_def_id).collect();
        for track in streams {
            crate::parts::take_stream_def(Arc::make_mut(&mut d), track, (&beside, None))?;
        }
    }
    Ok(Some(RunClocks::of(&d)))
}

/// A project with its writers.
struct Side {
    store: Store,
    writers: Vec<Option<StoreWriter>>,
    ids: Vec<Option<RunId>>,
    /// Each comment made, with what its clock was
    comments: Vec<(EntryRef, (Option<Rate>, ClockOrigin))>,
    /// Deletes of comments, not taken back
    deleted: Vec<EntryRef>,
    /// A trim removed pieces: from then on the names may tell another set of clocks than the files, but as the project is
    /// opened (CORE-240)
    trimmed: bool,
}

impl Side {
    fn open(path: &Path) -> Self {
        Self::open_in(path, ProjectLayout::default())
    }

    fn open_in(path: &Path, layout: ProjectLayout) -> Self {
        Self {
            store: Store::open(path, options_in(layout)).expect("opens"),
            writers: (0..SEEDS).map(|_| None).collect(),
            ids: vec![None; usize::from(SEEDS)],
            comments: Vec::new(),
            deleted: Vec::new(),
            trimmed: false,
        }
    }

    /// Remove the pieces before the one being written, but for `left`.
    fn trim(&mut self, left: u8) -> Result<(), StoreError> {
        let written = self.store.project().piece_written()?.map_or(0, |p| p.seq);
        self.trimmed |= self.store.project().trim(written.saturating_sub(left.into()))?.removed > 0;
        Ok(())
    }

    /// Put a comment on the clock of key `key` of run `run`, if the names know it.
    fn comment(&mut self, run: RunId, key: bool) -> Result<(), StoreError> {
        let names = self.store.clock_names();
        let Some(name) = names.own(run, KEYS[usize::from(key)]) else {
            return Ok(());
        };
        let clocks = names.keys[&KEYS[usize::from(key)]].clocks.iter();
        let is = clocks.filter(|c| c.name == name).map(|c| (c.rate, c.origin)).next().expect("a run's clock is said");
        let actor = Actor { id: ActorId(7), session: 1 };
        let made = self.store.call_made_as(actor, |_, id| {
            Ok::<_, std::convert::Infallible>(CallOwned::PutItem(UserItemOwned {
                id,
                anchors: vec![AnchorOwned {
                    clock: name,
                    place: Place::At(Tick(1)),
                    on: OnOwned::Time,
                    run: None,
                }],
                parent: None,
                payload: TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: Vec::new() },
                based_on: None,
                attachments: Vec::new(),
            }))
        });
        match made {
            Ok(id) => self.comments.push((id, is)),
            Err(crate::CallMadeError::Store(e)) => return Err(e),
            Err(crate::CallMadeError::Maker(e)) => match e {},
        }
        Ok(())
    }

    /// Assert that each comment `store` has is on the clock it was put on, whatever became of the clock's run.
    #[track_caller]
    fn check_comments(&self, store: &Store, what: &str) {
        let (names, state) = (store.clock_names(), store.project().state());
        for (id, is) in &self.comments {
            let Some(item) = state.items.get(id) else { continue };
            let clock = item.anchors[0].clock_ref();
            assert_eq!(names.said(clock), Some(*is), "the comment {id:?} on {clock:?}, {what}");
        }
    }

    /// Do `op`, which the store may refuse: what it refuses changes nothing.
    fn step(&mut self, op: Op) -> Result<(), StoreError> {
        let id = |s: &Self, run: u8| s.ids[usize::from(run)].unwrap_or(RunId { record: [run; 16], nonce: 0 });
        let store = &self.store;
        match op {
            Op::Begin { seed, module, unsaved } => {
                let mut o = run_options(seed);
                if unsaved {
                    o.storage = Storage::unsaved();
                }
                let w = store.begin_run(&record(seed), o)?;
                if module {
                    w.mark_by_module()?;
                }
                self.ids[usize::from(seed)] = Some(w.id());
                self.writers[usize::from(seed)] = Some(w);
            }
            Op::Clock { run, key, exponent } => {
                if let Some(w) = &mut self.writers[usize::from(run)] {
                    w.add_clock(&clock(KEYS[usize::from(key)], EXPONENTS[usize::from(exponent)]))?;
                }
            }
            Op::Map { run, key } => {
                if let Some(w) = &mut self.writers[usize::from(run)] {
                    w.add_clock(&clock(HOST, 9))?;
                    let segment = MapSegment::new(Tick(0), None, Tick(5), Ratio64::ONE, 0).expect("not empty");
                    w.add_map(&ClockMap::new(KEYS[usize::from(key)], HOST, vec![segment]).expect("a map"))?;
                }
            }
            Op::Track { run, clock, own_file } => {
                if let Some(w) = &mut self.writers[usize::from(run)] {
                    let chain = if own_file { EventsChain::Own } else { EventsChain::Shared };
                    let mut t = w.add_events_track_with(&track(clock), EventsOptions { window: Some(0), chain })?;
                    t.push(Tick(1), Tick(1), 0, b"x")?;
                }
            }
            Op::Close { run, aborted } => {
                if let Some(mut w) = self.writers[usize::from(run)].take() {
                    w.close(if aborted {
                        CloseAs::Aborted { why: "test" }
                    } else {
                        CloseAs::Closed
                    })?;
                }
            }
            Op::Leave { run } => self.writers[usize::from(run)] = None,
            Op::Reopen { run } => {
                let w = store.reopen(id(self, run), run_options(run))?;
                self.writers[usize::from(run)] = Some(w);
            }
            Op::Again { run, key, exponent } => {
                self.step(Op::Reopen { run })?;
                if let Some(w) = &mut self.writers[usize::from(run)] {
                    let number = w.add_clock(&clock(KEYS[usize::from(key)], EXPONENTS[usize::from(exponent)]))?;
                    let number = u8::try_from(number).expect("few clocks");
                    w.add_events_track(&track(number))?.push(Tick(1), Tick(1), 0, b"x")?;
                }
                self.step(Op::Close { run, aborted: false })?;
            }
            Op::Show { run } => _ = store.set_current(id(self, run))?,
            Op::Hide { run } => store.delete_run(id(self, run))?,
            Op::Restore { run } => store.restore_run(id(self, run))?,
            Op::Prune { run } => _ = store.prune_track(id(self, run), crate::describe::track_def_id(&track(1)))?,
            Op::Compact => _ = store.compact()?,
            Op::Undo => _ = store.undo()?,
            Op::Redo => _ = store.redo()?,
            Op::Cut => store.project().cut()?,
            Op::Save { run } => _ = store.save_run(id(self, run))?,
            Op::Discard { run } => store.discard_run(id(self, run))?,
            Op::Straighten { run } => _ = store.straighten(id(self, run))?,
            Op::Comment { run, key } => {
                let runs: Vec<RunId> = store.clock_names().names.keys().copied().collect();
                if let Some(run) = runs.get(usize::from(run) % runs.len().max(1)) {
                    self.comment(*run, key)?;
                }
            }
            Op::Marked { seed, key, exponent } => {
                self.step(Op::Begin { seed, module: false, unsaved: false })?;
                self.step(Op::Clock { run: seed, key, exponent })?;
                self.step(Op::Track { run: seed, clock: 1, own_file: false })?;
                self.comment(id(self, seed), key)?;
                self.step(Op::Close { run: seed, aborted: false })?;
            }
            Op::UndoPastTrim { comment } => {
                // no undo reaches back over a trim but to what the piece being written holds
                self.step(Op::Cut)?;
                self.step(Op::Delete { comment })?;
                let trimmed = self.trim(0);
                self.step(Op::Undelete)?;
                trimmed?;
            }
            Op::Redefined { run, key, exponent } => {
                for exponent in [exponent, exponent + 1] {
                    self.step(Op::Reopen { run })?;
                    self.store.clock_names();
                    let defined = self.step(Op::Clock { run, key, exponent: exponent % 3 });
                    let marked = defined.and_then(|()| self.comment(id(self, run), key));
                    self.step(Op::Close { run, aborted: false })?;
                    marked?;
                }
            }
            Op::Delete { comment } => {
                if let Some((id, _)) = self.comments.get(usize::from(comment) % self.comments.len().max(1)) {
                    self.deleted.push(store.call(CallOwned::DeleteItem(DeleteItem { id: *id }))?);
                }
            }
            Op::Undelete => {
                if let Some(of) = self.deleted.pop() {
                    store.undo_entry(of)?;
                }
            }
            Op::Trim { left } => {
                store.project().cut()?;
                self.trim(left)?;
            }
            Op::Refer(_) | Op::PutFrom { .. } | Op::RefreshReferences | Op::RefreshOther | Op::Follow | Op::Reload => {}
        }
        Ok(())
    }
}

/// A clock as it was when an entry saved it.
#[derive(Debug, Clone, Copy)]
struct Was {
    says: (Option<Rate>, ClockOrigin),
    /// Known at the last look, its run at rest: from then on the file holds it. Of an open run it may not, for no track
    /// is on it
    in_file: bool,
}

/// Clocks as entries of a project saved them.
#[derive(Default)]
struct Saved(BTreeMap<ClockRef, Was>);

impl Saved {
    /// Forget the clocks that no file holds, before a run is begun or taken again: a run is closed without those that no
    /// track of it is on, so it may define one of them otherwise in its next session, and an unsaved run may be gone whole,
    /// its id free here, where ids are no random numbers. What is saved on one is not known by then.
    fn forget_unwritten(&mut self, store: &Store) {
        let (names, rested) = (names_anew(&store.inner), at_rest(store));
        let known = |run| store.project().state().runs.contains_key(&run) || store.inner.unsaved_store(run).is_some();
        let unwritten = |run| rested.contains(&run) || !known(run);
        self.0
            .retain(|clock, was| was.in_file || names.said(*clock).is_some() || !clock.run.is_some_and(unwritten));
    }

    /// Forget the clocks of runs that `store` does not have, of which a copy may be shown that defines them otherwise.
    fn forget_gone(&mut self, store: &Store) {
        let state = store.project().state();
        self.0.retain(|clock, _| clock.run.is_some_and(|run| state.runs.contains_key(&run)));
    }

    /// Assert that each clock saved before is still the clock it was, or is not known, which none is whose run was at rest
    /// at the last look and is now; then save every clock that `store` knows now.
    #[track_caller]
    fn check(&mut self, store: &Store, what: &str) {
        let names = store.clock_names();
        let rested = at_rest(store);
        for (clock, was) in &mut self.0 {
            let rests = clock.run.is_some_and(|run| rested.contains(&run));
            let is = names.said(*clock);
            match is {
                Some(is) => assert_eq!(is, was.says, "{clock:?} moved, {what}"),
                None => assert!(!(was.in_file && rests), "{clock:?} is lost, {what}"),
            }
            was.in_file = rests && is.is_some();
        }
        for of_key in names.keys.values() {
            // nothing is saved on a clock that only runs taken again define, over one kept under their key
            for c in of_key.clocks.iter().filter(|c| !names.unsaved.contains(&c.name)) {
                let clock = names.saved(c.name);
                let run = clock.run.expect("a clock that a run defines is saved with a run");
                assert_eq!(names.resolve(clock), Some(c.name), "{what}");
                let was = Was { says: (c.rate, c.origin), in_file: rested.contains(&run) };
                self.0.insert(clock, was);
            }
        }
    }
}

/// The runs of this project itself that are closed, whose clocks its file holds.
fn at_rest(store: &Store) -> BTreeSet<RunId> {
    let own = store.project().id();
    let state = store.project().state();
    let closed = state.runs.iter().filter(|(run, r)| r.is_closed() && store.project().data_in(**run) == Some(own));
    let unsaved = |run: &RunId| store.inner.unsaved_store(*run).is_some();
    closed.map(|(run, _)| *run).filter(|run| !unsaved(run)).collect()
}

#[track_caller]
fn check(store: &Store, what: &str) {
    assert_eq!(*store.clock_names(), names_anew(&store.inner), "{what}");
}

/// After a trim: no clock is another than the one that the files say, though one of the two may not know it.
#[track_caller]
fn check_agree(store: &Store, what: &str) {
    let (names, anew) = (store.clock_names(), names_anew(&store.inner));
    for clock in names.saved.values().chain(anew.saved.values()) {
        if let (Some(kept), Some(made)) = (names.said(*clock), anew.said(*clock)) {
            assert_eq!(kept, made, "{clock:?}, {what}");
        }
    }
}

fn run(steps: &[Step], layout: ProjectLayout) {
    let dir = tempfile::tempdir().expect("scratch");
    let (path, lib_path) = (dir.path().join("p.wwt"), dir.path().join("lib.wwt"));
    let (mut main, mut lib) = (Side::open_in(&path, layout), Side::open_in(&lib_path, layout));
    let lib_id = lib.store.project().id();
    let follower = Store::open_read(&path, options(), Follow::OnRefresh).expect("follows");
    // a run opened by a reader says what is in the file now, its state what it read last: the two are compared only while
    // nothing was written since
    let (mut main_moved, mut lib_moved) = (false, false);
    let (mut saved, mut saved_lib) = (Saved::default(), Saved::default());
    for (n, &(op, on_lib, asked)) in steps.iter().enumerate() {
        if matches!(
            op,
            Op::Begin { .. } | Op::Again { .. } | Op::Reopen { .. } | Op::Marked { .. } | Op::Redefined { .. }
        ) {
            saved.forget_unwritten(&main.store);
            saved_lib.forget_unwritten(&lib.store);
        }
        if matches!(
            op,
            Op::Refer(true) | Op::PutFrom { .. } | Op::RefreshReferences | Op::Begin { .. } | Op::Marked { .. }
        ) {
            saved.forget_gone(&main.store);
            saved_lib.forget_gone(&lib.store);
        }
        // a refusal is an answer: the names are compared after it too
        let refused = match op {
            Op::Refer(true) => {
                let whole = n % 2 == 0;
                main.store.refer(lib_id, "lib.wwt", whole).expect("the library is where the path says");
                None
            }
            Op::Refer(false) => main.store.dereference(lib_id).err(),
            Op::PutFrom { run } => {
                let tracks: Vec<TrackId> = [1, 2].map(|c| crate::describe::track_def_id(&track(c))).into();
                let id = lib.ids[usize::from(run)];
                id.and_then(|id| main.store.put_from(lib_id, id, &tracks[..1], None, Aborted::Allow).err())
            }
            Op::RefreshReferences => {
                lib.store.project().flush().expect("flushes");
                main.store.refresh_references().err()
            }
            Op::RefreshOther => {
                lib.store.project().flush().expect("flushes");
                main.store.referenced(lib_id).and_then(|s| s.refresh().err())
            }
            Op::Follow => {
                main.store.project().flush().expect("flushes");
                // the library is read on apart: a refresh is of the project's own file
                follower.refresh().and_then(|_| follower.refresh_references()).err()
            }
            Op::Reload => {
                main.writers.iter_mut().for_each(|w| *w = None);
                main.store.close().err();
                main.store = Store::open(&path, options_in(layout)).expect("opens again");
                None
            }
            op if on_lib => lib.step(op).err(),
            op => main.step(op).err(),
        };
        match op {
            Op::Follow => main_moved = false,
            Op::RefreshReferences | Op::RefreshOther => (main_moved, lib_moved) = (true, false),
            Op::Refer(_) | Op::PutFrom { .. } | Op::Reload => main_moved = true,
            _ if on_lib => lib_moved = true,
            _ => main_moved = true,
        }
        if asked || n + 1 == steps.len() {
            let what = format!("step {n}, {op:?}, refused: {refused:?}");
            main.check_comments(&main.store, &what);
            lib.check_comments(&lib.store, &what);
            saved.check(&main.store, &what);
            saved_lib.check(&lib.store, &format!("the other project, {what}"));
            let check = |store: &Store, trimmed, what: &str| if trimmed { check_agree(store, what) } else { check(store, what) };
            check(&lib.store, lib.trimmed, &format!("the other project, {what}"));
            if !lib_moved {
                let opened = matches!(op, Op::Reload) && !lib.trimmed;
                check(&main.store, (main.trimmed || lib.trimmed) && !opened, &what);
            }
            if !main_moved && !lib_moved {
                check(&follower, main.trimmed || lib.trimmed, &format!("the follower, {what}"));
                main.check_comments(&follower, &format!("the follower, {what}"));
            }
        }
    }
}

/// A run of the library taken again: a follower that reads on in the project and in its library says so too.
#[test]
fn a_follower_reads_on_in_its_library() {
    let begin = Op::Begin { seed: 0, module: false, unsaved: false };
    let again = Op::Again { run: 2, key: false, exponent: 0 };
    let marked = Op::Marked { seed: 2, key: true, exponent: 0 };
    let steps = [
        (begin, false, false),
        (marked, true, false),
        (Op::Refer(true), false, false),
        (Op::Refer(true), false, false),
        (Op::Follow, false, true),
        (again, true, false),
        (Op::RefreshReferences, false, false),
        (Op::Follow, false, true),
    ];
    run(&steps, ProjectLayout::default());
    // the library whole and for single puts
    run(&steps[1..], ProjectLayout::default());
}

/// A project in a folder that made `before`, was closed and opened, and then made `after`: its names are those of its files.
#[track_caller]
fn names_of_files(before: &[Op], after: &[Op]) {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let mut side = Side::open_in(&path, ProjectLayout::Pieces);
    for op in before {
        side.step(*op).expect("the store takes it");
    }
    side.writers.iter_mut().for_each(|w| *w = None);
    side.store.close().expect("closes");
    side.store = Store::open(&path, options_in(ProjectLayout::Pieces)).expect("opens again");
    for op in after {
        side.step(*op).expect("the store takes it");
    }
    check(&side.store, "after the last");
}

/// The file still says the clocks of the trimmed run, for the one begun under its id.
#[test]
#[ignore = "CORE-240: after a trim the names tell other clocks than the files until the project is opened again"]
fn a_run_begun_again_after_a_trim_says_what_its_file_says() {
    let marked = |key| Op::Marked { seed: 1, key, exponent: 0 };
    names_of_files(&[marked(true), Op::Delete { comment: 0 }, Op::Trim { left: 0 }], &[marked(false)]);
}

/// The run stays for its track's own file, and the clock of its live log went with the piece.
#[test]
#[ignore = "CORE-240: after a trim the names tell other clocks than the files until the project is opened again"]
fn a_run_that_a_trim_leaves_says_what_its_files_say() {
    let begin = Op::Begin { seed: 2, module: false, unsaved: false };
    let clock = Op::Clock { run: 2, key: false, exponent: 0 };
    let track = Op::Track { run: 2, clock: 1, own_file: true };
    names_of_files(&[begin, clock, track], &[Op::Trim { left: 0 }]);
}

/// A file of eventfull 0.132, whose runs share the clocks: every run says those that no run owns.
#[test]
fn names_of_an_older_builds_file_are_those_made_anew() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v0_132_0/p.wwt");
    std::fs::copy(fixture, &path).expect("a copy");
    let mut main = Side::open(&path);
    let device = ClockKey(0xd1);
    let of_device = main.store.clock_names().names.values().filter(|n| n.iter().any(|(key, _)| *key == device)).count();
    assert_eq!(of_device, 2, "each run reads the device's clock");
    check(&main.store, "as written");
    main.step(Op::Begin { seed: 0, module: false, unsaved: false }).expect("begins");
    main.step(Op::Clock { run: 0, key: true, exponent: 1 }).expect("defines a clock");
    main.step(Op::Close { run: 0, aborted: false }).expect("closes");
    check(&main.store, "written on");
    main.ids[1] = main.store.project().state().runs.keys().copied().find(|id| Some(*id) != main.ids[0]);
    main.step(Op::Again { run: 1, key: true, exponent: 1 })
        .expect("takes a run of the older build again");
    assert!(
        kept(&main, 1).is_some_and(|k| k.contains(&device) && k.contains(&KEYS[1])),
        "the shared clock and its own"
    );
    check(&main.store, "a run of the older build taken again");
}

/// A run of another project defines a clock more while it is written, and only that project's store reads on: no entry of
/// this project says so.
#[test]
fn a_clock_added_to_a_run_of_another_project_is_named() {
    let dir = tempfile::tempdir().expect("scratch");
    let (mut main, mut lib) = (Side::open(&dir.path().join("p.wwt")), Side::open(&dir.path().join("lib.wwt")));
    let id = lib.store.project().id();
    let begin = Op::Begin { seed: 1, module: false, unsaved: false };
    let write = |lib: &mut Side, key: bool, clock: u8| {
        lib.step(Op::Clock { run: 1, key, exponent: 0 }).expect("defines a clock");
        lib.step(Op::Track { run: 1, clock, own_file: false }).expect("adds a track");
        lib.store.project().flush().expect("flushes");
    };
    lib.step(begin).expect("begins");
    write(&mut lib, false, 1);
    main.step(Op::Begin { seed: 0, module: false, unsaved: false }).expect("begins");
    main.store.refer(id, "lib.wwt", false).expect("refers");
    let run = lib.ids[1].expect("begun");
    let tracks = [crate::describe::track_def_id(&track(1))];
    main.store.put_from(id, run, &tracks, None, Aborted::Allow).expect("shown");
    let named = |main: &Side| main.store.clock_names().names.get(&run).map_or(0, |n| n.len());
    assert_eq!(named(&main), 1);
    write(&mut lib, true, 2);
    assert!(main.store.referenced(id).expect("found").refresh().expect("reads on"));
    assert_eq!(named(&main), 2);
    check(&main.store, "after the other store read on");
}

/// A run is taken again and defines a key under which a comment keeps another clock of it: the names hear of it while the
/// run is written, and nothing more is saved on the clock.
#[test]
fn a_kept_key_defined_again_in_an_open_run_is_named() {
    let dir = tempfile::tempdir().expect("scratch");
    let mut main = Side::open(&dir.path().join("p.wwt"));
    main.step(Op::Begin { seed: 0, module: false, unsaved: false }).expect("begins");
    main.step(Op::Clock { run: 0, key: false, exponent: 0 }).expect("defines a clock");
    let run = main.ids[0].expect("begun");
    main.comment(run, false).expect("a comment");
    main.step(Op::Close { run: 0, aborted: false }).expect("closes");
    main.step(Op::Reopen { run: 0 }).expect("taken again");
    check(&main.store, "taken again");
    main.step(Op::Clock { run: 0, key: false, exponent: 1 }).expect("the file does not have the clock");
    check(&main.store, "defined again");
    main.check_comments(&main.store, "defined again");
    let names = main.store.clock_names();
    assert_ne!(names.own(run, KEYS[0]), names.resolve(ClockRef { key: KEYS[0], run: Some(run) }));
    let refused = main.comment(run, false).expect_err("the run and the key mean the other");
    assert!(matches!(refused, StoreError::Refused(crate::Refused::ClockDefinedAgain { .. })), "{refused}");
}

/// A comment on the clock of a library's run keeps it when the reference is undone, while the store lists the run still.
#[test]
fn a_comment_keeps_its_clock_when_the_library_is_let_go() {
    let dir = tempfile::tempdir().expect("scratch");
    let (mut main, mut lib) = (Side::open(&dir.path().join("p.wwt")), Side::open(&dir.path().join("lib.wwt")));
    lib.step(Op::Marked { seed: 1, key: false, exponent: 0 }).expect("written");
    lib.store.project().flush().expect("flushes");
    let id = lib.store.project().id();
    main.store.refer(id, "lib.wwt", true).expect("refers");
    main.comment(lib.ids[1].expect("begun"), false).expect("a comment");
    main.store.undo().expect("undoes the reference");
    main.check_comments(&main.store, "let go");
    check(&main.store, "let go");
    assert_eq!(main.comments.len(), 1);
}

/// A library referenced whole keeps a clock under the id of a run of this project, which defines the key otherwise: what
/// the run says here stands.
#[test]
fn a_library_does_not_say_what_a_clock_of_this_project_is() {
    let dir = tempfile::tempdir().expect("scratch");
    let (mut main, mut lib) = (Side::open(&dir.path().join("p.wwt")), Side::open(&dir.path().join("lib.wwt")));
    main.step(Op::Begin { seed: 0, module: false, unsaved: false }).expect("begins");
    main.step(Op::Clock { run: 0, key: false, exponent: 0 }).expect("defines a clock");
    lib.step(Op::Marked { seed: 0, key: false, exponent: 1 }).expect("written");
    lib.store.project().flush().expect("flushes");
    assert_eq!(main.ids[0], lib.ids[0], "one id");
    let clock = ClockRef { key: KEYS[0], run: main.ids[0] };
    let before = main.store.clock_names().said(clock);
    assert!(before.is_some());
    main.store.refer(lib.store.project().id(), "lib.wwt", true).expect("refers");
    assert_eq!(main.store.clock_names().said(clock), before);
}

/// Entries of a file from elsewhere keep clocks that contradict each other and the run itself, and clocks of runs that
/// nobody has: the project opens, and a comment is on the clock kept first.
#[test]
fn a_file_whose_kept_clocks_contradict_opens() {
    let dir = tempfile::tempdir().expect("scratch");
    for layout in [ProjectLayout::default(), ProjectLayout::Pieces] {
        let path = dir.path().join(format!("{layout:?}"));
        let mut main = Side::open_in(&path, layout);
        main.step(Op::Marked { seed: 0, key: false, exponent: 0 }).expect("written");
        let run = main.ids[0].expect("begun");
        let state = main.store.project().state();
        let mut item = UserItemOwned::clone(state.items.values().next().expect("the comment"));
        let nobodys = RunId { record: [9; 16], nonce: 9 };
        let kept = |run, key, exponent| KeptClock {
            run,
            key,
            rate: clock(key, exponent).rate().expect("counts time"),
            origin: ClockOrigin::Boot,
            by_module: exponent == 3,
            places: false,
        };
        (item.anchors[0].clock, item.anchors[0].run) = (KEYS[1], Some(nobodys));
        let clocks = vec![
            kept(run, KEYS[0], 3),
            kept(run, KEYS[0], 6),
            kept(nobodys, KEYS[1], 6),
            kept(nobodys, KEYS[1], 3),
            kept(nobodys, KEYS[0], 3),
        ];
        for _ in 0..2 {
            main.store
                .project()
                .inner()
                .call_with_clocks(CallOwned::PutItem(item.clone()), clocks.clone())
                .expect("written");
        }
        check(&main.store, "written");
        main.store.close().expect("closes");
        let store = Store::open(&path, options_in(layout)).expect("opens");
        check(&store, "opened");
        let said = |key, run| store.clock_names().said(ClockRef { key, run: Some(run) }).map(|(rate, _)| rate);
        assert_eq!(said(KEYS[1], nobodys), Some(clock(KEYS[1], 6).rate()));
        assert_eq!(said(KEYS[0], run), Some(clock(KEYS[0], 9).rate()), "kept with its first comment");
        // only a project kept in a folder is trimmed
        store.project().cut().expect("cuts");
        assert_eq!(store.project().trim(1).is_ok(), layout == ProjectLayout::Pieces);
        check(&store, "trimmed");
        store.close().expect("closes");
        let store = Store::open(&path, options_in(layout)).expect("opens trimmed");
        check(&store, "opened trimmed");
    }
}

/// A map of a clock that only a track in a stream file is on never reaches the project file: neither does the clock it
/// leads to, and the names of the closed run do not hold it.
#[test]
fn a_clock_that_no_file_holds_is_not_named_once_its_run_is_closed() {
    let dir = tempfile::tempdir().expect("scratch");
    let mut main = Side::open(&dir.path().join("p.wwt"));
    for op in [
        Op::Begin { seed: 0, module: false, unsaved: false },
        Op::Clock { run: 0, key: true, exponent: 0 },
        Op::Track { run: 0, clock: 1, own_file: true },
        Op::Map { run: 0, key: true },
    ] {
        main.step(op).expect("taken");
    }
    assert!(
        main.store.clock_names().names.values().any(|n| n.iter().any(|(key, _)| *key == HOST)),
        "the writer knows it"
    );
    main.step(Op::Close { run: 0, aborted: false }).expect("closes");
    check(&main.store, "closed");
}

/// A follower that asked for the names before another process compacts the file reads the new file for them, not the old
/// one it holds open.
#[test]
fn a_follower_names_the_clocks_of_a_compacted_file() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let mut main = Side::open(&path);
    let follower = Store::open_read(&path, options(), Follow::OnRefresh).expect("follows");
    let mut write = |ops: &[Op]| {
        for op in ops {
            main.step(*op).expect("taken");
        }
        main.store.project().flush().expect("flushes");
        follower.refresh().expect("reads on");
        check(&follower, "read on");
        follower.clock_names().names.values().map(|n| n.len()).sum::<usize>()
    };
    let (begin, close) = (|seed| Op::Begin { seed, module: false, unsaved: false }, |run| Op::Close { run, aborted: false });
    assert_eq!(write(&[begin(0), close(0), Op::Hide { run: 0 }, begin(1), close(1)]), 0);
    assert_eq!(write(&[Op::Compact, Op::Again { run: 1, key: false, exponent: 0 }]), 1);
}

/// The clocks that the store keeps of run `run` of `side`, in the session it is in; None when it is to read them again.
fn kept(side: &Side, run: usize) -> Option<Vec<ClockKey>> {
    let id = side.ids[run].expect("begun");
    let session = side.store.inner.session_of(id).expect("known");
    let kept = side
        .store
        .inner
        .lock_run_clocks()
        .get(&id)
        .filter(|(of, _)| *of == session)
        .map(|(_, c)| Arc::clone(&c.said));
    kept.map(|said| said.iter().map(|(key, ..)| *key).collect())
}

/// The clocks of a run are kept as it closes, those that its file gives it: the next question does not read the project
/// file again, however often the run is taken again. A view asks it on its window's thread.
#[test]
fn a_run_that_closes_has_its_clocks_kept() {
    let dir = tempfile::tempdir().expect("scratch");
    let mut main = Side::open(&dir.path().join("p.wwt"));
    for seed in [0, 1] {
        main.step(Op::Begin { seed, module: false, unsaved: false }).expect("begins");
        main.step(Op::Clock { run: seed, key: false, exponent: 0 }).expect("defines a clock");
    }
    main.step(Op::Track { run: 0, clock: 1, own_file: false }).expect("adds a track");
    main.step(Op::Close { run: 0, aborted: false }).expect("closes");
    assert_eq!(kept(&main, 0), Some(vec![KEYS[0]]), "its clock is in the project file with its track");
    main.step(Op::Close { run: 1, aborted: false }).expect("closes");
    assert_eq!(kept(&main, 1), Some(vec![]), "no track is on its clock: the file does not hold it");
    check(&main.store, "both closed");
    main.step(Op::Again { run: 0, key: true, exponent: 0 }).expect("adds a track on another clock");
    assert_eq!(kept(&main, 0), Some(KEYS.to_vec()), "taken again");
    check(&main.store, "taken again");
    main.step(Op::Reopen { run: 0 }).expect("reopens");
    main.step(Op::Track { run: 0, clock: 3, own_file: true }).expect_err("no such clock");
    main.step(Op::Close { run: 0, aborted: true }).expect("closes");
    assert_eq!(kept(&main, 0), Some(KEYS.to_vec()), "taken again with nothing written");
    check(&main.store, "taken again twice");
}

/// What a run defined for no track is written with a track of a later session, which did not know of it: the names have it.
#[test]
fn a_clock_written_by_a_later_session_is_named() {
    let dir = tempfile::tempdir().expect("scratch");
    let mut main = Side::open(&dir.path().join("p.wwt"));
    main.step(Op::Begin { seed: 1, module: false, unsaved: false }).expect("begins");
    main.step(Op::Clock { run: 1, key: false, exponent: 0 }).expect("defines a clock");
    main.step(Op::Map { run: 1, key: false }).expect("defines a map");
    main.step(Op::Close { run: 1, aborted: false }).expect("closes");
    main.step(Op::Again { run: 1, key: false, exponent: 0 }).expect("adds a track on the clock");
    assert!(kept(&main, 1).is_some_and(|k| k.contains(&HOST)), "the file is not read for it");
    let run = main.ids[1].expect("begun");
    let of = main.store.inner.run_clocks(run).expect("reads").expect("known");
    assert!(of.said.iter().any(|(key, ..)| *key == HOST), "the file has the clock that the map leads to");
    check(&main.store, "taken again");
}

/// A put of another project's run that the project refuses leaves the run unknown to it, as before the call: the names,
/// asked for on the way, do not miss a run that no entry tells of.
#[test]
fn a_refused_put_of_another_projects_run_leaves_the_names() {
    let dir = tempfile::tempdir().expect("scratch");
    let (mut main, mut lib) = (Side::open(&dir.path().join("p.wwt")), Side::open(&dir.path().join("lib.wwt")));
    let id = lib.store.project().id();
    lib.step(Op::Begin { seed: 1, module: false, unsaved: false }).expect("begins");
    main.step(Op::Begin { seed: 0, module: false, unsaved: false }).expect("begins");
    main.store.refer(id, "lib.wwt", false).expect("refers");
    lib.step(Op::Clock { run: 1, key: false, exponent: 0 }).expect("defines a clock");
    lib.step(Op::Track { run: 1, clock: 1, own_file: false }).expect("adds a track");
    lib.store.project().flush().expect("flushes");
    // the other store knows the track, the entries this project took of it do not
    assert!(main.store.referenced(id).expect("found").refresh().expect("reads on"));
    let run = lib.ids[1].expect("begun");
    let tracks = [crate::describe::track_def_id(&track(1))];
    let refused = main.store.put_from(id, run, &tracks, None, Aborted::Allow).expect_err("no such track yet");
    assert!(matches!(refused, StoreError::Project(eventfull_core::Refusal::Missing(_))), "{refused}");
    assert!(!main.store.project().state().runs.contains_key(&run), "a refused call changes nothing");
    check(&main.store, "after the refusal");
    lib.step(Op::Close { run: 1, aborted: false }).expect("closes");
    lib.store.project().flush().expect("flushes");
    assert!(main.store.refresh_references().expect("reads on"));
    main.store.put_from(id, run, &tracks, None, Aborted::Allow).expect("shown");
    check(&main.store, "shown");
}

/// Places a damage test changes one byte of a file at.
const DAMAGED_PLACES: usize = 300;

/// A file with one byte changed names the clocks that opening its runs does, wherever the byte lies: a definition that is
/// lost, does not decode or was not read is never told otherwise by the project file's index.
#[test]
fn a_damaged_file_names_what_its_runs_say() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("p.wwt");
    let mut main = Side::open(&path);
    for (seed, exponent) in [(0, 0), (1, 1), (2, 0)] {
        main.step(Op::Begin { seed, module: seed == 2, unsaved: false }).expect("begins");
        for (key, clock) in [(false, 1), (true, 2)] {
            main.step(Op::Clock { run: seed, key, exponent }).expect("defines a clock");
            main.step(Op::Track { run: seed, clock, own_file: clock == 2 }).expect("adds a track");
        }
        main.step(Op::Close { run: seed, aborted: false }).expect("closes");
    }
    let whole = main.store.clock_names();
    drop(main);
    let files = std::fs::read_dir(crate::layout::files_dir(&path)).expect("the stream files");
    let streams: Vec<_> = files.map(|f| f.expect("listed").path()).filter(|p| p.is_file()).collect();
    assert_eq!(streams.len(), 3, "a stream file of each run");

    let mut other = 0;
    let mut compare = |what: &str| {
        // one the store refuses to open names nothing
        let Ok(store) = Store::open_read(&path, options(), Follow::OnRefresh) else {
            return;
        };
        check(&store, what);
        other += usize::from(*store.clock_names() != *whole);
    };
    for file in [&path, &streams[0], &streams[1]] {
        let bytes = std::fs::read(file).expect("reads");
        // the space a file keeps free is all zeros
        let written: Vec<usize> = (0..bytes.len()).filter(|at| bytes[*at] != 0).collect();
        for at in written.iter().step_by((written.len() / DAMAGED_PLACES).max(1)) {
            let mut damaged = bytes.clone();
            damaged[*at] ^= 0x55;
            std::fs::write(file, damaged).expect("writes");
            compare(&format!("byte {at} of {}", file.display()));
        }
        std::fs::write(file, &bytes[..bytes.len() / 2]).expect("writes");
        compare(&format!("half of {}", file.display()));
        std::fs::write(file, &bytes).expect("writes");
    }
    std::fs::remove_file(&streams[2]).expect("removes");
    compare("a stream file gone");
    assert!(other > 0, "some damage makes a run say something else");
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

    #[test]
    fn names_kept_are_those_made_anew(steps in prop::collection::vec((op(), prop::bool::weighted(0.25), prop::bool::weighted(0.6)), 1..50)) {
        run(&steps, ProjectLayout::default());
    }

    /// The same in folders, whose pieces a trim removes.
    #[test]
    fn names_kept_of_trimmed_projects_are_those_made_anew(
        steps in prop::collection::vec((op(), prop::bool::weighted(0.25), prop::bool::weighted(0.6)), 1..50),
    ) {
        run(&steps, ProjectLayout::Pieces);
    }
}

/// A library referenced whole keeps a clock under the id of a run of the library beneath it, which defines the key
/// otherwise: what the run says itself stands.
#[test]
#[ignore = "CORE-235: a library speaks for the runs of one beneath it"]
fn a_library_does_not_say_what_a_clock_of_another_library_is() {
    let dir = tempfile::tempdir().expect("scratch");
    let side = |name: &str| Side::open(&dir.path().join(name));
    let (mut main, mut lib, mut beneath) = (side("p.wwt"), side("lib.wwt"), side("beneath.wwt"));
    for op in [
        Op::Begin { seed: 0, module: false, unsaved: false },
        Op::Clock { run: 0, key: false, exponent: 0 },
        Op::Track { run: 0, clock: 1, own_file: false },
        Op::Close { run: 0, aborted: false },
    ] {
        beneath.step(op).expect("taken");
    }
    beneath.store.project().flush().expect("flushes");
    let run = beneath.ids[0].expect("begun");
    lib.store.refer(beneath.store.project().id(), "beneath.wwt", true).expect("refers");
    lib.step(Op::Marked { seed: 1, key: true, exponent: 0 }).expect("written");
    let item = UserItemOwned::clone(lib.store.project().state().items.values().next().expect("the comment"));
    let lie = KeptClock::new(run, (KEYS[0], clock(KEYS[0], 3).rate(), ClockOrigin::Boot), false);
    let written = lib.store.project().inner().call_with_clocks(CallOwned::PutItem(item), vec![lie]);
    written.expect("written");
    lib.store.project().flush().expect("flushes");
    main.store.refer(lib.store.project().id(), "lib.wwt", true).expect("refers");
    let said = main.store.clock_names().said(ClockRef { key: KEYS[0], run: Some(run) });
    assert_eq!(said.map(|(rate, _)| rate), Some(clock(KEYS[0], 9).rate()));
    main.comment(run, false).expect("a comment on the recording's clock");
}
