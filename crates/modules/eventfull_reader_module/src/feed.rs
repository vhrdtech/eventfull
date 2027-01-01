//! The feed of the recording that is being written.

use std::collections::BTreeMap;
use std::error::Error as _;
use std::sync::Arc;
use std::task::{Context, Poll};

use eventfull_feed::{Carrier, EventItems, FeedWriter, LevelsBatch, SampleValues, TrackForm, TrackShape, WriteError, WriteItems as _};
use eventfull_feed_api::{AttachOwned, EndOwned, Gap, GapCause, HowOwned};
use eventfull_module_kit::{ItemType, Result, failed};
use eventfull_reader_api::{JobCheck, RecordingOwned};
use eventfull_table_api::JobErrorOwned;
use eventfull_time::{Clock, Tick};
use shrink_wrap::prelude::*;
use ww_tape::levels::BankShape;
use ww_tape::{DescribeOwned, ItemNum, ItemsOwned, SeriesGrid, TrackDefOwned, TrackKindOwned, TrackNum};

use crate::job::fault;

/// The bytes written before the feed is asked to send: what is written at once goes in blocks of a good size, also where the
/// author writes a sample at a time.
const SEND_MIN: usize = 256 << 10;
/// How often a feed is polled that has no room although all of it was taken. The other side may take while it is asked.
const POLLS_MAX: u32 = 8;

/// What an author writes for a track.
#[derive(Debug)]
pub(crate) enum Written {
    Samples(SampleValues),
    /// Items, and the type the author has for them.
    Items(Box<EventItems>, Option<Box<ItemType>>),
    /// What the signals of a bank do.
    Levels(Box<LevelsBatch>),
    /// The signals of a bank stay as they are up to there.
    Mark(Tick),
    /// So many are lost. Of a bank: its signals are not known, and the count says nothing.
    Gap(u64),
    /// The next sample is here.
    Start(Tick),
}

/// What a track holds, as far as what is written for it depends on it.
#[derive(Debug, Clone)]
pub(crate) enum Holds {
    /// The numbers of a sample; 1 for a track of items.
    Numbers(usize),
    /// Digital signals.
    Bank(Arc<BankShape>),
}

/// A track that is wanted, as it was found.
#[derive(Debug, Clone)]
pub(crate) struct Track {
    def: TrackDefOwned,
    form: TrackForm,
    /// The number of its next item.
    next: ItemNum,
    /// The time grid of its samples. It goes on over a gap.
    grid: SeriesGrid,
    /// The writer has to be told the grid before the next sample.
    starts: bool,
    /// Nothing came after the last gap.
    in_gap: bool,
}

impl Track {
    pub fn new(def: &TrackDefOwned) -> Result<Self> {
        let number = def.number.get();
        let record = DescribeOwned::Track(def.clone()).to_ww_bytes_owned();
        let record = record.map_err(|e| faulty(&format!("track {number} cannot be written: {e:?}")))?;
        let form = TrackForm::read(&record).map_err(|e| faulty(&e.to_string()))?;
        let scale = match &def.kind {
            TrackKindOwned::Series(grid) => grid.scale,
            _ => ww_tape::Magnitude::ONE,
        };
        Ok(Self {
            def: def.clone(),
            form,
            next: ItemNum::ZERO,
            grid: SeriesGrid::start(0, 0, scale),
            starts: true,
            in_gap: false,
        })
    }

    pub fn holds(&self) -> Holds {
        match &self.form.shape {
            TrackShape::Levels(shape) => Holds::Bank(Arc::clone(shape)),
            TrackShape::Series { .. } | TrackShape::Events { .. } => Holds::Numbers(self.lanes()),
        }
    }

    /// Whether `what` is something that the track takes: changes for a bank, samples or items for any other.
    fn takes(&self, what: &Written) -> Result<()> {
        let is_bank = matches!(self.form.shape, TrackShape::Levels(_));
        let number = self.def.number.get();
        match what {
            Written::Levels(_) | Written::Mark(_) if !is_bank => Err(faulty(&format!("track {number} is no bank of digital signals"))),
            Written::Samples(_) | Written::Items(..) | Written::Start(_) if is_bank => {
                Err(faulty(&format!("track {number} is a bank of digital signals, which has changes only")))
            }
            _ => Ok(()),
        }
    }

