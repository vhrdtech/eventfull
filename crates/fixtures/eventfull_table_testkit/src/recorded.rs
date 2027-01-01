//! A recording as lists, the same however its feed was cut.

use core::fmt;
use core::task::{Context, Poll, Waker};
use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_feed::{EventRef, FeedSample, LevelsBatch, Pump, ReadItems, RunsError, SampleValues, TrackForm, TrackShape, WriteItems};
use eventfull_feed_api::{Gap, HowOwned, Late, RunId};
use eventfull_look::{Shower, find_stored};
use eventfull_reader_api::{Amount, BeginError, JobEnd, RecordingOwned, RecordingSink, RestOwned};
use eventfull_time::Tick;
use wire_weaver::shrink_wrap::prelude::*;
use ww_self::TypeOwned;
use ww_tape::{DescribeOwned, ItemNum, ItemsOwned, Ratio64, SeriesGrid, TrackDefOwned, TrackNum};

use crate::recorded_bank::{RecordedBank, Step};

/// What came of a recording.
#[derive(Debug, Clone, Default)]
pub struct Recorded {
    /// Its tracks that were asked for.
    pub tracks: BTreeMap<TrackNum, RecordedTrack>,
}

/// What came of a track.
#[derive(Debug, Clone, Default)]
pub struct RecordedTrack {
    /// How it was defined.
    pub definition: Option<TrackDefOwned>,
    /// The samples of a series, cut only where the time or the numbering jumps.
    pub samples: Vec<Stretch>,
    /// The items of an events track.
    pub items: Vec<RecordedItem>,
    /// What the signals of a bank did. Each change counts as an item.
    pub bank: RecordedBank,
    /// What is lost: the number of the first one, and how many. Two in a row are one. Of a bank there is none: its signals
    /// say where they are not known.
    pub gaps: Vec<(u64, u64)>,
    /// The number of each item from which other flags hold, and these flags. Without any all are 0.
    pub flags: Vec<(u64, u32)>,
    /// Up to when it is complete, where it goes on after its last item.
    pub until: Option<Tick>,
    /// The number of its items and samples, lost ones included, once it ended.
    pub len: Option<u64>,
    /// The number of what comes next
    next: u64,
    grid: Option<SeriesGrid>,
    form: Option<TrackForm>,
}

/// Samples without a break.
#[derive(Debug, Clone)]
pub struct Stretch {
    /// The number of the first one.
    pub first: u64,
    /// The time of the first one.
    pub at: Tick,
    /// The numbers, the channels interleaved.
    pub values: SampleValues,
    grid: SeriesGrid,
}

/// An item of an events track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedItem {
    /// Its number.
    pub number: u64,
    /// Where it starts.
    pub start: Tick,
    /// Where it ends: its start for an instant.
    pub end: Tick,
    /// Its bytes.
    pub payload: Vec<u8>,
    /// Its relations that keep values.
    pub relations: Vec<u64>,
}

impl Recorded {
    /// All that `source` gives, such as a run that a store reads back.
    ///
    /// # Errors
    ///
    /// The source fails, or gives what does not go with its definitions.
    pub fn of<R: ReadItems<Error: fmt::Debug>>(source: &mut R) -> Result<Self, String> {
        let (mut pump, mut lists) = (Pump::default(), Lists::new(u64::MAX, false));
        // whatever a source waits for goes on by itself or in the next poll
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(ended) = pump.poll(&mut cx, source, &mut lists) {
                return ended.map(|()| lists.recorded).map_err(|error| format!("{error:?}"));
            }
        }
    }

    /// Whether both are the same, bit for bit: another zero or another NaN is another number.
    ///
    /// # Errors
    ///
    /// The first difference, in words.
    pub fn same(&self, other: &Self) -> Result<(), String> {
        let numbers = |recorded: &Self| recorded.tracks.keys().copied().collect::<Vec<_>>();
        if numbers(self) != numbers(other) {
            return Err(format!("other tracks: {:?} and {:?}", numbers(self), numbers(other)));
        }
        for (number, track) in &self.tracks {
            track.same(&other.tracks[number]).map_err(|what| format!("track {}: {what}", number.get()))?;
        }
        Ok(())
    }
}

