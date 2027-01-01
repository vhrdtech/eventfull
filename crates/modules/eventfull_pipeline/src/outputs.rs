//! What a pipeline puts out.

use std::fmt::Display;
use std::sync::Arc;

use eventfull_feed::{EventItems, FeedSample, SampleValues};
use eventfull_feed_api::GapCause;
use eventfull_look::{FLAG_ERROR, FLAG_WARNING, Severity, Shower, find_stored};
use eventfull_pipeline_api::{GivesOwned, Lost, OutputPortOwned, PlanOwned, TRACKS_OUT_MAX};
use eventfull_signal::Levels;
use eventfull_time::Tick;
use shrink_wrap::UNib32;
use ww_self::TypeOwned;
use ww_tape::{
    ClockMapOwned, ClockNum, DescribeOwned, DimensionOwned, ItemNum, ItemsOwned, Magnitude, Ratio64, SeriesGrid, TrackDefOwned,
    TrackKindOwned, TrackNum,
};

use crate::control::Control;
use crate::plan::{definition, events, shape_of};
use crate::signals_out::{BankMisuse, BankOut, BankPiece};
use crate::{Error, Info, Item, Port, Result, When, failed};

/// The most bytes one batch puts out. More ends the work.
pub const OUTPUT_BYTES_MAX: usize = 64 << 20;

/// A further track of an output, made by [Outputs::track].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutTrack(usize);

/// Where an item goes: a [Port], for its first track, or an [OutTrack].
pub trait Target: Copy {
    /// The place of the track among those of `outputs`; none for one that is not there.
    #[doc(hidden)]
    fn track(self, outputs: &Outputs) -> Option<usize>;
}

impl Target for Port {
    fn track(self, outputs: &Outputs) -> Option<usize> {
        outputs.tracks.iter().position(|track| track.output == self)
    }
}

impl Target for OutTrack {
    fn track(self, outputs: &Outputs) -> Option<usize> {
        (self.0 < outputs.tracks.len()).then_some(self.0)
    }
}

/// Takes what a pipeline puts out. It never waits: what one batch puts is kept until the batch is over.
#[derive(Debug)]
pub struct Outputs {
    info: Info,
    /// The clock of the tracks that are made while it runs
    clock: ClockNum,
    on: Vec<bool>,
    rules: Rules,
    pub(crate) tracks: Vec<OutputTrack>,
    control: Control,
    /// The clocks of a source and the maps between them, for the writer
    pub(crate) definitions: Vec<DescribeOwned>,
    clocks: Vec<ClockNum>,
    /// It has no inputs: what comes too late is counted, and the rest is put out also after a stop
    pub(crate) is_source: bool,
    /// What a source lost: the items that were counted, and the times they were not
    lost: (u64, u64),
    /// The bytes put in this batch
    bytes: usize,
    /// The items in work are older than some before them, so what comes of them may be too late
    pub(crate) out_of_order: bool,
}

/// How bad the items of each output are, by the rules of its look. None for an output without such rules, whose items are
/// never read for it.
#[derive(Debug)]
pub(crate) struct Rules(Vec<Option<Shower>>);

impl Rules {
    /// The rules of the outputs of `info`.
    ///
    /// # Errors
    ///
    /// The type of such an output is not in the definitions of the module, or its look cannot be used.
    pub(crate) fn of(info: &Info) -> Result<Self> {
        let showers: Result<_> = info.info.outputs.iter().map(|port| Self::of_port(info, port)).collect();
        showers.map(Self)
    }

    fn of_port(info: &Info, port: &OutputPortOwned) -> Result<Option<Shower>> {
        let (GivesOwned::Events(ty), Some(look)) = (&port.gives, &port.look) else {
            return Ok(None);
        };
        if look.severities.is_empty() {
            return Ok(None);
        }
        let faulty =
            |why: &dyn Display| failed(format!("The module is faulty: nobody can tell which items of `{}` are errors: {why}.", port.name));
        let bundle = info.bundles.iter().find(|bundle| bundle.hash == ty.bundle);
        let bundle = bundle.ok_or_else(|| faulty(&"their type has no definition"))?;
        let bundle = ww_self::snapshot::decode(&bundle.bytes).map_err(|e| faulty(&e))?;
        let index = find_stored(&bundle, &ty.krate, &ty.path).ok_or_else(|| faulty(&"the definitions lack their type"))?;
        let ty = TypeOwned::OutOfLine { type_idx: UNib32(index) };
        Shower::new(Arc::new(bundle), ty, Some(look.clone())).map(Some).map_err(|e| faulty(&e))
    }

