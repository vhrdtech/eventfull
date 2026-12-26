//! Runs a job between a reader and a writer.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::task::{Context, Poll, ready};

use eventfull_feed::{ByTime, EventBatch, News, ReadItems, SampleBatch, WriteItems};
use eventfull_feed_api::{HowOwned, Input, Late, Position};
use eventfull_pipeline_api::At;
use eventfull_time::Tick;
use exact_units::Bytes;
use ww_tape::{ClockNum, DescribeOwned, ItemNum, Ratio64, SeriesGrid, TrackKindOwned, TrackNum};

use crate::control::{Control, Now};
use crate::input::Refusals;
use crate::module::Job;
use crate::outputs::{Outputs, Piece};
use crate::{Cause, EVENTS_MAX, Error, Events, Gap, Port, Result, SAMPLES_MAX, Samples, Tracks, Work, failed};

/// The most the engine holds while it waits for the other inputs.
pub const HELD_MAX: Bytes<u64> = Bytes::new(64 << 20);

/// A job at work: it reads the inputs from `R` in order of time, lets the pipeline work batch by batch, and writes what
/// comes out into `W`.
///
/// The app and a program both run it, over a store or over a feed. It has no thread and waits for nothing: a caller polls
/// it.
pub struct Engine<R, W> {
    reader: ByTime<R>,
    writer: W,
    /// None once the job is over
    work: Option<Box<dyn Work>>,
    outputs: Outputs,
    control: Control,
    tracks: Tracks,
    inputs: BTreeMap<TrackNum, InputTrack>,
    /// What was read and not yet worked off
    pending: Option<Pending>,
    refusals: RefCell<Refusals>,
    /// The switches seen
    switched: u64,
    batch: Batch,
    over: Option<HowOwned>,
}

/// The largest batches.
#[derive(Debug, Clone, Copy)]
struct Batch {
    events: usize,
    samples: usize,
}

/// An input track as it goes on.
struct InputTrack {
    from: Port,
    clock: ClockNum,
    /// None for items
    period: Option<Ratio64>,
    position: Position,
    /// Nothing of it that starts earlier follows
    until: Option<Tick>,
    /// The start of the last item worked off
    worked: Option<Tick>,
    /// The grid of its last samples, and the sample after them
    grid: Option<(SeriesGrid, ItemNum)>,
    ended: bool,
}

impl InputTrack {
    /// The first item of the batch in work.
    fn first(&self) -> At {
        At { track: self.position.track, item: self.position.next_item }
    }
}

/// News of which a part is worked off.
struct Pending {
    news: News,
    /// Its items worked off, and where the payload of the next begins
    done: usize,
    payload: usize,
}

/// What one step of an [Engine] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// It worked, and may go on at once.
    Worked,
    /// The job is over, and how it ended. Every output has ended, and the writer may still have to send it.
    Over(HowOwned),
}

/// Why an engine cannot go on: the reader or the writer failed, not the pipeline. After a broken link it goes on over a
/// new one through [Engine::reader_mut] and [Engine::writer_mut].
#[derive(Debug)]
pub enum EngineError<R, W> {
    /// The inputs.
    Read(R),
    /// The outputs.
    Write(W),
}

impl<R: fmt::Display, W: fmt::Display> fmt::Display for EngineError<R, W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(e) => write!(f, "the inputs cannot be read: {e}"),
            Self::Write(e) => write!(f, "the outputs cannot be written: {e}"),
        }
    }
}

impl<R: std::error::Error + 'static, W: std::error::Error + 'static> std::error::Error for EngineError<R, W> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(e) => Some(e),
            Self::Write(e) => Some(e),
        }
    }
}

type Polled<T, R, W> = Poll<core::result::Result<T, EngineError<<R as ReadItems>::Error, <W as WriteItems>::Error>>>;
type Written<W> = core::result::Result<(), <W as WriteItems>::Error>;

