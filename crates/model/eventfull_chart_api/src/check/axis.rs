//! Axes and scales.

use eventfull_table_api::Region;

use super::structure::{Counts, is_place, unit};
use crate::limits::{EPOCH_MAX, FOLDS_MAX, TEXTS_MAX};
use crate::refused::{at_most, require};
use crate::{AngleUnit, Axis, DecibelOf, Distribution, Relation, Scale, Second, Shown, TimeOrigin, What, Why};

/// The narrowest range beside the larger of its ends: under it neighbouring floats leave no room for ticks.
const NARROW_MIN: f64 = 1e-9;

impl Counts<'_, '_> {
    /// Checks an axis of a pane.
    pub(super) fn axis(&mut self, axis: &Axis<'_>) -> Result<(), Why> {
        self.text_or_none(axis.title)?;
        unit(axis.unit)?;
        scale(axis.scale)?;
        range(axis.scale, axis.range)?;
        let has_names = axis.scale == Scale::Names;
        require(has_names != axis.names.is_empty(), Why::Unfit(What::Scale))?;
        self.texts(&axis.names)?;
        if has_names {
            require(axis.unit.is_empty() && axis.second.is_none(), Why::Unfit(What::Scale))?;
        }
        if let Some(Second { title, unit: of, relation }) = &axis.second {
            self.text_or_none(title)?;
            unit(of)?;
            second(*relation)?;
        }
        self.folds += axis.folds.len();
        at_most(What::Fold, self.folds as u64, FOLDS_MAX as u64)?;
        folds(axis)
    }

    /// Checks the scale of the colours, which has no names, no second number and no folds.
    pub(super) fn heat(&mut self, heat: &Axis<'_>) -> Result<(), Why> {
        let plain = heat.names.is_empty() && heat.second.is_none() && heat.folds.is_empty() && heat.scale != Scale::Names;
        require(plain, Why::Unfit(What::Shade))?;
        self.axis(heat)
    }
}

fn scale(scale: Scale) -> Result<(), Why> {
    let newer = matches!(
        scale,
        Scale::Unknown(_)
            | Scale::Decibel(DecibelOf::Unknown(_))
            | Scale::Angle(AngleUnit::Unknown(_))
            | Scale::Time(TimeOrigin::Unknown(_))
            | Scale::Probability(Distribution::Unknown(_))
    );
    require(!newer, Why::Newer(What::Scale))?;
    match scale {
        Scale::Time(TimeOrigin::Calendar { epoch }) => require((-EPOCH_MAX..=EPOCH_MAX).contains(&epoch), Why::Number(What::Scale)),
        _ => Ok(()),
    }
}

/// Whether a fixed range is wide enough for ticks, and on its scale.
fn range(scale: Scale, range: Shown) -> Result<(), Why> {
    let Region { from, to } = match range {
        Shown::Fit => return Ok(()),
        Shown::Fixed(region) => region,
        Shown::Unknown(_) => return Err(Why::Newer(What::Range)),
    };
    let wide = is_place(from) && is_place(to) && to - from > from.abs().max(to.abs()) * NARROW_MIN;
    require(wide, Why::Number(What::Range))?;
    let is_on = match scale {
        Scale::Log | Scale::Reciprocal | Scale::Decibel(DecibelOf::Power | DecibelOf::Amplitude) => from > 0.0,
        Scale::SquareRoot => from >= 0.0,
        Scale::Probability(_) => from > 0.0 && to < 1.0,
        _ => true,
    };
    require(is_on, Why::Unfit(What::Range))
}

fn second(relation: Relation) -> Result<(), Why> {
    let (times, others) = match relation {
        Relation::Linear { factor, plus } => (factor, [plus, 0.0]),
        Relation::Reciprocal { over, shift, plus } => (over, [shift, plus]),
        Relation::Unknown(_) => return Err(Why::Newer(What::Relation)),
    };
    let fits = is_place(times) && times != 0.0 && others.into_iter().all(is_place);
    require(fits, Why::Number(What::Relation))
}

fn folds(axis: &Axis<'_>) -> Result<(), Why> {
    if axis.folds.is_empty() {
        return Ok(());
    }
    require(matches!(axis.scale, Scale::Linear | Scale::Time(_)), Why::Unfit(What::Fold))?;
    let mut end = f64::NEG_INFINITY;
    for fold in axis.folds.iter() {
        let Region { from, to } = fold.map_err(Why::Bytes)?;
        require(is_place(from) && is_place(to), Why::Number(What::Fold))?;
        require(end < from && from < to, Why::Order(What::Fold))?;
        end = to;
    }
    Ok(())
}

const _: () = assert!(FOLDS_MAX <= TEXTS_MAX, "each fold has its length written on it");