impl RecordedTrack {
    fn same(&self, other: &Self) -> Result<(), String> {
        if self.definition != other.definition {
            return Err("another definition".to_owned());
        }
        if (self.len, self.until) != (other.len, other.until) {
            return Err(format!("it ends otherwise: {:?} and {:?}", (self.len, self.until), (other.len, other.until)));
        }
        if self.gaps != other.gaps {
            return Err(format!("other gaps: {:?} and {:?}", self.gaps, other.gaps));
        }
        self.bank.same(&other.bank)?;
        if self.flags != other.flags {
            return Err(format!("other flags: {:?} and {:?}", self.flags, other.flags));
        }
        if let Some((a, b)) = self.items.iter().zip(&other.items).find(|(a, b)| a != b) {
            return Err(format!("another item: {a:?} and {b:?}"));
        }
        let places = |track: &Self| track.samples.iter().map(|s| (s.first, s.at, s.values.len())).collect::<Vec<_>>();
        if (self.items.len(), places(self)) != (other.items.len(), places(other)) {
            return Err(format!("other stretches of samples: {:?} and {:?}", places(self), places(other)));
        }
        match self.samples.iter().zip(&other.samples).find(|(a, b)| !same_bits(&a.values, &b.values)) {
            Some((a, _)) => Err(format!("other numbers in the samples from number {}", a.first)),
            None => Ok(()),
        }
    }

    /// The numbers of a sample, and the time between two.
    fn shape(&self) -> Option<(usize, Ratio64)> {
        match &self.form.as_ref()?.shape {
            TrackShape::Series { shape, period } => Some((usize::try_from(shape.lanes()?).ok()?, *period)),
            TrackShape::Events { .. } | TrackShape::Levels(_) => None,
        }
    }

    fn is_bank(&self) -> bool {
        matches!(&self.form, Some(TrackForm { shape: TrackShape::Levels(_), .. }))
    }

    fn flagged(&mut self, flags: u32) {
        if self.flags.last().map_or(0, |last| last.1) != flags {
            self.flags.push((self.next, flags));
        }
    }
}

/// Whether the numbers are the same bit for bit.
fn same_bits(a: &SampleValues, b: &SampleValues) -> bool {
    match (a, b) {
        (SampleValues::F32(a), SampleValues::F32(b)) => a.iter().map(|v| v.to_bits()).eq(b.iter().map(|v| v.to_bits())),
        (SampleValues::F64(a), SampleValues::F64(b)) => a.iter().map(|v| v.to_bits()).eq(b.iter().map(|v| v.to_bits())),
        (a, b) => a == b,
    }
}

/// Fails unless the items of `recorded` are whole items of the types that `said` defines, and the tracks have as many as
/// the file states, or `rest` says why not.
///
/// # Panics
///
/// They have not, with `case`.
pub(crate) fn check_recorded(case: &str, place: u16, said: &RecordingOwned, recorded: &Recorded, rest: &RestOwned) {
    for (number, track) in &recorded.tracks {
        let found = said.tracks.iter().find(|found| found.def.number == *number);
        let found = found.unwrap_or_else(|| panic!("{case}: track {number:?} was not said"));
        assert_eq!(track.definition.as_ref(), Some(&found.def), "{case}: another definition than was said");
        let len = track.len.unwrap_or_else(|| panic!("{case}: track {number:?} has no end"));
        let is_short = rest.short.iter().any(|short| (short.recording, short.track) == (place, *number));
        if let Some(Amount::Stated(stated)) = found.amount {
            assert!(
                len == stated || (is_short && len < stated),
                "{case}: track {number:?} has {len} items, and the file states {stated}"
            );
        }
        let ItemsOwned::ShrinkWrap(ty) = &found.def.items else { continue };
        assert!(
            ty.wire.is_some_and(|wire| wire.line.0 > 0),
            "{case}: no project keeps items of {}, whose crate has the wire version {:?}: set `w1.0` or later",
            ty.path,
            ty.wire
        );
        let bundle = said.bundles.iter().find(|bundle| bundle.hash == ty.bundle);
        let bundle = bundle.unwrap_or_else(|| panic!("{case}: no bundle defines the items of track {number:?}"));
        let bundle = ww_self::snapshot::decode(&bundle.bytes).unwrap_or_else(|e| panic!("{case}: a bundle does not read: {e}"));
        let index = find_stored(&bundle, &ty.krate, &ty.path);
        let index = index.unwrap_or_else(|| panic!("{case}: its bundle does not define {}", ty.path));
        let shower = Shower::new(Arc::new(bundle), TypeOwned::OutOfLine { type_idx: UNib32(index) }, None);
        let shower = shower.unwrap_or_else(|e| panic!("{case}: the type {} does not read: {e}", ty.path));
        for item in &track.items {
            let read = shower.check(&item.payload);
            read.unwrap_or_else(|e| panic!("{case}: item {} of track {number:?} is no {}: {e}", item.number, ty.path));
        }
    }
}