    /// The numbers of a sample; 1 for a track of items.
    fn lanes(&self) -> usize {
        match &self.form.shape {
            TrackShape::Series { shape, .. } => shape.lanes().and_then(|lanes| usize::try_from(lanes).ok()).unwrap_or(1),
            TrackShape::Events { .. } | TrackShape::Levels(_) => 1,
        }
    }

    /// The time of the sample `item`. None for an item of an events track, and past the last tick.
    fn tick(&self, item: ItemNum) -> Option<Tick> {
        match self.form.shape {
            TrackShape::Series { period, .. } => self.grid.tick(period, item).map(Tick),
            TrackShape::Events { .. } | TrackShape::Levels(_) => None,
        }
    }

    /// Writes samples, and gives how many. The inner error is the writer's.
    fn push_samples(
        &mut self,
        writer: &mut FeedWriter<Box<dyn Carrier>>,
        values: &SampleValues,
    ) -> Result<core::result::Result<u64, WriteError>> {
        let number = self.def.number;
        if let TrackShape::Series { shape, .. } = &self.form.shape
            && shape.element.scalar() != values.scalar()
        {
            let (given, found) = (values.scalar(), shape.element.scalar());
            return Err(faulty(&format!("track {} holds {found:?} and is given {given:?}", number.get())));
        }
        if self.starts {
            self.starts = false;
            if let Err(e) = writer.start_samples(number, self.grid) {
                return Ok(Err(e));
            }
        }
        let count = values.len().checked_div(self.lanes()).unwrap_or_default() as u64;
        Ok(writer.push_values(number, values).map(|()| count))
    }

    /// Whether `items` can be written: they are of the track's type, if the author has one, and whole.
    fn fits(&self, items: &EventItems, ty: Option<&ItemType>) -> Result<()> {
        let number = self.def.number.get();
        if let Some(ty) = ty
            && !is_of(&self.def.items, ty)
        {
            return Err(faulty(&format!("track {number} is given a {} and holds something else", ty.name)));
        }
        if !items.is_even() {
            return Err(faulty(&format!("the columns of items for track {number} are not of one length")));
        }
        Ok(())
    }

    /// The next sample is at `at`.
    fn start(&mut self, at: Tick) -> Result<()> {
        if matches!(self.form.shape, TrackShape::Events { .. }) {
            return Err(faulty(&format!("track {} has no samples", self.def.number.get())));
        }
        self.grid = SeriesGrid::start(self.next.get(), at.0, self.grid.scale);
        self.starts = true;
        Ok(())
    }
}

/// What the feed waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// More to write.
    Writing,
    /// Room for what is left, after the author finished.
    Finishing,
    /// That the last frame is taken: the app was told its number.
    Finished,
}

/// The recording that is being written, over the carrier of its attach.
pub(crate) struct Feed {
    recording: u16,
    writer: FeedWriter<Box<dyn Carrier>>,
    tracks: BTreeMap<TrackNum, Track>,
    /// The bytes written since the feed was asked to send.
    unsent: usize,
    /// The count of frames that the app was told to take.
    until: Option<u64>,
    stage: Stage,
}

impl Feed {
    /// The feed of the recording at `recording`, which was `said` so, with its definitions written.
    pub fn begin(
        (recording, said): (u16, &RecordingOwned),
        tracks: BTreeMap<TrackNum, Track>,
        request: &AttachOwned,
        carrier: Box<dyn Carrier>,
    ) -> Result<Self> {
        let writer = FeedWriter::new(carrier, &request.limits);
        let mut feed = Self {
            recording,
            writer,
            tracks,
            unsent: 0,
            until: None,
            stage: Stage::Writing,
        };
        let clocks = said.clocks.iter().map(|clock| DescribeOwned::Clock(clock.definition()));
        let bundles = said
            .bundles
            .iter()
            .map(|bundle| DescribeOwned::Bundle { hash: bundle.hash.clone(), bytes: bundle.bytes.clone() });
        let defs: Vec<_> = feed.tracks.values().map(|track| DescribeOwned::Track(track.def.clone())).collect();
        for definition in clocks.chain(bundles).chain(defs) {
            let defined = feed.writer.define(&definition);
            defined.map_err(|e| feed.told(&e))?;
        }
        Ok(feed)
    }