    /// The flags of the item `payload` of `output`. None are set where the bytes are no item of the type.
    fn flags(&self, output: Port, payload: &[u8]) -> u32 {
        let Some(Some(shower)) = self.0.get(output.index()) else {
            return 0;
        };
        match shower.severity(payload) {
            Ok(Severity::Error) => FLAG_ERROR,
            Ok(Severity::Warning) => FLAG_WARNING,
            Ok(Severity::Normal | Severity::Unknown(_)) | Err(_) => 0,
        }
    }
}

/// A track that comes out.
#[derive(Debug)]
pub(crate) struct OutputTrack {
    pub output: Port,
    pub def: TrackDefOwned,
    /// The writer knows it
    pub defined: bool,
    /// What was put and not yet written
    pub pieces: Vec<Piece>,
    /// Up to where it is complete, as the writer was told
    pub until: Option<Tick>,
    /// The items that came too late, and how many of them the writer was told of
    pub late: (u64, u64),
    next_item: u64,
    /// The numbers that losses took
    lost: u64,
    /// Up to where the source said that it is complete
    pub(crate) reached: Option<Tick>,
    last_start: Option<Tick>,
    /// The earliest item still to come
    hold: Option<Tick>,
    /// The time grid of its samples; none before the first and after a gap
    grid: Option<SeriesGrid>,
    /// The grid of its last sample
    last_grid: Option<SeriesGrid>,
    /// Of a bank of digital signals
    bank: Option<BankOut>,
}

/// A part of what a track is to be written.
#[derive(Debug)]
pub(crate) enum Piece {
    Events(EventItems),
    Grid(SeriesGrid),
    Samples(SampleValues),
    Bank(BankPiece),
    /// Items that the source lost here
    Lost(GapCause, u64),
}

impl Outputs {
    pub(crate) fn new((info, rules): (Info, Rules), plan: PlanOwned, clock: ClockNum, on: Vec<bool>, control: Control) -> Self {
        let is_source = info.info.source.is_some();
        let clocks = plan.clocks.iter().map(|clock| clock.number).collect();
        let definitions = plan.clocks.into_iter().map(DescribeOwned::Clock).collect();
        let tracks = plan.tracks.into_iter().map(|planned| OutputTrack::new(Port(planned.output), planned.def));
        Self {
            info,
            clock,
            on,
            rules,
            tracks: tracks.collect(),
            control,
            definitions,
            clocks,
            is_source,
            lost: (0, 0),
            bytes: 0,
            out_of_order: is_source,
        }
    }

    /// Puts out an item: at a tick or over `start..end`, in ticks of the output's clock. An end before the start is moved
    /// to the start. An item of an output that is off is dropped. One that the look of the output calls an error or a warning
    /// is written with the flag of it, so that a lane shows it.
    ///
    /// # Errors
    ///
    /// The items of a track start in order, and none before the time the output was already complete up to:
    /// [hold](Self::hold) keeps that back. Also after the job was told to stop.
    pub fn put<T: Item>(&mut self, target: impl Target, when: impl Into<When>, item: &T) -> Result<()> {
        let index = self.target(target)?;
        let ty = T::ty();
        let named = self
            .track_mut(index)?
            .item_type()
            .is_some_and(|named| named.path.ends_with(ty.name) && named.bundle == ty.hash);
        if !named {
            return Err(failed(format!("The module is faulty: it puts a {} into another output.", ty.name)));
        }
        let payload = item.to_ww_bytes_owned().map_err(|e| failed(format!("A {} cannot be written: {e:?}.", ty.name)))?;
        self.push(index, when.into(), &payload)
    }

    /// Puts out an item as the bytes of the output's type, for a pipeline that knows its types only while it runs. As
    /// [put](Self::put) otherwise.
    ///
    /// # Errors
    ///
    /// As [put](Self::put). The bytes are not checked: those that are no item of the type are written, never as an error.
    pub fn put_bytes(&mut self, target: impl Target, when: impl Into<When>, payload: &[u8]) -> Result<()> {
        let index = self.target(target)?;
        self.push(index, when.into(), payload)
    }

