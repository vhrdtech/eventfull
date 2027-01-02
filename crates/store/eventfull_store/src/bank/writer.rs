//! A bank being written through its handle, [BankWriter].
//!
//! The open changes are shared with the readers of the process ([LiveBank]). A chunk is made of those before the tick
//! passed, written, and only then taken out of the open ones: a reader that takes the open changes before it opens the
//! chain sees every change, and leaves out the chunks that begin at the open changes' start or later. A chunk made that
//! could not be written is kept and goes first the next time.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use eventfull_core::{TrackId, TrackKindOwned};
use eventfull_time::{Tick, TickSpan};
use logweaver_marks::span;
use shrink_wrap::prelude::*;
use ww_tape::bank::LevelsDef;
use ww_tape::levels::{
    BankError, BankShape, GapCause, LEVELS_CHANGES_MAX, LevelsChunk, LevelsChunkBuilder, LevelsColumns, LevelsSummaries, LevelsSummary,
    Planes,
};
use ww_tape::{ALIGNMENT, Block, CloseReason, ItemNum, TrackDefOwned};

use super::force::Places;
use super::{BankChain, BankOptions, BankRefused, OpenBank};
use crate::chain::{Chain, ClosedPiece};
use crate::describe::{DescribeState, Scope};
use crate::error::{CodecError, Refused, StoreError};
use crate::kinds::last_said;
use crate::pieces_writer::PiecesWriter;
use crate::project::own_chains::{Gate, Items, OwnTold};
use crate::project::run::{Sends, TrackOut};
use crate::sync::Mutex;
use crate::write::{Parked, Shared};

/// Bytes of open changes after which a chunk is due.
const OPEN_BYTES_DUE: usize = 24 << 20;

/// How many times longer than another a chunk without a change waits.
const QUIET_AGES: u32 = 10;

/// The open changes of a bank, shared by its writer and the readers of the process.
#[derive(Debug)]
pub(crate) struct LiveBank(Mutex<Arc<OpenBank>>);

impl LiveBank {
    /// The open changes as they are now, by one count.
    pub fn open(&self) -> Arc<OpenBank> {
        Arc::clone(&self.0.held("no panic holds a bank's open changes"))
    }

    fn change<R>(&self, f: impl FnOnce(&mut OpenBank) -> R) -> R {
        f(Arc::make_mut(&mut *self.0.held("no panic holds a bank's open changes")))
    }
}

/// A chunk made and not written yet.
struct Made {
    columns: LevelsColumns,
}

/// A bank's stream file and its summaries.
struct Own {
    chain: Chain,
    summaries: LevelsSummaries,
}

/// A bank's pieces ([BankChain::Pieces]), with summaries where they are files.
pub(crate) struct Pieces {
    own: Own,
    of: PiecesWriter,
}

impl Pieces {
    pub(crate) fn new(chain: Chain, of: PiecesWriter) -> Self {
        Self { own: Own { chain, summaries: LevelsSummaries::default() }, of }
    }

    /// Cut the piece being written, its summaries ended, before the chunk of the changes `next` up to `end`.
    fn cut(&mut self, id: u64, check: u32, changes: (u64, u64)) -> Result<(), StoreError> {
        self.own.end_summaries(id, check)?;
        self.of.cut(&mut self.own.chain, changes)
    }

    /// Write the chunk of `columns`, its first change number `first`, after a cut where one is due; the summaries that are due
    /// behind it.
    fn write(
        &mut self,
        shared: &Shared,
        (id, shape): (u64, &BankShape),
        columns: &LevelsColumns,
        first: u64,
    ) -> Result<Vec<LevelsSummary>, StoreError> {
        let chain = &mut self.own.chain;
        let head = columns.head(ww_tape::TrackId::new(id), chain.track(), ItemNum::new(first));
        let end = first + u64::from(head.count);
        // it says what the signals are up to its end, a change there or not
        let ticks = (head.first_tick, last_said(head.kind, head.last_tick, head.latest_end));
        let of_rules = self.of.cut_due(chain, ticks);
        if of_rules || chain.cut_due(Some(chain.track().get()), shared.describe_len.load(Ordering::Acquire)) {
            self.cut(id, shape.check(), (first, end))?;
        }
        shared.sync_stream(&mut self.own.chain)?;
        self.of.before_chunk(&self.own.chain, (first, end), ticks.0)?;
        let due = if self.of.is_in_files() {
            self.own.write_chunk(shape, &head, columns)?
        } else {
            self.own.chain.out()?.write_chunk(&head, &columns.columns())?;
            Vec::new()
        };
        self.of.wrote(self.own.chain.seq(), Items { first, end, starts: ticks })?;
        Ok(due)
    }
}

