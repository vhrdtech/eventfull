//! What a chart of the app has for layers of a module to lie on.

use eventfull_chart_api::{
    AngleUnit, Counted, CountedOwned, DecibelOf, Distribution, Ground, On, OnOwned, Scale, TimeOrigin, Zero, names_key,
};
use ve_chart as ve;

/// The panes of a chart, as [Offered::grounds](eventfull_chart_api::Offered::grounds) takes them.
#[derive(Debug, Clone, PartialEq)]
pub struct Grounds<'a>(Vec<Ground<'a>>);

impl<'a> Grounds<'a> {
    /// Those of `chart`. A pane that has the axis of the one before it counts what that one counts. They end before a
    /// plane or a scale that this version does not know.
    pub fn of(chart: &'a ve::Chart) -> Self {
        let mut before: Option<[Counted<'a>; 2]> = None;
        let grounds = chart.panes.iter().map_while(|pane| {
            let on = match &pane.plane {
                ve::Plane::Xy(xy) => {
                    let of = |of: &'a ve::AxisOf, place: usize| match of {
                        ve::AxisOf::Own(axis) => counted(axis),
                        ve::AxisOf::Before => before.as_ref()?.get(place).cloned(),
                    };
                    let [x, y] = [of(&xy.x, 0)?, of(&xy.y, 1)?];
                    before = Some([x.clone(), y.clone()]);
                    let right = match &xy.right {
                        Some(axis) => Some(counted(axis)?),
                        None => None,
                    };
                    On::Xy { x, y, right }
                }
                ve::Plane::Smith(smith) => On::Smith { reference: smith.reference },
                ve::Plane::Polar(polar) => On::Polar {
                    angle: angle(polar.angle),
                    zero: match polar.zero {
                        ve::Zero::Right => Zero::Right,
                        ve::Zero::Up => Zero::Up,
                    },
                    radius: counted(&polar.radius)?,
                },
                ve::Plane::Triangle(triangle) => On::Triangle { whole: triangle.whole },
                _ => return None,
            };
            let has_colours = pane
                .layers
                .iter()
                .any(|layer| layer.shades.is_some() || matches!(layer.mark, ve::Mark::Cells { .. }));
            Some(Ground { on, has_colours })
        });
        Self(grounds.collect())
    }

    /// The panes, in their order.
    pub fn list(&self) -> &[Ground<'a>] {
        &self.0
    }
}

/// Whether a layer that means `over` may lie on `ground`. The checker asked the same of what was offered; the chart may be
/// another by now.
pub(crate) fn fits(over: &OnOwned, ground: &On<'_>) -> bool {
    let same = |a: &CountedOwned, b: &Counted<'_>| a.unit == b.unit && a.scale == b.scale && a.names == b.names;
    match (over, ground) {
        (OnOwned::Xy { x, y, right }, On::Xy { x: of_x, y: of_y, right: of_right }) => {
            let fits_right = right.as_ref().is_none_or(|right| of_right.as_ref().is_some_and(|of| same(right, of)));
            same(x, of_x) && same(y, of_y) && fits_right
        }
        (OnOwned::Smith { reference }, On::Smith { reference: of }) => reference == of,
        (OnOwned::Polar { angle, zero, radius }, On::Polar { angle: of_angle, zero: of_zero, radius: of }) => {
            angle == of_angle && zero == of_zero && same(radius, of)
        }
        (OnOwned::Triangle { whole }, On::Triangle { whole: of }) => whole == of,
        _ => false,
    }
}

fn counted(axis: &ve::Axis) -> Option<Counted<'_>> {
    let scale = match axis.scale {
        ve::Scale::Linear => Scale::Linear,
        ve::Scale::Log => Scale::Log,
        ve::Scale::Decibel(ve::DecibelOf::Level) => Scale::Decibel(DecibelOf::Level),
        ve::Scale::Decibel(ve::DecibelOf::Power) => Scale::Decibel(DecibelOf::Power),
        ve::Scale::Decibel(ve::DecibelOf::Amplitude) => Scale::Decibel(DecibelOf::Amplitude),
        ve::Scale::Angle(unit) => Scale::Angle(angle(unit)),
        ve::Scale::Time(ve::TimeOrigin::Start) => Scale::Time(TimeOrigin::Start),
        ve::Scale::Time(ve::TimeOrigin::Calendar { epoch }) => Scale::Time(TimeOrigin::Calendar { epoch }),
        ve::Scale::SquareRoot => Scale::SquareRoot,
        ve::Scale::Reciprocal => Scale::Reciprocal,
        ve::Scale::Probability(ve::Distribution::Normal) => Scale::Probability(Distribution::Normal),
        ve::Scale::Probability(ve::Distribution::Weibull) => Scale::Probability(Distribution::Weibull),
        ve::Scale::Names => Scale::Names,
        _ => return None,
    };
    let names = match scale {
        Scale::Names => names_key(axis.names.iter().map(String::as_str)),
        _ => 0,
    };
    Some(Counted { unit: axis.unit.symbol(), scale, names })
}

const fn angle(unit: ve::AngleUnit) -> AngleUnit {
    match unit {
        ve::AngleUnit::Degrees => AngleUnit::Degrees,
        ve::AngleUnit::Radians => AngleUnit::Radians,
        ve::AngleUnit::Turns => AngleUnit::Turns,
    }
}
