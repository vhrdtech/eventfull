//! The readout bar's fields (IX-3): the cursor, the selection, its extent and rate, and what the host adds, cut by
//! priority to the bar's length; the view's width, which the bar's width button shows (TL-139).

use eventfull_time::{AxisAnchor, ClockOrigin, FloatSecs, Moment, TickSpan};
use exact_units::format::FIGURE_SPACE;

use crate::exact::{Grid, Instant};
use crate::moments::offset_of;
use crate::ruler::fmt_wall_moment;
use crate::state::ViewState;
use crate::time_text::{WIDTH_DIGITS, duration_of};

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

/// A readout bar's field with its rank: the lowest rank is kept longest when the fields are cut to fit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankedField {
    /// Its rank: 0 for the cursor, which goes last.
    pub rank: usize,
    /// The field.
    pub field: ReadoutField,
}

/// The readout bar's fields for `view`, then `extra`, cut to fit `room` points.
///
/// Fields keep their order on the bar ("cursor", "selection", "Δ", then `extra` such as "in view" or
/// "selected") and drop from the least needed on until they fit; `width` measures a field, label and value with the gap
/// between them, and `gap` is the room between fields. The cursor goes last, the selection's extent next.
pub fn readout(view: &ViewState, extra: &[ReadoutField], room: f32, width: &dyn Fn(&ReadoutField) -> f32, gap: f32) -> Vec<ReadoutField> {
    fit_readout(&ranked_readout(view, extra), room, width, gap)
}

/// Every field of the readout bar for `view`, then `extra`, in their order on the bar, with their ranks (TL-233): what
/// [fit_readout] cuts to a bar's length where the view is not at hand.
pub fn ranked_readout(view: &ViewState, extra: &[ReadoutField]) -> Vec<RankedField> {
    let clock = view.clock();
    let calendar = clock.origin() == ClockOrigin::UnixEpoch;
    let mut fields: Vec<RankedField> = Vec::new();
    let mut push = |rank, field| fields.push(RankedField { rank, field });
    let grid = Grid::of(clock);
    let at = (Instant { sec: 0, sub: 0 }, Some(view.readout_point()));
    if let (Some(g), Some(c)) = (grid.as_ref(), view.cursor_moment()) {
        push(0, ReadoutField::new("cursor", fmt_wall_moment(c, g, calendar, at)));
    }
    if let (Some(g), Some(s)) = (grid.as_ref(), view.selection().range_moments()) {
        let (a, b) = (fmt_wall_moment(s.start(), g, calendar, at), fmt_wall_moment(s.end(), g, calendar, at));
        push(3, ReadoutField::new("selection", format!("{a} → {b}")));
        if let Some(e) = view.extent_of(g, s) {
            let mut held = view.held_extent();
            let length = held.exact_length(e);
            let (units, per_s) = (e.units, e.per_s);
            let value = match (held.rate(units, per_s), held.rate_cells()) {
                (Some(r), _) => format!("{length} · {r}"),
                (None, 0) => length.to_string(),
                // past a second the rate leaves its room, so the fields after it stay
                (None, cells) => format!("{length}   {}", String::from(FIGURE_SPACE).repeat(cells)),
            };
            push(1, ReadoutField::new("Δ", value));
        }
    }
    for (i, f) in extra.iter().enumerate() {
        push(4 + i, f.clone());
    }
    fields
}

/// Where the playhead of a view is in a run, each from the run's start (TL-237).
#[derive(Debug, Clone, Copy)]
pub struct RunPlace {
    /// The playhead; the run's start without a cursor, before 0 for a cursor before the run.
    pub at: FloatSecs,
    /// How long the run is.
    pub length: FloatSecs,
    /// The range a loop plays, while one does ([ViewState::loop_span]).
    pub looped: Option<(FloatSecs, FloatSecs)>,
}

impl PartialEq for RunPlace {
    /// The same place, the seconds as `f64` compares them.
    fn eq(&self, other: &Self) -> bool {
        let looped = |p: &Self| p.looped.map(|(a, b)| (a.get(), b.get()));
        self.at.get() == other.at.get() && self.length.get() == other.length.get() && looped(self) == looped(other)
    }
}

/// The playhead's place in `run` (TL-237); none where the clock cannot measure it.
pub fn run_place(view: &ViewState, run: TickSpan) -> Option<RunPlace> {
    let start = AxisAnchor::new(view.clock().key(), run.start());
    let from_start = |m| offset_of(start, view.clock(), m);
    let looped = view.loop_span().and(view.loop_moments());
    Some(RunPlace {
        at: from_start(view.cursor_moment().unwrap_or(Moment::at(run.start())))?,
        length: from_start(Moment::at(run.end()))?,
        looped: looped.and_then(|s| from_start(s.start()).zip(from_start(s.end()))),
    })
}

/// `fields` cut to fit `room` points: they keep their order and drop from the highest rank on until they fit;
/// `width` measures a field, `gap` is the room between fields.
pub fn fit_readout(fields: &[RankedField], room: f32, width: &dyn Fn(&ReadoutField) -> f32, gap: f32) -> Vec<ReadoutField> {
    let mut fields = fields.to_vec();
    let total = |f: &[RankedField]| -> f32 {
        let n = f.len() as f32;
        f.iter().map(|x| width(&x.field)).sum::<f32>() + gap * (n - 1.0).max(0.0)
    };
    while !fields.is_empty() && total(&fields) > room {
        let worst = fields.iter().enumerate().max_by_key(|(_, f)| f.rank).map(|(i, _)| i);
        if let Some(i) = worst {
            fields.remove(i);
        }
    }
    fields.into_iter().map(|f| f.field).collect()
}

/// The window's width, "150.00 ms", its digits and unit in place while it zooms; none on a clock without a grid.
pub fn view_width(view: &ViewState) -> Option<String> {
    Grid::of(view.clock()).map(|_| view.held_width().show(view.window().span(), WIDTH_DIGITS).to_string())
}

/// `span` on the reference clock's grid of `view`, "150 ms"; none on a clock without one.
pub fn span_text(view: &ViewState, span: FloatSecs) -> Option<String> {
    let g = Grid::of(view.clock())?;
    let units = (span.get() * g.per_s() as f64).round();
    (units.is_finite() && units > 0.0 && units < i128::MAX as f64).then(|| duration_of(units as i128, g.per_s()).to_string())
}
