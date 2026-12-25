//! [RecordStream]: the stream a recording reads, its own or the one listeners had running.

use std::collections::VecDeque;
use std::fmt;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Duration;

use exact_units::Count;
use shrink_wrap::prelude::RefVec;

use super::keeper::{Claim, Command};
use crate::metering::Metering;
use crate::refusal::RefusalOwned;
use crate::ring::BlockMeta;
use crate::source::CaptureStream;
use crate::stream::{Block, Captured, EventOwned, StopCauseOwned, StreamInfoOwned};

/// Longest stretch still delivered after a stop when the device runs on for listeners: what a backend's ring holds.
const REST_MAX: Duration = Duration::from_secs(2);

/// The stream of a recording, measured as it is read.
///
/// Where listeners had the endpoint's stream running at the same format, it joins that stream as it starts: its first
/// block is the next one, told by [EventOwned::Started] and its position as [EventOwned::StartOffset]; what the
/// device lost before is not the recording's. As it stops, a stream somebody still listens to runs on without it.
/// Listeners never stand between the device and the recording: it reads the backend's stream itself.
pub struct RecordStream<S: CaptureStream> {
    info: StreamInfoOwned,
    metering: Metering,
    commands: SyncSender<Command<S>>,
    /// The device's stream; `None` before a joining recording starts and once the stream went back.
    stream: Option<S>,
    phase: Phase,
    /// Events of its own, before anything else.
    pending: VecDeque<EventOwned>,
    /// The first block of a stream joined, kept while the events before it are read.
    first: Option<BlockMeta>,
    first_samples: Vec<u8>,
    /// Whether the keeper knows it ended.
    told: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Not started.
    Opened,
    /// Started on a running stream, its first block still to come.
    Joining,
    Running,
    /// Stopped while the device runs on: this many frames may still come.
    Rest(u64),
    /// Stopped with the device: its last blocks and its end still come.
    Stopping,
    /// Its end was delivered.
    Ended,
}

impl<S: CaptureStream> fmt::Debug for RecordStream<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecordStream")
            .field("info", &self.info)
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}

impl<S: CaptureStream> RecordStream<S> {
    pub(super) fn new(claim: Claim<S>, metering: Metering, commands: SyncSender<Command<S>>) -> Self {
        Self {
            info: claim.info,
            metering,
            commands,
            stream: claim.stream,
            phase: Phase::Opened,
            pending: VecDeque::new(),
            first: None,
            first_samples: Vec::new(),
            told: false,
        }
    }

    /// The meter it feeds.
    pub const fn metering(&self) -> &Metering {
        &self.metering
    }

    /// Whether it joins a stream that runs already, or did.
    fn joins(&self) -> bool {
        self.stream.is_none()
    }

    /// Tells the keeper that the recording is over, with the stream if it runs on.
    fn give_back(&mut self, stream: Option<S>) {
        if core::mem::replace(&mut self.told, true) {
            return;
        }
        let (reply, done) = sync_channel(1);
        // The keeper outlives every sender: no answer means its thread is gone, and the stream with it.
        if self.commands.send(Command::Back { stream, reply }).is_ok() {
            done.recv().ok();
        }
    }

    /// The most frames that still come after a stop with the device running on.
    fn rest(&self) -> u64 {
        u64::from(self.info.format.rate.get()).saturating_mul(REST_MAX.as_secs())
    }
}

impl<S: CaptureStream> CaptureStream for RecordStream<S> {
    fn info(&self) -> &StreamInfoOwned {
        &self.info
    }

    fn start(&mut self) -> Result<(), RefusalOwned> {
        if self.phase != Phase::Opened {
            return Err(RefusalOwned::WrongState { what: "the stream was started before".to_owned() });
        }
        if !self.joins() {
            if let Some(stream) = &mut self.stream {
                stream.start()?;
            }
            self.phase = Phase::Running;
            return Ok(());
        }
        let (reply, answer) = sync_channel(1);
        self.commands.send(Command::HandOver { reply }).map_err(|_gone| RefusalOwned::EndpointGone)?;
        // The stream it was to join ended since: the device went away.
        self.stream = answer.recv().ok().flatten();
        if self.stream.is_none() {
            return Err(RefusalOwned::EndpointGone);
        }
        self.phase = Phase::Joining;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), RefusalOwned> {
        match self.phase {
            Phase::Opened | Phase::Rest(_) | Phase::Stopping | Phase::Ended => return Ok(()),
            Phase::Joining | Phase::Running => {}
        }
        if self.metering.listeners() > 0 {
            let started = self.phase == Phase::Running;
            self.phase = Phase::Rest(if started { self.rest() } else { 0 });
            return Ok(());
        }
        self.phase = Phase::Stopping;
        self.stream.as_mut().map_or(Ok(()), CaptureStream::stop)
    }