/// Where a bank's chunks go.
enum To {
    /// The project file, through its mux
    Shared(Box<TrackOut>),
    /// A stream file of its own
    Own(Box<Own>),
    /// Pieces of its own
    Pieces(Box<Pieces>),
}

/// Where the chunks of a bank of a run taken again go.
pub(crate) enum Retaken {
    Shared(Box<TrackOut>),
    Own(Box<Chain>),
    Pieces(Box<Pieces>),
}

/// A bank's writer: what its handle holds, and the run while no handle does.
pub(crate) struct BankTrack {
    pub id: u64,
    number: u32,
    options: BankOptions,
    live: Arc<LiveBank>,
    /// A chunk was written
    has_chunks: bool,
    made: Option<Made>,
    to: To,
    /// Changes in the chunks written
    next_item: u64,
    /// When the open changes began, by the live log's clock
    since: Option<Duration>,
    /// A push was refused for want of room: the next advance writes what it can
    is_wanted: bool,
    /// Taken again, and not told yet where it goes on
    needs_start: bool,
}

fn refused(track: u32, why: BankRefused) -> StoreError {
    StoreError::Refused(Refused::Bank { track, why })
}

/// The bank levels track `def` holds.
pub(crate) fn shape_of(def: &TrackDefOwned) -> Result<BankShape, StoreError> {
    let number = def.number.get();
    let TrackKindOwned::Levels(levels) = &def.kind else {
        return Err(StoreError::Refused(Refused::WrongKind { number }));
    };
    let bad = |e| refused(number, BankRefused::Definition(e));
    let is_stream = def.repeat.state().is_none();
    if !is_stream || !def.relations.is_empty() || !matches!(def.items, ww_tape::ItemsOwned::RawBytes) {
        return Err(bad(BankError::Track));
    }
    let bytes = levels.to_ww_bytes_owned().map_err(StoreError::Encode)?;
    let levels = LevelsDef::from_ww_bytes(&bytes).map_err(|e| bad(BankError::Bytes(e)))?;
    BankShape::of(&levels).map_err(bad)
}

impl Own {
    /// Write the summaries `due`.
    fn put(&mut self, id: u64, check: u32, due: Vec<LevelsSummary>) -> Result<(), StoreError> {
        let track = self.chain.track();
        let mut out = self.chain.out()?;
        for summary in due {
            let block = summary.block(out.next_id(), ww_tape::TrackId::new(id), track, check);
            out.defer_block(block.map_err(|e| StoreError::Codec(CodecError::SummaryBlock(e)))?)?;
        }
        Ok(())
    }

    /// End the summaries of the piece being written.
    fn end_summaries(&mut self, id: u64, check: u32) -> Result<(), StoreError> {
        let due = self.summaries.finish();
        self.put(id, check, due)
    }

    /// Before a chunk: a cut when due, then what the run added since the chain last took it. Every cut of the chain is
    /// made here or at its close.
    fn before_chunk(&mut self, shared: &Shared, id: u64, check: u32) -> Result<(), StoreError> {
        if self.chain.cut_due(Some(self.chain.track().get()), shared.describe_len.load(Ordering::Acquire)) {
            self.end_summaries(id, check)?;
            self.chain.cut()?;
        }
        shared.sync_stream(&mut self.chain)
    }

    /// Write the chunk of `columns`; the summaries that are due behind it.
    fn write(
        &mut self,
        shared: &Shared,
        (id, shape): (u64, &BankShape),
        columns: &LevelsColumns,
        first: ItemNum,
    ) -> Result<Vec<LevelsSummary>, StoreError> {
        self.before_chunk(shared, id, shape.check())?;
        let head = columns.head(ww_tape::TrackId::new(id), self.chain.track(), first);
        self.write_chunk(shape, &head, columns)
    }

