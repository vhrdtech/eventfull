//! A run written into a project file: its tracks and clocks defined through the project's [TapeMux] with the run as
//! owner, its chunks sent there by each track's [ChunkSender], its facts on its own facts track.
//!
//! The run keeps the numbers it gives its producer (clock and track numbers of its describe set) and maps them to the
//! mux's: the project file numbers every owner's tracks in one space ([ww_tape::Definitions]).

use logweaver_marks::span;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use eventfull_core::{CallOwned, RunId, TrackId, TracksOwned};
use eventfull_time::Clock;
use exact_units::Bytes;
use shrink_wrap::prelude::*;
use ww_tape::{
    ChunkHead, ClockDefOwned, ClockNum, ClockSpec, ColumnSpec, Describe, ItemNum, OwnerId, Sample, SeriesGrid, TrackDefOwned, TrackNum,
};
use ww_tape::{DescribeError, InputError, WriteError};
use ww_tape_mux::{CallError, ChunkSender, GridHandle, GridOptions, Leaves, MuxError, RecordsHandle, SampleLeaves, StateHandle, TapeMux};
use ww_tape_summary::{EventFields, EventRuns, Scalar};

use super::held::HeldClocks;
use super::{Home, ProjectInner};
use crate::describe::track_def_id;
use crate::error::{CodecError, KeyedRefused, Refused, RunRefused, StoreError};
use crate::hidden::Hidden;
use crate::live::{LiveRun, MemoryHome, PieceHome, PieceLoc};
use crate::livelog::LogOut;
use crate::sink::{RunTapes, SinkError};

/// A run's place in its project: the project, the run's owner id and the mux's numbers of its clocks.
pub(crate) struct ProjectRun {
    project: Hidden<Arc<ProjectInner>>,
    run: RunId,
    owner: OwnerId,
    /// The most bytes of a summary block of level 0 of the run's series, not of its grids
    /// ([RunOptions::summary_block_bytes](crate::RunOptions))
    summary_blocks: Bytes<u32>,
    /// The mux's number of each clock, by the run's own number
    clocks: BTreeMap<u32, ClockNum>,
    /// The mux's number of the clock without an owner that a track of an older build's run stays on, by the run's own
    /// number of the track ([Self::keep_clock])
    kept_clocks: BTreeMap<u32, ClockNum>,
    /// The mux's number of each track, by the run's own number
    tracks: BTreeMap<u32, TrackNum>,
    /// A track of the run on each of the mux's clocks: a clock's maps are put with the definition of a track on it
    on_clocks: BTreeMap<ClockNum, TrackNum>,
    /// A map came after a track was defined: no definition put since may lead to it
    late_map: bool,
    /// The run's own clocks and maps as the mux holds them, those of its sessions before that no track led to among them
    held: HeldClocks,
    /// The clocks the project file gave the run when it was taken again, none for a run begun; once it is ended, with
    /// those written since
    in_file: Vec<Clock>,
    /// The run's describe items held by the mux: their bytes and hashes.
    items: Vec<(Vec<u8>, ww_tape::ItemHash)>,
    /// Where the run's own record blocks go: its live log
    records: RecordsHandle<RunTapes>,
    /// Where the pieces its chunks are placed in are kept
    home: PieceHome,
    /// Its tracks in stream files that the project file defines too; None where it is to define none
    streams: Option<BTreeSet<TrackId>>,
    /// Whether a track added has no item in the file for certain: that of a run begun, and of one taken again with no data lost
    adds_new: bool,
}

/// Where one track's chunks go: its sender, and the runs of its item tree's leaves (None for a track whose chunks
/// may overlap, which has no tree).
pub(crate) struct TrackOut {
    to: To,
    home: PieceHome,
    run: RunId,
    /// The project, told of each placement when it is kept in memory
    project: Hidden<Arc<ProjectInner>>,
}

/// What a track of a run sends into the project file.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Sends {
    /// Chunks of events in order, with the leaves of its item tree of these fields
    Events(EventFields),
    /// Chunks of events in any order, which may overlap: no item tree
    Unordered,
    /// The puts of a state track
    State,
    /// Chunks of samples, with the leaves of its summaries when it keeps them
    Series { summaries: bool },
    /// Chunks of a bank of digital signals, which has no summaries here
    Levels,
}

/// What a track's writer sends through: chunks, or the puts of a state track.
pub(super) enum To {
    Chunks {
        sender: ChunkSender<RunTapes>,
        runs: Option<EventRuns>,
    },
    /// A state track's handle and the item in force: the same item put again changes nothing
    State {
        handle: StateHandle<RunTapes>,
        current: Option<Vec<u8>>,
    },
}

/// A chunk to be sent: its head, its columns, its summary leaves.
pub(super) type Unsent = (ChunkHead, Vec<(ColumnSpec, Vec<u8>)>, Option<Leaves>);

