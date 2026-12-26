//! Authors' mistakes. The kit ends a job for some of them; the others only show when a job runs again in another way.

use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::mem;

use eventfull_pipeline::{
    Events, Gap, Info, Look, Module, NoSettings, OUTPUT_BYTES_MAX, Outputs, Pipeline, Planning, Port, Result, Tracks, failed,
};
use eventfull_time::Tick;
use ww_tape::Ratio64;

use super::PERIOD;
use crate::{Number, Seen};

/// The one output of each pipeline.
const OUT: Port = Port(0);
/// Bytes of an item of [TooMuch].
const ITEM: usize = 1 << 20;

/// A module of the kit whose pipelines each have a mistake, by their ids:
///
/// - `random`: it puts out random numbers.
/// - `batch_size`: it puts out how many items came in the batch.
/// - `batches_at_gap`: after a gap it puts out how many batches came before.
/// - `fails_at_gap`: it cannot go on after a gap.
/// - `off_the_grid`: its samples go on within a period.
/// - `too_much`: it puts out more than 64 MiB in one batch.
pub fn careless() -> Module {
    Module::new("org.example.careless", "Careless", "1.0.0", "MIT")
        .pipeline::<Random>()
        .pipeline::<BatchSize>()
        .pipeline::<BatchesAtGap>()
        .pipeline::<FailsAtGap>()
        .pipeline::<OffTheGrid>()
        .pipeline::<TooMuch>()
}

/// What each of them takes.
fn takes_numbers(id: &str, about: &str) -> Info {
    Info::new(id, id, about).takes::<Number>("numbers", "Numbers").tracks(1, 1)
}

fn gives_seen(id: &str, about: &str) -> Info {
    takes_numbers(id, about).gives::<Seen>("seen", "Seen", Look::line("{value}"))
}

/// Puts out random numbers.
struct Random;

impl Pipeline for Random {
    type Settings = NoSettings;

    fn info() -> Info {
        gives_seen("random", "Puts out random numbers.")
    }

    fn start(_settings: NoSettings, _tracks: &Tracks) -> Result<Self> {
        Ok(Self)
    }

    fn events(&mut self, _from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        for item in items.read::<Number>() {
            // each state has other keys, so the hash of nothing is another number each time
            let [low, high, ..] = RandomState::new().build_hasher().finish().to_le_bytes();
            out.put(OUT, item.start, &Seen { from: 0, value: u16::from_le_bytes([low, high]) })?;
        }
        Ok(())
    }
}

/// Puts out the size of the batch.
struct BatchSize;

impl Pipeline for BatchSize {
    type Settings = NoSettings;

    fn info() -> Info {
        gives_seen("batch_size", "Puts out how many items came at once.")
    }

    fn start(_settings: NoSettings, _tracks: &Tracks) -> Result<Self> {
        Ok(Self)
    }

    fn events(&mut self, _from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        let value = u16::try_from(items.len()).map_err(failed)?;
        for item in items.read::<Number>() {
            out.put(OUT, item.start, &Seen { from: 0, value })?;
        }
        Ok(())
    }
}

/// Puts out its input, and after a gap the number of batches so far.
struct BatchesAtGap {
    batches: u16,
    gap: bool,
}

impl Pipeline for BatchesAtGap {
    type Settings = NoSettings;

    fn info() -> Info {
        gives_seen("batches_at_gap", "Puts out how many batches came before a gap.")
    }

    fn start(_settings: NoSettings, _tracks: &Tracks) -> Result<Self> {
        Ok(Self { batches: 0, gap: false })
    }

    fn events(&mut self, _from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        for item in items.read::<Number>() {
            let value = if mem::take(&mut self.gap) { self.batches } else { item.value.value };
            out.put(OUT, item.start, &Seen { from: 0, value })?;
        }
        self.batches = self.batches.wrapping_add(1);
        Ok(())
    }

    fn gap(&mut self, _gap: Gap, _out: &mut Outputs) -> Result<()> {
        self.gap = true;
        Ok(())
    }
}

/// Puts out its input, and fails at a gap.
struct FailsAtGap;

impl Pipeline for FailsAtGap {
    type Settings = NoSettings;

    fn info() -> Info {
        gives_seen("fails_at_gap", "Fails where items are missing.")
    }

    fn start(_settings: NoSettings, _tracks: &Tracks) -> Result<Self> {
        Ok(Self)
    }

    fn events(&mut self, _from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        for item in items.read::<Number>() {
            out.put(OUT, item.start, &Seen { from: 0, value: item.value.value })?;
        }
        Ok(())
    }

    fn gap(&mut self, _gap: Gap, _out: &mut Outputs) -> Result<()> {
        Err(failed("Nobody thought of a gap."))
    }
}

/// Puts out samples that go on too early.
struct OffTheGrid;

impl Pipeline for OffTheGrid {
    type Settings = NoSettings;

    fn info() -> Info {
        takes_numbers("off_the_grid", "Puts out samples within a period of those before.").gives_samples("level", "Level")
    }

    fn plan(_settings: &NoSettings, _tracks: &Tracks, plan: &mut Planning) -> Result<()> {
        let period = Ratio64::new(PERIOD, 1).ok_or_else(|| failed("a period of no ticks"))?;
        plan.samples::<f32>(OUT, 1, period, None)
    }

    fn start(_settings: NoSettings, _tracks: &Tracks) -> Result<Self> {
        Ok(Self)
    }

    fn events(&mut self, _from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        if let Some(first) = items.read::<Number>().next() {
            let Tick(start) = first.start;
            out.sample(OUT, Tick(start), 0.0_f32)?;
            // the next sample is due a whole period later
            out.sample(OUT, Tick(start.saturating_add(5)), 0.0_f32)?;
        }
        Ok(())
    }
}

/// Puts out more in one batch than a job may hold.
struct TooMuch;

impl Pipeline for TooMuch {
    type Settings = NoSettings;

    fn info() -> Info {
        gives_seen("too_much", "Puts out more than 64 MiB at once.")
    }

    fn start(_settings: NoSettings, _tracks: &Tracks) -> Result<Self> {
        Ok(Self)
    }

    fn events(&mut self, _from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        if let Some(first) = items.read::<Number>().next() {
            let payload = vec![0; ITEM];
            for _ in 0..=OUTPUT_BYTES_MAX / ITEM {
                out.put_bytes(OUT, first.start, &payload)?;
            }
        }
        Ok(())
    }
}
