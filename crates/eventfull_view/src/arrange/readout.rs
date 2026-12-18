//! The readout bar's fields (IX-3): the cursor, the selection, its extent and rate, and what the host adds, cut by
//! priority to the bar's length; the view's width, which the bar's width button shows (TL-139).

use eventfull_time::{ClockOrigin, FloatSecs, TickSpan};
use exact_units::Millis;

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
    if let (Some(g), Some(c)) = (grid.as_ref(), view.cursor()) {
        push(0, ReadoutField::new("cursor", fmt_wall_exact(g.tick(c), g, calendar)));
    }
    if let (Some(g), Some(s)) = (grid.as_ref(), view.selection().range()) {
        let (a, b) = (g.tick(s.start()), g.tick(s.end()));
        push(
            3,
            ReadoutField::new("selection", format!("{} → {}", fmt_wall_exact(a, g, calendar), fmt_wall_exact(b, g, calendar))),
        );
        if let Some(units) = g.units(g.sub(b, a)) {
            let (d, rate) = delta(units, g.per_s());
            let value = match rate {
                Some(r) => format!("{} · {r}", d.trim_start_matches("Δ ")),
                None => d.trim_start_matches("Δ ").to_owned(),
            };
            push(1, ReadoutField::new("Δ", value));
        }
    }
    for (i, f) in extra.iter().enumerate() {
        push(4 + i, f.clone());
    }
    fields
}

/// The playhead's place in `run` and the run's length, as a player writes them (TL-237).
///
/// Both are to the millisecond from the run's start, "0:01.250" and "0:10.000", hours shown for a run an hour long or
/// longer. None without a cursor, or for a clock the readout cannot write.
pub fn run_offset(view: &ViewState, run: TickSpan) -> Option<(String, String)> {
    let g = Grid::of(view.clock())?;
    let start = g.tick(run.start());
    // toward zero: a place before the start reads as far before it as one after it reads after
    let ms = |units: i128| -> Option<Millis<i64>> {
        let ms = units.checked_mul(1000)?.checked_div(g.per_s())?;
        Some(Millis::new(i64::try_from(ms).ok()?))
    };
    let at = ms(g.units(g.sub(g.tick(view.cursor()?), start))?)?;
    let len = ms(g.units(g.sub(g.tick(run.end()), start))?)?;
    let hours = len.get() >= 3_600_000;
    Some((player_clock(at, hours), player_clock(len, hours)))
}

/// `ms` as a player's clock writes them: "1:02.250", "1:01:02.250" with `hours`; a minus before.
fn player_clock(ms: Millis<i64>, hours: bool) -> String {
    let ms = ms.get();
    let sign = if ms < 0 { "\u{2212}" } else { "" };
    let ms = ms.unsigned_abs();
    let (s, frac) = (ms / 1000, ms % 1000);
    if hours {
        format!("{sign}{}:{:02}:{:02}.{frac:03}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{sign}{}:{:02}.{frac:03}", s / 60, s % 60)
    }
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
