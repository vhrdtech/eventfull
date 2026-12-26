//! Planes, axes and scales.

use eventfull_chart_api::{
    AngleUnit, AxisOfOwned, AxisOwned, DecibelOf, Distribution, PlaneOwned, PolarOwned, Relation, Scale, SecondOwned, Shown, TimeOrigin,
    TriangleOwned, XyOwned, Zero,
};
use ve_chart as ve;

/// Why a part cannot be drawn.
pub(crate) enum Bad {
    /// It is of a kind that this version does not know.
    Newer,
    /// Its range is none.
    Range,
    /// The chart does not take its data.
    Data(ve::DataError),
}

impl From<ve::DataError> for Bad {
    fn from(cause: ve::DataError) -> Self {
        Self::Data(cause)
    }
}

pub(crate) fn plane(plane: &PlaneOwned) -> Result<ve::Plane, Bad> {
    Ok(match plane {
        PlaneOwned::Xy(XyOwned { x, y, right, square }) => {
            let mut xy = ve::Xy::new(axis_of(x)?, axis_of(y)?);
            if let Some(right) = right {
                xy = xy.right(axis(right)?);
            }
            if *square { xy.square().into() } else { xy.into() }
        }
        PlaneOwned::Smith(smith) => smith.reference.map_or_else(ve::Smith::default, ve::Smith::in_ohms).into(),
        PlaneOwned::Polar(PolarOwned { angle, zero, radius }) => {
            let zero = match zero {
                Zero::Right => ve::Zero::Right,
                Zero::Up => ve::Zero::Up,
                Zero::Unknown(_) => return Err(Bad::Newer),
            };
            ve::Polar::new(angle_unit(*angle)?, zero, axis(radius)?).into()
        }
        PlaneOwned::Triangle(TriangleOwned { right, top, left, whole }) => {
            ve::Triangle::new([right.as_str(), top.as_str(), left.as_str()], *whole).into()
        }
        PlaneOwned::Unknown(_) => return Err(Bad::Newer),
    })
}

fn axis_of(of: &AxisOfOwned) -> Result<ve::AxisOf, Bad> {
    match of {
        AxisOfOwned::Own(own) => Ok(axis(own)?.into()),
        AxisOfOwned::Before => Ok(ve::AxisOf::Before),
        AxisOfOwned::Unknown(_) => Err(Bad::Newer),
    }
}

/// An axis of a pane, or the scale of the colours.
pub(crate) fn axis(from: &AxisOwned) -> Result<ve::Axis, Bad> {
    let AxisOwned { title, unit, scale: on, range, reversed, second, names, folds } = from;
    let mut axis = if *on == Scale::Names {
        ve::Axis::of_names(title.as_str(), names.iter().map(String::as_str))
    } else {
        ve::Axis::new(title.as_str(), unit.as_str()).scale(scale(*on)?)
    };
    match range {
        Shown::Fit => {}
        // the checker let it through, so it is a range
        Shown::Fixed(range) => axis = axis.over(ve::Span::new(range.from, range.to).ok_or(Bad::Range)?),
        Shown::Unknown(_) => return Err(Bad::Newer),
    }
    if *reversed {
        axis = axis.reversed();
    }
    if let Some(SecondOwned { title, unit, relation }) = second {
        let relation = match *relation {
            Relation::Linear { factor, plus } => ve::Relation::Linear { factor, plus },
            Relation::Reciprocal { over, shift, plus } => ve::Relation::Reciprocal { over, shift, plus },
            Relation::Unknown(_) => return Err(Bad::Newer),
        };
        axis = axis.second(ve::Second::new(title.as_str(), unit.as_str(), relation));
    }
    if !folds.is_empty() {
        axis = axis.folded(ve::Folds::new(folds.iter().map(|fold| [fold.from, fold.to]))?);
    }
    Ok(axis)
}

fn scale(scale: Scale) -> Result<ve::Scale, Bad> {
    Ok(match scale {
        Scale::Linear => ve::Scale::Linear,
        Scale::Log => ve::Scale::Log,
        Scale::Decibel(DecibelOf::Level) => ve::Scale::Decibel(ve::DecibelOf::Level),
        Scale::Decibel(DecibelOf::Power) => ve::Scale::Decibel(ve::DecibelOf::Power),
        Scale::Decibel(DecibelOf::Amplitude) => ve::Scale::Decibel(ve::DecibelOf::Amplitude),
        Scale::Angle(unit) => ve::Scale::Angle(angle_unit(unit)?),
        Scale::Time(TimeOrigin::Start) => ve::Scale::Time(ve::TimeOrigin::Start),
        Scale::Time(TimeOrigin::Calendar { epoch }) => ve::Scale::Time(ve::TimeOrigin::Calendar { epoch }),
        Scale::SquareRoot => ve::Scale::SquareRoot,
        Scale::Reciprocal => ve::Scale::Reciprocal,
        Scale::Probability(Distribution::Normal) => ve::Scale::Probability(ve::Distribution::Normal),
        Scale::Probability(Distribution::Weibull) => ve::Scale::Probability(ve::Distribution::Weibull),
        Scale::Names => ve::Scale::Names,
        Scale::Decibel(DecibelOf::Unknown(_))
        | Scale::Time(TimeOrigin::Unknown(_))
        | Scale::Probability(Distribution::Unknown(_))
        | Scale::Unknown(_) => return Err(Bad::Newer),
    })
}

const fn angle_unit(unit: AngleUnit) -> Result<ve::AngleUnit, Bad> {
    match unit {
        AngleUnit::Degrees => Ok(ve::AngleUnit::Degrees),
        AngleUnit::Radians => Ok(ve::AngleUnit::Radians),
        AngleUnit::Turns => Ok(ve::AngleUnit::Turns),
        AngleUnit::Unknown(_) => Err(Bad::Newer),
    }
}