    /// Write the chunk of `columns` and `head`; the summaries that are due behind it.
    fn write_chunk(
        &mut self,
        shape: &BankShape,
        head: &ww_tape::ChunkHead,
        columns: &LevelsColumns,
    ) -> Result<Vec<LevelsSummary>, StoreError> {
        let summaries = |e| StoreError::Codec(CodecError::LevelsRead(e));
        // the builder keeps its directory to itself, so the summaries take it from the chunk as a reader has it
        let len = columns
            .columns()
            .iter()
            .map(|(spec, _)| spec.len.next_multiple_of(ALIGNMENT as usize))
            .sum::<usize>();
        let mut block = vec![0; len + len / 512 + (4 << 10)];
        let mut out = self.chain.out()?;
        let written = ww_tape::chunk::write_chunk(&mut block, out.next_id(), head, &columns.columns(), 0);
        let written = written.map_err(|e| StoreError::Write(ww_tape::WriteError::Chunk(e)))?;
        let chunk = block.get(..written).and_then(|b| Block::read(b).ok()).and_then(|b| b.chunk());
        let chunk = chunk.expect("a chunk just written reads");
        // before the write: a chunk is refused before it is in the file, never kept there and written again
        let read = LevelsChunk::read(chunk, shape).map_err(summaries)?;
        out.write_chunk(head, &columns.columns())?;
        // only once it is in the file: one that a full disk refused is counted when it is written at last
        Ok(self.summaries.add(head, read.directory()))
    }
}

impl BankTrack {
    /// Bank `def` of a run taken again, to be parked: its chunks hold `next_item` changes and end at `end`.
    pub(crate) fn reopened(
        shared: &Shared,
        def: &TrackDefOwned,
        (next_item, end): (u64, Option<i64>),
        place: Retaken,
    ) -> Result<Box<Self>, StoreError> {
        let to = match place {
            Retaken::Shared(out) => To::Shared(out),
            Retaken::Own(chain) => To::Own(Box::new(Own { chain: *chain, summaries: LevelsSummaries::default() })),
            Retaken::Pieces(own) => To::Pieces(own),
        };
        let shape = shape_of(def)?;
        let mut t = Self::new(shared, def, (shape, end.unwrap_or(i64::MIN)), BankOptions::default(), to);
        t.next_item = next_item;
        t.has_chunks = true;
        t.needs_start = true;
        shared.live.add_bank(TrackId(t.id), Arc::clone(&t.live));
        Ok(Box::new(t))
    }

    fn new(shared: &Shared, def: &TrackDefOwned, (shape, start): (BankShape, i64), options: BankOptions, to: To) -> Self {
        let places = Arc::new(Places::new(Arc::new(shape)));
        let live = LiveBank(Mutex::new(shared.marks().lock("bank.open"), Arc::new(OpenBank::new(places, start))));
        Self {
            id: crate::describe::track_def_id(def).0,
            number: def.number.get(),
            options,
            live: Arc::new(live),
            has_chunks: false,
            made: None,
            to,
            next_item: 0,
            since: None,
            is_wanted: false,
            needs_start: false,
        }
    }

    fn refuse(&self, why: BankRefused) -> StoreError {
        refused(self.number, why)
    }

    fn check_started(&self) -> Result<(), StoreError> {
        if self.needs_start {
            Err(self.refuse(BankRefused::NeedsStart))
        } else {
            Ok(())
        }
    }

    /// A chunk of the open changes before `end`.
    ///
    /// Its builder is made anew from the levels in force, which a chunk states anyway: one kept would hold its lists of every
    /// signal that ever changed.
    fn make(open: &OpenBank, end: i64) -> Result<LevelsColumns, StoreError> {
        let mut builder = LevelsChunkBuilder::new(Arc::clone(&open.places().shape), open.start(), LEVELS_CHANGES_MAX);
        for i in open.base().known() {
            if let Some(level) = open.base().level(i) {
                let signal = u32::try_from(i).expect("a bank has at most a Mi signals");
                builder.set_start(signal, level).map_err(levels)?;
            }
        }
        for (signal, runs) in open.signals() {
            for run in runs {
                let ticks = run.ticks();
                let n = ticks.partition_point(|t| *t < end);
                if n > 0 {
                    let words = run.levels().value.len() / ticks.len();
                    let part = run.levels().part(0, n, words).expect("the first of the run's changes");
                    builder.push(signal, ticks.get(..n).unwrap_or(ticks), part).map_err(levels)?;
                }
                match run.gap().filter(|(at, _)| *at < end) {
                    Some((at, cause)) => builder.gap(signal, at, cause).map_err(levels)?,
                    None if n < ticks.len() || run.gap().is_some() => break,
                    None => {}
                }
            }
        }
        builder.finish(end).map_err(levels)
    }

