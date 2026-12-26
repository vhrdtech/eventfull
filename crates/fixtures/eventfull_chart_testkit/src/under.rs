//! A chart of the app for overlays.

use ve_chart as ve;

/// A chart with a pane of each plane: a voltage and a current over time, a Smith chart, a polar plane in degrees and a
/// triangle.
///
/// # Panics
///
/// Never: its columns are as long as each other.
pub fn under() -> ve::Chart {
    let volts = ve::Series::new(
        ve::Column::Even { start: 0.0, step: 0.1, len: 101 },
        ve::Column::Even { start: 3.2, step: 0.002, len: 101 },
    );
    let volts = volts.expect("columns as long as each other");
    let time = ve::Axis::new("Time", "s").scale(ve::Scale::Time(ve::TimeOrigin::Start));
    let plane = ve::Xy::new(time, ve::Axis::new("Voltage", "V")).right(ve::Axis::new("Current", "A"));
    ve::Chart::new([
        ve::Pane::new(plane, [ve::Layer::new("supply", ve::Mark::Line(volts), ve::Look::series(0))]),
        ve::Pane::new(ve::Smith::in_ohms(50.0), []),
    ])
}