    /// Puts out samples, the channels interleaved. `at` is the time of the first of them: that of the first call after the
    /// start or a gap sets the time grid, and the others must lie on it.
    ///
    /// # Errors
    ///
    /// The samples are of another type than planned, are no whole samples, or do not follow those before. Also after the
    /// job was told to stop.
    pub fn samples<T: FeedSample>(&mut self, target: impl Target, at: Tick, values: &[T]) -> Result<()> {
        let index = self.target(target)?;
        if values.is_empty() || !self.is_wanted(index) {
            return Ok(());
        }
        self.count(size_of_val(values))?;
        let track = self.track_mut(index)?;
        let (period, lanes) = track.samples_of(T::SCALAR)?;
        if !values.len().is_multiple_of(lanes) {
            return Err(failed("The module is faulty: it puts a part of a sample."));
        }
        match track.grid {
            None => track.begin_grid(at, Magnitude::ONE)?,
            Some(grid) => {
                let expected = grid.tick(period, ItemNum::new(track.next_item)).map(Tick);
                // a time worked out from the input may be one tick off by rounding
                if expected.is_none_or(|expected| expected.0.abs_diff(at.0) > 1) {
                    let expected = expected.map_or(i64::MAX, |tick| tick.0);
                    return Err(failed(format!(
                        "The module is faulty: its samples `{}` go on at tick {} where {expected} follows.",
                        track.def.label, at.0
                    )));
                }
            }
        }
        let count = u64::try_from(values.len().checked_div(lanes).unwrap_or(0)).unwrap_or(u64::MAX);
        track.next_item = track.next_item.saturating_add(count);
        if let Some(Piece::Samples(last)) = track.pieces.last_mut()
            && let Some(last) = T::of_mut(last)
        {
            last.extend_from_slice(values);
        } else {
            track.pieces.push(Piece::Samples(T::wrap(values.to_vec())));
        }
        Ok(())
    }

    /// Puts out one sample of a track with one channel, as [samples](Self::samples) does.
    ///
    /// # Errors
    ///
    /// As [samples](Self::samples).
    pub fn sample<T: FeedSample>(&mut self, target: impl Target, at: Tick, value: T) -> Result<()> {
        self.samples(target, at, &[value])
    }

    /// Begins a new stretch of samples at `at`, where a stored number is worth `scale` of the unit. Without it a number is
    /// worth 1, and a stretch begins with the first sample after a gap of an input.
    ///
    /// # Errors
    ///
    /// The output has no samples, or the stretch begins before the last sample.
    pub fn start_samples(&mut self, target: impl Target, at: Tick, scale: Magnitude) -> Result<()> {
        let index = self.target(target)?;
        if self.is_wanted(index) {
            self.track_mut(index)?.begin_grid(at, scale)
        } else {
            Ok(())
        }
    }

    /// The level of signal `signal` of a bank is `level` from `at` on. Before the first change, and after a gap of an input,
    /// nobody knows it. The level that it has already is no change. Of an output that is off the level is kept, not told.
    ///
    /// # Errors
    ///
    /// The changes of a signal come in order, those of a [source](crate::Source) in order over all signals, and none before
    /// the time the output was already complete up to: [hold](Self::hold) keeps that back. Also where the output is no bank,
    /// has no such signal, or `level` is none of it, and after the job was told to stop.
    pub fn change(&mut self, target: impl Target, signal: u32, at: Tick, level: Levels<'_>) -> Result<()> {
        // a plane of each kind at most, and the tick
        let words = level.value.len().saturating_mul(4).saturating_add(1);
        self.signal(target, (signal, at), words, |bank| bank.change(signal, at, level))
    }

    /// Nobody knows the level of signal `signal` of a bank from `at` on, until the next [change](Self::change) of it.
    ///
    /// # Errors
    ///
    /// As [change](Self::change).
    pub fn lose(&mut self, target: impl Target, signal: u32, at: Tick, cause: eventfull_signal::GapCause) -> Result<()> {
        self.signal(target, (signal, at), 2, |bank| bank.lose(signal, at, cause))
    }