impl<R: ReadItems, W: WriteItems> Engine<R, W> {
    /// Runs `job` from `reader` into `writer`. `inputs` say which run each track is of, as the feed's attach does.
    pub fn new(job: Job, inputs: &[Input], reader: R, writer: W, now: impl Now) -> Self {
        let (work, tracks, outputs, control) = job.parts(now);
        let inputs = tracks.all().filter_map(|track| {
            let input = inputs.iter().find(|input| input.track == track.number())?;
            let def = &track.offered().def;
            let period = match &def.kind {
                TrackKindOwned::Series(grid) => Some(grid.period),
                _ => None,
            };
            let input = InputTrack {
                from: track.input(),
                clock: def.clock,
                period,
                position: Position { track: input.track, run: input.run, next_item: input.first_item },
                until: None,
                worked: None,
                grid: None,
                ended: false,
            };
            Some((track.number(), input))
        });
        Self {
            reader: ByTime::new(reader, HELD_MAX),
            writer,
            work: Some(work),
            outputs,
            control,
            inputs: inputs.collect(),
            tracks,
            pending: None,
            refusals: RefCell::default(),
            switched: 0,
            batch: Batch { events: EVENTS_MAX, samples: SAMPLES_MAX },
            over: None,
        }
    }

    /// The same with batches of at most `events` items or `samples` samples: a shorter step on a thread that draws. The
    /// result is the same.
    #[must_use]
    pub fn with_batch_max(mut self, events: usize, samples: usize) -> Self {
        self.batch = Batch {
            events: events.clamp(1, EVENTS_MAX),
            samples: samples.clamp(1, SAMPLES_MAX),
        };
        self
    }

    /// Stops and switches the job, and says how it goes.
    pub fn control(&self) -> &Control {
        &self.control
    }

    /// The reader, to go on over another link.
    pub fn reader_mut(&mut self) -> &mut R {
        self.reader.reader_mut()
    }

    /// The writer: to go on over another link, or to end it once the job is over.
    pub fn writer_mut(&mut self) -> &mut W {
        &mut self.writer
    }

    /// The writer, once the job is over.
    pub fn into_writer(self) -> W {
        self.writer
    }

    /// Works off one batch at most. Pending wakes the task once there is something to read, or room to write.
    ///
    /// # Errors
    ///
    /// The reader or the writer failed. A pipeline that fails ends the job with [HowOwned::Failed], and its error is in the
    /// status.
    pub fn poll_step(&mut self, cx: &mut Context<'_>) -> Polled<Step, R, W> {
        if let Some(how) = &self.over {
            return Poll::Ready(Ok(Step::Over(how.clone())));
        }
        ready!(self.writer.poll_room(cx)).map_err(EngineError::Write)?;
        if self.control.is_stopped() {
            return Poll::Ready(self.end(Ok(())).map_err(EngineError::Write));
        }
        if let Some(on) = self.control.switches(&mut self.switched) {
            self.outputs.switch(on);
        }
        if self.pending.is_none() {
            match ready!(self.reader.poll_next(cx)).map_err(EngineError::Read)? {
                Some(news) => {
                    if let News::Define(definition) = &news {
                        self.define(definition).map_err(EngineError::Write)?;
                        return Poll::Ready(Ok(Step::Worked));
                    }
                    self.pending = Some(Pending { news, done: 0, payload: 0 });
                }
                None => return Poll::Ready(self.finish().map_err(EngineError::Write)),
            }
        }
        let worked = self.work_off();
        let step = match worked {
            Ok(()) => self.flush().map(|()| Step::Worked),
            Err(error) => self.end(Err(error)),
        };
        Poll::Ready(step.map_err(EngineError::Write))
    }

    /// Passes the clocks on and the maps between them. The tracks that go in, and their types, stay here.
    fn define(&mut self, definition: &DescribeOwned) -> Written<W> {
        match definition {
            DescribeOwned::Clock(_) | DescribeOwned::Map(_) => self.writer.define(definition),
            _ => Ok(()),
        }
    }

