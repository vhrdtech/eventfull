//! A pipeline that writes down what it sees, and misbehaves where its settings say so (MOD-22). For tests only.
#![forbid(unsafe_code)]

pub mod hostile;
mod judge;
mod logic;
pub mod source;

use eventfull_pipeline::{
    Cause, Events, Gap, Group, Info, Look, Module, Outputs, Pipeline, Port, Result, Samples, Tracks, failed, iq, items,
};
use eventfull_pipeline_testkit::Outcome;
use eventfull_time::Tick;
use shrink_wrap::prelude::*;

pub use judge::{Judge, NO_ITEM};
pub use logic::{Did, Logged, Logic, PICKED, steps};

/// A number.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Number {
    /// It.
    pub value: u16,
}

/// Another type, one byte short of a number.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Short {
    /// A number.
    pub value: u8,
}

/// What the pipeline saw.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Seen {
    /// The input.
    pub from: u16,
    /// The number, that of samples, or 0xffff for a gap.
    pub value: u16,
}

items!(Number, Short, Seen);

/// What the pipeline does wrong.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default))]
pub struct TrialSettings {
    /// It fails at this number; 0 for none.
    pub fails_at: u16,
    /// It puts an item in the past at this number; 0 for none.
    pub late_at: u16,
    /// It panics at this number; 0 for none.
    pub crashes_at: u16,
    /// It works on this number until it is stopped; 0 for none.
    pub hangs_at: u16,
}

impl Group for TrialSettings {
    const ID: &'static str = "org.example.trial";
    const LABEL: &'static str = "Trial";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::TrialSettings);
}

/// What it saw.
pub const SEEN: Port = Port(0);
/// The same, and each break; can be off.
pub const EXTRA: Port = Port(1);

/// Writes down what it sees.
pub struct Trial(TrialSettings);

impl Pipeline for Trial {
    type Settings = TrialSettings;

    fn info() -> Info {
        Info::new("trial", "Trial", "Writes down what it sees.")
            .takes::<Number>("numbers", "Numbers")
            .tracks(0, 4)
            .takes_samples("iq", "IQ", iq())
            .tracks(0, 1)
            .gives::<Seen>("seen", "Seen", Look::line("{value} of {from}"))
            .gives::<Seen>("extra", "Extra", Look::line("{value}"))
            .optional(false)
    }

    fn start(settings: TrialSettings, _tracks: &Tracks) -> Result<Self> {
        Ok(Self(settings))
    }

    fn events(&mut self, _from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        let track = items.track().get();
        let Ok(from) = u16::try_from(track) else {
            return Err(failed("a large number"));
        };
        for item in items.read::<Number>() {
            let value = item.value.value;
            if value != 0 && value == self.0.fails_at {
                return Err(failed("the test's failure"));
            }
            assert!(value == 0 || value != self.0.crashes_at, "the test's crash");
            while value != 0 && value == self.0.hangs_at && !out.stopped() {
                std::thread::yield_now();
            }
            let late = value != 0 && value == self.0.late_at;
            let start = if late { Tick(0) } else { item.start };
            out.put(SEEN, start, &Seen { from, value })?;
            out.put(EXTRA, item.start, &Seen { from, value })?;
        }
        Ok(())
    }

    fn samples(&mut self, _from: Port, samples: Samples<'_>, out: &mut Outputs) -> Result<()> {
        for (at, pair) in samples.values::<i16>()?.as_chunks::<2>().0.iter().enumerate() {
            let value = pair.first().map_or(0, |i| i.unsigned_abs());
            out.put(SEEN, samples.tick(at)?, &Seen { from: 0, value })?;
        }
        Ok(())
    }

    fn gap(&mut self, gap: Gap, out: &mut Outputs) -> Result<()> {
        if gap.cause == Cause::Break {
            out.put(EXTRA, Tick(1_000_000), &Seen { from: 0, value: 0xffff })?;
        }
        Ok(())
    }
}

/// The module.
pub fn module() -> Module {
    Module::new("org.example.trial", "Trial", "1.0.0", "MIT")
        .pipeline::<Trial>()
        .pipeline::<Judge>()
        .pipeline::<Logic<false>>()
        .pipeline::<Logic<true>>()
}

/// The start and the number of each item of the output `label`.
///
/// # Panics
///
/// When there is no such output.
pub fn seen(outcome: &Outcome, label: &str) -> Vec<(i64, u16)> {
    outcome
        .track(label)
        .read::<Seen>()
        .into_iter()
        .map(|((start, _), seen)| (start, seen.value))
        .collect()
}
