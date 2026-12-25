//! The thread that keeps an endpoint's stream while it is listened to, hands it to a recording and takes it back.
//!
//! One thread decides everything about the stream, asked by [Command]s, so no lock is held while a device opens. A
//! recording reads the stream itself: while it does, this thread has no stream and waits.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

use super::listener::Listener;
use crate::endpoint::SessionState;
use crate::format::Format;
use crate::listen::{Activity, users};
use crate::metering::Metering;
use crate::mode::Mode;
use crate::refusal::RefusalOwned;
use crate::source::{AudioInput, CaptureStream};
use crate::stream::{Captured, EventOwned, Period, StopCauseOwned, StreamInfoOwned};
use crate::{SessionOwned, StateOwned};

/// How long the thread waits for a block before it looks for a command.
const POLL: Duration = Duration::from_millis(20);

/// Wait between two tries to share the device again after an exclusive recording.
const RETURN_RETRY: Duration = Duration::from_millis(100);

/// Longest time the system may take to have the device back after an exclusive recording: a sound server finds the card
/// free and sets its source up anew. Past it the listeners' streams end.
const RETURN_WAIT_MAX: Duration = Duration::from_secs(5);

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
pub(super) enum Ask {
    /// With the device to itself.
    Exclusive { format: Format, period: Period },
    /// Through the system's sound engine, at its format.
    Shared { period: Period },
}

impl Ask {
    const fn mode(self) -> Mode {
        match self {
            Self::Exclusive { .. } => Mode::Exclusive,
            Self::Shared { .. } => Mode::Shared,
        }
    }

    const fn period(self) -> Period {
        match self {
            Self::Exclusive { period, .. } | Self::Shared { period } => period,
        }
    }

    /// Opens the stream on `input`, stopped.
    fn open<I: AudioInput>(self, input: &I, id: &str) -> Result<I::Stream, RefusalOwned> {
        match self {
            Self::Exclusive { format, period } => input.open(id, format, period),
            Self::Shared { period } => input.open_shared(id, period),
        }
    }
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
    /// What the listeners asked for last: their stream comes back so after a recording in another mode.
    heard: Option<Ask>,
    /// Until when the listeners' shared stream is tried again, while the system does not have the device back.
    returning: Option<Instant>,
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
            heard: None,
            returning: None,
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
                match self.wait(commands) {
                    Ok(Some(command)) => command,
                    Ok(None) => continue,
                    Err(_gone) => break,
                }
            };
            self.answer(command);
        }
        self.close();
        self.metering.end_listeners();
    }

    /// Waits for a command with no stream running; `None` after another try to bring the listeners' stream back.
    fn wait(&mut self, commands: &Receiver<Command<I::Stream>>) -> Result<Option<Command<I::Stream>>, std::sync::mpsc::RecvError> {
        if self.returning.is_none() {
            return commands.recv().map(Some);
        }
        match commands.recv_timeout(RETURN_RETRY) {
            Ok(command) => Ok(Some(command)),
            Err(RecvTimeoutError::Timeout) => {
                self.come_back();
                Ok(None)
            }
            Err(RecvTimeoutError::Disconnected) => Err(std::sync::mpsc::RecvError),
        }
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
                // The recording is over once its device closed; it does not wait for the listeners' stream.
                let reopens = self.back(stream);
                reply.send(()).ok();
                if reopens {
                    self.returning = Some(Instant::now() + RETURN_WAIT_MAX);
                    self.come_back();
                }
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
        let mut stream = ask.open(&*self.input, &self.id)?;
        self.metering.begin(stream.info().clone(), Activity::Listening);
        if let Err(refusal) = stream.start() {
            drop(stream);
            self.metering.set_activity(Activity::Closed);
            return Err(refusal);
        }
        self.running = Some(stream);
        self.asked = Some(ask);
        self.returning = None;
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

    /// Opens the listeners' stream as they asked it, after a recording closed its own. A shared one is tried until the
    /// system has the device back; then, or at a refusal of an exclusive one, the listeners' streams end.
    fn come_back(&mut self) {
        let Some(until) = self.returning else { return };
        let ask = self.heard.filter(|_| self.metering.listeners() > 0);
        let Some(ask) = ask else {
            self.returning = None;
            return;
        };
        if self.open(ask).is_err() && (ask.mode() != Mode::Shared || Instant::now() >= until) {
            self.returning = None;
            self.metering.end_listeners();
        }
    }

    /// Whether the running stream is the one `ask` would open.
    fn runs(&self, ask: Ask) -> bool {
        let (Some(stream), Some(asked)) = (&self.running, self.asked) else {
            return false;
        };
        let format = match ask {
            Ask::Exclusive { format, .. } => stream.info().format == format,
            Ask::Shared { .. } => true,
        };
        let period = match ask.period() {
            Period::Default => true,
            Period::Asked { period } => period == stream.info().period,
            Period::Minimum | Period::Unknown(_) => false,
        };
        ask.mode() == asked.mode() && format && (period || ask.period() == asked.period())
    }

    fn join(&self) -> Result<Listener, RefusalOwned> {
        let counters = self.metering.counters();
        let info = counters.map(|counters| counters.info).ok_or(RefusalOwned::EndpointGone)?;
        Ok(Listener::new(self.metering.clone(), info))
    }

    fn listen(&mut self, ask: Ask, take_over: bool) -> Result<Listener, RefusalOwned> {
        let listener = self.listener(ask, take_over)?;
        self.heard = Some(ask);
        Ok(listener)
    }

    fn listener(&mut self, ask: Ask, take_over: bool) -> Result<Listener, RefusalOwned> {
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
        if ask.mode() == Mode::Shared {
            self.open(ask)?;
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
        self.returning = None;
        match ask.open(&*self.input, &self.id) {
            Ok(stream) => {
                let info = stream.info().clone();
                self.metering.begin(info.clone(), Activity::Recording);
                self.asked = Some(ask);
                self.recording = Recording::Reading;
                Ok(Claim { info, stream: Some(stream) })
            }
            Err(refusal) => {
                // A shared stream needs the system to have the device back first.
                if before.map(Ask::mode) == Some(Mode::Shared) && self.metering.listeners() > 0 {
                    self.returning = Some(Instant::now() + RETURN_WAIT_MAX);
                    self.come_back();
                } else {
                    self.open_again(before);
                }
                Err(refusal)
            }
        }
    }

    /// Takes the stream back from a recording that ended; true when the listeners' stream is to be opened again.
    fn back(&mut self, stream: Option<I::Stream>) -> bool {
        let joining = core::mem::replace(&mut self.recording, Recording::None) == Recording::Joining;
        if joining {
            // It never started: the stream stayed here, unless it ended meanwhile.
            let runs = self.running.is_some();
            self.metering.set_activity(if runs { Activity::Listening } else { Activity::Closed });
            return false;
        }
        let heard = self.heard.or(self.asked).map(Ask::mode);
        if stream.is_some() && heard == self.asked.map(Ask::mode) {
            self.running = stream;
            self.metering.restart(Activity::Listening);
            return false;
        }
        // The listeners share the device: the recording's hold on it ends with the recording.
        self.running = stream;
        self.close();
        self.metering.set_activity(Activity::Closed);
        self.metering.listeners() > 0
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
