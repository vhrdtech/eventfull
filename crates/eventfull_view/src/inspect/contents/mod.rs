//! What a track holds, over its whole length (TL-348): the Contents section of the inspector as figures ready to
//! draw, from what `eventfull_spread` counted so far.
//!
//! - [Subject]: what of a track is counted, from its definition alone, so an item type needs no code of its own.
//! - [Subject::figures]: a report of the count as [Figures], in shares of a figure's width and height and in texts.

mod events;
mod grid;
mod numbers;
mod series;

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_field::numbers_of;
use eventfull_spread::{Detail, Lanes, Report, SPREADS_MAX, State, What};
use eventfull_store::GridShape;
use eventfull_time::Clock;
use ww_self::signature::Resolve;
use ww_tape::{TrackDefOwned, TrackKindOwned};

use crate::digits::group_digits;

pub use events::{EventsFigure, FieldRow, FieldShown, ItemBar, RateBars};
pub use grid::{AxisFigure, GridFigure, HeatPicture};
pub use numbers::{Bars, BarsScale, Mark, TimeSpan};
pub use series::{Column, InAll, LaneFigure, LargestFigure, SeriesFigure};

/// What of a track is counted and drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Subject {
    clock: Clock,
    what: What,
    kind: Kind,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Events(events::Fields),
    Series(series::Values),
    Grid(Box<grid::Cells>),
}

