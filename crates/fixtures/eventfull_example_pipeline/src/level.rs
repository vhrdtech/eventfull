//! Samples in, samples and items out: the mean power of IQ over windows.

use eventfull_pipeline::{Gap, Group, Info, Look, Outputs, Pipeline, Planning, Port, Result, Samples, Tracks, failed, iq, items};
use eventfull_time::Tick;
use exact_units::units::Item;
use exact_units::{Count, Range};
use shrink_wrap::prelude::*;
use ww_tape::samples::Scalar;
use ww_tape::{ElementDesc, Ratio64};

/// A time in which the power was above the threshold.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct Above {
    /// The highest mean power of a window in it, 1 at full scale.
    pub peak: f32,
}

items!(Above);

/// How the power is taken.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct LevelSettings {
    /// The samples of each window.
    pub window: Count<Item, u32, Range<1, 1048576>>,
    /// The power above which an item begins, 1 at full scale.
    pub threshold: f32,
}

impl Default for LevelSettings {
    fn default() -> Self {
        Self {
            window: Count::<Item, u32, Range<1, 1048576>>::try_new(64).expect("64 is within the range"),
            threshold: 0.25,
        }
    }
}

impl Group for LevelSettings {
    const ID: &'static str = "org.example.pipelines.level";
    const LABEL: &'static str = "Level";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::LevelSettings);

    fn check(&self) -> core::result::Result<(), (&'static str, String)> {
        if self.threshold.is_finite() && self.threshold >= 0.0 {
            Ok(())
        } else {
            Err(("threshold", "The threshold must be 0 or more.".to_owned()))
        }
    }
}

const IQ: Port = Port(0);
/// The outputs, in the order of [Level::info].
const LEVEL: Port = Port(0);
const ABOVE: Port = Port(1);

/// The power of the largest I and Q of 16 bits.
const FULL_SCALE: f64 = 32768.0 * 32768.0;

/// Takes the power of IQ.
pub struct Level {
    settings: LevelSettings,
    /// The window in work: its first tick, its sum of squares and its samples
    window: Option<(Tick, u64, u32)>,
    above: Option<(Tick, Above)>,
    /// The end of the last full window above the threshold
    until: Option<Tick>,
}

impl Pipeline for Level {
    type Settings = LevelSettings;

    fn info() -> Info {
        Info::new("level", "Level", "Mean power of IQ over windows.")
            .menu("Examples")
            .takes_samples("iq", "IQ", iq())
            .gives_samples("level", "Level")
            .gives::<Above>("above", "Above threshold", Look::line("{peak}"))
    }

    fn plan(settings: &LevelSettings, tracks: &Tracks, plan: &mut Planning) -> Result<()> {
        let iq = tracks.first(IQ)?;
        if iq.shape()?.element != ElementDesc::of_scalar(Scalar::I16, 2) {
            return Err(iq.refuse("The level is made of IQ of 16 bits only."));
        }
        // one level per window: the period is exact, whatever the rate
        let (ticks, samples) = iq.period()?.parts();
        let ticks = ticks.checked_mul(settings.window.get().into());
        let period = ticks.and_then(|ticks| Ratio64::new(ticks, samples));
        let period = period.ok_or_else(|| iq.refuse("The window is too long for this rate."))?;
        plan.samples::<f32>(LEVEL, 1, period, None)
    }

    fn start(settings: LevelSettings, _tracks: &Tracks) -> Result<Self> {
        Ok(Self { settings, window: None, above: None, until: None })
    }

    fn samples(&mut self, _from: Port, iq: Samples<'_>, out: &mut Outputs) -> Result<()> {
        for (at, pair) in iq.values::<i16>()?.as_chunks::<2>().0.iter().enumerate() {
            let power: u64 = pair.iter().map(|part| u64::from(part.unsigned_abs()).pow(2)).sum();
            let (start, sum, count) = match self.window {
                Some(window) => window,
                None => (iq.tick(at)?, 0, 0),
            };
            // at most 2^20 samples of 2^31 each
            let (sum, count) = (sum.saturating_add(power), count.saturating_add(1));
            self.window = Some((start, sum, count));
            if count == self.settings.window.get() {
                self.window = None;
                self.level(start, sum, iq.tick(at.saturating_add(1))?, out)?;
            }
        }
        let open = self.above.map(|(start, _)| start).or(self.window.map(|(start, ..)| start));
        if let Some(open) = open {
            out.hold(ABOVE, open)?;
        }
        Ok(())
    }

    fn gap(&mut self, _gap: Gap, out: &mut Outputs) -> Result<()> {
        self.window = None;
        self.end_above(None, out)
    }

    fn finish(mut self, out: &mut Outputs) -> Result<()> {
        self.end_above(None, out)
    }
}

impl Level {
    /// A window from `start` to `end` is full.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "a level is a rounded number; a sum of 2^51 at most is exact in f64"
    )]
    fn level(&mut self, start: Tick, sum: u64, end: Tick, out: &mut Outputs) -> Result<()> {
        let mean = sum as f64 / f64::from(self.settings.window.get()) / FULL_SCALE;
        let level = mean as f32;
        out.sample(LEVEL, start, level)?;
        if level <= self.settings.threshold {
            return self.end_above(Some(start), out);
        }
        match &mut self.above {
            Some((_, above)) => above.peak = above.peak.max(level),
            None => self.above = Some((start, Above { peak: level })),
        }
        self.until = Some(end);
        Ok(())
    }

    /// The power is below the threshold from `at` on; none where nobody knows, after the last full window.
    fn end_above(&mut self, at: Option<Tick>, out: &mut Outputs) -> Result<()> {
        let Some((start, above)) = self.above.take() else { return Ok(()) };
        let end = at.or(self.until).ok_or_else(|| failed("A window has no end."))?;
        out.put(ABOVE, start..end, &above)
    }
}