/// What a [Recorder] does with a job.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Refuses {
    /// It takes no recording from this one on, counted from 0.
    pub recording: Option<usize>,
    /// It takes no items.
    pub items: bool,
}

/// Takes recordings into lists.
#[derive(Debug, Default)]
pub(crate) struct Recorder {
    pub refuses: Refuses,
    /// The bytes it takes, over all recordings
    pub bytes_max: u64,
    pub begun: usize,
    pub recordings: Vec<(HowOwned, Recorded)>,
    /// How the job was closed, each time that it was
    pub closed: Vec<&'static str>,
}

/// The lists of a recording that is being written.
#[derive(Debug)]
pub(crate) struct Lists {
    recorded: Recorded,
    refuses: bool,
    left: u64,
}

/// Why lists take no more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Full {
    /// The test wants it so.
    Refuses,
    /// A damaged length fills the memory.
    Memory,
    /// What no feed of a file brings.
    Unfit,
}

impl fmt::Display for Full {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Refuses => "the test takes no items",
            Self::Memory => "the recording fills the memory",
            Self::Unfit => "a recording has what does not go with its definition",
        })
    }
}

impl core::error::Error for Full {}

impl RecordingSink for Recorder {
    type Writer = Lists;

    fn begin(&mut self, _: &RecordingOwned, _: &[TrackNum]) -> Result<(RunId, Lists), BeginError> {
        if self.refuses.recording.is_some_and(|first| self.begun >= first) {
            return Err(BeginError::Refused { reason: REFUSED.to_owned() });
        }
        self.begun += 1;
        let run = RunId { record: [1; 16], nonce: self.begun as u64 };
        Ok((run, Lists::new(self.bytes_max, self.refuses.items)))
    }

    fn end(&mut self, writer: Lists, how: &HowOwned) -> Result<(), RunsError> {
        self.bytes_max = writer.left;
        self.recordings.push((how.clone(), writer.recorded));
        Ok(())
    }

    fn close(&mut self, over: JobEnd<'_>) -> Result<(), RunsError> {
        self.closed.push(match over {
            JobEnd::Done(_) => "done",
            JobEnd::Cancelled => "cancelled",
            JobEnd::Refused(_) => "refused",
            JobEnd::Faulty(_) => "faulty",
            JobEnd::Failed(_) => "failed",
        });
        Ok(())
    }
}

/// The sentence of a [Recorder] that refuses.
pub(crate) const REFUSED: &str = "The test takes no more recordings.";

impl Lists {
    fn new(bytes_max: u64, refuses: bool) -> Self {
        Self { recorded: Recorded::default(), refuses, left: bytes_max }
    }

    /// The track, with room for so many bytes more.
    fn track(&mut self, number: TrackNum, bytes: usize) -> Result<&mut RecordedTrack, Full> {
        if self.refuses {
            return Err(Full::Refuses);
        }
        self.left = self.left.checked_sub(bytes as u64).ok_or(Full::Memory)?;
        self.recorded.tracks.get_mut(&number).ok_or(Full::Unfit)
    }
}

