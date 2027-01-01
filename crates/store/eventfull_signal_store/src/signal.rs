//! The series of bits of a run as signals: [RunSignals], [SeriesSignal].

use std::error::Error;
use std::fmt;
use std::ops::{ControlFlow, Range};
use std::sync::Arc;

use eventfull_core::{ClockKey, RunId, TrackId, TrackKindOwned};
use eventfull_signal::{
    Alphabet, ColumnsBuf, Edge, GapCause, ReadError, Repeats, SIGNAL_WIDTH_MAX, SignalCursor, SignalInfo, SignalRead, Steps, Wire,
};
use eventfull_store::{BitsPart, ChainReader, HeldRun, ProjectPieces, Store, StoreError};
use eventfull_time::{Tick, TickSpan, Ticks};
use exact_units::{Count, Index};
use ww_tape::bank::LevelsDefOwned;
use ww_tape::{Element, ElementDesc, ItemsOwned};

use crate::bank::{BankSignal, HeldBank, alphabet_of};
use crate::nodes;
use crate::samples::{SampleFacts, read_error};
use crate::stretches::Stretches;
use crate::words::Channels;

/// Why a track is no signal.
#[derive(Debug)]
#[non_exhaustive]
pub enum OpenError {
    /// The run has no such track.
    NoTrack,
    /// The track is no series of bits.
    NotBits,
    /// The track is no bank of signals.
    NotBank,
    /// The bank has no signal of this number.
    NoSignal {
        /// The number asked for.
        signal: u32,
    },
    /// The series has no channel, or more than a signal has wires.
    Channels {
        /// How many.
        channels: Count<Wire, u32>,
    },
    /// The track's clock is not defined.
    Clock,
    /// The ticks of the samples don't fit.
    Ticks,
    /// The store's read failed.
    Store(StoreError),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTrack => f.write_str("the run has no such track"),
            Self::NotBits => f.write_str("the track is no series of bits"),
            Self::NotBank => f.write_str("the track is no bank of signals"),
            Self::NoSignal { signal } => write!(f, "the bank has no signal {signal}"),
            Self::Channels { channels } => {
                write!(f, "a series of {} channels, where a signal has 1 to {}", channels.get(), SIGNAL_WIDTH_MAX.get())
            }
            Self::Clock => f.write_str("the track's clock is not defined"),
            Self::Ticks => f.write_str("the ticks of the samples don't fit"),
            Self::Store(_) => f.write_str("the run could not be read"),
        }
    }
}

impl Error for OpenError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            _ => None,
        }
    }
}

impl From<StoreError> for OpenError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// A run opened for its signals.
///
/// It holds the run as it was when it was opened, and so do its signals. A reader that follows a run lets go of its
/// signals, calls [Self::refresh] and takes new ones.
#[derive(Debug)]
pub struct RunSignals {
    run: Arc<HeldRun>,
    id: RunId,
    is_ended: bool,
}

impl RunSignals {
    /// Run `run` of `store` as it is now, what its writer has not sealed yet included.
    pub fn open(store: &Store, run: RunId) -> Result<Self, StoreError> {
        // asked first: data that comes after a no is read below
        let is_ended = !store.may_grow(run);
        Ok(Self { run: Arc::new(store.read_run(run)?), id: run, is_ended })
    }

    /// Goes on to what the run holds now. In place where no signal of it is left, else it is opened anew.
    ///
    /// # Errors
    ///
    /// Those of a read of the store; it then stays as it was, or holds a part of what is new.
    pub fn refresh(&mut self, store: &Store) -> Result<(), StoreError> {
        let is_ended = !store.may_grow(self.id);
        match Arc::get_mut(&mut self.run) {
            Some(run) => match store.refresh_held(run).failed {
                Some(error) => return Err(error),
                None => self.is_ended = is_ended,
            },
            None => *self = Self::open(store, self.id)?,
        }
        Ok(())
    }