    /// Write the chunk made, if there is one, and let go of the open changes it holds.
    fn write_made(&mut self, shared: &Shared) -> Result<(), StoreError> {
        if self.made.is_none() {
            return Ok(());
        }
        let told = self.told();
        // the chain moves into the project's between two chunks
        let mut gate = told.as_ref().map(|t| t.gate());
        if let Some(out) = gate.as_mut().and_then(|g| g.take()) {
            self.to = To::Shared(out);
        }
        let Some(made) = &self.made else { return Ok(()) };
        let (columns, first) = (&made.columns, ItemNum::new(self.next_item));
        let due = match &mut self.to {
            To::Shared(out) => {
                let head = columns.head(ww_tape::TrackId::new(self.id), out.number(), first);
                let parts = columns.columns().into_iter().map(|(spec, bytes)| (spec, bytes.to_vec())).collect();
                out.send(&head, parts, None)?;
                Vec::new()
            }
            To::Own(own) => {
                let open = self.live.open();
                own.write(shared, (self.id, &open.places().shape), columns, first)?
            }
            To::Pieces(own) => {
                let open = self.live.open();
                own.write(shared, (self.id, &open.places().shape), columns, self.next_item)?
            }
        };
        self.next_item += u64::from(columns.changes);
        self.has_chunks = true;
        let end = columns.end;
        // written first: a reader that took the changes open finds them there, one that comes later in the chain
        self.live.change(|open| open.drop_before(end));
        self.made = None;
        self.since = shared.log_at().map(|log| log.now);
        shared.live.series_changed(TrackId(self.id));
        let own = match &mut self.to {
            To::Own(own) => &mut **own,
            To::Pieces(own) => &mut own.own,
            To::Shared(_) => return Ok(()),
        };
        if due.is_empty() {
            return Ok(());
        }
        own.put(self.id, self.live.open().places().shape.check(), due)
    }

    /// What the chain of a bank in pieces of its own shares with who moves it.
    fn told(&self) -> Option<Arc<OwnTold>> {
        match &self.to {
            To::Pieces(own) => Some(own.of.told()),
            To::Shared(_) | To::Own(_) => None,
        }
    }

    /// Before something new is taken: a keep rule set meanwhile covers none of what is open. What is known of it is written
    /// now, and the rule covers from the first chunk that starts behind the last tick said.
    fn look_at_rules(&mut self, shared: &Shared) -> Result<(), StoreError> {
        let To::Pieces(own) = &mut self.to else { return Ok(()) };
        if !own.of.rules_changed() {
            return Ok(());
        }
        self.seal(shared)?;
        let last = self.end().saturating_sub(1);
        if let To::Pieces(own) = &mut self.to {
            own.of.cover_after(Some(last));
        }
        Ok(())
    }

    /// Write what is known as a chunk; nothing where no tick passed since the last one.
    pub(crate) fn seal(&mut self, shared: &Shared) -> Result<(), StoreError> {
        self.write_made(shared)?;
        let open = self.live.open();
        if open.known_to() <= open.start() {
            return Ok(());
        }
        let mut marked = shared
            .marks()
            .span(|| span!(Level::Debug, "store.seal", track: u64 = self.id, items: u64 = _, bytes: u64 = _));
        let columns = Self::make(&open, open.known_to())?;
        drop(open);
        marked.set("items", columns.changes as usize);
        marked.set("bytes", columns.columns().iter().map(|(spec, _)| spec.len).sum::<usize>());
        self.made = Some(Made { columns });
        self.is_wanted = false;
        self.write_made(shared)
    }

    /// The tick everything said lies before.
    fn end(&self) -> i64 {
        let open = self.live.open();
        open.last().map_or(open.known_to(), |last| open.known_to().max(last.saturating_add(1)))
    }

