//! Recorded samples set on the frames of their track.

use eventfull_export_api::{ExportErrorOwned, FrameGrid, RecordedInput, RequestOwned, ShapeOwned, Stored};
use eventfull_feed::{News, SampleBatch, SampleValues};
use eventfull_feed_api::{GapCause, HowOwned};
use exact_units::Magnitude;
use ww_tape::{DescribeOwned, ItemNum, Ratio64, SeriesGrid, TrackKindOwned};

use super::Stretch;
use super::values::{Picks, Scaling, is_stored_as, none_of, picked};
use crate::{Result, bad_block, failed, too_large};

/// The frames of one track: what has come of them, and where the next samples stand.
#[derive(Debug)]
pub(super) struct Frames {
    track: u16,
    grid: FrameGrid,
    picks: Picks,
    parts: usize,
    stored: Stored,
    is_scaled: bool,
    /// How many there are, and how many of them are missing, where the request says so.
    frames: Option<u64>,
    missing_said: Option<u64>,
    /// The frame after the last one given.
    next: u64,
    missing: u64,
    /// The scale of every sample, where they are not scaled.
    scale: Option<Magnitude>,
    /// The input being read. None before the first.
    input: Option<RecordedInput>,
    /// The ticks between two samples of it.
    period: Option<Ratio64>,
    /// The grid of the last samples of the input and the item after them.
    last: Option<(SeriesGrid, u64)>,
    /// Why items were left out last, for the person.
    cause: Option<GapCause>,
}

impl Frames {
    /// The frames of track `track`, whose shape the kit has checked.
    pub(super) fn new(request: &RequestOwned, track: u16) -> Result<Self> {
        let of = request.tracks.get(usize::from(track));
        let Some((of, ShapeOwned::SampleBlocks { stored, rate, first, frames, missing, recorded, .. })) = of.map(|of| (of, &of.shape))
        else {
            return Err(bad_block(format!("Track {track} does not come in recorded blocks.")));
        };
        let grid = FrameGrid::new(of.clock.ticks_per_second, *rate, *first);
        let (Some(grid), Some(parts)) = (grid, recorded.parts.count()) else {
            return Err(bad_block(format!("The rate or the parts of track {track} cannot be used.")));
        };
        Ok(Self {
            track,
            grid,
            picks: Picks::new(recorded.held, &recorded.picked, parts),
            parts,
            stored: *stored,
            is_scaled: recorded.is_scaled,
            frames: *frames,
            missing_said: *missing,
            next: 0,
            missing: 0,
            scale: None,
            input: None,
            period: None,
            last: None,
            cause: None,
        })
    }

    pub(super) const fn track(&self) -> u16 {
        self.track
    }

    /// The items that follow are of `input`.
    pub(super) fn begin(&mut self, input: RecordedInput) {
        self.input = Some(input);
        self.period = None;
        self.last = None;
    }

    /// The samples of `news` that belong into the file, at their place.
    pub(super) fn take(&mut self, news: News) -> Result<Option<Stretch>> {
        match news {
            News::Define(of) => {
                if let DescribeOwned::Track(def) = *of
                    && let TrackKindOwned::Series(series) = def.kind
                {
                    self.period = Some(series.period);
                }
                Ok(None)
            }
            News::Samples(batch) => self.samples(batch),
            News::Gap(gap) => {
                self.cause = Some(gap.cause);
                Ok(None)
            }
            News::End(end) => match end.how {
                HowOwned::Finished => Ok(None),
                HowOwned::Failed(why) => Err(failed(format!("the recording ended early: {why}"))),
                _ => Err(failed("the recording was stopped before its end")),
            },
            News::Events(_) => Err(bad_block("Events where samples were to come.")),
            News::Levels(_) => Err(bad_block("Digital signals where samples were to come.")),
            News::Restart(_) | News::Mark(_) | News::Late(_) => Ok(None),
        }
    }

    /// The frames that are missing at the end of the track.
    pub(super) fn end(&mut self) -> Result<Option<Stretch>> {
        let frames = self.frames.unwrap_or(self.next);
        self.stretch(frames, none_of(self.stored), 0).map(|rest| rest.filter(|rest| rest.missing > 0))
    }