    /// Series track `track` of bits as a signal: wire `i` is channel `i`.
    ///
    /// `store` is the one the run was opened from. It says which data a memory bound dropped.
    pub fn series(&self, store: &Store, track: TrackId) -> Result<SeriesSignal, OpenError> {
        let chain = self.run.chain_of(track);
        let described = chain.described();
        let def = described.track_by_id(track).ok_or(OpenError::NoTrack)?;
        let TrackKindOwned::Series(series) = &def.kind else {
            return Err(OpenError::NotBits);
        };
        if !matches!(&def.items, ItemsOwned::Numbers { element, .. } if *element == ElementDesc::of(Element::Bool)) {
            return Err(OpenError::NotBits);
        }
        let channels = Count::new(series.channels.0);
        let clock = described.clocks.get(&def.clock.get()).ok_or(OpenError::Clock)?.key();
        let (num, den) = series.period.parts();
        let early = Ticks(i64::try_from(num.div_ceil(den)).unwrap_or(i64::MAX));
        let info = SignalInfo { width: channels, alphabet: Alphabet::Two, clock, early };
        let lanes = usize::try_from(channels.get())
            .ok()
            .filter(|_| info.is_valid())
            .ok_or(OpenError::Channels { channels })?;
        // the timeline counts the samples of damaged chunks: they are gaps
        let (timeline, _) = chain.series_timeline(track)?;
        let evicted = store.evicted(self.id, track).into_iter().map(|e| e.span);
        let dropped = evicted.chain(store.dropped_by_rules(self.id, track).into_iter().map(|h| h.span)).collect();
        Ok(SeriesSignal {
            info,
            track,
            channels: Channels::new((0..lanes).collect(), lanes),
            lanes,
            held: Arc::new(Held {
                stretches: Stretches::new(&timeline).ok_or(OpenError::Ticks)?,
                dropped,
                run: Arc::clone(&self.run),
                is_ended: self.is_ended,
            }),
        })
    }

    /// Bank `track` of digital signals, whose signals [BankSignals::signal] gives.
    ///
    /// `store` is the one the run was opened from. It says which data a memory bound or a keep rule dropped, and where the
    /// source recorded nothing.
    pub fn bank(&self, store: &Store, track: TrackId) -> Result<BankSignals, OpenError> {
        let described = self.run.chain_of(track).described();
        let def = described.track_by_id(track).ok_or(OpenError::NoTrack)?;
        if !matches!(def.kind, TrackKindOwned::Levels(_)) {
            return Err(OpenError::NotBank);
        }
        let clock = described.clocks.get(&def.clock.get()).ok_or(OpenError::Clock)?.key();
        let evicted = store.evicted(self.id, track).into_iter().map(|e| e.span);
        let holes = store.dropped_by_rules(self.id, track);
        let mut bank = self.run.bank(track)?;
        bank.leave_out(&holes);
        let mut dropped: Vec<TickSpan> = evicted.chain(holes.iter().map(|h| h.span)).collect();
        dropped.sort_by_key(|s| s.start());
        let held = HeldBank {
            bank,
            dropped,
            paused: store.gaps(self.id, track),
            run: Arc::clone(&self.run),
            is_ended: self.is_ended,
        };
        Ok(BankSignals { clock, track, held: Arc::new(held) })
    }
}

/// A bank of digital signals of a run ([RunSignals::bank]).
#[derive(Debug, Clone)]
pub struct BankSignals {
    clock: ClockKey,
    track: TrackId,
    held: Arc<HeldBank>,
}

impl BankSignals {
    /// What the bank's definition says of its signals: widths, names and the scopes they stand in.
    ///
    /// None where the run no longer describes the track.
    pub fn def(&self) -> Option<&LevelsDefOwned> {
        match &self.held.run.chain_of(self.track).described().track_by_id(self.track)?.kind {
            TrackKindOwned::Levels(def) => Some(def),
            _ => None,
        }
    }

    /// How far before its tick a change of any signal may have happened, as the bank's definition says.
    ///
    /// A change at tick `t` happened in `(t - early, t]`; 0 where the times are exact.
    pub fn early(&self) -> Ticks {
        Ticks(i64::try_from(self.def().map_or(0, |d| d.early)).unwrap_or(i64::MAX))
    }

    /// The first tick the bank holds, as the run held it when opened; None where nothing was measured yet.
    ///
    /// No signal is told of before it. It is where the writer said the bank begins, or later where a memory bound or a
    /// keep rule dropped data from its front. Between it and a signal's first change the signal holds the level it was
    /// first said to have, which [SignalRead::changes] gives; where none was said, that stretch is a gap.
    pub fn first_tick(&self) -> Option<Tick> {
        let bank = &self.held.bank;
        let sealed = bank.chunks().first().map(|c| c.first_tick);
        // where its writer begins may still move until something is known
        let open = || bank.open().filter(|o| o.known_to() > o.start()).map(|o| o.start());
        sealed.or_else(open).map(Tick)
    }

    /// How many signals it has.
    pub fn count(&self) -> Count<BankSignal, u32> {
        Count::new(u32::try_from(self.held.bank.shape().signals().len()).unwrap_or(u32::MAX))
    }

