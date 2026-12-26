//! What a pipeline puts out.

use std::fmt::Display;
use std::ops::Range;
use std::sync::Arc;

use eventfull_feed::{EventItems, FeedSample, SampleValues};
use eventfull_look::{FLAG_ERROR, FLAG_WARNING, Severity, Shower, find_stored};
use eventfull_pipeline_api::{GivesOwned, OutputPortOwned, PlanOwned, TRACKS_OUT_MAX};
use eventfull_time::Tick;
use shrink_wrap::UNib32;
use ww_self::TypeOwned;
use ww_tape::{ClockNum, DimensionOwned, ItemNum, ItemsOwned, Magnitude, Ratio64, SeriesGrid, TrackDefOwned, TrackKindOwned, TrackNum};

use crate::control::Control;
use crate::plan::{definition, events};
use crate::{Error, Info, Item, Port, Result, failed};

/// The most bytes one batch puts out. More ends the work.
pub const OUTPUT_BYTES_MAX: usize = 64 << 20;

/// Where an item lies in time: a tick, or `start..end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct When {
    /// Where it starts.
    pub start: Tick,
    /// Where it ends.
    pub end: Tick,
}

impl From<Tick> for When {
    fn from(at: Tick) -> Self {
        Self { start: at, end: at }
    }
}

impl From<Range<Tick>> for When {
    fn from(range: Range<Tick>) -> Self {
        Self { start: range.start, end: range.end }
    }
}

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
        let faulty = |why: &dyn Display| {
            failed(format!(
                "The module is faulty: nobody can tell which items of `{}` are errors: {why}.",
                port.name
            ))
        };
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
    last_start: Option<Tick>,
    /// The earliest item still to come
    hold: Option<Tick>,
    /// The time grid of its samples; none before the first and after a gap
    grid: Option<SeriesGrid>,
    /// The grid of its last sample
    last_grid: Option<SeriesGrid>,
}

/// A part of what a track is to be written.
#[derive(Debug)]
pub(crate) enum Piece {
    Events(EventItems),
    Grid(SeriesGrid),
    Samples(SampleValues),
}

impl Outputs {
    pub(crate) fn new((info, rules): (Info, Rules), plan: PlanOwned, clock: ClockNum, on: Vec<bool>, control: Control) -> Self {
        let tracks = plan.tracks.into_iter().map(|planned| OutputTrack::new(Port(planned.output), planned.def));
        Self {
            info,
            clock,
            on,
            rules,
            tracks: tracks.collect(),
            control,
            bytes: 0,
            out_of_order: false,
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
        if self.stopped() {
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
            return Err(failed("The module is faulty: it puts an item into an output of samples."));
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
        Self {
            output,
            def,
            defined: false,
            pieces: Vec::new(),
            until: None,
            late: (0, 0),
            next_item: 0,
            last_start: None,
            hold: None,
            grid: None,
            last_grid: None,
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

    /// Up to where it is complete once the inputs are worked off up to `inputs`, where that is news.
    pub(crate) fn complete(&mut self, inputs: Tick) -> Option<Tick> {
        let mut until = self.hold.map_or(inputs, |hold| hold.min(inputs));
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