    /// Puts something that a signal does at a tick, `words` long, into a bank.
    fn signal(
        &mut self,
        target: impl Target,
        (signal, at): (u32, Tick),
        words: usize,
        put: impl FnOnce(&mut BankOut) -> core::result::Result<bool, BankMisuse>,
    ) -> Result<()> {
        let index = self.target(target)?;
        self.count(words.saturating_mul(size_of::<u64>()))?;
        let (out_of_order, is_source) = (self.out_of_order, self.is_source);
        let track = self.track_mut(index)?;
        if track.hold.is_some_and(|hold| at >= hold) {
            track.hold = None;
        }
        let Some(bank) = &mut track.bank else {
            return Err(failed("The module is faulty: it puts digital signals into an output of another kind."));
        };
        let earliest = track.until.max(bank.last((!is_source).then_some(signal)));
        if let Some(earliest) = earliest.filter(|earliest| at < *earliest) {
            if out_of_order {
                track.late.0 = track.late.0.saturating_add(1);
                return Ok(());
            }
            return Err(failed(format!(
                "The module is faulty: signal {signal} of `{}` changes at tick {}, after it was complete up to {}. \
                 `Outputs::hold` says that a change is still to come.",
                track.def.label, at.0, earliest.0
            )));
        }
        if put(bank).map_err(|misuse| failed(format!("The module is faulty: {misuse}.")))? {
            track.last_start = track.last_start.max(Some(at));
        }
        Ok(())
    }

    /// Makes a further track of `output`, told apart by `name` = `value`: `address` = `0x68`. The same again gives the
    /// same track. The output was planned with [Planning::opens](crate::Planning::opens).
    ///
    /// # Errors
    ///
    /// It is no output of items, or there are more than [TRACKS_OUT_MAX] tracks.
    pub fn track(&mut self, output: Port, name: &str, value: &str) -> Result<OutTrack> {
        let dimensions = vec![DimensionOwned { name: name.to_owned(), value: value.to_owned() }];
        let same = |track: &OutputTrack| track.output == output && track.def.dimensions == dimensions;
        if let Some(index) = self.tracks.iter().position(same) {
            return Ok(OutTrack(index));
        }
        let port = self.info.info.outputs.get(output.index()).ok_or(Error::Output(output.0))?;
        let GivesOwned::Events(ty) = &port.gives else {
            return Err(failed("The module is faulty: only an output of items has further tracks."));
        };
        if self.tracks.len() >= TRACKS_OUT_MAX {
            return Err(failed(format!("It would make more than {TRACKS_OUT_MAX} tracks.")));
        }
        let items = ItemsOwned::ShrinkWrap(ty.clone());
        let mut def = definition(&self.info, output, self.clock, dimensions, items, events(port.look.as_ref()))?;
        let number = self.tracks.iter().map(|track| track.def.number.get()).max().unwrap_or(0);
        def.number = TrackNum::new(number.saturating_add(1));
        self.tracks.push(OutputTrack::new(output, def));
        Ok(OutTrack(self.tracks.len().saturating_sub(1)))
    }

    /// Says that an item from `from` on is still to come, so the output is not complete after it. It holds until an item at
    /// or after `from` is put, or until it is said again.
    ///
    /// # Errors
    ///
    /// There is no such track.
    pub fn hold(&mut self, target: impl Target, from: Tick) -> Result<()> {
        let index = self.target(target)?;
        self.track_mut(index)?.hold = Some(from);
        Ok(())
    }

    /// Takes a [hold](Self::hold) back: the item does not come.
    ///
    /// # Errors
    ///
    /// There is no such track.
    pub fn release(&mut self, target: impl Target) -> Result<()> {
        let index = self.target(target)?;
        self.track_mut(index)?.hold = None;
        Ok(())
    }