impl To {
    /// Where track `number` of `mux` sends what `sends` says, from item `first` on.
    pub(super) fn of(mux: &TapeMux<RunTapes>, number: TrackNum, sends: Sends, first: u64) -> Result<Self, StoreError> {
        Ok(match sends {
            Sends::State => Self::State {
                handle: mux.state(number).map_err(StoreError::Mux)?,
                current: None,
            },
            Sends::Unordered | Sends::Levels | Sends::Series { summaries: false } => {
                Self::Chunks { sender: mux.chunks(number).map_err(StoreError::Mux)?, runs: None }
            }
            Sends::Series { summaries: true } => Self::Chunks {
                sender: mux.summarized_chunks(number).map_err(StoreError::Mux)?,
                runs: None,
            },
            Sends::Events(fields) => {
                let sender = mux.summarized_chunks(number).map_err(StoreError::Mux)?;
                let first = ItemNum::new(first);
                // a track taken again goes on with the item tree the mux holds of it, else a new one from its next item
                let runs = sender.event_runs(first).unwrap_or_else(|| EventRuns::new(fields, first));
                Self::Chunks { sender, runs: Some(runs) }
            }
        })
    }

    pub(super) fn number(&self) -> TrackNum {
        match self {
            Self::Chunks { sender, .. } => sender.track(),
            Self::State { handle, .. } => handle.track(),
        }
    }

    /// The runs of the item tree's leaves; None for a track without one.
    pub(super) fn runs(&mut self) -> Option<&mut EventRuns> {
        match self {
            Self::Chunks { runs, .. } => runs.as_mut(),
            Self::State { .. } => None,
        }
    }

    /// [Self::runs] for a chunk whose first item is `first`: behind a hole that a keep rule left the leaves start anew.
    pub(super) fn runs_from(&mut self, first: u64) -> Option<&mut EventRuns> {
        let first = ItemNum::new(first);
        let runs = self.runs()?;
        if runs.next_item() != first {
            *runs = EventRuns::new(runs.fields(), first);
        }
        Some(runs)
    }

    /// [TrackOut::sample_leaves].
    pub(super) fn sample_leaves<S: Scalar + Sample>(
        &self,
        first_item: u64,
        grid: SeriesGrid,
    ) -> Result<Option<SampleLeaves<S>>, StoreError> {
        let Self::Chunks { sender, .. } = self else {
            return Ok(None);
        };
        sender
            .sample_leaves::<S>(ItemNum::new(first_item), grid)
            .map_err(|e| StoreError::Codec(CodecError::Summary(e)))
    }

    /// Send a chunk, not waiting for its place.
    pub(super) fn send(&self, (head, columns, leaves): Unsent) -> Result<(), StoreError> {
        let Self::Chunks { sender, .. } = self else {
            return Err(StoreError::Refused(Refused::WrongKind { number: self.number().get() }));
        };
        sender.send_placed(head, columns, leaves).map_err(StoreError::Mux)?;
        Ok(())
    }
}

/// Where the pieces of a run of `project` are, readers in the process reading it through `live`: a run in memory is
/// told of the pieces its project's bound drops.
fn home_of(project: &ProjectInner, live: &Arc<LiveRun>) -> PieceHome {
    match &project.home {
        Home::File(path) => PieceHome::File(path.clone()),
        Home::Pieces(folder) => {
            folder.add_run(live);
            PieceHome::Folder(folder.clone())
        }
        Home::Memory { ring, .. } => {
            let mut ring = ring.held("no panic holds the memory project's pieces");
            ring.add_run(live);
            PieceHome::Memory(MemoryHome { tapes: ring.tapes.clone(), gone: live.gone() })
        }
    }
}

impl ProjectRun {
    /// The home of the run's pieces.
    pub(crate) fn home(&self) -> &PieceHome {
        &self.home
    }

    /// Start run `run` in `project`: its describe items (`items`, encoded [Describe] records: run record, notes,
    /// manifest) put for every piece that holds its tracks, then its [Began](eventfull_core::Call::Began) entry
    /// ([ProjectInner::begin]). Readers in the process see it through `live`.
    pub(crate) fn begin<'b>(
        project: Arc<ProjectInner>,
        (run, summary_blocks): (RunId, Bytes<u32>),
        (bundles, items): (impl Iterator<Item = &'b [u8]>, &[Vec<u8>]),
        live: &Arc<LiveRun>,
    ) -> Result<Self, StoreError> {
        let home = home_of(&project, live);
        let records = project.mux()?.records();
        let mut r = Self {
            home,
            owner: run.to_tape(),
            summary_blocks,
            records,
            project: project.into(),
            run,
            clocks: BTreeMap::new(),
            kept_clocks: BTreeMap::new(),
            tracks: BTreeMap::new(),
            on_clocks: BTreeMap::new(),
            late_map: false,
            held: HeldClocks::default(),
            in_file: Vec::new(),
            items: Vec::new(),
            streams: Some(BTreeSet::new()),
            // its id is its own: nothing of another run has it
            adds_new: true,
        };
        let bundles = bundles
            .map(|b| Describe::from_ww_bytes(b).map_err(StoreError::Encode))
            .collect::<Result<Vec<_>, _>>()?;
        let project = Arc::clone(&r.project);
        // a run that began already is refused before anything of it is sent
        project.begin(run, |mux| {
            mux.define_all(&bundles).map_err(StoreError::Mux)?;
            r.put_items_in(mux, items)
        })?;
        Ok(r)
    }

