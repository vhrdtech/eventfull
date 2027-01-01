//! A decoder of digital signals: it writes down what each signal of a bank does, and puts the bank out again (FEED-11).

use std::collections::BTreeMap;

use eventfull_pipeline::signal::{GapCause, Levels, ReadError, Repeats, SignalRead, Step};
use eventfull_pipeline::{Info, Look, NoSettings, Outputs, Pipeline, Planning, Port, Result, Signals, Tracks, failed, items};
use eventfull_time::{Tick, TickSpan};
use shrink_wrap::prelude::*;

/// The signals that the pipeline takes that picks some.
pub const PICKED: [u32; 2] = [1, 3];

/// What it does with its bank, in order.
const STEPS: Port = Port(0);
const COPY: Port = Port(1);

/// Something that a signal did.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord))]
pub struct Logged {
    /// Which signal.
    pub signal: u32,
    /// 0: it is not known any more, 1: it is known again, 2: it changed.
    pub what: u8,
    /// The levels of its first 64 wires, as a number.
    pub level: u64,
}

items!(Logged);

/// What one signal does, step by step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Did<'a> {
    /// It is not known from here on.
    Lost(GapCause),
    /// It is known from here on.
    Known(Levels<'a>),
    /// It changed.
    Changed(Levels<'a>),
}

/// Tells `told` what a signal does over `span`. `is_known` says whether it was known before, and then whether it is after:
/// the spans of a signal read one after another tell what one read over all of them does.
///
/// # Errors
///
/// The signal does not read, or `told` fails.
pub fn steps<E: From<ReadError>>(
    signal: &dyn SignalRead,
    span: TickSpan,
    is_known: &mut bool,
    mut told: impl FnMut(Tick, Did<'_>) -> Result<(), E>,
) -> Result<(), E> {
    let mut cursor = signal.changes(span, Repeats::Last)?;
    loop {
        match cursor.next()? {
            Step::Start { .. } => {}
            Step::Changes(changes) => {
                for (tick, level) in changes.iter() {
                    told(Tick(tick), Did::Changed(level))?;
                }
            }
            Step::Gap { span, cause, then } => {
                if std::mem::replace(is_known, then.is_some()) {
                    told(span.start(), Did::Lost(cause))?;
                }
                if let Some(level) = then {
                    told(span.end(), Did::Known(level))?;
                }
            }
            Step::Held(_) | Step::End(_) => return Ok(()),
        }
    }
}

impl Logged {
    /// What `signal` did, as it is written down.
    pub fn of(signal: u32, did: Did<'_>) -> Self {
        let (what, level) = match did {
            Did::Lost(_) => (0, 0),
            Did::Known(level) => (1, first(level)),
            Did::Changed(level) => (2, first(level)),
        };
        Self { signal, what, level }
    }
}

fn first(level: Levels<'_>) -> u64 {
    level.value.first().copied().unwrap_or_default()
}

/// Writes down what the signals of a bank do and puts them out again: all of them, or the [PICKED] ones where `PICKS`.
#[derive(Default)]
pub struct Logic<const PICKS: bool> {
    known: BTreeMap<u32, bool>,
}

/// What stops a read.
struct Stop(eventfull_pipeline::Error);

impl From<ReadError> for Stop {
    fn from(error: ReadError) -> Self {
        Self(failed(error))
    }
}

impl<const PICKS: bool> Pipeline for Logic<PICKS> {
    type Settings = NoSettings;

    fn info() -> Info {
        let (id, label) = if PICKS { ("logic-some", "Some logic") } else { ("logic", "Logic") };
        Info::new(id, label, "Writes down what digital signals do.")
            .takes_signals("bank", "Bank")
            .gives::<Logged>("steps", "Steps", Look::line("{signal}: {level}"))
            .gives_signals("copy", "Copy")
            .optional(true)
    }

    fn plan(_settings: &NoSettings, tracks: &Tracks, plan: &mut Planning) -> Result<()> {
        let track = tracks.first(Port(0))?;
        if PICKS {
            plan.only(track.number(), PICKED)?;
        }
        plan.bank(COPY, track.bank()?.clone())
    }

    fn start(_settings: NoSettings, _tracks: &Tracks) -> Result<Self> {
        Ok(Self::default())
    }

    fn levels(&mut self, _from: Port, bank: Signals<'_>, out: &mut Outputs) -> Result<()> {
        let mut all = Vec::new();
        for signal in bank.signals() {
            let is_known = self.known.entry(signal).or_default();
            let read = bank.read(signal)?;
            let done = steps(&read, bank.span(), is_known, |at, did| {
                all.push((at, Logged::of(signal, did)));
                match did {
                    Did::Lost(cause) => out.lose(COPY, signal, at, cause),
                    Did::Known(level) | Did::Changed(level) => out.change(COPY, signal, at, level),
                }
                .map_err(Stop)
            });
            done.map_err(|Stop(error)| error)?;
        }
        // the signals were read one after another, and items come in order
        all.sort_by_key(|(at, logged)| (*at, logged.signal));
        all.iter().try_for_each(|(at, logged)| out.put(STEPS, *at, logged))
    }
}
