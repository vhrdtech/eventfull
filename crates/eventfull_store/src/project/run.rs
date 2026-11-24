//! A run written into a project file: its tracks and clocks defined through the project's [TapeMux] with the run as
//! owner, its chunks sent there by each track's [ChunkSender], its facts on its own facts track.
//!
//! The run keeps the numbers it gives its producer (clock and track numbers of its describe set) and maps them to the
//! mux's: the project file numbers every owner's tracks in one space ([ww_tape::Definitions]).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use eventfull_core::{CallOwned, RunId, TracksOwned};
use shrink_wrap::prelude::*;
use ww_tape::{
    ChunkHead, ClockDefOwned, ClockNum, ClockSpec, ColumnSpec, Describe, ItemNum, OwnerId, Sample, SeriesGrid, TrackDef, TrackDefOwned,
    TrackNum,
};
use ww_tape_mux::{ChunkSender, ItemCarry, Leaves, RecordsHandle, SampleLeaves, StateHandle};
use ww_tape_summary::{EventFields, EventRuns, Scalar};

use super::ProjectInner;
use crate::error::{CodecError, Refused, StoreError};
use crate::live::{PieceHome, PieceLoc};
use crate::livelog::LogOut;
use crate::sink::RunTapes;

/// A run's place in its project: the project, the run's owner id and the mux's numbers of its clocks.
pub(crate) struct ProjectRun {
    project: Arc<ProjectInner>,
    run: RunId,
    owner: OwnerId,
    /// The mux's number of each clock, by the run's own number
    clocks: BTreeMap<u32, ClockNum>,
    /// The mux's number of each track, by the run's own number
    tracks: BTreeMap<u32, TrackNum>,
    /// The run's describe items held by the mux for later pieces
    items: Vec<ww_tape::ItemHash>,
    /// Where the run's own record blocks go: its live log
    records: RecordsHandle<RunTapes>,
}

/// Where one track's chunks go: its sender, and the runs of its item tree's leaves (None for a track whose chunks
/// may overlap, which has no tree).
pub(crate) struct TrackOut {
    to: To,
    path: Arc<PathBuf>,
    run: RunId,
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
}

/// What a track's writer sends through: chunks, or the puts of a state track.
enum To {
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

impl ProjectRun {
    /// Start run `run` in `project`: its describe items (`items`, encoded [Describe] records: run record, notes,
    /// manifest) put for every piece that holds its tracks, and its [Began](eventfull_core::Call::Began) entry.
    pub(crate) fn begin(project: Arc<ProjectInner>, run: RunId, items: &[Vec<u8>]) -> Result<Self, StoreError> {
        let mut r = Self {
            owner: run.to_tape(),
            records: project.mux.records(),
            project,
            run,
            clocks: BTreeMap::new(),
            tracks: BTreeMap::new(),
            items: Vec::new(),
        };
        r.put_items(items)?;
        r.project.call(CallOwned::Began(TracksOwned { run, tracks: Vec::new() }))?;
        Ok(r)
    }

    /// The project the run is written into.
    pub(crate) fn project(&self) -> &Arc<ProjectInner> {
        &self.project
    }

    /// Put the run's describe items `items` for every piece that holds its tracks, and hold those it put before no
    /// more: the run's describe changes as tracks are added.
    pub(crate) fn put_items(&mut self, items: &[Vec<u8>]) -> Result<(), StoreError> {
        let mut held = Vec::with_capacity(items.len());
        for bytes in items {
            if let Describe::Item(item) = Describe::from_ww_bytes(bytes).map_err(StoreError::Encode)? {
                held.push(self.project.mux.put_item(&item, ItemCarry::Owner(self.owner)).map_err(StoreError::Mux)?);
            }
        }
        for old in std::mem::replace(&mut self.items, held.clone()) {
            if !held.contains(&old) {
                self.project.mux.release_item(old).map_err(StoreError::Mux)?;
            }
        }
        Ok(())
    }

    /// Define clock `def`, numbered `def.number` by the run, in the project file.
    pub(crate) fn add_clock(&mut self, def: &ClockDefOwned) -> Result<(), StoreError> {
        let spec = ClockSpec {
            key: def.key,
            rate: def.rate,
            resolution: def.resolution,
            origin: def.origin,
            label: &def.label,
        };
        let n = self.project.mux.define_clock(spec).map_err(StoreError::Mux)?;
        self.clocks.insert(def.number.get(), n);
        Ok(())
    }

    /// Define map `map`, between clocks numbered by the run, in the project file.
    pub(crate) fn add_map(&self, map: &ww_tape::ClockMapOwned) -> Result<(), StoreError> {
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
        self.project.mux.define_all(&[def]).map_err(StoreError::Mux)
    }

