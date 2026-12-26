//! Items in, items out: pulses with short pauses are one burst.

use eventfull_pipeline::{Events, Gap, Group, Info, Look, Outputs, Pipeline, Port, Result, Tracks, items};
use eventfull_time::{Tick, Ticks};
use exact_units::Micros;
use shrink_wrap::prelude::*;

/// A pulse, from its rising edge to its falling edge.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Pulse {
    /// Its height, in steps of the converter.
    pub height: u16,
}

/// Pulses with short pauses between them.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Burst {
    /// How many pulses.
    pub pulses: u32,
    /// The height of the highest, in steps of the converter.
    pub height: u16,
}

/// The time between two bursts.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Pause {
    /// The number of the burst before it, counted from 0.
    pub after: u32,
}

items!(Pulse, Burst, Pause);

/// Which pulses are one burst.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct BurstSettings {
    /// The longest pause within a burst.
    pub pause_max: Micros<u32>,
}

impl Default for BurstSettings {
    fn default() -> Self {
        Self { pause_max: Micros::new(100) }
    }
}

impl Group for BurstSettings {
    const ID: &'static str = "org.example.pipelines.bursts";
    const LABEL: &'static str = "Bursts";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::BurstSettings);
}

/// The outputs, in the order of [Bursts::info].
const BURSTS: Port = Port(0);
const PAUSES: Port = Port(1);

/// Joins pulses into bursts.
pub struct Bursts {
    pause_max: Ticks,
    /// The burst that may still go on: its start, its end so far and what it is
    open: Option<(Tick, Tick, Burst)>,
    /// The end of the burst before
    last: Option<Tick>,
    count: u32,
}

impl Pipeline for Bursts {
    type Settings = BurstSettings;

    fn info() -> Info {
        Info::new("bursts", "Bursts", "Joins pulses with short pauses.")
            .menu("Examples")
            .takes::<Pulse>("pulses", "Pulses")
            .gives::<Burst>("bursts", "Bursts", Look::line("{pulses} pulses").label("{pulses}"))
            .gives::<Pause>("pauses", "Pauses", Look::line("after burst {after}"))
            .optional(false)
    }

    fn start(settings: BurstSettings, tracks: &Tracks) -> Result<Self> {
        Ok(Self {
            pause_max: tracks.first(Port(0))?.ticks(settings.pause_max)?,
            open: None,
            last: None,
            count: 0,
        })
    }

    fn events(&mut self, _from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        for item in items.read::<Pulse>() {
            match &mut self.open {
                Some((_, end, burst)) if item.start.0.saturating_sub(end.0) <= self.pause_max.0 => {
                    *end = item.end.max(*end);
                    burst.pulses = burst.pulses.saturating_add(1);
                    burst.height = burst.height.max(item.value.height);
                }
                _ => {
                    self.close(out)?;
                    self.open = Some((item.start, item.end, Burst { pulses: 1, height: item.value.height }));
                }
            }
        }
        if let Some((start, ..)) = self.open {
            // this burst is still to come, and the pause before it
            out.hold(BURSTS, start)?;
            out.hold(PAUSES, self.last.unwrap_or(start))?;
        }
        Ok(())
    }

    fn gap(&mut self, _gap: Gap, out: &mut Outputs) -> Result<()> {
        self.close(out)?;
        // nobody knows how long the pause is
        self.last = None;
        out.release(PAUSES)
    }

    fn finish(mut self, out: &mut Outputs) -> Result<()> {
        self.close(out)
    }
}

impl Bursts {
    fn close(&mut self, out: &mut Outputs) -> Result<()> {
        let Some((start, end, burst)) = self.open.take() else {
            return Ok(());
        };
        if let Some(last) = self.last {
            out.put(PAUSES, last..start, &Pause { after: self.count.saturating_sub(1) })?;
        }
        out.put(BURSTS, start..end, &burst)?;
        self.last = Some(end);
        self.count = self.count.saturating_add(1);
        Ok(())
    }
}