    fn samples(&mut self, batch: SampleBatch) -> Result<Option<Stretch>> {
        let Some(input) = self.input else {
            return Err(bad_block("Samples before their input has begun."));
        };
        let scaling = self.check(&batch)?;
        let count = batch.len();
        let from = batch.first_item.get();
        let until = from.saturating_add(count as u64);
        let (start, end) = (input.first_item.max(from), input.end_item.min(until));
        if start >= end {
            return Ok(None);
        }
        let index = |item: u64| usize::try_from(item - from).unwrap_or(count);
        let tick = if start == from {
            Some(batch.first_tick)
        } else {
            self.period.and_then(|period| batch.grid.tick(period, ItemNum::new(start)))
        };
        let tick = tick
            .and_then(|tick| tick.checked_add(input.shift))
            .ok_or_else(|| bad_block("Samples at no time a clock has."))?;
        let goes_on = self.last.is_some_and(|(grid, item)| grid.same_grid(&batch.grid) && item == start);
        let frame = if goes_on {
            Some(self.next)
        } else {
            self.grid.place(tick, self.next)
        };
        let frame = frame.ok_or_else(|| too_large("The recording is too long to count its frames."))?;
        self.last = Some((batch.grid, end));
        let values = picked(batch.values, &(index(start)..index(end)), &self.picks, scaling);
        let stretch = self.stretch(frame, values, end - start)?;
        // it was of the frames before these
        self.cause = None;
        Ok(stretch)
    }

    /// `values` of `count` frames from `frame` on, and the frames missing before them.
    fn stretch(&mut self, frame: u64, values: SampleValues, count: u64) -> Result<Option<Stretch>> {
        let missing = frame.saturating_sub(self.next);
        self.missing = self.missing.saturating_add(missing);
        if self.missing_said.is_some_and(|said| self.missing > said) {
            return Err(self.unsaid(frame));
        }
        self.next = frame
            .checked_add(count)
            .ok_or_else(|| too_large("The recording is too long to count its frames."))?;
        if let Some(frames) = self.frames.filter(|frames| self.next > *frames) {
            return Err(bad_block(format!("More frames of track {} come than the {frames} the request said.", self.track)));
        }
        Ok(Some(Stretch { track: self.track, missing, first_frame: frame, values }))
    }

    /// Frames are missing before `frame` that the request did not count.
    fn unsaid(&self, frame: u64) -> ExportErrorOwned {
        let why = match self.cause {
            Some(GapCause::Damaged) => ": a block of the recording is damaged",
            Some(GapCause::Removed) => ": a part of the recording was deleted",
            Some(GapCause::MemoryLimit) => ": they were dropped from memory",
            Some(GapCause::TooLarge) => ": a block of the recording is too large to read",
            Some(GapCause::SourceLost | GapCause::SourceLostUncounted) => ": the source lost them while it was recorded",
            _ => "",
        };
        let said = self.missing_said.unwrap_or(0);
        let (first, last) = (self.next, frame.saturating_sub(1));
        failed(format!(
            "the recording lacks frames {first} to {last}, and only {said} were known to be missing{why}"
        ))
    }

    /// How the numbers of `batch` become those of the file, if it is what the request said.
    fn check(&mut self, batch: &SampleBatch) -> Result<Option<Scaling>> {
        let element = batch.shape.element;
        let parts = usize::try_from(element.parts.0).unwrap_or(usize::MAX);
        let lanes = batch.shape.lanes().and_then(|lanes| usize::try_from(lanes).ok());
        if parts != self.parts || lanes != Some(self.picks.lanes) || !batch.is_even() {
            return Err(bad_block(format!("The samples of track {} have other channels than the request said.", self.track)));
        }
        if self.is_scaled {
            let zero = element.zero.map_or(0.0, |zero| {
                let (num, den) = zero.parts();
                num as f64 / den as f64
            });
            return Ok(Some(Scaling { zero, factor: batch.grid.scale.to_f64() }));
        }
        if !is_stored_as(batch.values.scalar(), self.stored) {
            return Err(bad_block(format!("The samples of track {} are of another type than the request said.", self.track)));
        }
        if *self.scale.get_or_insert(batch.grid.scale) != batch.grid.scale {
            return Err(bad_block(format!("The scale of track {} changes, which the request did not say.", self.track)));
        }
        Ok(None)
    }
}