    /// Write everything as chunks: nothing comes any more before the last tick said.
    pub(crate) fn seal_all(&mut self, shared: &Shared) -> Result<(), StoreError> {
        if self.needs_start {
            return Ok(());
        }
        let end = self.end();
        self.live.change(|open| open.advance(end));
        self.seal(shared)
    }

    /// Whether a chunk is due.
    fn is_due(&self, shared: &Shared, open: &OpenBank) -> bool {
        let (changes, bytes) = (open.changes(), open.bytes());
        let due = self.options.chunk_changes.clamp(1, LEVELS_CHANGES_MAX) as usize;
        if self.is_wanted {
            return true;
        }
        if changes >= due || bytes >= OPEN_BYTES_DUE {
            // a producer far ahead of the tick it passes would else cut chunks of next to nothing
            let ready = open.ready();
            if ready >= due.div_ceil(2) || ready >= changes.div_ceil(2) {
                return true;
            }
        }
        let age = shared.log_at().zip(self.since).map(|(log, since)| log.now.saturating_sub(since));
        let wait = if changes == 0 {
            self.options.chunk_age * QUIET_AGES
        } else {
            self.options.chunk_age
        };
        age.is_some_and(|age| age >= wait)
    }

    fn advance(&mut self, shared: &Shared, to: i64) -> Result<(), StoreError> {
        self.check_started()?;
        if self.live.open().known_to() >= to {
            return Ok(());
        }
        self.look_at_rules(shared)?;
        self.live.change(|open| open.advance(to));
        if self.since.is_none() {
            self.since = shared.log_at().map(|log| log.now);
        }
        let track = TrackId(self.id);
        shared.live.cover_track_to(track, to);
        shared.live.series_changed(track);
        if self.is_due(shared, &self.live.open()) {
            self.seal(shared)
        } else {
            Ok(())
        }
    }

    fn restart(&mut self, shared: &Shared, at: i64, cause: GapCause) -> Result<(), StoreError> {
        self.look_at_rules(shared)?;
        let open = self.live.open();
        // a run's chunks end where its writer went: the levels there are not known to be those here
        let from = if self.needs_start {
            open.known_to().saturating_add(1)
        } else {
            self.end()
        };
        let is_new = !self.has_chunks && open.is_empty() && open.known_to() == open.start();
        if !is_new && at < from {
            return Err(self.refuse(BankRefused::RestartBefore { at, from }));
        }
        drop(open);
        if !is_new && !self.needs_start {
            if at == from {
                // no tick is missing: the levels hold
                return self.advance(shared, at);
            }
            self.seal_all(shared)?;
            self.write_made(shared)?;
        }
        if cause == GapCause::NOT_RECORDED
            && !is_new
            && let Some(span) = TickSpan::new(Tick(self.live.open().known_to()), Tick(at))
        {
            shared.core().project.gap(self.id, span)?;
        }
        self.live.change(|open| *open = OpenBank::new(Arc::clone(open.places()), at));
        self.needs_start = false;
        shared.live.series_changed(TrackId(self.id));
        Ok(())
    }

    /// Close the stream file for `close`: the summaries ended, what the run added since it last took it, the close.
    /// None for a bank in the project's own chain or pieces, which end with it.
    pub(crate) fn finish_own(
        self: Box<Self>,
        describe: &DescribeState,
        close: CloseReason,
    ) -> Result<Option<Vec<ClosedPiece>>, StoreError> {
        let told = self.told();
        let gate = told.as_ref().map(|t| t.gate());
        let check = self.live.open().places().shape.check();
        let mut own = match self.to {
            To::Shared(_) => return Ok(None),
            To::Pieces(_) if gate.as_ref().is_some_and(|g| matches!(**g, Gate::Moved(_))) => return Ok(None),
            To::Pieces(own) => {
                let Pieces { mut own, mut of } = *own;
                if own.chain.close_cut_due() {
                    own.end_summaries(self.id, check)?;
                    own.chain.cut()?;
                }
                own.end_summaries(self.id, check)?;
                let mut chain = own.chain;
                chain.sync(describe)?;
                chain.declare()?;
                of.before_close(&mut chain)?;
                let pieces = chain.close(close)?;
                of.closed()?;
                return Ok(of.is_in_files().then_some(pieces));
            }
            To::Own(own) => own,
        };
        if own.chain.close_cut_due() {
            own.end_summaries(self.id, check)?;
            own.chain.cut()?;
        }
        own.end_summaries(self.id, check)?;
        own.chain.sync(describe)?;
        own.chain.declare()?;
        own.chain.close(close).map(Some)
    }
}