    /// Take run `run` of `project` again to write on, readers in the process reading it through `live`: `entry`
    /// written first when given, its describe items (`items`) put again as at [Self::begin]. A track added later has no item in
    /// the file where `adds_new` says so.
    pub(crate) fn resume<'b>(
        project: Arc<ProjectInner>,
        (run, summary_blocks, live): (RunId, Bytes<u32>, &Arc<LiveRun>),
        (entry, bundles, adds_new): (Option<CallOwned>, impl Iterator<Item = &'b [u8]>, bool),
        items: &[Vec<u8>],
    ) -> Result<Self, StoreError> {
        let records = project.mux()?.records();
        let held = project.held_items().clocks_of(run);
        let mut r = Self {
            home: home_of(&project, live),
            owner: run.to_tape(),
            summary_blocks,
            records,
            project: project.into(),
            run,
            clocks: BTreeMap::new(),
            kept_clocks: BTreeMap::new(),
            tracks: BTreeMap::new(),
            on_clocks: BTreeMap::new(),
            late_map: false,
            held,
            in_file: Vec::new(),
            items: Vec::new(),
            streams: Some(BTreeSet::new()),
            adds_new,
        };
        // a reopen refused writes nothing
        if let Some(call) = entry {
            r.project.call(call)?;
        }
        let bundles = bundles
            .map(|b| Describe::from_ww_bytes(b).map_err(StoreError::Encode))
            .collect::<Result<Vec<_>, _>>()?;
        r.project.mux()?.define_all(&bundles).map_err(StoreError::Mux)?;
        r.put_items(items)?;
        Ok(r)
    }

    /// The project the run is written into.
    pub(crate) fn project(&self) -> &Arc<ProjectInner> {
        &self.project
    }

    /// Put the run's describe items `items` for every piece that holds its tracks, and hold those it put before no
    /// more: the run's describe changes as tracks are added.
    pub(crate) fn put_items(&mut self, items: &[Vec<u8>]) -> Result<(), StoreError> {
        let project = Arc::clone(&self.project);
        self.put_items_in(&*project.mux()?, items)
    }

    /// [Self::put_items] through `mux`, the project's writer, held by the caller.
    fn put_items_in(&mut self, mux: &TapeMux<RunTapes>, items: &[Vec<u8>]) -> Result<(), StoreError> {
        let mut old = std::mem::take(&mut self.items);
        let put = items.iter().try_for_each(|bytes| {
            // an item held already is in every piece the run's tracks are in: not put again
            if let Some(at) = old.iter().position(|(b, _)| b == bytes) {
                self.items.push(old.swap_remove(at));
                return Ok(());
            }
            if let Describe::Item(item) = Describe::from_ww_bytes(bytes).map_err(StoreError::Encode)? {
                let hash = self.project.held_items().put(mux, &item, self.owner)?;
                self.items.push((bytes.clone(), hash));
            }
            Ok(())
        });
        if put.is_err() {
            // still the run's, let go at its end
            self.items.append(&mut old);
            return put;
        }
        for (_, hash) in old {
            self.project.held_items().replaced(mux, hash)?;
        }
        Ok(())
    }

    /// Define clock `def`, numbered `def.number` by the run, in the project file as the run's own: another run's clock
    /// of its key stays as it is.
    pub(crate) fn add_clock(&mut self, def: &ClockDefOwned) -> Result<(), StoreError> {
        let mux = self.project.mux()?;
        self.project.state_owned_clocks(&mux)?;
        let n = mux.define_clock(clock_spec(def, self.owner.0)).map_err(StoreError::Mux)?;
        self.clocks.insert(def.number.get(), n);
        self.held.clocks.insert(n, crate::describe::clock_from_tape(def)?);
        Ok(())
    }

    /// Leave track `track`, by the run's own number, on clock `def` of the project file, which names no owner: what an
    /// older build wrote of a run taken again stays on the clock it was written on. `def` is that clock as the run
    /// reads it, so its definition stays as it is.
    pub(crate) fn keep_clock(&mut self, track: u32, def: &ClockDefOwned) -> Result<(), StoreError> {
        let n = self.project.mux()?.define_clock(clock_spec(def, [0; 32])).map_err(StoreError::Mux)?;
        self.kept_clocks.insert(track, n);
        Ok(())
    }