    /// Lets the pipeline work on the next part of what was read.
    fn work_off(&mut self) -> Result<()> {
        let (Some(mut pending), Some(work)) = (self.pending.take(), self.work.as_mut()) else {
            return Ok(());
        };
        let out_of_order = self.reader.out_of_order();
        let out = &mut self.outputs;
        let Some(input) = pending.news.track().and_then(|track| self.inputs.get_mut(&track)) else {
            return Err(Error::BadCall {
                reason: "The app sends a track that it did not offer.".to_owned(),
            });
        };
        let gap = |cause, items, input: &InputTrack| Gap { from: input.from, track: input.position.track, items, cause };
        let control = &self.control;
        match &pending.news {
            News::Events(batch) => {
                let (events, payload) = events(&pending, batch, self.batch.events, &self.refusals)?;
                let (count, last) = (events.len(), batch.items.starts.get(pending.done.saturating_add(events.len()).saturating_sub(1)));
                let first = batch.items.starts.get(pending.done).copied().map(Tick);
                out.out_of_order = input.until > first;
                control.batch(|| work.events(input.from, events, out)).map_err(|e| e.at(input.first()))?;
                pending.done = pending.done.saturating_add(count);
                pending.payload = payload;
                input.advance(batch.first_item, pending.done, last.copied().map(Tick));
                if pending.done < batch.items.len() {
                    self.pending = Some(pending);
                }
            }
            News::Samples(batch) => {
                let period = input.period.ok_or_else(|| failed("The app sends samples of a track of items."))?;
                if pending.done == 0 && input.breaks(batch, period) {
                    out.break_samples();
                    let gap = gap(Cause::Break, None, input);
                    control.batch(|| work.gap(gap, out)).map_err(|e| e.at(input.first()))?;
                }
                let end = pending.done.saturating_add(self.batch.samples).min(batch.len());
                let samples = Samples::of(batch, period, &(pending.done..end));
                let last = samples.tick(samples.len().saturating_sub(1))?;
                out.out_of_order = input.until > Some(samples.tick(0)?);
                control.batch(|| work.samples(input.from, samples, out)).map_err(|e| e.at(input.first()))?;
                pending.done = end;
                input.advance(batch.first_item, end, Some(last));
                input.grid = Some((batch.grid, input.position.next_item));
                if end < batch.len() {
                    self.pending = Some(pending);
                }
            }
            News::Gap(lost) => {
                input.grid = None;
                out.break_samples();
                let gap = gap(Cause::Lost(lost.cause), Some(lost.items), input);
                control.batch(|| work.gap(gap, out)).map_err(|e| e.at(input.first()))?;
                let next = lost.first_item.checked_add(lost.items).unwrap_or(lost.first_item);
                input.position.next_item = input.position.next_item.max(next);
            }
            News::Restart(_) => {
                input.grid = None;
                out.break_samples();
                let gap = gap(Cause::Restarted, None, input);
                control.batch(|| work.gap(gap, out)).map_err(|e| e.at(input.first()))?;
            }
            News::Mark(mark) => input.until = input.until.max(Some(mark.until)),
            News::End(_) => input.ended = true,
            // they lie in another run, which nobody asked for
            News::Late(_) | News::Define(_) => {}
        }
        self.control.tell(None, |status| {
            status.out_of_order = out_of_order;
            let refusals = self.refusals.borrow();
            if status.refused != refusals.count {
                status.refused = refusals.count;
                status.last_refused.clone_from(&refusals.last);
            }
            let position = input.position;
            match status.done.iter_mut().find(|done| done.track == position.track) {
                Some(done) => *done = position,
                None => status.done.push(position),
            }
        });
        Ok(())
    }

    /// Writes what the pipeline put out, and says up to where the outputs are complete.
    fn flush(&mut self) -> Written<W> {
        self.define_outputs()?;
        self.outputs.flushed();
        for track in &mut self.outputs.tracks {
            let number = track.def.number;
            for piece in track.pieces.drain(..) {
                match piece {
                    Piece::Events(items) => self.writer.push_items(number, &items)?,
                    Piece::Grid(grid) => self.writer.start_samples(number, grid)?,
                    Piece::Samples(values) => self.writer.push_values(number, &values)?,
                }
            }
            let (late, told) = track.late;
            if late != told {
                self.writer.late(Late { track: number, items: late })?;
                track.late.1 = late;
            }
            let Some(inputs) = inputs_until(&self.inputs, track.def.clock) else {
                continue;
            };
            if let Some(until) = track.complete(inputs) {
                self.writer.mark(number, until)?;
                self.control.tell(Some(until), |_| {});
            }
        }
        Ok(())
    }

