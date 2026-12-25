//! The reports of a long call, as the app may show them.

use std::time::{Duration, Instant};

use eventfull_module_api::{REPORT_MAX, ReportOwned, misleads};
use exact_units::Ppm;

/// The least time between two reports shown: four a second can still be read.
const SHOWN_EVERY: Duration = Duration::from_millis(250);
/// The whole of a call: 100 %.
const ALL_DONE: Ppm<u32> = Ppm::new(1_000_000);

/// What a module says it does now, fit to be shown.
#[derive(Debug, Clone, PartialEq)]
pub struct ShownReport {
    /// What it is doing, in the module's words: one line of at most [REPORT_MAX] bytes, without characters that mislead.
    /// Empty where the module gave no words.
    pub text: String,
    /// How much of the whole call is done, up to 100 %. `None`: unknown, or more than all.
    pub done: Option<Ppm<u32>>,
}

impl ShownReport {
    /// `report` without what must not be shown. The cut comes first, so a long text costs no more than a short one.
    pub fn of(report: ReportOwned) -> Self {
        let ReportOwned { text: mut said, done } = report;
        said.truncate(said.floor_char_boundary(REPORT_MAX));
        let mut text = String::with_capacity(said.len());
        for c in said.chars() {
            if c.is_whitespace() || c.is_control() {
                // one space for a run of them, none at the start
                if !text.is_empty() && !text.ends_with(' ') {
                    text.push(' ');
                }
            } else if !misleads(c) {
                text.push(c);
            }
        }
        text.truncate(text.trim_end().len());
        Self { text, done: done.filter(|done| *done <= ALL_DONE) }
    }
}

/// Which reports of a module are shown, and when. It keeps one report at most, however many come.
#[derive(Debug, Default)]
pub(crate) struct Reports {
    /// When the last one was shown.
    shown_at: Option<Instant>,
    /// The newest report that came too soon after it.
    kept: Option<ShownReport>,
}

impl Reports {
    /// No report came yet.
    pub(crate) const fn new() -> Self {
        Self { shown_at: None, kept: None }
    }

    /// Takes a report that came `now`, and gives it when it may be shown at once. `None`: it is too soon after the last
    /// one shown, so it is kept in place of an older one until [due](Self::due).
    pub(crate) fn take(&mut self, report: ReportOwned, now: Instant) -> Option<ShownReport> {
        self.kept = Some(ShownReport::of(report));
        self.late(now)
    }

    /// When the kept report may be shown. `None`: none is kept.
    pub(crate) fn due(&self) -> Option<Instant> {
        self.kept.as_ref()?;
        self.shown_at.map(|shown_at| shown_at + SHOWN_EVERY)
    }