    /// Define API bundle `def`, encoded, in the project file.
    pub(crate) fn add_bundle(&self, def: &[u8]) -> Result<(), StoreError> {
        let def = Describe::from_ww_bytes(def).map_err(StoreError::Encode)?;
        self.project.mux()?.define_all(&[def]).map_err(StoreError::Mux)
    }

    /// Define map `map`, between clocks numbered by the run, in the project file.
    pub(crate) fn add_map(&mut self, map: &ww_tape::ClockMapOwned) -> Result<(), StoreError> {
        let num = |n: ClockNum| {
            self.clocks
                .get(&n.get())
                .copied()
                .ok_or(StoreError::Refused(Refused::UnknownClockNumber { number: n.get() }))
        };
        let held = ww_tape::DescribeOwned::Map(ww_tape::ClockMapOwned {
            from: num(map.from)?,
            to: num(map.to)?,
            segments: map.segments.clone(),
        });
        let bytes = held.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        let def = Describe::from_ww_bytes(&bytes).map_err(StoreError::Encode)?;
        self.project.mux()?.define_all(&[def]).map_err(StoreError::Mux)?;
        self.held.maps.insert((num(map.from)?, num(map.to)?));
        self.late_map |= !self.on_clocks.is_empty();
        Ok(())
    }

    /// Define tracks `defs` of the run in the project file, each with its identity id, owned by the run and on the mux's
    /// number of its clock, name them in one [TracksAdded](eventfull_core::Call::TracksAdded) entry, and give where the
    /// items of each go as its [Sends] says. None are defined for none.
    pub(crate) fn add_tracks(&mut self, defs: &[(&TrackDefOwned, u64, Sends)]) -> Result<Vec<TrackOut>, StoreError> {
        if defs.is_empty() {
            return Ok(Vec::new());
        }
        let numbers = defs.iter().map(|(def, ..)| self.define_only(def)).collect::<Result<Vec<_>, _>>()?;
        for ((_, id, sends), number) in defs.iter().zip(&numbers) {
            if !matches!(sends, Sends::State) {
                self.begin_items(*number, TrackId(*id))?;
            }
        }
        self.project.mux()?.put_definitions(&numbers).map_err(StoreError::Mux)?;
        for ((def, ..), number) in defs.iter().zip(&numbers) {
            self.note_clock(def, *number)?;
        }
        self.tracks.extend(defs.iter().map(|(def, ..)| def.number.get()).zip(numbers.iter().copied()));
        let outs = defs
            .iter()
            .zip(numbers)
            .map(|((_, _, sends), number)| Ok(self.out(self.to(number, *sends, 0)?)))
            .collect::<Result<Vec<_>, StoreError>>()?;
        let tracks = defs.iter().map(|(_, id, _)| eventfull_core::TrackId(*id)).collect();
        self.project.call(CallOwned::TracksAdded(TracksOwned { run: self.run, tracks }))?;
        Ok(outs)
    }

