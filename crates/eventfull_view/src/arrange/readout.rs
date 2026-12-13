//! The readout bar's fields (IX-3): the cursor, the selection, its extent and rate, and what the host adds, cut by
//! priority to the bar's length; the view's width, which the bar's width button shows (TL-139).

use eventfull_time::{ClockOrigin, FloatSecs};

use crate::exact::Grid;
use crate::ruler::{delta, fmt_dur, fmt_wall_exact};
use crate::state::ViewState;

/// One field of the readout bar: a faint label and its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadoutField {
    /// The label, "cursor".
    pub label: String,
    /// The value, "12:03:14.452 800 000".
    pub value: String,
}

impl ReadoutField {
    /// A field labelled `label` showing `value`.
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self { label: label.into(), value: value.into() }
    }
}

/// The readout bar's fields for `view`, then `extra`, cut to fit `room` points.
///
/// Fields keep their order on the bar ("cursor", "selection", "Δ", then `extra` such as "in view" or
/// "selected") and drop from the least needed on until they fit; `width` measures a field, label and value with the gap
/// between them, and `gap` is the room between fields. The cursor goes last, the selection's extent next.
pub fn readout(view: &ViewState, extra: &[ReadoutField], room: f32, width: &dyn Fn(&ReadoutField) -> f32, gap: f32) -> Vec<ReadoutField> {
    let clock = view.clock();
    let calendar = clock.origin() == ClockOrigin::UnixEpoch;
    // (priority, field): the lowest priority number is kept longest
    let mut fields: Vec<(usize, ReadoutField)> = Vec::new();
    let grid = Grid::of(clock);
    if let (Some(g), Some(c)) = (grid.as_ref(), view.cursor()) {
        fields.push((0, ReadoutField::new("cursor", fmt_wall_exact(g.tick(c), g, calendar))));
    }
    if let (Some(g), Some(s)) = (grid.as_ref(), view.selection().range()) {
        let (a, b) = (g.tick(s.start()), g.tick(s.end()));
        fields.push((
            3,
            ReadoutField::new("selection", format!("{} → {}", fmt_wall_exact(a, g, calendar), fmt_wall_exact(b, g, calendar))),
        ));
        if let Some(units) = g.units(g.sub(b, a)) {
            let (d, rate) = delta(units, g.per_s());
            let value = match rate {
                Some(r) => format!("{} · {r}", d.trim_start_matches("Δ ")),
                None => d.trim_start_matches("Δ ").to_owned(),
            };
            fields.push((1, ReadoutField::new("Δ", value)));
        }
    }
    fields.extend(extra.iter().enumerate().map(|(i, f)| (4 + i, f.clone())));
    let total = |f: &[(usize, ReadoutField)]| -> f32 {
        let n = f.len() as f32;
        f.iter().map(|(_, x)| width(x)).sum::<f32>() + gap * (n - 1.0).max(0.0)
    };
    while !fields.is_empty() && total(&fields) > room {
        let worst = fields.iter().enumerate().max_by_key(|(_, (p, _))| *p).map(|(i, _)| i);
        if let Some(i) = worst {
            fields.remove(i);
        }
    }
    fields.into_iter().map(|(_, f)| f).collect()
}

/// The window's width on the reference clock's grid, "150 ms"; none on a clock without one.
pub fn view_width(view: &ViewState) -> Option<String> {
    span_text(view, view.window().span())
}

/// `span` on the reference clock's grid of `view`, "150 ms"; none on a clock without one.
pub fn span_text(view: &ViewState, span: FloatSecs) -> Option<String> {
    let g = Grid::of(view.clock())?;
    let units = (span.get() * g.per_s() as f64).round();
    (units.is_finite() && units > 0.0 && units < i128::MAX as f64).then(|| fmt_dur(units as i128, g.per_s()))
}
