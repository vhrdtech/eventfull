//! Runs a job between a reader and a writer.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_feed::{ByTime, EventBatch, LevelsBatch, News, ReadItems, SampleBatch, WriteItems};
use eventfull_feed_api::{Gap as FeedGap, GapCause, HowOwned, Input, Late, Position};
use eventfull_pipeline_api::At;
use eventfull_time::Tick;
use exact_units::Bytes;
use ww_tape::series::is_gap;
use ww_tape::{ClockNum, DescribeOwned, ItemNum, ItemsOwned, Ratio64, SampleShape, SeriesGrid, TrackDefOwned, TrackKindOwned, TrackNum};

use crate::control::{Control, Now};
use crate::input::Refusals;
use crate::module::{Doing, Job};
use crate::outputs::{OutputTrack, Outputs, Piece};
use crate::signals::BankInput;
use crate::signals_out::BankPiece;
use crate::source::{Going, Opens};
use crate::{CHANGES_MAX, Cause, EVENTS_MAX, Error, Events, Gap, Port, Result, SAMPLES_MAX, Samples, Signals, Tracks, failed};

/// The most the engine holds while it waits for the other inputs.
pub const HELD_MAX: Bytes<u64> = Bytes::new(64 << 20);

/// The most gaps an output gets where they happen; a store keeps 65,536 of a track. Those after them are put together and
/// written at its end, so their number is still right.
const GAPS_MAX: usize = 65_000;

/// The most causes that gaps put together keep apart. More of them go under the last one.
const CAUSES_MAX: usize = 16;

/// A job at work: it reads the inputs from `R` in order of time, lets the pipeline work batch by batch, and writes what
/// comes out into `W`.
///
/// The app and a program both run it, over a store or over a feed. It has no thread and waits for nothing: a caller polls
/// it, also at the time that [wake_at](Self::wake_at) says.
///
/// Items that an input lacks are a gap with its number and cause for the pipeline, and for each output that is on. Samples
/// that go on without a hole in time all the same get none.
pub struct Engine<R, W> {
    reader: ByTime<R>,
    writer: W,
    /// None once the job is over
    work: Option<Doing>,
    outputs: Outputs,
    control: Control,
    tracks: Tracks,
    inputs: BTreeMap<TrackNum, InputTrack>,
    /// What was read and not yet worked off
    pending: Option<Pending>,
    /// The parts of a bank that follow it
    parts: VecDeque<LevelsBatch>,
    refusals: RefCell<Refusals>,
    /// The switches seen
    switched: u64,
    batch: Batch,
    /// How long items wait for an input that says nothing; None without a limit
    wait_max: Option<Duration>,
    /// When it goes on although no input says anything
    wake_at: Option<Duration>,
    /// For each track of the outputs, in their order
    numbers: Vec<Numbers>,
    /// What the input in work lost: the outputs are told once what came before it is written
    lost: Option<FeedGap>,
    over: Option<HowOwned>,
}

/// The numbers of an output as its writer counts them. [Outputs] counts only what was put, and what gaps left out has
/// numbers too.
#[derive(Debug, Default)]
struct Numbers {
    /// The number of the next item
    next: ItemNum,
    /// How many of those before it were left out
    left_out: u64,
    /// The grid of the samples written last
    grid: Option<SeriesGrid>,
    /// What was left out and the writer was not told
    owed: Vec<(GapCause, u64)>,
    /// How many gaps the writer was told
    gaps: usize,
}

