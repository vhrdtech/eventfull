//! The standard view widths (TL-139): the spans a window's width menu offers, from 1 µs to a day.

/// One standard width: its span and how the menu names it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewWidth {
    /// The span, in seconds.
    pub span_s: f64,
    /// Its name in the menu, "10 ms".
    pub label: &'static str,
}

/// Seconds in a minute, an hour and a day.
const MIN_S: f64 = 60.0;
const HOUR_S: f64 = 3600.0;
const DAY_S: f64 = 86_400.0;

/// The standard widths, shortest first: decades below a second, then the spans a person counts in.
pub const VIEW_WIDTHS: [ViewWidth; 16] = [
    ViewWidth { span_s: 1e-6, label: "1 µs" },
    ViewWidth { span_s: 1e-5, label: "10 µs" },
    ViewWidth { span_s: 1e-4, label: "100 µs" },
    ViewWidth { span_s: 1e-3, label: "1 ms" },
    ViewWidth { span_s: 1e-2, label: "10 ms" },
    ViewWidth { span_s: 0.1, label: "100 ms" },
    ViewWidth { span_s: 1.0, label: "1 s" },
    ViewWidth { span_s: 10.0, label: "10 s" },
    ViewWidth { span_s: 30.0, label: "30 s" },
    ViewWidth { span_s: MIN_S, label: "1 min" },
    ViewWidth { span_s: 5.0 * MIN_S, label: "5 min" },
    ViewWidth { span_s: 15.0 * MIN_S, label: "15 min" },
    ViewWidth { span_s: HOUR_S, label: "1 h" },
    ViewWidth { span_s: 6.0 * HOUR_S, label: "6 h" },
    ViewWidth { span_s: DAY_S, label: "1 day" },
    ViewWidth { span_s: 7.0 * DAY_S, label: "1 week" },
];

#[cfg(test)]
mod tests {
    #[test]
    fn the_widths_are_shortest_first() {
        let spans: Vec<f64> = super::VIEW_WIDTHS.iter().map(|w| w.span_s).collect();
        assert!(spans.is_sorted_by(|a, b| a < b), "{spans:?}");
    }
}
