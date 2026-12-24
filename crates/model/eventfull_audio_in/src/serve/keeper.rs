//! The thread that keeps an endpoint's stream while it is listened to, hands it to a recording and takes it back.
//!
//! One thread decides everything about the stream, asked by [Command]s, so no lock is held while a device opens. A
//! recording reads the stream itself: while it does, this thread has no stream and waits.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

use super::listener::Listener;
use crate::endpoint::SessionState;
use crate::format::Format;
use crate::listen::{Activity, users};
use crate::metering::Metering;
use crate::refusal::RefusalOwned;
use crate::source::{AudioInput, CaptureStream};
use crate::stream::{Captured, EventOwned, Period, StopCauseOwned, StreamInfoOwned};
use crate::{SessionOwned, StateOwned};

/// How long the thread waits for a block before it looks for a command.
const POLL: Duration = Duration::from_millis(20);

/// The answer to a [Command].
pub(super) type Reply<T> = SyncSender<T>;

/// Work on a closed device: told false while a recording has the stream, it gives back what sends its answer.
pub(super) type Job = Box<dyn FnOnce(bool) -> Box<dyn FnOnce() + Send> + Send>;

/// What the thread is asked.
pub(super) enum Command<S> {
    /// A client listens.
    Listen {
        ask: Ask,
        take_over: bool,
        reply: Reply<Result<Listener, RefusalOwned>>,
    },
    /// A recording opens its stream.
    Record {
        ask: Ask,
        reply: Reply<Result<Claim<S>, RefusalOwned>>,
    },
    /// The recording that joined starts: it gets the running stream; `None` when that ended meanwhile.
    HandOver { reply: Reply<Option<S>> },
    /// The recording ended, with the stream if it still runs.
    Back { stream: Option<S>, reply: Reply<()> },
    /// Runs a job with the listening stream closed, opens that again and then answers.
    Aside { job: Job },
}

/// The stream asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Ask {
    pub(super) format: Format,
    pub(super) period: Period,
}

/// The stream a recording gets.
pub(super) struct Claim<S> {
    pub(super) info: StreamInfoOwned,
    /// The stream, stopped; `None` when the recording joins the one that runs as it starts.
    pub(super) stream: Option<S>,
}

/// Where a recording of the endpoint stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recording {
    None,
    /// It joins the running stream once it starts.
    Joining,
    /// It has the stream.
    Reading,
}

/// The endpoint's stream and who has it.
pub(super) struct Keeper<I: AudioInput> {
    input: Arc<I>,
    id: String,
    metering: Metering,
    linger: Duration,
    /// The stream while this thread reads it.
    running: Option<I::Stream>,
    /// What the last stream was opened as.
    asked: Option<Ask>,
    recording: Recording,
    /// Since when nobody listens to the running stream.
    alone: Option<Instant>,
}

impl<I: AudioInput> Keeper<I> {
    pub(super) const fn new(input: Arc<I>, id: String, metering: Metering, linger: Duration) -> Self {
        Self {
            input,
            id,
            metering,
            linger,
            running: None,
            asked: None,
            recording: Recording::None,
            alone: None,
        }
    }

    /// Answers `commands` until nobody can send one: the server and its recording are gone.
    pub(super) fn run(mut self, commands: &Receiver<Command<I::Stream>>) {
        loop {
            let command = if self.running.is_some() {
                self.read();
                match commands.try_recv() {
                    Ok(command) => command,
                    Err(TryRecvError::Empty) => continue,
                    Err(TryRecvError::Disconnected) => break,
                }
            } else {
                let Ok(command) = commands.recv() else { break };
                command
            };
            self.answer(command);
        }
        self.close();
        self.metering.end_listeners();
    }

    // An asker that went away meanwhile does not read its answer; what it was given drops with it.
    fn answer(&mut self, command: Command<I::Stream>) {
        match command {
            Command::Listen { ask, take_over, reply } => {
                reply.send(self.listen(ask, take_over)).ok();
            }
            Command::Record { ask, reply } => {
                reply.send(self.record(ask)).ok();
            }
            Command::HandOver { reply } => {
                self.recording = Recording::Reading;
                self.metering.restart(Activity::Recording);
                reply.send(self.running.take()).ok();
            }
            Command::Back { stream, reply } => {
                self.back(stream);
                reply.send(()).ok();
            }
            Command::Aside { job } => self.aside(job),
        }
    }

    /// Reads and drops what the stream delivers next, and closes the stream once nobody listened for the linger.
    fn read(&mut self) {
        let Some(stream) = self.running.as_mut() else { return };
        let ended = match stream.next(POLL) {
            Ok(None) => false,
            Ok(Some(captured)) => {
                self.metering.take(&captured);
                matches!(captured, Captured::Event(EventOwned::Stopped { .. }))
            }
            Err(refusal) => {
                let cause = StopCauseOwned::Failed { call: refusal.to_string(), code: 0 };
                self.metering.take(&Captured::Event(EventOwned::Stopped { cause }));
                true
            }
        };
        if ended {
            self.running = None;
            self.metering.end_listeners();
            if self.recording == Recording::None {
                self.metering.set_activity(Activity::Closed);
            }
            return;
        }
        if self.recording != Recording::None || self.metering.listeners() > 0 {
            self.alone = None;
        } else if self.alone.get_or_insert_with(Instant::now).elapsed() >= self.linger {
            self.close();
        }
    }

