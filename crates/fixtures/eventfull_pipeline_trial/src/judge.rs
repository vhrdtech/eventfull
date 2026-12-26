//! A pipeline whose looks say which items are errors and warnings.

use eventfull_pipeline::{Events, Info, Look, NoSettings, Outputs, Pipeline, Planning, Port, Result, Severity, Tracks};

use crate::{Number, Seen};

/// The number for which the judged outputs get bytes that are no item.
pub const NO_ITEM: u16 = 9;

/// The outputs, in order.
const JUDGED: Port = Port(0);
const PLAIN: Port = Port(1);
const OPENED: Port = Port(2);

/// Says of each number how bad it is: 5 is a warning and 7 an error. One output says nothing of that, and the tracks of one
/// appear while it runs.
pub struct Judge;

impl Pipeline for Judge {
    type Settings = NoSettings;

    fn info() -> Info {
        let judged = || {
            Look::line("{value}")
                .severity("value", "5", Severity::Warning)
                .severity("value", "7", Severity::Error)
        };
        Info::new("judge", "Judge", "Says how bad a number is.")
            .takes::<Number>("numbers", "Numbers")
            .gives::<Seen>("judged", "Judged", judged())
            .gives::<Seen>("plain", "Plain", Look::line("{value}"))
            .gives::<Seen>("opened", "Opened", judged())
    }

    fn plan(_settings: &NoSettings, _tracks: &Tracks, plan: &mut Planning) -> Result<()> {
        plan.opens(OPENED);
        Ok(())
    }

    fn start(_settings: NoSettings, _tracks: &Tracks) -> Result<Self> {
        Ok(Self)
    }

    fn events(&mut self, _from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        for item in items.read::<Number>() {
            let value = item.value.value;
            let seen = Seen { from: 0, value };
            out.put(PLAIN, item.start, &seen)?;
            if value == NO_ITEM {
                out.put_bytes(JUDGED, item.start, &[1])?;
                continue;
            }
            out.put(JUDGED, item.start, &seen)?;
            let opened = out.track(OPENED, "parity", if value.is_multiple_of(2) { "even" } else { "odd" })?;
            out.put(opened, item.start, &seen)?;
        }
        Ok(())
    }
}