/// The largest batches.
#[derive(Debug, Clone, Copy)]
struct Batch {
    events: usize,
    samples: usize,
    changes: usize,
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
    /// What a bank is where it is, of a bank
    bank: Option<BankInput>,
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
        let wait_max = job.wait_max();
        let wanted = job.wanted().to_vec();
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
                position: Position {
                    track: input.track,
                    run: input.run,
                    next_item: input.first_item,
                    known_to: None,
                },
                until: None,
                worked: None,
                bank: BankInput::of(&track, wanted.iter().find(|w| w.track == track.number()).map(|w| w.signals.clone())),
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
            parts: VecDeque::new(),
            refusals: RefCell::default(),
            switched: 0,
            batch: Batch { events: EVENTS_MAX, samples: SAMPLES_MAX, changes: CHANGES_MAX },
            wait_max,
            wake_at: None,
            numbers: Vec::new(),
            lost: None,
            over: None,
        }
    }

    /// The same with batches of at most `events` items, `samples` samples or as many changes of signals: a shorter step on a thread that draws. The
    /// result is the same.
    #[must_use]
    pub fn with_batch_max(mut self, events: usize, samples: usize) -> Self {
        self.batch = Batch {
            events: events.clamp(1, EVENTS_MAX),
            samples: samples.clamp(1, SAMPLES_MAX),
            changes: samples.clamp(1, CHANGES_MAX),
        };
        self
    }

    /// The same with what the app opened for a source. Without it, what the source names never opens.
    #[must_use]
    pub fn with_opens(mut self, opens: impl Opens + 'static) -> Self {
        if let Some(Doing::Source(live)) = &mut self.work {
            live.set_opens(Box::new(opens));
        }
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

    /// When to poll it again although nothing woke the task, on the clock it was given: items then waited long enough for an
    /// input that says nothing. Asked after a poll that was pending. None: only the reader or the writer wakes it.
    pub fn wake_at(&self) -> Option<Duration> {
        self.wake_at
    }

    /// Works off one batch at most. Pending wakes the task once there is something to read, or room to write; it does not
    /// at the time of [wake_at](Self::wake_at), which the caller sees to.
    ///
    /// # Errors
    ///
    /// The reader or the writer failed. A pipeline that fails ends the job with [HowOwned::Failed], and its error is in the
    /// status.
    pub fn poll_step(&mut self, cx: &mut Context<'_>) -> Polled<Step, R, W> {
        if let Some(how) = &self.over {
            return Poll::Ready(Ok(Step::Over(how.clone())));
        }
        self.wake_at = None;
        if matches!(self.work, Some(Doing::Source(_))) {
            return self.poll_source(cx).map_err(EngineError::Write);
        }
        ready!(self.writer.poll_room(cx)).map_err(EngineError::Write)?;
        if self.control.is_stopped() {
            return Poll::Ready(self.end(Ok(())).map_err(EngineError::Write));
        }
        if let Some(on) = self.control.switches(&mut self.switched) {
            self.outputs.switch(on);
        }
        if self.pending.is_none()
            && let Some(batch) = self.parts.pop_front()
        {
            self.pending = Some(Pending { news: News::Levels(batch), done: 0, payload: 0 });
        }
        if self.pending.is_none() {
            match ready!(self.poll_news(cx)).map_err(EngineError::Read)? {
                Some(news) => {
                    if let News::Define(definition) = &news {
                        self.define(definition).map_err(EngineError::Write)?;
                        return Poll::Ready(Ok(Step::Worked));
                    }
                    let news = match news {
                        News::Levels(batch) => {
                            self.parts.extend(batch.in_parts(self.batch.changes));
                            return Poll::Ready(Ok(Step::Worked));
                        }
                        news => news,
                    };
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

    /// One batch of a source: news of what was opened, or its own turn.
    fn poll_source(&mut self, cx: &mut Context<'_>) -> Poll<core::result::Result<Step, W::Error>> {
        let now = self.control.now();
        let Some(Doing::Source(live)) = &mut self.work else {
            return Poll::Ready(self.finish());
        };
        // before the room: a stop also ends one whose output nobody takes
        let stops_at = self.control.is_stopped().then(|| live.stop(now));
        if stops_at.is_some_and(|at| live.is_drained() || now >= at) {
            return Poll::Ready(self.finish());
        }
        self.wake_at = stops_at;
        ready!(self.writer.poll_room(cx))?;
        if let Some(on) = self.control.switches(&mut self.switched) {
            self.outputs.switch(on);
        }
        let Some(Doing::Source(live)) = &mut self.work else {
            return Poll::Ready(self.finish());
        };
        let (control, out) = (&self.control, &mut self.outputs);
        let is_turn = stops_at.is_none() && live.takes_turn();
        let news = if is_turn { Poll::Pending } else { live.poll_news(cx) };
        let worked = match news {
            Poll::Ready(news) => Some(news.and_then(|part| control.batch(|| live.opened(&part, out)))),
            Poll::Pending => None,
        };
        let worked = match worked {
            Some(worked) => worked.map(|()| true),
            None if stops_at.is_some() => Ok(false),
            None => {
                let (going, wake_at) = control.batch(|| live.poll((now, control.utc()), cx.waker(), out));
                self.wake_at = wake_at;
                match going {
                    Ok(Going::Over) => return Poll::Ready(self.finish()),
                    Ok(Going::On) => Ok(is_turn),
                    Err(error) => Err(error),
                }
            }
        };
        match worked {
            Err(error) => Poll::Ready(self.end(Err(error))),
            Ok(more) => {
                let more = more || self.outputs.has_news();
                self.flush()?;
                if more {
                    return Poll::Ready(Ok(Step::Worked));
                }
                // how far the outputs are goes out at once: nothing else may come for long
                ready!(self.writer.poll_room(cx))?;
                Poll::Pending
            }
        }
    }

    /// Reads on. What waited longest for a silent input goes on without it.
    fn poll_news(&mut self, cx: &mut Context<'_>) -> Poll<core::result::Result<Option<News>, R::Error>> {
        let now = self.control.now();
        self.reader.set_now(now);
        loop {
            // first what is there: an input is silent only when nothing of it is left to read
            let read = self.reader.poll_next(cx);
            if read.is_ready() {
                return read;
            }
            let wake_at = self.wait_max.zip(self.reader.waits_since()).map(|(max, since)| since.saturating_add(max));
            if wake_at.is_none_or(|at| now < at) || !self.reader.give_waited() {
                self.wake_at = wake_at;
                return Poll::Pending;
            }
        }
    }

    /// Whether items were given that did not wait for all others, so that what follows may be older than they are.
    fn is_disordered(&self) -> bool {
        self.reader.out_of_order() > 0 || self.reader.late() > 0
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
        let out_of_order = self.reader.out_of_order().saturating_add(self.reader.late());
        let is_disordered = self.is_disordered();
        let (Some(mut pending), Some(Doing::Pipeline(work))) = (self.pending.take(), self.work.as_mut()) else {
            return Ok(());
        };
        let out = &mut self.outputs;
        let Some(input) = pending.news.track().and_then(|track| self.inputs.get_mut(&track)) else {
            return Err(Error::BadCall {
                reason: "The app sends a track that it did not offer.".to_owned(),
            });
        };
        let gap = |cause, items, input: &InputTrack| Gap { from: input.from, track: input.position.track, items, cause };
        let control = &self.control;
        // why the outputs that are banks are not known after it
        let mut breaks = None;
        match &pending.news {
            News::Events(batch) => {
                let (events, payload) = events(&pending, batch, self.batch.events, &self.refusals)?;
                let (count, last) = (events.len(), batch.items.starts.get(pending.done.saturating_add(events.len()).saturating_sub(1)));
                let first = batch.items.starts.get(pending.done).copied().map(Tick);
                out.out_of_order = is_disordered || input.until > first;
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
                    let gap = gap(Cause::Break, None, input);
                    control.batch(|| work.gap(gap, out)).map_err(|e| e.at(input.first()))?;
                    // what it put there belongs to the stretch before
                    out.break_samples();
                    input.grid = None;
                    self.pending = Some(pending);
                    let at = (input.clock, input.reached());
                    // the samples after it are the next step
                    self.break_banks(at, GapCause::NotRecorded);
                    return Ok(());
                }
                let end = pending.done.saturating_add(self.batch.samples).min(batch.len());
                let samples = Samples::of(batch, period, &(pending.done..end));
                let last = samples.tick(samples.len().saturating_sub(1))?;
                out.out_of_order = is_disordered || input.until > Some(samples.tick(0)?);
                control.batch(|| work.samples(input.from, samples, out)).map_err(|e| e.at(input.first()))?;
                pending.done = end;
                input.advance(batch.first_item, end, Some(last));
                input.grid = Some((batch.grid, input.position.next_item));
                if end < batch.len() {
                    self.pending = Some(pending);
                }
            }
            News::Levels(batch) => {
                out.out_of_order = is_disordered || input.until > Some(batch.from);
                input.levels(batch, |from, signals| control.batch(|| work.levels(from, signals, out)))?;
            }
            News::Gap(lost) => {
                input.grid = None;
                self.lost = Some(*lost);
                let gap = gap(Cause::Lost(lost.cause), Some(lost.items), input);
                control.batch(|| work.gap(gap, out)).map_err(|e| e.at(input.first()))?;
                out.break_samples();
                if let Some(bank) = &mut input.bank {
                    bank.lost(lost.cause);
                }
                breaks = Some(lost.cause);
                let next = lost.first_item.checked_add(lost.items).unwrap_or(lost.first_item);
                input.position.next_item = input.position.next_item.max(next);
            }
            News::Restart(_) => {
                input.grid = None;
                let gap = gap(Cause::Restarted, None, input);
                control.batch(|| work.gap(gap, out)).map_err(|e| e.at(input.first()))?;
                out.break_samples();
                if let Some(bank) = &mut input.bank {
                    bank.restart();
                }
                breaks = Some(GapCause::SourceLostUncounted);
            }
            News::Mark(mark) => {
                // a signal that does not change is news all the same: time went by
                let first_item = input.position.next_item;
                let quiet = input.bank.as_ref().and_then(|bank| bank.quiet(mark.track, first_item, mark.until));
                if let Some(batch) = quiet {
                    out.out_of_order = is_disordered;
                    input.levels(&batch, |from, signals| control.batch(|| work.levels(from, signals, out)))?;
                }
                input.until = input.until.max(Some(mark.until));
            }
            News::End(_) => input.ended = true,
            // they lie in another run, which nobody asked for
            News::Late(_) | News::Define(_) => {}
        }
        let position = input.position;
        let at = (input.clock, input.reached());
        if let Some(cause) = breaks {
            self.break_banks(at, cause);
        }
        self.control.tell(None, |status| {
            status.out_of_order = out_of_order;
            let refusals = self.refusals.borrow();
            if status.refused != refusals.count {
                status.refused = refusals.count;
                status.last_refused.clone_from(&refusals.last);
            }
            match status.done.iter_mut().find(|done| done.track == position.track) {
                Some(done) => *done = position,
                None => status.done.push(position),
            }
        });
        Ok(())
    }

    /// Writes what the pipeline put out, and says up to where the outputs are complete.
    fn flush(&mut self) -> Written<W> {
        self.take_banks(false);
        self.define_outputs()?;
        self.outputs.flushed();
        self.numbers.resize_with(self.outputs.tracks.len(), Numbers::default);
        for (track, numbers) in self.outputs.tracks.iter_mut().zip(&mut self.numbers) {
            let number = track.def.number;
            let series = series_of(&track.def);
            // whether samples lack any is known where they go on
            if series.is_none() {
                numbers.write_gaps(number, GAPS_MAX, &mut self.writer)?;
            }
            for piece in track.pieces.drain(..) {
                numbers.write(number, series, piece, &mut self.writer)?;
            }
        }
        if let Some(lost) = self.lost.take() {
            owe(&mut self.numbers, &self.outputs, &lost);
            let events = self
                .outputs
                .tracks
                .iter()
                .zip(&mut self.numbers)
                .filter(|(track, _)| series_of(&track.def).is_none());
            for (track, numbers) in events {
                numbers.write_gaps(track.def.number, GAPS_MAX, &mut self.writer)?;
            }
        }
        for track in &mut self.outputs.tracks {
            let number = track.def.number;
            let (late, told) = track.late;
            if late != told {
                self.writer.late(Late { track: number, items: late })?;
                track.late.1 = late;
            }
            let inputs = if self.outputs.is_source {
                track.passed()
            } else {
                inputs_until(&self.inputs, track.def.clock)
            };
            let Some(inputs) = inputs else { continue };
            if let Some(until) = track.complete(inputs) {
                self.writer.mark(number, until)?;
                self.control.tell(Some(until), |_| {});
            }
        }
        Ok(())
    }

    /// Something of an input is missing from tick `at` of `clock` on: nothing is known of the outputs that are banks.
    fn break_banks(&mut self, (clock, at): (ClockNum, Option<Tick>), cause: GapCause) {
        let inputs = &self.inputs;
        let until = |of: ClockNum| if of == clock { at } else { inputs_until(inputs, of) };
        self.outputs.break_banks(until, cause);
    }

    /// Takes what the outputs that are banks do up to where they are complete; at the `end` all of it.
    fn take_banks(&mut self, end: bool) {
        let (is_source, inputs) = (self.outputs.is_source, &self.inputs);
        let until = |track: &OutputTrack| {
            let clock = track.def.clock;
            let inputs = match (is_source, end) {
                (true, _) => track.passed(),
                // the last items of the inputs, and the time that went by after them
                (false, true) => inputs.values().filter(|input| input.clock == clock).filter_map(|input| input.until).max(),
                (false, false) => inputs_until(inputs, clock),
            };
            if end { inputs } else { inputs.map(|inputs| track.held(inputs)) }
        };
        self.outputs.take_banks(until, end);
    }

    /// Defines the tracks that come out and are not known yet: after the clocks they are on.
    fn define_outputs(&mut self) -> Written<W> {
        for definition in self.outputs.definitions.drain(..) {
            self.writer.define(&definition)?;
        }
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

    /// The inputs are over, or the source is: the pipeline puts out the rest.
    fn finish(&mut self) -> core::result::Result<Step, W::Error> {
        let Some(work) = self.work.take() else {
            return self.end(Ok(()));
        };
        let is_disordered = self.is_disordered();
        let (control, out) = (&self.control, &mut self.outputs);
        out.out_of_order = is_disordered || out.is_source;
        let finished = control.batch(|| match work {
            Doing::Pipeline(work) => work.finish(out),
            Doing::Source(live) => live.finish(out),
        });
        self.end(finished)
    }

    /// Ends every output. What was put before is written.
    fn end(&mut self, ended: Result<()>) -> core::result::Result<Step, W::Error> {
        self.work = None;
        self.pending = None;
        self.parts.clear();
        self.flush()?;
        self.take_banks(true);
        self.flush()?;
        // an error that the stop brought about is none
        let how = match ended {
            // a source has no other end than a stop, and it is whole
            _ if self.control.is_stopped() && !self.outputs.is_source => HowOwned::Cancelled,
            Ok(()) => HowOwned::Finished,
            Err(error) => {
                let error = error.shown();
                let how = HowOwned::Failed(error.to_string());
                self.control.tell(None, |status| status.error = Some(error));
                how
            }
        };
        for (track, numbers) in self.outputs.tracks.iter().zip(&mut self.numbers) {
            // samples too: none goes on after the loss, so nothing shows that they lack none, and it is told once too often
            // rather than not at all
            numbers.write_gaps(track.def.number, usize::MAX, &mut self.writer)?;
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

/// Notes for each output that is on what an input `lost`.
fn owe(numbers: &mut Vec<Numbers>, out: &Outputs, lost: &FeedGap) {
    numbers.resize_with(out.tracks.len(), Numbers::default);
    // a bank counts nothing that it lacks
    let counts = |track: &OutputTrack| out.on(track.output) && !matches!(track.def.kind, TrackKindOwned::Levels(_));
    let tracks = out.tracks.iter().zip(numbers).filter(|(track, _)| counts(track));
    tracks.for_each(|(_, numbers)| numbers.owe(lost.cause, lost.items));
}

/// The period of a track of samples, and the numbers of one sample. None for a track of items.
fn series_of(def: &TrackDefOwned) -> Option<(Ratio64, usize)> {
    let (TrackKindOwned::Series(grid), ItemsOwned::Numbers { element, .. }) = (&def.kind, &def.items) else {
        return None;
    };
    let lanes = SampleShape::new(*element, grid.channels.0).lanes();
    let lanes = lanes.and_then(|lanes| usize::try_from(lanes).ok()).filter(|lanes| *lanes > 0);
    Some((grid.period, lanes.unwrap_or(1)))
}

impl Numbers {
    /// Notes `items` that were left out by `cause`.
    fn owe(&mut self, cause: GapCause, items: u64) {
        let is_full = self.owed.len() >= CAUSES_MAX;
        match self.owed.iter_mut().find(|(owed, _)| *owed == cause) {
            Some((_, owed)) => *owed = owed.saturating_add(items),
            None if is_full => {
                if let Some((_, owed)) = self.owed.last_mut() {
                    *owed = owed.saturating_add(items);
                }
            }
            None => self.owed.push((cause, items)),
        }
    }

    /// Tells `writer` what `track` lacks, unless it was told of `gaps_max` gaps.
    fn write_gaps<W: WriteItems>(&mut self, track: TrackNum, gaps_max: usize, writer: &mut W) -> Written<W> {
        if self.gaps >= gaps_max {
            return Ok(());
        }
        for (cause, items) in std::mem::take(&mut self.owed) {
            // past the last number there is no item that could be missing
            let Some(next) = self.next.checked_add(items).filter(|_| items > 0) else {
                continue;
            };
            writer.gap(FeedGap { track, first_item: self.next, items, cause })?;
            self.next = next;
            self.left_out = self.left_out.saturating_add(items);
            self.gaps = self.gaps.saturating_add(1);
        }
        Ok(())
    }

    /// Whether samples are missing between the last one and the next at `at`. By the rule of the tape for a new stretch, which
    /// leaves room for the rounding of a grid that begins anew at a whole tick.
    fn has_hole(&self, period: Ratio64, at: i64) -> bool {
        let last = self.grid.zip(self.next.checked_sub(1)).and_then(|(grid, last)| grid.tick(period, last));
        last.is_none_or(|last| is_gap(period, last, at))
    }

    /// Writes `piece` of `track` under the numbers of the writer. `series` is the period and the numbers of one sample.
    fn write<W: WriteItems>(&mut self, track: TrackNum, series: Option<(Ratio64, usize)>, piece: Piece, writer: &mut W) -> Written<W> {
        match piece {
            Piece::Events(items) => {
                writer.push_items(track, &items)?;
                self.advance(items.len());
            }
            Piece::Grid(grid) => {
                // what a source says that it lost is told in any case
                let is_lost = self
                    .owed
                    .iter()
                    .any(|(cause, _)| matches!(cause, GapCause::SourceLost | GapCause::SourceLostUncounted));
                if is_lost || series.is_none_or(|(period, _)| self.has_hole(period, grid.grid_tick)) {
                    self.write_gaps(track, GAPS_MAX, writer)?;
                } else {
                    // they go on without a hole
                    self.owed.clear();
                }
                let grid = SeriesGrid {
                    grid_index: grid.grid_index.saturating_add(self.left_out),
                    ..grid
                };
                writer.start_samples(track, grid)?;
                self.grid = Some(grid);
            }
            Piece::Lost(cause, items) => {
                self.owe(cause, items);
                // of samples it is told where they go on
                if series.is_none() {
                    self.write_gaps(track, GAPS_MAX, writer)?;
                }
            }
            Piece::Bank(BankPiece::Levels(batch)) => {
                writer.push_levels(&LevelsBatch { first_item: self.next, ..batch.clone() })?;
                self.advance(batch.len());
            }
            Piece::Bank(BankPiece::Gap(cause)) => {
                writer.gap(FeedGap { track, first_item: self.next, items: 0, cause })?;
            }
            Piece::Samples(values) => {
                writer.push_values(track, &values)?;
                let lanes = series.map_or(1, |(_, lanes)| lanes);
                self.advance(values.len().checked_div(lanes).unwrap_or(0));
            }
        }
        Ok(())
    }

    fn advance(&mut self, items: usize) {
        let items = u64::try_from(items).unwrap_or(u64::MAX);
        self.next = self.next.checked_add(items).unwrap_or(self.next);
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
    /// How far what came of it goes: of a bank the time it is known up to, else its last item.
    fn reached(&self) -> Option<Tick> {
        if self.bank.is_some() { self.position.known_to } else { self.worked }
    }

    /// Lets `work` work on the signals in `batch`, which comes next.
    fn levels(&mut self, batch: &LevelsBatch, work: impl FnOnce(Port, Signals<'_>) -> Result<()>) -> Result<()> {
        let first = self.first();
        let bank = self.bank.as_mut().ok_or_else(|| Error::BadCall {
            reason: "The app sends digital signals of a track that is no bank.".to_owned(),
        })?;
        bank.check(batch)?;
        work(self.from, bank.part(batch)).map_err(|e| e.at(first))?;
        bank.went(batch);
        self.advance(batch.first_item, batch.len(), Some(batch.from));
        self.until = self.until.max(Some(batch.to));
        self.position.known_to = Some(batch.to);
        Ok(())
    }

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

#[cfg(test)]
mod tests {
    use ww_tape::Magnitude;

    use super::*;

    #[test]
    fn a_grid_that_begins_anew_at_a_rounded_tick_is_no_hole() {
        let period = Ratio64::new(1000, 3).expect("a period");
        // sample 4 is at 1333 1/3, and its grid begins at 1333
        let numbers = Numbers {
            next: ItemNum::new(6),
            grid: Some(SeriesGrid::start(4, 1333, Magnitude::ONE)),
            ..Numbers::default()
        };
        assert!(!numbers.has_hole(period, 2000), "sample 6 is there, which its grid has at 1999 2/3");
        assert!(numbers.has_hole(period, 2333), "sample 7 is there");
        assert!(Numbers::default().has_hole(period, 0), "nothing says what came before the first");
    }
}