    /// Tells `check` what was defined.
    pub fn defined(&self, said: &RecordingOwned, check: &mut JobCheck) -> Result<()> {
        for found in &said.clocks {
            let clock = Clock::try_from(&found.clock).map_err(|e| faulty(&e.to_string()))?;
            check.clock_defined(found.number, &clock).map_err(fault)?;
        }
        self.tracks.values().try_for_each(|track| check.track_defined(&track.def).map_err(fault))
    }

    /// The sentence for `error`: whose fault it is, and every cause.
    fn told(&self, error: &WriteError) -> JobErrorOwned {
        let mut why = error.to_string();
        let mut cause = error.source();
        while let Some(next) = cause {
            why = format!("{why}: {next}");
            cause = next.source();
        }
        match error {
            WriteError::Broken(_) => failed(format!("The app ended the feed of recording {}: {why}.", self.recording)),
            _ => faulty(&why),
        }
    }

    /// Writes `what` for the track `number`, and tells `check` of it.
    pub fn write(&mut self, number: TrackNum, what: Written, check: &mut JobCheck) -> Result<()> {
        let Some(track) = self.tracks.get_mut(&number) else {
            return Err(faulty(&format!("recording {} has no track {}", self.recording, number.get())));
        };
        track.takes(&what)?;
        let first = track.next;
        let (count, last) = match what {
            Written::Levels(mut batch) => {
                batch.first_item = first;
                let count = batch.len() as u64;
                check.levels(number, first, count, (batch.from, batch.to)).map_err(fault)?;
                track.next = first.checked_add(count).ok_or_else(|| faulty("a track has too many changes"))?;
                self.unsent = self.unsent.saturating_add(batch.size());
                return self.writer.push_levels(&batch).map_err(|e| self.told(&e));
            }
            Written::Mark(until) => return self.writer.mark(number, until).map_err(|e| self.told(&e)),
            Written::Samples(values) => {
                self.unsent = self.unsent.saturating_add(values.len().saturating_mul(size_of::<u64>()));
                let count = track.push_samples(&mut self.writer, &values)?;
                let count = count.map_err(|e| self.told(&e))?;
                // the writer has a time for each sample it took
                let last = count.checked_sub(1).and_then(|last| first.checked_add(last));
                (count, last.and_then(|last| self.tracks.get(&number)?.tick(last)))
            }
            Written::Items(items, ty) => {
                track.fits(&items, ty.as_deref())?;
                self.unsent = self.unsent.saturating_add(items.payload.len()).saturating_add(items.len().saturating_mul(24));
                self.writer.push_items(number, &items).map_err(|e| self.told(&e))?;
                (items.len() as u64, items.starts.last().copied().map(Tick))
            }
            Written::Gap(0) => return Ok(()),
            Written::Gap(items) => {
                // nobody knows how many changes of a bank are lost
                let items = if matches!(track.form.shape, TrackShape::Levels(_)) {
                    0
                } else {
                    items
                };
                let gap = Gap {
                    track: number,
                    first_item: first,
                    items,
                    cause: GapCause::Damaged,
                };
                check.gap(&gap).map_err(fault)?;
                track.next = first.checked_add(items).unwrap_or(first);
                // the grid goes on, and is said again
                (track.starts, track.in_gap) = (true, true);
                return self.writer.gap(gap).map_err(|e| self.told(&e));
            }
            Written::Start(at) => return track.start(at),
        };
        if count > 0
            && let Some(track) = self.tracks.get_mut(&number)
        {
            let last = last.ok_or_else(|| faulty("a sample has no time"))?;
            track.in_gap = false;
            track.next = check_items(check, number, (first, count), last)?;
        }
        Ok(())
    }

    /// Ends each track, and with them the recording.
    pub fn finish(&mut self, check: &mut JobCheck) -> Result<()> {
        for (number, track) in &self.tracks {
            if track.in_gap && matches!(track.form.shape, TrackShape::Series { .. }) {
                // nothing else says how long the lost end was
                let until = track.tick(track.next).unwrap_or(Tick(i64::MAX));
                self.writer.mark(*number, until).map_err(|e| self.told(&e))?;
            }
            let end = EndOwned { track: *number, items: track.next, how: HowOwned::Finished };
            check.track_ended(&end).map_err(fault)?;
            self.writer.end(*number, &HowOwned::Finished).map_err(|e| self.told(&e))?;
        }
        self.stage = Stage::Finishing;
        Ok(())
    }