    /// The source lost `items` here, None where nobody knows how many: a gap in this output and a number in the status. For
    /// an output that is off it is only counted.
    ///
    /// # Errors
    ///
    /// There is no such track, or it is no source. So many that the items would have no numbers left.
    pub fn lost(&mut self, target: impl Target, items: Option<u64>) -> Result<()> {
        let index = self.target(target)?;
        if !self.is_source {
            return Err(failed("The module is faulty: only a source loses items of its own."));
        }
        let (cause, count) = match items {
            Some(0) => return Ok(()),
            Some(items) => (GapCause::SourceLost, items),
            None => (GapCause::SourceLostUncounted, 1),
        };
        let track = self.track_mut(index)?;
        if track.bank.is_some() {
            let until = track.passed();
            track.break_bank(until, cause);
            self.count_lost(items, count);
            return Ok(());
        }
        let taken = track.lost.checked_add(count);
        let next = taken.and_then(|taken| taken.checked_add(track.next_item)).filter(|next| *next < u64::MAX);
        let (Some(taken), Some(_)) = (taken, next) else {
            return Err(failed(format!("The source says that it lost {count} items, more than can be counted.")));
        };
        let is_on = self.is_wanted(index);
        if is_on {
            let track = self.track_mut(index)?;
            track.lost = taken;
            // the samples after it are a new stretch
            track.grid = None;
            match track.pieces.last_mut() {
                Some(Piece::Lost(same, before)) if *same == cause => *before = before.saturating_add(count),
                _ => track.pieces.push(Piece::Lost(cause, count)),
            }
        }
        self.count_lost(items, count);
        Ok(())
    }

    /// Counts what a source lost: `items` of it, or `count` times that nobody knows.
    fn count_lost(&mut self, items: Option<u64>, count: u64) {
        let sum = if items.is_some() { &mut self.lost.0 } else { &mut self.lost.1 };
        *sum = sum.saturating_add(count);
        let (items, uncounted) = self.lost;
        self.control.tell(None, |status| status.lost = Lost { items, uncounted });
    }

    /// Says that nothing of this output follows that starts before `until`: a source says it also while nothing happens, so
    /// that what waits for it goes on. Of a pipeline with inputs they say it.
    ///
    /// # Errors
    ///
    /// There is no such track, or it is no source.
    pub fn reached(&mut self, target: impl Target, until: Tick) -> Result<()> {
        let index = self.target(target)?;
        if !self.is_source {
            return Err(failed("The module is faulty: its inputs say up to where it is complete."));
        }
        let track = self.track_mut(index)?;
        track.reached = track.reached.max(Some(until));
        Ok(())
    }

    /// How two clocks of a source relate. A map between the same two takes the place of the one before.
    ///
    /// # Errors
    ///
    /// A clock that the source did not plan.
    pub fn map(&mut self, map: ClockMapOwned) -> Result<()> {
        if !(self.clocks.contains(&map.from) && self.clocks.contains(&map.to)) {
            return Err(failed("The module is faulty: it relates a clock that it did not plan."));
        }
        self.definitions.push(DescribeOwned::Map(map));
        Ok(())
    }

    /// Whether an output is on. Work for one that is off can be saved.
    pub fn on(&self, output: Port) -> bool {
        self.on.get(output.index()).copied().unwrap_or(false)
    }

    /// Whether the job was told to stop. A batch that takes long asks for it, and returns.
    pub fn stopped(&self) -> bool {
        self.control.is_stopped()
    }

    pub(crate) fn switch(&mut self, on: Vec<bool>) {
        for (output, on) in (0..).map(Port).zip(&on) {
            if !on {
                // what follows after it was off is a new stretch
                self.tracks.iter_mut().filter(|track| track.output == output).for_each(|track| track.grid = None);
            }
        }
        self.on = on;
    }

    /// A gap of an input: samples begin a new stretch after it.
    pub(crate) fn break_samples(&mut self) {
        self.tracks.iter_mut().for_each(|track| track.grid = None);
    }

    /// A gap of an input, or its end, at which an output on `clock` is complete up to `until`: nothing is known of a bank
    /// after it until the pipeline says it again.
    pub(crate) fn break_banks(&mut self, until: impl Fn(ClockNum) -> Option<Tick>, cause: GapCause) {
        for index in 0..self.tracks.len() {
            let is_on = self.is_wanted(index);
            let Some(track) = self.tracks.get_mut(index).filter(|track| track.bank.is_some()) else {
                continue;
            };
            let until = until(track.def.clock);
            if is_on {
                track.break_bank(until, cause);
            } else {
                track.pass_bank(until);
            }
        }
    }