    /// Define grid track `def` of the run in the project file as [Self::add_tracks] does, and give the mux's handle of
    /// its whole grid, of values `S`, cut into chunks as `options` say.
    pub(crate) fn add_grid<S: Scalar + Sample + Send + 'static>(
        &mut self,
        def: &TrackDefOwned,
        id: u64,
        options: GridOptions,
    ) -> Result<GridHandle<RunTapes, S>, StoreError> {
        let number = self.define(def)?;
        self.begin_items(number, TrackId(id))?;
        let handle = self.project.mux()?.grid::<S>(number, options).map_err(StoreError::Mux)?;
        let tracks = vec![eventfull_core::TrackId(id)];
        self.project.call(CallOwned::TracksAdded(TracksOwned { run: self.run, tracks }))?;
        Ok(handle)
    }

    /// Define grid track `def` as [Self::add_grid] does, without a handle: [Self::grid_box] gives one per box. Its number
    /// in the project file.
    pub(crate) fn define_grid(&mut self, def: &TrackDefOwned, id: u64) -> Result<TrackNum, StoreError> {
        let number = self.define(def)?;
        self.begin_items(number, TrackId(id))?;
        let tracks = vec![eventfull_core::TrackId(id)];
        self.project.call(CallOwned::TracksAdded(TracksOwned { run: self.run, tracks }))?;
        Ok(number)
    }

    /// The mux's handle of the box `cells` of grid track `number`, a range of cells per fixed axis, of values `S`.
    pub(crate) fn grid_box<S: Scalar + Sample + Send + 'static>(
        &self,
        number: TrackNum,
        cells: &[Range<u32>],
        options: GridOptions,
    ) -> Result<GridHandle<RunTapes, S>, StoreError> {
        self.project.mux()?.grid_box::<S>(number, cells, options).map_err(StoreError::Mux)
    }

    /// What track `number` of the mux sends through as `sends` says, its chunks from item `first` on.
    fn to(&self, number: TrackNum, sends: Sends, first: u64) -> Result<To, StoreError> {
        To::of(&*self.project.mux()?, number, sends, first)
    }

    /// Have the mux take the items of track `id`, new to the run and `number` in the mux, from 0 on. Refused
    /// ([RunRefused::EndLost]) where bytes lost may have held items of it.
    fn begin_items(&self, number: TrackNum, id: TrackId) -> Result<(), StoreError> {
        if self.adds_new {
            return self.go_on_at(number, 0);
        }
        if self.project.mux()?.next_item_proven(number).map_err(StoreError::Mux)? {
            return Ok(());
        }
        Err(StoreError::Runs(RunRefused::EndLost { run: self.run, track: id }))
    }

    /// Have the mux go on with track `number` at item `next`, known to be proven, where it waits for the number.
    fn go_on_at(&self, number: TrackNum, next: u64) -> Result<(), StoreError> {
        let mux = self.project.mux()?;
        if mux.next_item_proven(number).map_err(StoreError::Mux)? {
            return Ok(());
        }
        mux.accept_next_item(number, ItemNum::new(next)).map_err(StoreError::Mux)
    }

    /// Take track `def` of the run, in the project file already, again: defined as before (the mux gives it the number
    /// it has), no entry written, its chunks sent as `sends` says from item `next_item` on, which no lost item can have.
    pub(crate) fn retake_track(&mut self, def: &TrackDefOwned, sends: Sends, next_item: u64) -> Result<TrackOut, StoreError> {
        let number = self.define(def)?;
        if !matches!(sends, Sends::State) {
            self.go_on_at(number, next_item)?;
        }
        let to = self.to(number, sends, next_item)?;
        Ok(self.out(to))
    }

    /// Say in a [Gap](eventfull_core::Call::Gap) entry that track `id` of the run recorded nothing over `span`.
    pub(crate) fn gap(&self, id: u64, span: eventfull_time::TickSpan) -> Result<(), StoreError> {
        let gap = eventfull_core::Gap { run: self.run, track: eventfull_core::TrackId(id), span };
        self.project.call(CallOwned::Gap(gap))?;
        Ok(())
    }

    /// Say in a [GapFrom](eventfull_core::Call::GapFrom) entry that track `id` of the run records nothing from `from`
    /// on, until its next item.
    pub(crate) fn gap_from(&self, id: u64, from: eventfull_time::Tick) -> Result<(), StoreError> {
        let gap = eventfull_core::GapFrom { run: self.run, track: eventfull_core::TrackId(id), from };
        self.project.call_own(CallOwned::GapFrom(gap))?;
        Ok(())
    }

    /// Name track `id`, written to a stream file of its own, in a [TracksAdded](eventfull_core::Call::TracksAdded)
    /// entry: the project knows every track of the run. `defs`, the track with its clock, is defined here before
    /// ([Self::define_streams]): its number then lies between those of the tracks added before it and after it.
    pub(crate) fn add_stream(&mut self, id: u64, defs: &[(TrackDefOwned, ClockDefOwned)]) -> Result<(), StoreError> {
        self.define_streams(defs)?;
        let tracks = vec![eventfull_core::TrackId(id)];
        self.project.call(CallOwned::TracksAdded(TracksOwned { run: self.run, tracks }))?;
        Ok(())
    }

    /// Define track `def` of the run in the project file, owned by the run and on the mux's number of its clock; its
    /// number there.
    fn define(&mut self, def: &TrackDefOwned) -> Result<TrackNum, StoreError> {
        let number = self.define_unnumbered(def)?;
        self.note_clock(def, number)?;
        self.tracks.insert(def.number.get(), number);
        Ok(number)
    }

    /// Take track `number`, defined as `def`, as one on its clock.
    fn note_clock(&mut self, def: &TrackDefOwned, number: TrackNum) -> Result<(), StoreError> {
        let clock = LogOut::clock(self, def.number.get(), def.clock.get())?;
        self.on_clocks.insert(clock, number);
        Ok(())
    }

    /// Define track `def` as [Self::define] does, without a number of the run: a track the store keeps for the run,
    /// which no producer's call names. Its definition is put into the file now and into every later piece, so a track
    /// that never gets data is read back present and empty.
    fn define_unnumbered(&self, def: &TrackDefOwned) -> Result<TrackNum, StoreError> {
        let number = self.define_only(def)?;
        self.project.mux()?.put_definitions(&[number]).map_err(StoreError::Mux)?;
        Ok(number)
    }

    /// Define track `def` in the mux, its definition not put into the file yet.
    fn define_only(&self, def: &TrackDefOwned) -> Result<TrackNum, StoreError> {
        let clock = LogOut::clock(self, def.number.get(), def.clock.get())?;
        let mux = self.project.mux()?;
        let number = super::stream_tracks::define_owned(&mux, def, clock, self.owner)?;
        if matches!(&def.kind, ww_tape::TrackKindOwned::Series(s) if s.axes.is_empty()) {
            mux.set_summary_block_bytes(number, crate::write::by_level(self.summary_blocks))
                .map_err(StoreError::Mux)?;
        }
        Ok(number)
    }

    /// Define state track `def`, kept by the store for the run ([Self::define_unnumbered]), and its handle.
    pub(crate) fn add_state(&self, def: &TrackDefOwned) -> Result<TrackOut, StoreError> {
        let number = self.define_unnumbered(def)?;
        let handle = self.project.mux()?.state(number).map_err(StoreError::Mux)?;
        Ok(self.out(To::State { handle, current: None }))
    }

    /// Where a track of the run sends `to`.
    fn out(&self, to: To) -> TrackOut {
        TrackOut {
            to,
            home: self.home.clone(),
            run: self.run,
            project: Arc::clone(&self.project).into(),
        }
    }

    /// Define the run's live log, its clock `clock` and mark track `track` ([crate::livelog]), in the project file.
    pub(crate) fn add_live_log(&mut self, (clock, track): (&ClockDefOwned, &TrackDefOwned)) -> Result<(), StoreError> {
        self.add_clock(clock)?;
        self.define(track)?;
        Ok(())
    }

    /// Write the live log's waiting records `log` at `now` as record blocks of the run, and wait until they are placed:
    /// they are in the file before any chunk sent after them.
    pub(crate) fn write_log(&mut self, log: &mut crate::livelog::LogWriter, now: std::time::Duration) -> Result<(), StoreError> {
        log.flush(self, now)?;
        self.records.flush().map_err(StoreError::Mux)?;
        self.project.trim_memory()
    }

    /// Define no track of a stream file in the project file from here on, as an older build did.
    #[cfg(feature = "fakes")]
    pub(crate) fn leave_streams_undefined(&mut self) {
        self.streams = None;
    }

    /// Take the tracks `ids`, in stream files of their own, as defined in the project file by an earlier session.
    pub(crate) fn with_streams_defined(&mut self, ids: impl Iterator<Item = TrackId>) {
        if let Some(streams) = &mut self.streams {
            streams.extend(ids);
        }
    }

    /// Define those of tracks `defs`, each in a stream file of its own, that are not yet in the project file there too, with
    /// their clocks: an opening knows them without the stream files ([super::stream_tracks]). One the project's
    /// writer refuses is left out, as the stream file says it: only a writer that stopped is an error.
    pub(crate) fn define_streams(&mut self, defs: &[(TrackDefOwned, ClockDefOwned)]) -> Result<(), StoreError> {
        let Some(streams) = &mut self.streams else { return Ok(()) };
        let mut lacking = defs
            .iter()
            .map(|(def, clock)| (track_def_id(def), def, clock))
            .filter(|(id, ..)| !streams.contains(id))
            .peekable();
        if lacking.peek().is_none() || !super::gather::has_room(&self.project.options, streams.len().saturating_add(defs.len())) {
            return Ok(());
        }
        let mux = self.project.mux()?;
        // no reason to shut an older build out of a file it reads: a gather defines them there
        if !self.project.states_owned_clocks() {
            return Ok(());
        }
        let mut defined = Vec::new();
        for (id, def, clock) in lacking {
            match ProjectInner::define_stream_track(&mux, self.run, def, clock) {
                Ok(()) => defined.push(id),
                Err(StoreError::Mux(e @ (MuxError::Closed | MuxError::Failed(_)))) => return Err(StoreError::Mux(e)),
                Err(_) => {}
            }
        }
        streams.extend(defined);
        Ok(())
    }

    /// Put `record`, one more describe item of the run that says where its tracks end
    /// ([DescribeState::ends_record](crate::describe::DescribeState::ends_record)), as the run is about to end with
    /// every item sealed. For an opening's sake alone: a caller lets an error go.
    pub(crate) fn put_ends(&mut self, record: Vec<u8>) -> Result<(), StoreError> {
        let hash = match Describe::from_ww_bytes(&record).map_err(StoreError::Encode)? {
            Describe::Item(item) => {
                // the writer first: one made anew takes the held items' lock
                let mux = self.project.mux()?;
                self.project.held_items().put(&mux, &item, self.owner)?
            }
            _ => return Ok(()),
        };
        self.items.push((record, hash));
        Ok(())
    }

    /// End the run's session in the project: its `facts` (an abort or a recovery, then the close) on its facts track,
    /// every unit sent before them placed.
    pub(crate) fn end(&mut self, facts: Vec<CallOwned>) -> Result<(), StoreError> {
        if self.late_map {
            // a closed run is read from the file: its maps are not to come there with a later piece
            let tracks: Vec<TrackNum> = self.on_clocks.values().copied().collect();
            self.project.mux()?.put_definitions(&tracks).map_err(StoreError::Mux)?;
            self.late_map = false;
        }
        for call in facts {
            self.project.call(call)?;
        }
        self.let_items_go();
        let written = self.held.written_with(self.on_clocks.keys().copied());
        let unwritten = self.held.clocks.keys().any(|n| !written.contains(n));
        let held = std::mem::take(&mut self.held);
        for (_, clock) in held.clocks.iter().filter(|(n, _)| written.contains(n)) {
            if !self.in_file.contains(clock) {
                self.in_file.push(clock.clone());
            }
        }
        self.project.held_items().clocks_ended(self.run, unwritten.then_some(held));
        Ok(())
    }

    /// The project file gave the run `clocks` as it was taken again.
    pub(crate) fn opened_with(&mut self, clocks: Vec<Clock>) {
        self.in_file = clocks;
    }

    /// The clocks that the project file gives the run, once [Self::end] ended it: those it was taken again with and those
    /// written since.
    pub(crate) fn clocks_in_file(&self) -> &[Clock] {
        &self.in_file
    }

    /// The run is written no more: its items stay in the mux only while no other run needs their room.
    fn let_items_go(&mut self) {
        let items = std::mem::take(&mut self.items);
        if !items.is_empty() {
            self.project.held_items().run_ended(items.into_iter().map(|(_, hash)| hash));
        }
    }
}

