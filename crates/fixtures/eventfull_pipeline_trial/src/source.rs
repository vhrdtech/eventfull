//! Sources that write down what they are told, and misbehave where their settings say so (MOD-30).

use std::collections::VecDeque;
use std::time::Duration;

use eventfull_module_api::{NeedsOwned, PermissionKindOwned, PermissionOwned};
use eventfull_pipeline::{Going, Group, Info, Look, Module, Opened, Outputs, Planning, Port, Result, Source, Turn, failed};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::{ClockKey, ClockOrigin, ClockRate, ClockResolution, Magnitude};

use crate::{Number, Seen};

/// The opener that the sources ask for.
pub const OPENER: &str = "org.example.trial.wire";
/// How long [Ticking] waits between two of its numbers.
pub const PAUSE: Duration = Duration::from_secs(1);
/// The output of each source.
const OUT: Port = Port(0);

/// What a source listens to, and what it does wrong.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq, Default))]
pub struct SourceSettingsOwned {
    /// What is opened first, some of them at once.
    pub what: Vec<String>,
    /// What is opened beside it.
    pub also: String,
    /// It panics at this number; 0 for none.
    pub crashes_at: u16,
    /// It is over after this number; 0 for none.
    pub last: u16,
    /// It puts nothing out after this number, and still says how far it is; 0 for none.
    pub quiet_after: u16,
    /// Its times are the time of day as the PC says it, which may step back.
    pub is_by_day: bool,
}

impl Group for SourceSettingsOwned {
    const ID: &'static str = "org.example.trial_source";
    const LABEL: &'static str = "Trial source";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::source::SourceSettingsOwned);
}

/// Reads numbers of 2 bytes, little end first, from one or two things that the app opens. Each is an item at its own value on
/// a clock without a known zero.
pub struct Listening<const PLACES: u16> {
    settings: SourceSettingsOwned,
    /// The first half of a number, for each place
    half: [Option<u8>; 2],
}

impl<const PLACES: u16> Source for Listening<PLACES> {
    type Settings = SourceSettingsOwned;

    fn info() -> Info {
        let info = Info::new(if PLACES == 1 { "listening" } else { "both" }, "Listening", "Writes down what it reads.")
            .source()
            .opens(OPENER, SourceSettingsOwned::ID, "what");
        let info = if PLACES == 1 {
            info
        } else {
            info.opens(OPENER, SourceSettingsOwned::ID, "also")
        };
        info.gives::<Seen>("seen", "Seen", Look::line("{value} of {from}"))
    }

    fn plan(_: &SourceSettingsOwned, plan: &mut Planning) -> Result<()> {
        let one = Magnitude::ONE;
        plan.clock(ClockKey::new(7), "wire", ClockOrigin::Free, ClockRate::new(one), ClockResolution::new(one));
        plan.options(0, vec![1, 2, 3]);
        Ok(())
    }

    fn start(settings: SourceSettingsOwned) -> Result<Self> {
        Ok(Self { settings, half: [None; 2] })
    }

    fn opened(&mut self, place: u16, news: Opened<'_>, out: &mut Outputs) -> Result<()> {
        let half = self.half.get_mut(usize::from(place)).ok_or_else(|| failed("a third place"))?;
        match news {
            Opened::Open | Opened::End(None) => Ok(()),
            Opened::Bytes(bytes) => bytes.iter().try_for_each(|byte| {
                let Some(low) = half.take() else {
                    *half = Some(*byte);
                    return Ok(());
                };
                let value = u16::from_le_bytes([low, *byte]);
                assert!(value == 0 || value != self.settings.crashes_at, "the test's crash");
                out.put(OUT, Tick(value.into()), &Seen { from: place, value })
            }),
            Opened::Lost(items) => {
                *half = None;
                out.lost(OUT, items)
            }
            Opened::End(Some(why)) => Err(failed(why)),
        }
    }

    fn poll(&mut self, _: &mut Turn<'_>, _: &mut Outputs) -> Result<Going> {
        Ok(Going::On)
    }
}

/// Counts up by itself, one number for each [PAUSE], on a clock of the PC.
pub struct Ticking {
    settings: SourceSettingsOwned,
    /// The numbers not put out yet
    next: VecDeque<u16>,
    due: Option<Duration>,
}

impl Source for Ticking {
    type Settings = SourceSettingsOwned;

    fn info() -> Info {
        Info::new("ticking", "Ticking", "Counts up.")
            .source()
            .gives::<Number>("number", "Number", Look::line("{value}"))
    }

    fn start(settings: SourceSettingsOwned) -> Result<Self> {
        Ok(Self { settings, next: (1..=u16::MAX).collect(), due: None })
    }

    fn poll(&mut self, turn: &mut Turn<'_>, out: &mut Outputs) -> Result<Going> {
        let due = self.due.unwrap_or(turn.now());
        if turn.now() >= due {
            let value = self.next.pop_front().ok_or_else(|| failed("no number left"))?;
            assert!(value != self.settings.crashes_at, "the test's crash");
            let at = if self.settings.is_by_day {
                let utc = turn.utc().ok_or_else(|| failed("no time of day"))?;
                Tick(i64::try_from(utc.as_nanos()).map_err(failed)?)
            } else {
                turn.tick()?
            };
            let is_quiet = self.settings.quiet_after != 0 && value > self.settings.quiet_after;
            if is_quiet {
                out.reached(OUT, at)?;
            } else {
                out.put(OUT, at, &Number { value })?;
            }
            if value == self.settings.last {
                return Ok(Going::Over);
            }
            self.due = Some(due.saturating_add(PAUSE));
        }
        turn.wake_at(self.due.unwrap_or(due));
        Ok(Going::On)
    }
}

/// The module of the sources.
pub fn module() -> Module {
    let wire = PermissionOwned {
        required: false,
        kind: PermissionKindOwned::Opener(OPENER.to_owned()),
        reason: "Reads what the test sends.".to_owned(),
    };
    Module::new("org.example.trial_source", "Trial source", "1.0.0", "MIT")
        .needs(NeedsOwned { permissions: vec![wire], ..NeedsOwned::default() })
        .source::<Listening<1>>()
        .source::<Listening<2>>()
        .source::<Ticking>()
}