    /// Takes from each bank what it does up to where it is complete: `until` says it of a track. At the `end` all of it.
    pub(crate) fn take_banks(&mut self, until: impl Fn(&OutputTrack) -> Option<Tick>, end: bool) {
        for index in 0..self.tracks.len() {
            let is_on = self.is_wanted(index);
            let Some(track) = self.tracks.get_mut(index).filter(|track| track.bank.is_some()) else {
                continue;
            };
            let until = until(track);
            if !is_on {
                track.pass_bank(until);
                continue;
            }
            let Some(bank) = &mut track.bank else { continue };
            let taken = if end {
                bank.take_all(until)
            } else {
                until.and_then(|until| bank.take(until))
            };
            if end {
                track.until = track.until.max(taken.as_ref().map(|batch| batch.to));
            }
            track.pieces.extend(taken.map(|batch| Piece::Bank(BankPiece::Levels(batch))));
        }
    }

    /// Whether anything waits to be written, beside how far it is complete.
    pub(crate) fn has_news(&self) -> bool {
        self.tracks.iter().any(|track| !track.pieces.is_empty() || track.late.0 != track.late.1)
    }

    /// What was put in this batch goes out now.
    pub(crate) fn flushed(&mut self) {
        self.bytes = 0;
    }

    pub(crate) fn bundle(&self, track: &TrackDefOwned) -> Option<(Vec<u8>, Vec<u8>)> {
        let ItemsOwned::ShrinkWrap(ty) = &track.items else { return None };
        let bundle = self.info.bundles.iter().find(|bundle| bundle.hash == ty.bundle)?;
        Some((bundle.hash.clone(), bundle.bytes.clone()))
    }

    fn target(&self, target: impl Target) -> Result<usize> {
        if self.stopped() && !self.is_source {
            return Err(failed("The job was stopped."));
        }
        target
            .track(self)
            .ok_or_else(|| failed("The module is faulty: it puts into an output without a track."))
    }

    fn track_mut(&mut self, index: usize) -> Result<&mut OutputTrack> {
        self.tracks
            .get_mut(index)
            .ok_or_else(|| failed("The module is faulty: it puts into an output without a track."))
    }

    fn is_wanted(&self, index: usize) -> bool {
        self.tracks.get(index).is_some_and(|track| self.on(track.output))
    }

    fn count(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > OUTPUT_BYTES_MAX {
            return Err(failed(format!("It puts out more than {} MiB at once.", OUTPUT_BYTES_MAX >> 20)));
        }
        Ok(())
    }

    fn push(&mut self, index: usize, when: When, payload: &[u8]) -> Result<()> {
        let wanted = self.is_wanted(index);
        // the times and the length beside it
        self.count(payload.len().saturating_add(32))?;
        let out_of_order = self.out_of_order;
        let track = self.track_mut(index)?;
        if track.item_type().is_none() {
            return Err(failed("The module is faulty: it puts an item into an output of another kind."));
        }
        if track.hold.is_some_and(|hold| when.start >= hold) {
            track.hold = None;
        }
        let earliest = track.until.max(track.last_start);
        if let Some(earliest) = earliest.filter(|earliest| when.start < *earliest) {
            if out_of_order {
                track.late.0 = track.late.0.saturating_add(1);
                return Ok(());
            }
            return Err(failed(format!(
                "The module is faulty: an item of `{}` starts at tick {}, after the output was complete up to {}. \
                 `Outputs::hold` says that an item is still to come.",
                track.def.label, when.start.0, earliest.0
            )));
        }
        if !wanted {
            return Ok(());
        }
        let length = u32::try_from(payload.len()).map_err(failed)?;
        let output = track.output;
        let flags = self.rules.flags(output, payload);
        let track = self.track_mut(index)?;
        track.last_start = Some(when.start);
        track.next_item = track.next_item.saturating_add(1);
        if !matches!(track.pieces.last(), Some(Piece::Events(_))) {
            track.pieces.push(Piece::Events(EventItems::default()));
        }
        if let Some(Piece::Events(items)) = track.pieces.last_mut() {
            items.starts.push(when.start.0);
            items.ends.push(when.end.0.max(when.start.0));
            items.flags.push(flags);
            items.lengths.push(length);
            items.payload.extend_from_slice(payload);
        }
        Ok(())
    }
}

