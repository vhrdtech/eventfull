//! The standard view widths (TL-139): the spans a window's width menu offers, from 1 µs to a day.

use eventfull_time::FloatSecs;

/// One standard width: its span and how the menu names it.
#[derive(Debug, Clone, Copy)]
pub struct ViewWidth {
    /// The span.
    pub span: FloatSecs,
    /// Its name in the menu, "10 ms".
    pub label: &'static str,
}

impl PartialEq for ViewWidth {
    /// The same span, as `f64` compares it, and the same name.
    fn eq(&self, o: &Self) -> bool {
        self.span.get() == o.span.get() && self.label == o.label
    }
}

/// Seconds in a minute, an hour and a day.
const MIN: f64 = 60.0;
const HOUR: f64 = 3600.0;
const DAY: f64 = 86_400.0;

/// The standard widths, shortest first: decades below a second, then the spans a person counts in.
pub const VIEW_WIDTHS: [ViewWidth; 16] = [
    ViewWidth { span: FloatSecs::of(1e-6), label: "1 µs" },
    ViewWidth { span: FloatSecs::of(1e-5), label: "10 µs" },
    ViewWidth { span: FloatSecs::of(1e-4), label: "100 µs" },
    ViewWidth { span: FloatSecs::of(1e-3), label: "1 ms" },
    ViewWidth { span: FloatSecs::of(1e-2), label: "10 ms" },
    ViewWidth { span: FloatSecs::of(0.1), label: "100 ms" },
    ViewWidth { span: FloatSecs::of(1.0), label: "1 s" },
    ViewWidth { span: FloatSecs::of(10.0), label: "10 s" },
    ViewWidth { span: FloatSecs::of(30.0), label: "30 s" },
    ViewWidth { span: FloatSecs::of(MIN), label: "1 min" },
    ViewWidth { span: FloatSecs::of(5.0 * MIN), label: "5 min" },
    ViewWidth { span: FloatSecs::of(15.0 * MIN), label: "15 min" },
    ViewWidth { span: FloatSecs::of(HOUR), label: "1 h" },
    ViewWidth { span: FloatSecs::of(6.0 * HOUR), label: "6 h" },
    ViewWidth { span: FloatSecs::of(DAY), label: "1 day" },
    ViewWidth { span: FloatSecs::of(7.0 * DAY), label: "1 week" },
];

#[cfg(test)]
mod tests {
    #[test]
    fn the_widths_are_shortest_first() {
        let spans: Vec<f64> = super::VIEW_WIDTHS.iter().map(|w| w.span.get()).collect();
        assert!(spans.is_sorted_by(|a, b| a < b), "{spans:?}");
    }
}