    /// Defines the tracks that come out and are not known yet: after the clocks they are on.
    fn define_outputs(&mut self) -> Written<W> {
        let new = |outputs: &Outputs| outputs.tracks.iter().position(|track| !track.defined);
        while let Some(index) = new(&self.outputs) {
            let Some(def) = self.outputs.tracks.get(index).map(|track| track.def.clone()) else {
                break;
            };
            if let Some((hash, bytes)) = self.outputs.bundle(&def) {
                self.writer.define(&DescribeOwned::Bundle { hash, bytes })?;
            }
            self.writer.define(&DescribeOwned::Track(def))?;
            if let Some(track) = self.outputs.tracks.get_mut(index) {
                track.defined = true;
            }
        }
        Ok(())
    }

    /// The inputs are over: the pipeline puts out the rest.
    fn finish(&mut self) -> core::result::Result<Step, W::Error> {
        let Some(work) = self.work.take() else {
            return self.end(Ok(()));
        };
        let (control, out) = (&self.control, &mut self.outputs);
        out.out_of_order = false;
        let finished = control.batch(|| work.finish(out));
        self.end(finished)
    }

    /// Ends every output. What was put before is written.
    fn end(&mut self, ended: Result<()>) -> core::result::Result<Step, W::Error> {
        self.work = None;
        self.pending = None;
        self.flush()?;
        // an error that the stop brought about is none
        let how = match ended {
            _ if self.control.is_stopped() => HowOwned::Cancelled,
            Ok(()) => HowOwned::Finished,
            Err(error) => {
                let error = error.shown();
                let how = HowOwned::Failed(error.to_string());
                self.control.tell(None, |status| status.error = Some(error));
                how
            }
        };
        for track in &self.outputs.tracks {
            self.writer.end(track.def.number, &how)?;
        }
        self.over = Some(how.clone());
        Ok(Step::Over(how))
    }

    /// The tracks that go in.
    pub fn tracks(&self) -> &Tracks {
        &self.tracks
    }
}

/// The next items of `batch` for the pipeline, and where the payload after them begins.
fn events<'a>(pending: &Pending, batch: &'a EventBatch, max: usize, refusals: &'a RefCell<Refusals>) -> Result<(Events<'a>, usize)> {
    let end = pending.done.saturating_add(max).min(batch.items.len());
    Events::of(batch, pending.done..end, pending.payload, refusals).ok_or_else(|| Error::BadCall {
        reason: "The app sends items whose columns differ in length.".to_owned(),
    })
}

/// Up to where every input on `clock` is worked off. None before anything says so.
fn inputs_until(inputs: &BTreeMap<TrackNum, InputTrack>, clock: ClockNum) -> Option<Tick> {
    let on_clock = || inputs.values().filter(|input| input.clock == clock);
    // the items come in order of time: what was worked off of one track holds for the others, as nothing earlier follows
    let worked = on_clock().filter_map(|input| input.worked).max();
    let said = on_clock().filter(|input| !input.ended).map(|input| input.until).min().flatten();
    worked.max(said)
}

impl InputTrack {
    /// Items of a batch from `first` on are worked off up to `done` of them, the last of which starts at `last`.
    fn advance(&mut self, first: ItemNum, done: usize, last: Option<Tick>) {
        let done = u64::try_from(done).unwrap_or(u64::MAX);
        self.position.next_item = first.checked_add(done).unwrap_or(self.position.next_item);
        self.until = self.until.max(last);
        self.worked = self.worked.max(last);
    }

    /// Whether the samples of `batch` do not follow those before in time.
    fn breaks(&self, batch: &SampleBatch, period: Ratio64) -> bool {
        let Some((grid, next)) = self.grid else { return false };
        if grid.same_grid(&batch.grid) && next == batch.first_item {
            return false;
        }
        next != batch.first_item || grid.tick(period, next) != Some(batch.first_tick)
    }
}
