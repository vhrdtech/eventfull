//! The parts of a drawing, in the form most charts have them. Every field can still be set after.

use eventfull_chart_api::{
    AxisOfOwned, AxisOwned, Data, FieldOwned, FieldValuesOwned, LayerOwned, Look, MarkOwned, PaneOwned, PlaneOwned, Role, Scale,
    SeriesOwned, Shown, Side, VALUE_MAX, XyOwned,
};

/// An axis of numbers that fits what is on it. A `title` or `unit` may be empty.
pub fn axis(title: &str, unit: &str) -> AxisOwned {
    AxisOwned {
        title: title.to_owned(),
        unit: unit.to_owned(),
        scale: Scale::Linear,
        range: Shown::Fit,
        reversed: false,
        second: None,
        names: Vec::new(),
        folds: Vec::new(),
    }
}

/// An axis of `names`: the first is at 0, the next at 1.
pub fn names_axis(title: &str, names: impl IntoIterator<Item = impl Into<String>>) -> AxisOwned {
    AxisOwned {
        scale: Scale::Names,
        names: names.into_iter().map(Into::into).collect(),
        ..axis(title, "")
    }
}

/// `axis` as the pane's own.
pub const fn own(axis: AxisOwned) -> AxisOfOwned {
    AxisOfOwned::Own(axis)
}

/// A plane with `x` across and `y` up, each its own.
pub const fn xy(x: AxisOwned, y: AxisOwned) -> PlaneOwned {
    PlaneOwned::Xy(XyOwned { x: own(x), y: own(y), right: None, square: false })
}

/// `layers` on `plane`, the first one at the back. All panes made so are equally large.
pub const fn pane(plane: PlaneOwned, layers: Vec<LayerOwned>) -> PaneOwned {
    PaneOwned { plane, layers, share: 1.0 }
}

/// Marks in the look of `role`, without a card and a click. A layer with a `name` is in the legend.
pub fn layer(name: &str, mark: MarkOwned, role: Role) -> LayerOwned {
    LayerOwned {
        name: name.to_owned(),
        mark,
        look: Look::role(role),
        side: Side::Left,
        lift: 0.0,
        shades: None,
        ids: None,
        card: Vec::new(),
        click: None,
    }
}

/// Rows without gaps and errors.
pub const fn series(x: Data, y: Data) -> SeriesOwned {
    SeriesOwned { x, y, gaps: Vec::new(), x_error: None, y_error: None }
}

/// The numbers `start`, `start + step` and so on, which need not be sent.
pub const fn even(start: f64, step: f64, rows: u32) -> Data {
    Data::Even { start, step, rows }
}

/// Whether a mark can stand at `value`: it is a number, and not too far out to be drawn.
pub fn is_place(value: f64) -> bool {
    value.abs() <= VALUE_MAX
}

/// `value`, or a gap where it is infinite or too far out to be drawn: for heights, which may be missing.
pub fn or_gap(value: f64) -> f64 {
    if is_place(value) { value } else { f64::NAN }
}

/// A line on a card: a number of each mark.
pub fn number(name: &str, unit: &str, values: Data) -> FieldOwned {
    FieldOwned {
        name: name.to_owned(),
        values: FieldValuesOwned::Number { unit: unit.to_owned(), values },
    }
}

/// A line on a card: one of `texts` for each mark, by its place in them.
pub fn choice(name: &str, texts: impl IntoIterator<Item = impl Into<String>>, which: Data) -> FieldOwned {
    FieldOwned {
        name: name.to_owned(),
        values: FieldValuesOwned::Text { texts: texts.into_iter().map(Into::into).collect(), which },
    }
}