    /// Stops and closes the running stream.
    fn close(&mut self) {
        self.alone = None;
        if let Some(mut stream) = self.running.take() {
            // The stream goes either way: a refused stop leaves nothing to do but to drop it.
            stream.stop().ok();
            drop(stream);
            self.metering.set_activity(Activity::Closed);
        }
    }

    /// Opens and starts a stream for listeners.
    fn open(&mut self, ask: Ask) -> Result<(), RefusalOwned> {
        let mut stream = self.input.open(&self.id, ask.format, ask.period)?;
        self.metering.begin(stream.info().clone(), Activity::Listening);
        if let Err(refusal) = stream.start() {
            drop(stream);
            self.metering.set_activity(Activity::Closed);
            return Err(refusal);
        }
        self.running = Some(stream);
        self.asked = Some(ask);
        Ok(())
    }

    /// Opens the stream again for the listeners there are; without it their streams end.
    fn open_again(&mut self, ask: Option<Ask>) {
        if self.metering.listeners() == 0 {
            return;
        }
        if ask.is_none_or(|ask| self.open(ask).is_err()) {
            self.metering.end_listeners();
        }
    }

    /// Whether the running stream is the one `ask` would open.
    fn runs(&self, ask: Ask) -> bool {
        let (Some(stream), Some(asked)) = (&self.running, self.asked) else {
            return false;
        };
        let period = match ask.period {
            Period::Default => true,
            Period::Asked { period } => period == stream.info().period,
            Period::Minimum | Period::Unknown(_) => false,
        };
        stream.info().format == ask.format && (period || ask.period == asked.period)
    }

    fn join(&self) -> Result<Listener, RefusalOwned> {
        let counters = self.metering.counters();
        let info = counters.map(|counters| counters.info).ok_or(RefusalOwned::EndpointGone)?;
        Ok(Listener::new(self.metering.clone(), info))
    }

    fn listen(&mut self, ask: Ask, take_over: bool) -> Result<Listener, RefusalOwned> {
        if self.recording != Recording::None || self.runs(ask) {
            return self.join();
        }
        if self.running.is_some() {
            let before = self.asked;
            self.close();
            if let Err(refusal) = self.open(ask) {
                self.open_again(before);
                return Err(refusal);
            }
            return self.join();
        }
        let state = self.input.state(&self.id)?;
        if !take_over && let Some(held) = held(&state) {
            return Err(held);
        }
        match self.open(ask) {
            Ok(()) => self.join(),
            Err(RefusalOwned::InUse) => Err(held(&state).unwrap_or(RefusalOwned::InUse)),
            Err(refusal) => Err(refusal),
        }
    }

    fn record(&mut self, ask: Ask) -> Result<Claim<I::Stream>, RefusalOwned> {
        if self.recording != Recording::None {
            return Err(RefusalOwned::WrongState { what: "a recording of the endpoint has its stream".to_owned() });
        }
        if self.runs(ask)
            && let Some(stream) = &self.running
        {
            let info = stream.info().clone();
            self.recording = Recording::Joining;
            self.metering.set_activity(Activity::Recording);
            return Ok(Claim { info, stream: None });
        }
        let before = self.asked;
        self.close();
        match self.input.open(&self.id, ask.format, ask.period) {
            Ok(stream) => {
                let info = stream.info().clone();
                self.metering.begin(info.clone(), Activity::Recording);
                self.asked = Some(ask);
                self.recording = Recording::Reading;
                Ok(Claim { info, stream: Some(stream) })
            }
            Err(refusal) => {
                self.open_again(before);
                Err(refusal)
            }
        }
    }

    fn back(&mut self, stream: Option<I::Stream>) {
        let joining = core::mem::replace(&mut self.recording, Recording::None) == Recording::Joining;
        if joining {
            // It never started: the stream stayed here, unless it ended meanwhile.
            let runs = self.running.is_some();
            self.metering.set_activity(if runs { Activity::Listening } else { Activity::Closed });
        } else if stream.is_some() {
            self.running = stream;
            self.metering.restart(Activity::Listening);
        } else {
            self.metering.set_activity(Activity::Closed);
            self.open_again(self.asked);
        }
    }

    fn aside(&mut self, job: Job) {
        if self.recording != Recording::None {
            return job(false)();
        }
        let ran = self.running.is_some();
        self.close();
        let answer = job(true);
        if ran {
            self.open_again(self.asked);
        }
        answer();
    }
}

/// The refusal that names the other programs using the device in `state`; `None` when it is free.
fn held(state: &StateOwned) -> Option<RefusalOwned> {
    let users = users(state, std::process::id());
    let sessions = users.into_iter().map(|user| SessionOwned {
        process: user.process,
        name: user.name.or(user.through).unwrap_or_default(),
        state: SessionState::Active,
    });
    let sessions: Vec<_> = sessions.collect();
    (!sessions.is_empty()).then_some(RefusalOwned::Held { reserved: None, sessions })
}