    /// Signal `signal` of the bank; it costs no read.
    pub fn signal(&self, signal: Index<BankSignal, u32>) -> Result<BankSignal, OpenError> {
        let signal = signal.get();
        let of = self.held.bank.shape().signal(signal).ok_or(OpenError::NoSignal { signal })?;
        let width = Count::new(u32::try_from(of.width.wires()).unwrap_or(u32::MAX));
        let info = SignalInfo {
            width,
            alphabet: alphabet_of(of.alphabet),
            clock: self.clock,
            early: self.early(),
        };
        Ok(BankSignal { info, signal, held: Arc::clone(&self.held) })
    }
}

/// What the signals of one series share.
#[derive(Debug)]
struct Held {
    run: Arc<HeldRun>,
    stretches: Stretches,
    /// What a memory bound or a keep rule dropped
    dropped: Vec<TickSpan>,
    is_ended: bool,
}

/// Channels of a series of bits as a signal ([RunSignals::series]).
///
/// It is the series as the run held it when opened. [SignalRead::known_to] is the tick behind the last sample.
#[derive(Debug)]
pub struct SeriesSignal {
    info: SignalInfo,
    track: TrackId,
    channels: Channels,
    /// The channels of the series
    lanes: usize,
    held: Arc<Held>,
}

impl SeriesSignal {
    pub(crate) fn stretches(&self) -> &Stretches {
        &self.held.stretches
    }

    pub(crate) fn channels(&self) -> &Channels {
        &self.channels
    }

    pub(crate) fn lanes(&self) -> usize {
        self.lanes
    }

    pub(crate) fn words(&self) -> usize {
        self.info.words()
    }

    /// The chain that holds the series.
    pub(crate) fn chain(&self) -> &ChainReader<ProjectPieces> {
        self.held.run.chain_of(self.track)
    }

    pub(crate) fn track(&self) -> TrackId {
        self.track
    }

    /// The samples `items` to `f`, as [ChainReader::visit_bits](eventfull_store::ChainReader::visit_bits) gives them.
    pub(crate) fn visit(&self, items: Range<u64>, f: &mut dyn FnMut(BitsPart<'_>) -> ControlFlow<()>) -> Result<(), ReadError> {
        self.held.run.chain_of(self.track).visit_bits(self.track, items, f).map_err(read_error)
    }

    /// Whether samples were dropped at `tick`.
    fn is_dropped(&self, tick: i64) -> bool {
        self.held.dropped.iter().any(|s| s.start().0 <= tick && tick < s.end().0)
    }

    /// Why nothing is known at `tick`, before the first sample held.
    pub(crate) fn cause_before_first(&self, tick: i64) -> GapCause {
        if self.is_dropped(tick) {
            GapCause::Dropped
        } else {
            GapCause::NotStarted
        }
    }

    /// Why samples no chunk holds are missing from `tick` on.
    pub(crate) fn cause_of_missing(&self, tick: i64) -> GapCause {
        if self.is_dropped(tick) { GapCause::Dropped } else { GapCause::Lost }
    }
}

impl SignalRead for SeriesSignal {
    fn info(&self) -> &SignalInfo {
        &self.info
    }

    fn known_to(&self) -> Tick {
        // before the first sample nothing is known, not even that nothing was recorded
        self.stretches().last_tick().map_or(Tick(i64::MIN), |tick| Tick(tick.saturating_add(1)))
    }

    fn is_ended(&self) -> bool {
        self.held.is_ended
    }

    fn changes(&self, range: TickSpan, repeats: Repeats) -> Result<Box<dyn SignalCursor + '_>, ReadError> {
        Ok(Box::new(Steps::new(self, range, repeats, SampleFacts::new(self, range))))
    }

    fn columns(&self, bounds: &[Tick], out: &mut ColumnsBuf) -> Result<(), ReadError> {
        nodes::columns(self, bounds, out)
    }

    fn next_change(&self, after: Tick) -> Result<Edge, ReadError> {
        nodes::next_change(self, after)
    }

    fn prev_change(&self, before: Tick) -> Result<Edge, ReadError> {
        nodes::prev_change(self, before)
    }

    fn picked(&self, wires: &[Index<Wire, u32>]) -> Option<Arc<dyn SignalRead>> {
        let channel = |wire: &Index<Wire, u32>| self.channels.of().get(usize::try_from(wire.get()).ok()?).copied();
        let channels = wires.iter().map(channel).collect::<Option<Vec<_>>>()?;
        Some(Arc::new(Self {
            info: SignalInfo { width: Count::new(u32::try_from(wires.len()).ok()?), ..self.info },
            track: self.track,
            channels: Channels::new(channels, self.lanes),
            lanes: self.lanes,
            held: Arc::clone(&self.held),
        }))
    }
}