impl Drop for ProjectRun {
    /// A run whose writer went without an end holds nothing either. In a panic the lock may be poisoned, and a second
    /// panic would abort the process.
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.let_items_go();
        }
    }
}

impl LogOut for ProjectRun {
    fn next_id(&self) -> ww_tape::BlockId {
        // the mux numbers each block as the file's next
        ww_tape::BlockId::new(ww_tape::SessionTag::NONE, 0)
    }

    fn track(&self, track: u32) -> Result<TrackNum, StoreError> {
        self.tracks.get(&track).copied().ok_or(StoreError::Refused(Refused::UnknownTrack { number: track }))
    }

    fn clock(&self, track: u32, clock: u32) -> Result<ClockNum, StoreError> {
        let kept = self.kept_clocks.get(&track);
        kept.or_else(|| self.clocks.get(&clock))
            .copied()
            .ok_or(StoreError::Refused(Refused::UnknownClockNumber { number: clock }))
    }

    fn write_block(&mut self, block: &[u8]) -> Result<(), StoreError> {
        self.records.send(block.to_vec()).map_err(StoreError::Mux)?;
        Ok(())
    }
}

/// Clock `def` as ww_tape takes it, `owner`'s.
pub(super) fn clock_spec(def: &ClockDefOwned, owner: [u8; 32]) -> ClockSpec<'_> {
    ClockSpec {
        key: def.key,
        rate: def.rate,
        resolution: def.resolution,
        origin: def.origin,
        label: &def.label,
        owner,
    }
}

