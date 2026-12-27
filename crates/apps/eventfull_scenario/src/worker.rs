//! A scenario's steps on a thread of their own: [Worker] takes [Command]s and tells [Event]s, so a window stays live
//! while a step runs.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel};

use crate::run::{Made, Options, StepRun};
use crate::scenario::{ScenarioEntry, Stage, StepInfo};

/// Events the worker holds for its owner before it waits: a step tells three at most, so this is many steps.
const EVENTS_MAX: usize = 64;
/// Commands the worker holds before it refuses more.
const COMMANDS_MAX: usize = 4;

/// What the owner asks the worker to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Run the next step.
    Step,
    /// Run every step left.
    RunAll,
}

/// What happened on the worker, in order.
#[derive(Debug, Clone)]
pub enum Event {
    /// The scenario was made: its steps, and its stage before the first.
    Made { steps: &'static [StepInfo], stage: Stage },
    /// The scenario refused to be made; the worker ends.
    NotMade(String),
    /// Step `i` started.
    Started(usize),
    /// A step ended, and the stage after it.
    Done { step: StepRun, stage: Stage },
    /// Step `i` failed; no more steps run.
    Failed { step: usize, why: String },
    /// Every step ran.
    Finished,
}

/// Why the worker did not take a command or did not start.
#[derive(Debug)]
pub enum WorkerError {
    /// The thread could not be started.
    Spawn(std::io::Error),
    /// As many commands wait already as the worker holds.
    Busy,
    /// The worker has ended.
    Ended,
}

impl std::fmt::Display for WorkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn(e) => write!(f, "starting the worker: {e}"),
            Self::Busy => write!(f, "the worker has {COMMANDS_MAX} commands waiting"),
            Self::Ended => write!(f, "the worker has ended"),
        }
    }
}

impl std::error::Error for WorkerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Spawn(e) => Some(e),
            Self::Busy | Self::Ended => None,
        }
    }
}

/// A scenario run on a thread of its own, one step per [Command::Step].
///
/// Dropping it lets the thread go: the thread ends at its next event, after the step it runs, and its scratch folder
/// goes with it. Nothing waits for that.
pub struct Worker {
    commands: SyncSender<Command>,
    events: Receiver<Event>,
}

impl Worker {
    /// Makes `entry` with `options` on a new thread; `wake` is called after each event, so a window repaints.
    pub fn spawn(entry: &'static ScenarioEntry, options: Options, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self, WorkerError> {
        let (commands, command_rx) = sync_channel(COMMANDS_MAX);
        let (event_tx, events) = sync_channel(EVENTS_MAX);
        std::thread::Builder::new()
            .name(format!("scenario {}", entry.name))
            .spawn(move || {
                // Locals drop in reverse order, on a panic too: the commands' end goes before the events', so a send
                // is refused once [Worker::wait] says the worker ended.
                let tell = Tell { tx: event_tx, wake };
                let commands = command_rx;
                work(entry, &options, &commands, &tell);
            })
            .map_err(WorkerError::Spawn)?;
        Ok(Self { commands, events })
    }

    /// Asks for `c`.
    pub fn send(&self, c: Command) -> Result<(), WorkerError> {
        self.commands.try_send(c).map_err(|e| match e {
            TrySendError::Full(_) => WorkerError::Busy,
            TrySendError::Disconnected(_) => WorkerError::Ended,
        })
    }

    /// The events told since the last call, in order, without waiting.
    pub fn poll(&self) -> Vec<Event> {
        let mut out = Vec::new();
        loop {
            match self.events.try_recv() {
                Ok(e) => out.push(e),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return out,
            }
        }
    }

    /// The next event, waiting for it; None once the worker has ended and told everything. [Worker::send] is refused
    /// from then on.
    pub fn wait(&self) -> Option<Event> {
        self.events.recv().ok()
    }
}

/// Where the worker tells its events.
struct Tell {
    tx: SyncSender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Tell {
    /// Tells `e`; false once the owner is gone.
    fn tell(&self, e: Event) -> bool {
        let sent = self.tx.send(e).is_ok();
        (self.wake)();
        sent
    }
}

/// The worker's thread: make the scenario, then run steps as asked until done, failed, or the owner is gone.
fn work(entry: &ScenarioEntry, options: &Options, commands: &Receiver<Command>, tell: &Tell) {
    let mut made = match Made::new(entry, options) {
        Ok(m) => m,
        Err(e) => {
            tell.tell(Event::NotMade(e.to_string()));
            return;
        }
    };
    let steps = made.scenario.steps();
    if !tell.tell(Event::Made { steps, stage: made.scenario.stage() }) {
        return;
    }
    let mut next = 0;
    while let Ok(c) = commands.recv() {
        loop {
            if next >= steps.len() {
                break;
            }
            if !tell.tell(Event::Started(next)) {
                return;
            }
            let told = match made.step(next) {
                Ok(step) => {
                    next += 1;
                    tell.tell(Event::Done { step, stage: made.scenario.stage() }) && (next < steps.len() || tell.tell(Event::Finished))
                }
                Err(e) => {
                    tell.tell(Event::Failed { step: next, why: e.to_string() });
                    return;
                }
            };
            if !told {
                return;
            }
            if c == Command::Step {
                break;
            }
        }
    }
}