    /// The place of the recording in the file.
    pub const fn recording(&self) -> u16 {
        self.recording
    }

    /// Whether so much was written that it should go out.
    pub const fn is_due(&self) -> bool {
        self.unsent >= SEND_MIN || matches!(self.stage, Stage::Finishing)
    }

    /// Whether the app has taken all of it.
    pub fn is_over(&self) -> bool {
        self.stage == Stage::Finished && self.until.is_none()
    }

    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Result<()>> {
        self.unsent = 0;
        let polled = if self.stage == Stage::Writing {
            self.writer.poll_room(cx)
        } else {
            self.writer.poll_finish(cx)
        };
        polled.map_err(|e| self.told(&e))
    }

    /// Sends what was written. None where there is room for more, else the count of frames that the app has to take first.
    ///
    /// The last frame is always waited for: the app has to know that the recording is whole.
    pub fn send(&mut self, check: &mut JobCheck) -> Result<Option<u64>> {
        // nothing to wake: the app's next call polls again
        let mut cx = Context::from_waker(std::task::Waker::noop());
        for _ in 0..POLLS_MAX {
            let polled = self.poll(&mut cx)?;
            let (sent, taken) = (self.writer.sent(), self.writer.taken());
            let until = if self.stage != Stage::Writing && self.writer.has_finished() {
                self.stage = Stage::Finished;
                sent
            } else if polled.is_ready() {
                return Ok(None);
            } else {
                // the middle of what is on the way: the app calls again before it has nothing left to take
                match sent.saturating_sub(taken) {
                    0 => continue,
                    on_the_way => taken.saturating_add(on_the_way.div_ceil(2)),
                }
            };
            check.frames(taken).map_err(fault)?;
            self.until = Some(until);
            return Ok(Some(until));
        }
        Err(failed(format!("The app takes nothing more of recording {}.", self.recording)))
    }

    /// Waits until the count of frames that the app was told of has arrived, and tells `check`. The count comes by another way
    /// than the call that follows it, so it may be late.
    pub fn poll_taken(&mut self, cx: &mut Context<'_>, check: &mut JobCheck) -> Poll<Result<()>> {
        let Some(until) = self.until else { return Poll::Ready(Ok(())) };
        // it also sends on, and keeps the waker for the count
        let polled = self.poll(cx);
        let taken = self.writer.taken();
        if taken < until {
            // ready: the feed goes on, and only the count is missing
            return if let Poll::Ready(Err(e)) = polled {
                Poll::Ready(Err(e))
            } else {
                Poll::Pending
            };
        }
        self.until = None;
        check.frames(taken)?;
        if self.stage == Stage::Finished {
            check.ended(self.recording, true).map_err(fault)?;
        }
        Poll::Ready(Ok(()))
    }

    /// Tells `check` how many frames the app has taken by now.
    pub fn count(&self, check: &mut JobCheck) -> Result<()> {
        Ok(check.frames(self.writer.taken())?)
    }
}

impl core::fmt::Debug for Feed {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Feed")
            .field("recording", &self.recording)
            .field("stage", &self.stage)
            .finish_non_exhaustive()
    }
}

/// Counts `count` items of a track from `first` on, and gives the number of the next.
fn check_items(check: &mut JobCheck, track: TrackNum, (first, count): (ItemNum, u64), last: Tick) -> Result<ItemNum> {
    check.items(track, first, count, last).map_err(fault)?;
    first.checked_add(count).ok_or_else(|| faulty("a track has too many items"))
}

/// Whether a track of `items` holds the author's type `ty`.
fn is_of(items: &ItemsOwned, ty: &ItemType) -> bool {
    let ItemsOwned::ShrinkWrap(named) = items else { return false };
    named.bundle == ty.hash && named.path.rsplit("::").next() == Some(ty.name)
}

/// What is told of a fault of the author's code.
pub(crate) fn faulty(why: &str) -> JobErrorOwned {
    failed(format!("The module is faulty: {why}."))
}