/// The refusal of a put by key as [KeyedRefused] says it, the mux's other errors as they are.
fn keyed_refusal(e: MuxError<SinkError>) -> StoreError {
    let why = match &e {
        MuxError::Call(CallError::KeyTooLong { len }) => KeyedRefused::KeyTooLong { len: *len, max: ww_tape::STATE_KEY_LEN_MAX },
        MuxError::Call(CallError::Keyed { track, .. }) => return StoreError::Refused(Refused::WrongKind { number: track.get() }),
        MuxError::Refused(WriteError::Describe(DescribeError::KeyCollision { track })) => KeyedRefused::KeyCollision { track: track.get() },
        MuxError::Refused(WriteError::Input(InputError::CarryFull { needed, max, limit })) => {
            KeyedRefused::CarryFull { needed: *needed, max: *max, limit: *limit }
        }
        MuxError::Refused(WriteError::Input(InputError::CarryTooLong { blocks, max })) => {
            KeyedRefused::CarryTooLong { blocks: *blocks, max: *max }
        }
        _ => return StoreError::Mux(e),
    };
    StoreError::Refused(Refused::Keyed(why))
}

/// Where a chunk sent through a [TrackOut] was placed.
pub(crate) struct Placed {
    pub piece: Arc<PieceLoc>,
    /// Where the chunk block starts in the project file
    pub offset: u64,
    pub unit: ww_tape::UnitHash,
}

impl TrackOut {
    /// The mux's number of the track.
    pub(crate) fn number(&self) -> TrackNum {
        self.to.number()
    }