fn levels(e: ww_tape::levels::LevelsPushError) -> StoreError {
    StoreError::Codec(CodecError::Levels(e))
}

/// The handle of a bank of digital signals of a run ([RunWriter::add_bank_track](crate::RunWriter::add_bank_track)).
///
/// Changes come signal by signal ([Self::push]), those of one signal in order of time, two signals in any order.
/// [Self::advance] says up to which tick every change is in. A producer calls it often: nothing after the tick is seen by a
/// reader, none of it is in a file, and a crash loses it.
///
/// Dropped, the handle goes back to its run, and [RunWriter::bank](crate::RunWriter::bank) takes it again.
pub struct BankWriter {
    shared: Arc<Shared>,
    /// Some until dropped
    t: Option<Box<BankTrack>>,
}

impl BankWriter {
    pub(crate) fn new(shared: Arc<Shared>, t: Box<BankTrack>) -> Self {
        Self { shared, t: Some(t) }
    }

    /// Add levels track `def` to the run of `shared` and make its handle.
    pub(crate) fn add(shared: &Arc<Shared>, def: &TrackDefOwned, start: Tick, options: BankOptions) -> Result<Self, StoreError> {
        let shape = shape_of(def)?;
        shared.check_track(def)?;
        let project = Arc::clone(shared.core().project.project());
        project.state_banks()?;
        let is_own = options.chain == BankChain::Own && shared.reserve_stream()?;
        let to = if is_own {
            let (chain, _) = shared.add_stream_track(def, None)?;
            To::Own(Box::new(Own { chain, summaries: LevelsSummaries::default() }))
        } else if options.chain == BankChain::Pieces && shared.takes_pieces()? {
            let (chain, of, _) = shared.add_pieces_track(def, None, Sends::Levels)?;
            To::Pieces(Box::new(Pieces::new(chain, of)))
        } else {
            let mut core = shared.core();
            let id = shared.add_track(&mut core, def, Scope::Shared, None)?;
            match core.add_to_project(def, id, Sends::Levels) {
                Ok(out) => To::Shared(Box::new(out)),
                Err(e) => {
                    // added: the run keeps the track as dead
                    drop(core);
                    shared.park(def.number.get(), Parked::Dead);
                    return Err(e);
                }
            }
        };
        let t = BankTrack::new(shared, def, (shape, start.0), options, to);
        shared.live.add_bank(TrackId(t.id), Arc::clone(&t.live));
        Ok(Self::new(Arc::clone(shared), Box::new(t)))
    }

    fn t(&mut self) -> &mut BankTrack {
        self.t.as_mut().expect("a handle holds its track until dropped")
    }

    fn track(&self) -> &BankTrack {
        self.t.as_ref().expect("a handle holds its track until dropped")
    }

    /// The track's number in the run.
    pub fn number(&self) -> u32 {
        self.track().number
    }

    /// The track's identity id.
    pub fn id(&self) -> TrackId {
        TrackId(self.track().id)
    }

    /// How the bank is written from here on; its chain stays what it is.
    ///
    /// No file keeps these: a bank of a run taken again has the default ones until it is told others.
    pub fn set_options(&mut self, options: BankOptions) {
        let t = self.t();
        t.options = BankOptions { chain: t.options.chain, ..options };
    }

    /// Whether the bank has a stream file of its own; pieces of a memory project are none.
    pub fn has_own_chain(&self) -> bool {
        matches!(self.track().to, To::Own(_))
    }

    /// The tick passed so far: every change before it is in.
    pub fn known_to(&self) -> Tick {
        Tick(self.track().live.open().known_to())
    }

    /// Changes held that no chunk has yet.
    pub fn open_changes(&self) -> usize {
        self.track().live.open().changes()
    }