    fn next(&mut self, wait: Duration) -> Result<Option<Captured<'_>>, RefusalOwned> {
        if let Some(event) = self.pending.pop_front() {
            return Ok(Some(Captured::Event(event)));
        }
        if let Some(meta) = self.first.take() {
            return Ok(Some(Captured::Block(Block {
                position: meta.position,
                frames: meta.frames,
                host_time: meta.host_time,
                read_time: meta.read_time,
                flags: meta.flags,
                samples: RefVec::new_bytes(&self.first_samples),
                queued: meta.queued,
            })));
        }
        let wait = match self.phase {
            Phase::Opened => return Ok(None),
            Phase::Ended => {
                return Err(RefusalOwned::WrongState { what: "the stream has ended".to_owned() });
            }
            Phase::Rest(0) => {
                self.phase = Phase::Ended;
                let stream = self.stream.take();
                self.give_back(stream);
                return Ok(Some(Captured::Event(EventOwned::Stopped { cause: StopCauseOwned::Caller })));
            }
            Phase::Rest(_) => Duration::ZERO,
            Phase::Joining | Phase::Running | Phase::Stopping => wait,
        };
        let Some(stream) = self.stream.as_mut() else { return Ok(None) };
        let Some(captured) = stream.next(wait)? else {
            if matches!(self.phase, Phase::Rest(_)) {
                self.phase = Phase::Rest(0);
            }
            return Ok(None);
        };
        match captured {
            Captured::Event(event) if self.phase == Phase::Joining && before_the_first(&event) => Ok(None),
            Captured::Event(event) => {
                self.metering.take(&Captured::Event(event.clone()));
                if matches!(event, EventOwned::Stopped { .. }) {
                    self.phase = Phase::Ended;
                }
                Ok(Some(Captured::Event(event)))
            }
            Captured::Block(block) if self.phase == Phase::Joining => {
                self.phase = Phase::Running;
                // the gap it may flag lies before the recording
                let flags = crate::BlockFlags { discontinuity: false, ..block.flags };
                self.first_samples.clear();
                self.first_samples.extend_from_slice(block.samples.as_slice());
                self.first = Some(BlockMeta {
                    position: block.position,
                    frames: block.frames,
                    host_time: block.host_time,
                    read_time: block.read_time,
                    flags,
                    queued: block.queued,
                });
                let started = EventOwned::Started { at: block.host_time };
                let offset = EventOwned::StartOffset { frames: Count::new(block.position.get()) };
                self.metering.take(&Captured::Event(started.clone()));
                self.metering.take(&Captured::Event(offset.clone()));
                self.metering.take(&Captured::Block(Block { flags, ..block }));
                self.pending.push_back(offset);
                Ok(Some(Captured::Event(started)))
            }
            Captured::Block(block) => {
                if let Phase::Rest(left) = &mut self.phase {
                    *left = left.saturating_sub(u64::from(block.frames.get()));
                }
                let captured = Captured::Block(block);
                self.metering.take(&captured);
                Ok(Some(captured))
            }
        }
    }
}

/// Whether `event`, read before the first block of a recording that joins, is about the stream before it.
const fn before_the_first(event: &EventOwned) -> bool {
    matches!(
        event,
        EventOwned::Started { .. }
            | EventOwned::StartOffset { .. }
            | EventOwned::Discontinuity { .. }
            | EventOwned::Overrun { .. }
            | EventOwned::Stalled { .. }
            | EventOwned::EventsLost { .. }
    )
}

impl<S: CaptureStream> Drop for RecordStream<S> {
    fn drop(&mut self) {
        let runs = matches!(self.phase, Phase::Joining | Phase::Running | Phase::Rest(_));
        let stream = self.stream.take().filter(|_| runs && self.metering.listeners() > 0);
        self.give_back(stream);
    }
}