    /// The kept report, once it is due. So the last report of a call is always shown, late if need be.
    pub(crate) fn late(&mut self, now: Instant) -> Option<ShownReport> {
        if self.shown_at.is_some_and(|shown_at| now.saturating_duration_since(shown_at) < SHOWN_EVERY) {
            return None;
        }
        let report = self.kept.take()?;
        self.shown_at = Some(now);
        Some(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(text: &str) -> ReportOwned {
        ReportOwned { text: text.into(), done: None }
    }

    /// `text` as it is shown.
    fn shown(text: &str) -> String {
        ShownReport::of(report(text)).text
    }

    /// The text of a report that is shown.
    fn text(report: Option<ShownReport>) -> Option<String> {
        report.map(|report| report.text)
    }

    #[test]
    fn the_first_report_shows_at_once() {
        let mut reports = Reports::new();
        assert_eq!(reports.due(), None);
        assert_eq!(text(reports.take(report("Reading"), Instant::now())).as_deref(), Some("Reading"));
        assert_eq!(reports.due(), None, "nothing is left to show");
    }

    #[test]
    fn a_report_too_soon_is_kept_until_it_is_due() {
        let start = Instant::now();
        let mut reports = Reports::new();
        reports.take(report("one"), start).expect("the first shows");
        assert_eq!(reports.take(report("two"), start + SHOWN_EVERY / 4), None);
        assert_eq!(reports.take(report("three"), start + SHOWN_EVERY / 2), None);

        let due = reports.due().expect("the last one is kept");
        assert_eq!(due, start + SHOWN_EVERY);
        assert_eq!(reports.late(start + SHOWN_EVERY / 2), None, "not yet");
        assert_eq!(reports.due(), Some(due), "it is still kept");
        assert_eq!(text(reports.late(due)).as_deref(), Some("three"));
        assert_eq!(reports.due(), None);
        assert_eq!(reports.late(due + SHOWN_EVERY), None, "it shows once");
    }

    #[test]
    fn a_kept_report_never_shows_after_a_newer_one() {
        let start = Instant::now();
        let mut reports = Reports::new();
        reports.take(report("one"), start).expect("the first shows");
        assert_eq!(reports.take(report("two"), start), None);
        let later = start + SHOWN_EVERY;
        assert_eq!(text(reports.take(report("three"), later)).as_deref(), Some("three"));
        assert_eq!(reports.due(), None);
        assert_eq!(reports.late(later + SHOWN_EVERY), None);
    }

    #[test]
    fn a_late_report_counts_for_the_next_one() {
        let start = Instant::now();
        let mut reports = Reports::new();
        reports.take(report("one"), start).expect("the first shows");
        assert_eq!(reports.take(report("two"), start), None);
        reports.late(start + SHOWN_EVERY).expect("it is due");
        assert_eq!(reports.take(report("three"), start + SHOWN_EVERY), None);
        assert_eq!(reports.due(), Some(start + SHOWN_EVERY * 2));
    }

    /// A module that reports every 10 µs for a second.
    #[test]
    fn a_flood_shows_a_few_a_second_and_the_last_one() {
        let start = Instant::now();
        let mut reports = Reports::new();
        let mut seen = 0;
        for at in 0..100_000 {
            let now = start + Duration::from_micros(at * 10);
            seen += u32::from(reports.take(report("busy"), now).is_some());
        }
        assert_eq!(reports.take(report("last"), start + Duration::from_micros(999_999)), None);
        assert_eq!(seen, 4);
        let due = reports.due().expect("the last one is kept");
        assert_eq!(text(reports.late(due)).as_deref(), Some("last"));
    }

    #[test]
    fn a_long_text_is_cut_on_a_character() {
        assert_eq!(shown(&"x".repeat(REPORT_MAX)), "x".repeat(REPORT_MAX));
        assert_eq!(shown(&"x".repeat(1 << 20)), "x".repeat(REPORT_MAX));
        // 3 bytes each: the limit is inside one
        assert_eq!(shown(&"→".repeat(REPORT_MAX)), "→".repeat(REPORT_MAX / 3));
    }

    #[test]
    fn a_text_is_one_line_without_misleading_characters() {
        assert_eq!(shown("Writing channel 3 of 12"), "Writing channel 3 of 12");
        assert_eq!(shown("\r\n one\n\n\ttwo\u{2028}three \u{a0}"), "one two three");
        assert_eq!(shown("\u{1b}[2Jgone"), "[2Jgone");
        assert_eq!(shown("a\u{202e}b\u{200b}c\u{feff}"), "abc");
        assert_eq!(shown("\u{200b}\n\u{202e}"), "");
    }

    #[test]
    fn more_than_all_is_unknown() {
        let done = |ppm: u32| ShownReport::of(ReportOwned { text: String::new(), done: Some(Ppm::new(ppm)) }).done;
        assert_eq!(done(0), Some(Ppm::new(0)));
        assert_eq!(done(1_000_000), Some(ALL_DONE));
        assert_eq!(done(1_000_001), None);
        assert_eq!(done(u32::MAX), None);
        assert_eq!(ShownReport::of(report("no number")).done, None);
    }
}