    /// Define track `def` of the run in the project file, owned by the run and on the mux's number of its clock, name
    /// it in a [TracksAdded](eventfull_core::Call::TracksAdded) entry, and give where its items go as `sends` says.
    pub(crate) fn add_track(&mut self, def: &TrackDefOwned, id: u64, sends: Sends) -> Result<TrackOut, StoreError> {
        let number = self.define(def)?;
        let mux = &self.project.mux;
        let to = match sends {
            Sends::State => To::State {
                handle: mux.state(number).map_err(StoreError::Mux)?,
                current: None,
            },
            Sends::Unordered | Sends::Series { summaries: false } => {
                To::Chunks { sender: mux.chunks(number).map_err(StoreError::Mux)?, runs: None }
            }
            Sends::Series { summaries: true } => To::Chunks {
                sender: mux.summarized_chunks(number).map_err(StoreError::Mux)?,
                runs: None,
            },
            Sends::Events(fields) => {
                let sender = mux.summarized_chunks(number).map_err(StoreError::Mux)?;
                let runs = sender.event_runs(ItemNum::ZERO).unwrap_or_else(|| EventRuns::new(fields, ItemNum::ZERO));
                To::Chunks { sender, runs: Some(runs) }
            }
        };
        let tracks = vec![eventfull_core::TrackId(id)];
        self.project.call(CallOwned::TracksAdded(TracksOwned { run: self.run, tracks }))?;
        Ok(TrackOut { to, path: Arc::new(self.project.path.clone()), run: self.run })
    }

    /// Define track `def` of the run in the project file, owned by the run and on the mux's number of its clock; its
    /// number there.
    fn define(&mut self, def: &TrackDefOwned) -> Result<TrackNum, StoreError> {
        let number = self.define_unnumbered(def)?;
        self.tracks.insert(def.number.get(), number);
        Ok(number)
    }

    /// Define track `def` as [Self::define] does, without a number of the run: a track the store keeps for the run,
    /// which no producer's call names.
    fn define_unnumbered(&self, def: &TrackDefOwned) -> Result<TrackNum, StoreError> {
        let clock = LogOut::clock(self, def.clock.get())?;
        let bytes = def.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        let mut spec = TrackDef::from_ww_bytes(&bytes).map_err(StoreError::Encode)?.spec();
        spec.clock = clock;
        spec.owner = self.owner.0;
        self.project.mux.define_track(spec).map_err(StoreError::Mux)
    }

    /// Define state track `def`, kept by the store for the run ([Self::define_unnumbered]), and its handle.
    pub(crate) fn add_state(&self, def: &TrackDefOwned) -> Result<TrackOut, StoreError> {
        let number = self.define_unnumbered(def)?;
        let handle = self.project.mux.state(number).map_err(StoreError::Mux)?;
        Ok(TrackOut {
            to: To::State { handle, current: None },
            path: Arc::new(self.project.path.clone()),
            run: self.run,
        })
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
        self.records.flush().map_err(StoreError::Mux)
    }

    /// End the run's session in the project: its `facts` (an abort or a recovery, then the close) on its facts track,
    /// every unit sent before them placed.
    pub(crate) fn end(&self, facts: Vec<CallOwned>) -> Result<(), StoreError> {
        for call in facts {
            self.project.call(call)?;
        }
        Ok(())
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

    fn clock(&self, clock: u32) -> Result<ClockNum, StoreError> {
        self.clocks
            .get(&clock)
            .copied()
            .ok_or(StoreError::Refused(Refused::UnknownClockNumber { number: clock }))
    }

    fn write_block(&mut self, block: &[u8]) -> Result<(), StoreError> {
        self.records.send(block.to_vec()).map_err(StoreError::Mux)?;
        Ok(())
    }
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
        match &self.to {
            To::Chunks { sender, .. } => sender.track(),
            To::State { handle, .. } => handle.track(),
        }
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
        Ok(true)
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
        let To::Chunks { sender, .. } = &self.to else {
            return Ok(None);
        };
        sender
            .sample_leaves::<S>(ItemNum::new(first_item), grid)
            .map_err(|e| StoreError::Codec(CodecError::Summary(e)))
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
        let at = placing.wait().map_err(StoreError::Unplaced)?;
        let piece = Arc::new(PieceLoc {
            run: self.run,
            chain: 0,
            home: PieceHome::File(PathBuf::clone(&self.path)),
            seq: at.piece,
        });
        Ok(Placed { piece, offset: at.tape_offset(), unit: at.unit })
    }
}