impl WriteItems for Lists {
    type Error = Full;

    fn poll_room(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Full>> {
        Poll::Ready(Ok(()))
    }

    fn define(&mut self, definition: &DescribeOwned) -> Result<(), Full> {
        if let DescribeOwned::Track(def) = definition {
            let track = self.recorded.tracks.entry(def.number).or_default();
            track.definition = Some(def.clone());
            track.form = definition.to_ww_bytes_owned().ok().and_then(|record| TrackForm::read(&record).ok());
        }
        Ok(())
    }

    fn restart(&mut self, _: TrackNum) -> Result<(), Full> {
        Err(Full::Unfit)
    }

    fn begin_track(&mut self, _: TrackNum, first_item: ItemNum) -> Result<ItemNum, Full> {
        Ok(first_item)
    }

    fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), Full> {
        let track = self.track(track, item.payload.len() + size_of::<RecordedItem>())?;
        track.flagged(item.flags);
        track.items.push(RecordedItem {
            number: track.next,
            start: item.start,
            end: item.end,
            payload: item.payload.to_vec(),
            relations: item.relations.to_vec(),
        });
        track.next += 1;
        track.until = None;
        Ok(())
    }

    fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), Full> {
        self.track(track, 0)?.grid = Some(grid);
        Ok(())
    }

    fn push_flagged<T: FeedSample>(&mut self, track: TrackNum, values: &[T], flags: u32) -> Result<(), Full> {
        let track = self.track(track, size_of_val(values))?;
        let (Some(grid), Some((numbers, period))) = (track.grid, track.shape()) else {
            return Err(Full::Unfit);
        };
        let count = values.len().checked_div(numbers).ok_or(Full::Unfit)? as u64;
        let next = track.next;
        let tick = |grid: SeriesGrid| grid.tick(period, ItemNum::new(next)).map(Tick);
        let at = tick(grid).ok_or(Full::Unfit)?;
        track.flagged(flags);
        let goes_on = |last: &Stretch| last.first + (last.values.len() / numbers) as u64 == next && tick(last.grid) == Some(at);
        let last = track.samples.last_mut().filter(|last| goes_on(last));
        match last.and_then(|last| T::of_mut(&mut last.values)) {
            Some(all) => all.extend_from_slice(values),
            None => track.samples.push(Stretch { first: track.next, at, values: T::wrap(values.to_vec()), grid }),
        }
        track.next += count;
        track.until = None;
        Ok(())
    }

    fn push_levels(&mut self, batch: &LevelsBatch) -> Result<(), Full> {
        let bytes = batch.size().saturating_add(batch.len().saturating_mul(size_of::<Step>()));
        let track = self.track(batch.track, bytes)?;
        if !track.is_bank() || !track.bank.push(batch) {
            return Err(Full::Unfit);
        }
        track.next += batch.len() as u64;
        Ok(())
    }

    fn gap(&mut self, gap: Gap) -> Result<(), Full> {
        let track = self.track(gap.track, size_of::<Gap>())?;
        if track.is_bank() {
            track.bank.lose(gap.cause);
            return Ok(());
        }
        let first = gap.first_item.get();
        match track.gaps.last_mut().filter(|(from, items)| from + items == first) {
            Some((_, items)) => *items += gap.items,
            None => track.gaps.push((first, gap.items)),
        }
        track.next = first.checked_add(gap.items).ok_or(Full::Unfit)?;
        Ok(())
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), Full> {
        let track = self.track(track, 0)?;
        if track.is_bank() {
            track.bank.hold(until);
        } else {
            track.until = Some(until);
        }
        Ok(())
    }

    fn late(&mut self, _: Late) -> Result<(), Full> {
        Err(Full::Unfit)
    }

    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), Full> {
        let track = self.track(track, 0)?;
        track.len = (*how == HowOwned::Finished).then_some(track.next);
        Ok(())
    }
}