impl OutputTrack {
    fn new(output: Port, def: TrackDefOwned) -> Self {
        // the plan was checked: what is a bank has signals that make one
        let bank = shape_of(&def).ok().flatten().map(|shape| BankOut::new(def.number, shape));
        Self {
            bank,
            output,
            def,
            defined: false,
            pieces: Vec::new(),
            until: None,
            late: (0, 0),
            next_item: 0,
            lost: 0,
            reached: None,
            last_start: None,
            hold: None,
            grid: None,
            last_grid: None,
        }
    }

    /// Takes all that its bank does up to `until`, and says that nothing is known after it.
    fn break_bank(&mut self, until: Option<Tick>, cause: GapCause) {
        let Some(bank) = &mut self.bank else { return };
        for piece in bank.stop(until, cause).into_iter().flatten() {
            if let BankPiece::Levels(batch) = &piece {
                self.until = self.until.max(Some(batch.to));
            }
            self.pieces.push(Piece::Bank(piece));
        }
    }

    /// Leaves out what its bank does up to `until`: the output is off.
    fn pass_bank(&mut self, until: Option<Tick>) {
        let Some((bank, until)) = self.bank.as_mut().zip(until) else {
            return;
        };
        if bank.pass(until) {
            self.pieces.push(Piece::Bank(BankPiece::Gap(GapCause::NotRecorded)));
        }
    }

    fn item_type(&self) -> Option<&ww_tape::TypeRefOwned> {
        match &self.def.items {
            ItemsOwned::ShrinkWrap(ty) => Some(ty),
            _ => None,
        }
    }

    /// The period, and the numbers of one sample.
    fn samples_of(&self, scalar: ww_tape::samples::Scalar) -> Result<(Ratio64, usize)> {
        let (TrackKindOwned::Series(grid), ItemsOwned::Numbers { element, .. }) = (&self.def.kind, &self.def.items) else {
            return Err(failed("The module is faulty: it puts samples into an output of items."));
        };
        let shape = ww_tape::SampleShape::new(*element, grid.channels.0);
        let lanes = shape.lanes().and_then(|lanes| usize::try_from(lanes).ok()).filter(|lanes| *lanes > 0);
        match (lanes, element.scalar() == scalar) {
            (Some(lanes), true) => Ok((grid.period, lanes)),
            _ => Err(failed(format!("The module is faulty: its samples `{}` are not {scalar:?}.", self.def.label))),
        }
    }

    fn begin_grid(&mut self, at: Tick, scale: Magnitude) -> Result<()> {
        let TrackKindOwned::Series(def) = &self.def.kind else {
            return Err(failed("The module is faulty: it puts samples into an output of items."));
        };
        let last = self.next_item.checked_sub(1).zip(self.last_grid);
        let last = last.and_then(|(last, grid)| grid.tick(def.period, ItemNum::new(last)));
        if last.is_some_and(|last| at.0 < last) {
            return Err(failed(format!("The module is faulty: its samples `{}` go back in time.", self.def.label)));
        }
        let grid = SeriesGrid::start(self.next_item, at.0, scale);
        self.last_grid = Some(grid);
        self.grid = Some(grid);
        self.pieces.push(Piece::Grid(grid));
        Ok(())
    }

    /// Up to where a source is through with it: as it said, or up to its last item, as none before that follows.
    pub(crate) fn passed(&self) -> Option<Tick> {
        self.reached.max(self.last_start)
    }

    /// `inputs`, or the earliest item that is still to come before that.
    pub(crate) fn held(&self, inputs: Tick) -> Tick {
        self.hold.map_or(inputs, |hold| hold.min(inputs))
    }

    /// Up to where it is complete once the inputs are worked off up to `inputs`, where that is news.
    pub(crate) fn complete(&mut self, inputs: Tick) -> Option<Tick> {
        let mut until = self.held(inputs);
        if let TrackKindOwned::Series(def) = &self.def.kind {
            // the next sample lies on the grid; nobody knows where a new grid begins
            let next = self.grid?.tick(def.period, ItemNum::new(self.next_item))?;
            until = until.min(Tick(next));
        }
        if self.until.is_some_and(|before| until <= before) {
            return None;
        }
        self.until = Some(until);
        Some(until)
    }
}