    /// Take the levels `levels` of signal `signal`, one from each of `ticks` on; how many of them are changes.
    ///
    /// Ticks don't fall, and none lies before the signal's last one or before [Self::known_to]. A level equal to the one
    /// before is no change and is left out. The first level after a gap, a [Self::restart] or the bank's start says what
    /// the signal is, and is no edge. Many changes in one call cost far less each than a call for each.
    ///
    /// # Errors
    ///
    /// Nothing of a refused call is taken. [BankRefused::OpenFull] says that [Self::advance] is missing: call it, then push
    /// the same again.
    pub fn push(&mut self, signal: u32, ticks: &[i64], levels: Planes<'_>) -> Result<usize, StoreError> {
        self.shared.check_data()?;
        let shared = Arc::clone(&self.shared);
        let t = self.t();
        t.check_started()?;
        t.look_at_rules(&shared)?;
        let instants = t.options.instants;
        let taken = t.live.change(|open| open.push(signal, (ticks, levels), instants));
        let taken = taken.map_err(|why| {
            t.is_wanted |= matches!(why, BankRefused::OpenFull { .. });
            t.refuse(why)
        })?;
        self.shared.check_left()?;
        Ok(taken)
    }

    /// [Self::push] of one change of a signal of at most 64 wires at levels 0 and 1, wire 0 in bit 0.
    pub fn push_word(&mut self, signal: u32, tick: Tick, value: u64) -> Result<usize, StoreError> {
        self.push(signal, &[tick.0], Planes::of_value(&[value]))
    }

    /// Every change of every signal before tick `to` is in. A tick passed already changes nothing.
    ///
    /// Readers in the process see the bank up to there. A chunk is written when one is due ([super::BankOptions]).
    pub fn advance(&mut self, to: Tick) -> Result<(), StoreError> {
        self.shared.check_data()?;
        let shared = Arc::clone(&self.shared);
        self.t().advance(&shared, to.0)
    }

    /// Signal `signal` is not known from `from` on until its next level, which [Self::push] then states anew.
    ///
    /// `cause` says why: [GapCause::NOT_RECORDED], [GapCause::LOST] or [GapCause::DROPPED]. Nothing where the signal is not
    /// known already.
    pub fn gap(&mut self, signal: u32, from: Tick, cause: GapCause) -> Result<(), StoreError> {
        self.shared.check_data()?;
        let shared = Arc::clone(&self.shared);
        let t = self.t();
        t.check_started()?;
        t.look_at_rules(&shared)?;
        t.live.change(|open| open.gap(signal, from.0, cause)).map_err(|why| {
            t.is_wanted |= matches!(why, BankRefused::OpenFull { .. });
            t.refuse(why)
        })
    }

    /// Go on at tick `at` after a stretch without data: what was pushed before is written, and from its end to `at` no
    /// signal is known.
    ///
    /// Nor is any known behind `at` before its next level. So a writer that knows what its lines are says it: it pushes the
    /// level of each signal at `at`, also one that did not change. That is no edge. A line that never changes again stays
    /// unknown for good otherwise.
    ///
    /// `cause` is [GapCause::NOT_RECORDED] where the source paused; any other says that data was lost. The first call before
    /// any data moves the bank's start. A bank of a run taken again needs this call first, at a tick behind the last one
    /// its chunks know: what was open when its writer went is lost.
    ///
    /// # Errors
    ///
    /// [BankRefused::RestartBefore] for a tick the bank knows already.
    pub fn restart(&mut self, at: Tick, cause: GapCause) -> Result<(), StoreError> {
        self.shared.check_data()?;
        let shared = Arc::clone(&self.shared);
        self.t().restart(&shared, at.0, cause)
    }

    /// Write everything before [Self::known_to] as a chunk now, so that it is in the files.
    pub fn seal(&mut self) -> Result<(), StoreError> {
        self.shared.check_open()?;
        let shared = Arc::clone(&self.shared);
        self.t().seal(&shared)
    }
}

impl core::fmt::Debug for BankWriter {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("BankWriter")
            .field("number", &self.t.as_ref().map(|t| t.number))
            .finish_non_exhaustive()
    }
}

impl Drop for BankWriter {
    fn drop(&mut self) {
        if let Some(t) = self.t.take() {
            self.shared.park(t.number, Parked::Bank(t));
        }
    }
}