impl Subject {
    /// What to count of the track `def`, whose ticks are of `clock`; `bundles` are those of its run and `resolve` is
    /// as [numbers_of] takes it.
    ///
    /// # Errors
    ///
    /// One sentence for a reader that says why the track has no figures.
    pub fn of(
        def: &TrackDefOwned,
        clock: &Clock,
        bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>,
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, String> {
        let (what, kind) = match &def.kind {
            TrackKindOwned::Events(events) => {
                let fields = events::Fields::new(events.ends, numbers_of(def, bundles, resolve));
                (What::Fields(fields.paths()), Kind::Events(fields))
            }
            TrackKindOwned::Series(series) if series.media.is_some() => {
                return Err("Its samples are media packets: it has no numbers to count.".into());
            }
            TrackKindOwned::Series(_) => {
                let (values, kind) = if let Some(shape) = GridShape::of(def) {
                    (shape.lanes, Kind::Grid(grid::Cells::new(shape).into()))
                } else {
                    let values = series::Values::of(def).ok_or("Its samples are of a type without numbers.")?;
                    (values.count(), Kind::Series(values))
                };
                (What::Numbers(Lanes::These(0..values.min(SPREADS_MAX))), kind)
            }
            _ => return Err("This kind of track has no figures yet.".into()),
        };
        Ok(Self { clock: clock.clone(), what, kind })
    }

    /// What a count is asked for.
    pub fn what(&self) -> &What {
        &self.what
    }

    /// What `report` counted, laid out; its work is bounded whatever the track's length.
    pub fn figures(&self, report: &Report) -> Figures {
        let count = Count {
            clock: &self.clock,
            worth: report.worth.to_f64(),
            whole: matches!(report.state, State::Done | State::Following),
        };
        let figure = match (&self.kind, &report.detail) {
            (Kind::Events(fields), Some(Detail::Items(items))) => {
                events::figure(fields, items, &report.spreads, &count).map(Figure::Events)
            }
            (Kind::Series(values), Some(Detail::Samples(samples))) => {
                series::figure(values, samples, &report.spreads, &count).map(Figure::Series)
            }
            (Kind::Grid(cells), Some(Detail::Cells(axes))) => grid::figure(cells, axes, &report.spreads, &count).map(Figure::Grid),
            _ => None,
        };
        Figures {
            figure,
            progress: self.progress(report),
            quiet: self.quiet(report),
        }
    }

    /// What the track holds in a word or two, "6 fields", "12 000 samples"; None before the count knows how much.
    pub fn fact(&self, report: &Report) -> Option<String> {
        let held = report.progress.held;
        let (n, one) = match &self.kind {
            Kind::Events(fields) => (fields.count()? as u64, "field"),
            Kind::Series(_) if held > 0 => (held, "sample"),
            Kind::Grid(cells) if held > 0 => (held.saturating_mul(cells.per_step()), "cell"),
            Kind::Series(_) | Kind::Grid(_) => return None,
        };
        Some(match n {
            0 => format!("no {one}s"),
            1 => format!("1 {one}"),
            n => format!("{} {one}s", group_digits(n)),
        })
    }

    fn progress(&self, report: &Report) -> ProgressShown {
        let (passed, held) = (report.progress.passed, report.progress.held);
        let of = match self.kind {
            Kind::Events(_) => "items",
            Kind::Series(_) => "samples",
            Kind::Grid(_) => "time steps",
        };
        let step = match &report.state {
            State::Counting => Step::Counting,
            State::Following => Step::Following,
            State::Done => Step::Done,
            State::Cancelled => Step::Cancelled,
            State::Failed(e) => Step::Failed(e.to_string()),
        };
        let text = if held == 0 {
            String::new()
        } else {
            format!("{} of {} {of}", group_digits(passed), group_digits(held))
        };
        ProgressShown { step, share: report.progress.share(), text }
    }

    /// What the figures lack, a sentence each.
    fn quiet(&self, report: &Report) -> Vec<String> {
        let mut out = Vec::new();
        let mut say = |n: u64, one: &str, more: &str| match n {
            0 => {}
            1 => out.push(format!("1 {one}")),
            n => out.push(format!("{} {more}", group_digits(n))),
        };
        say(
            report.dropped,
            "was dropped from memory before it was counted.",
            "were dropped from memory before they were counted.",
        );
        let most = |f: fn(&eventfull_spread::Spread) -> u64| report.spreads.iter().map(f).max().unwrap_or(0);
        // an events track without a number field has no spread to say it
        let items = match &report.detail {
            Some(Detail::Items(items)) => items.unread(),
            _ => 0,
        };
        say(
            most(eventfull_spread::Spread::unread).max(items),
            "did not read and is left out.",
            "did not read and are left out.",
        );
        say(
            most(eventfull_spread::Spread::nan),
            "is not a number (NaN) and is left out.",
            "are not a number (NaN) and are left out.",
        );
        say(
            report.spreads.iter().map(|s| s.below().saturating_add(s.above())).max().unwrap_or(0),
            "is infinite and is left out.",
            "are infinite and are left out.",
        );
        match &self.kind {
            Kind::Events(fields) => out.extend(fields.left_out()),
            Kind::Series(values) if values.count() > SPREADS_MAX => {
                out.push(format!("Only the first {SPREADS_MAX} of {} values of a sample are counted.", values.count()));
            }
            Kind::Grid(cells) if cells.values() > 1 => {
                out.push(format!("The figures are of the first of {} values of a cell.", cells.values()));
            }
            Kind::Series(_) | Kind::Grid(_) => {}
        }
        out
    }
}

/// What a report is laid out by.
struct Count<'a> {
    clock: &'a Clock,
    /// A counted number in the track's unit
    worth: f64,
    /// Whether everything the track holds is counted
    whole: bool,
}

/// The Contents section, laid out.
#[derive(Debug, Clone, PartialEq)]
pub struct Figures {
    /// The figures of what is counted; None before the first number.
    pub figure: Option<Figure>,
    /// How far the count is.
    pub progress: ProgressShown,
    /// What the figures lack, a sentence each, for the foot of the page.
    pub quiet: Vec<String>,
}

/// The figures of a track, by its kind.
#[derive(Debug, Clone, PartialEq)]
pub enum Figure {
    /// Of an events track.
    Events(EventsFigure),
    /// Of a series.
    Series(SeriesFigure),
    /// Of a grid.
    Grid(GridFigure),
}

/// How far a count is.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgressShown {
    /// Where it is.
    pub step: Step,
    /// The share counted, 0 to 1.
    pub share: f64,
    /// The same in words, "1 200 of 3 400 items"; empty before it is known.
    pub text: String,
}

/// Where a count is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// It goes on.
    Counting,
    /// Everything there is counted, and the track is still being written.
    Following,
    /// The whole track is counted.
    Done,
    /// Cancelled: what was counted until then is drawn.
    Cancelled,
    /// It broke off, and why.
    Failed(String),
}