    /// Where a track of run `run`, so far in a chain of its own, sends `to` from now on: the memory project `project` lies in a
    /// file, which drops no piece.
    pub(super) fn of_own(project: &Arc<ProjectInner>, run: RunId, to: To) -> Result<Self, StoreError> {
        let ring = project.ring().ok_or(StoreError::Refused(Refused::ProjectClosed))?;
        let home = PieceHome::Memory(MemoryHome { tapes: ring.tapes.clone(), gone: Arc::default() });
        drop(ring);
        Ok(Self { to, home, run, project: Arc::clone(project).into() })
    }

    pub(super) fn to_mut(&mut self) -> &mut To {
        &mut self.to
    }

    /// Put `item` at `ticks` as the item in force of a state track from then on. The item in force put again changes
    /// nothing: the state keeps the tick it has in the file. Whether it put the item.
    pub(crate) fn put(&mut self, ticks: i64, item: &[u8]) -> Result<bool, StoreError> {
        let To::State { handle, current } = &mut self.to else {
            return Err(StoreError::Refused(Refused::WrongKind { number: self.number().get() }));
        };
        if current.as_deref() == Some(item) {
            return Ok(false);
        }
        handle.put(ticks, item).map_err(StoreError::Mux)?;
        *current = Some(item.to_vec());
        self.project.trim_memory()?;
        self.project.place_puts()?;
        Ok(true)
    }

    /// Put `value` of key `key` at `ticks` on a keyed state track, or its deletion for None, and wait until the mux
    /// took it: a refusal is the call's ([KeyedRefused]), and nothing of it is written.
    pub(crate) fn put_key(&mut self, ticks: i64, key: &[u8], value: Option<&[u8]>) -> Result<(), StoreError> {
        let To::State { handle, .. } = &mut self.to else {
            return Err(StoreError::Refused(Refused::WrongKind { number: self.number().get() }));
        };
        let sent = match value {
            Some(v) => handle.put_key(ticks, key, v),
            None => handle.delete_key(ticks, key),
        };
        sent.and_then(|_| handle.flush()).map_err(keyed_refusal)?;
        self.project.trim_memory()?;
        self.project.place_puts()
    }

    /// The summary leaves of an events chunk of items `starts`, `ends`, `flags`, taken from the track's runs; None for a
    /// track without an item tree.
    pub(crate) fn event_leaves(&mut self, (starts, ends, flags): (&[i64], &[i64], &[u32])) -> Result<Option<Leaves>, StoreError> {
        let To::Chunks { runs: Some(runs), .. } = &mut self.to else {
            return Ok(None);
        };
        for ((s, e), f) in starts.iter().zip(ends).zip(flags) {
            runs.push(*s, *e, *f).map_err(|e| StoreError::Codec(CodecError::Summary(e)))?;
        }
        Ok(Some(Leaves::events(runs)))
    }

    /// Leaves of a series chunk's samples of scalar `S` from sample `first_item` on, on `grid`; None for a track
    /// without summaries.
    pub(crate) fn sample_leaves<S: Scalar + Sample>(
        &self,
        first_item: u64,
        grid: SeriesGrid,
    ) -> Result<Option<SampleLeaves<S>>, StoreError> {
        self.to.sample_leaves(first_item, grid)
    }

    /// Send a chunk with head `head`, `columns` and its summary `leaves`, and wait until it is placed.
    pub(crate) fn send(
        &mut self,
        head: &ChunkHead,
        columns: Vec<(ColumnSpec, Vec<u8>)>,
        leaves: Option<Leaves>,
    ) -> Result<Placed, StoreError> {
        let To::Chunks { sender, .. } = &mut self.to else {
            return Err(StoreError::Refused(Refused::WrongKind { number: self.number().get() }));
        };
        let placing = sender.send_placed(*head, columns, leaves).map_err(StoreError::Mux)?;
        // a sender's pressure is wait: a chunk is never dropped for want of room
        let placing = placing.ok_or(StoreError::Refused(Refused::Closed))?;
        // a chunk lost when the mux failed: the failure says why
        let placed = {
            let _marked = self.project.marks().span(|| span!(Level::Debug, "store.seal.wait"));
            placing.wait()
        };
        let at = placed.map_err(|e| {
            self.project
                .mux()
                .and_then(|m| m.flush().map_err(StoreError::Mux))
                .err()
                .unwrap_or(StoreError::Unplaced(e))
        })?;
        if let Some(mut ring) = self.project.ring() {
            let items = u64::from(head.count);
            let ticks = (head.first_tick, crate::kinds::last_said(head.kind, head.last_tick, head.latest_end));
            ring.placed(at.piece, (self.run, head.track_id.get()), ticks, items)?;
        }
        self.project.place_puts()?;
        self.project.write_evicted()?;
        if let Some(bound) = self.project.shared_bound() {
            bound.enforce()?;
        }
        let piece = Arc::new(PieceLoc { run: self.run, chain: 0, home: self.home.clone(), seq: at.piece });
        Ok(Placed { piece, offset: at.tape_offset(), unit: at.unit })
    }
}
