//! What a person may choose for a small lane.

use eventfull_time::Tick;
use eventfull_view::series::ValueBounds;
use exact_units::Millis;

/// The time a small lane shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Span {
    /// The last stretch of this length: its right edge is now.
    Last(Millis<u32>),
    /// From the first tick to the second, on the clock of the lane's reader.
    Between(Tick, Tick),
}

impl Default for Span {
    /// The last 8 s.
    fn default() -> Self {
        Self::Last(Millis::new(8_000))
    }
}

/// The values a small lane reaches from and to.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Scale {
    /// From zero to the highest value shown; below zero as far as the values go.
    #[default]
    FromZero,
    /// From the lowest value shown to the highest.
    Fitted,
    /// These bounds, whatever the values.
    Fixed(ValueBounds),
}

/// What a person chose for a lane: the host carries it out and keeps it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Chosen {
    /// This scale.
    Scale(Scale),
    /// The last stretch of this length.
    Span(Millis<u32>),
    /// This moment on the timeline.
    Show(Tick),
}

/// One choice of a lane's button group and menu.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    /// What choosing it answers.
    pub what: Chosen,
    /// Why it cannot be chosen now; none when it can. It stays visible, disabled.
    pub why_not: Option<String>,
}

/// A span the host offers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpanOffer<'a> {
    /// How far back it reaches.
    pub length: Millis<u32>,
    /// Why the host cannot serve it; none when it can.
    pub why_not: Option<&'a str>,
}

/// What the host can do for a lane.
#[derive(Clone, Copy, Default)]
pub struct Offer<'a> {
    /// The spans to choose from, shortest first.
    pub spans: &'a [SpanOffer<'a>],
    /// Why the moment of a tick cannot be shown on the timeline; none when it can. A host without it has no timeline to
    /// show, and the lane offers none.
    pub why_not_shown: Option<&'a dyn Fn(Tick) -> Option<String>>,
}

impl Offer<'_> {
    /// Every choice, in the order of the menu: the scales, the spans, and the moment `at` on the timeline.
    pub fn choices(&self, at: Option<Tick>) -> Vec<Choice> {
        let scales = [Scale::FromZero, Scale::Fitted].map(|s| Choice { what: Chosen::Scale(s), why_not: None });
        let spans = self.spans.iter().map(|s| Choice {
            what: Chosen::Span(s.length),
            why_not: s.why_not.map(str::to_owned),
        });
        let shown = at
            .zip(self.why_not_shown)
            .map(|(at, why_not)| Choice { what: Chosen::Show(at), why_not: why_not(at) });
        scales.into_iter().chain(spans).chain(shown).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_that_cannot_be_used_stays_with_its_reason() {
        let spans = [
            SpanOffer { length: Millis::new(8_000), why_not: None },
            SpanOffer {
                length: Millis::new(600_000),
                why_not: Some("Record them to see more."),
            },
        ];
        let recorded = |at: Tick| (at < Tick(5)).then(|| "Not recorded.".to_owned());
        let offer = Offer { spans: &spans, why_not_shown: Some(&recorded) };
        let reasons = |at| offer.choices(at).into_iter().map(|c| c.why_not).collect::<Vec<_>>();
        let long = Some("Record them to see more.".to_owned());
        assert_eq!(reasons(None), [None, None, None, long.clone()]);
        assert_eq!(reasons(Some(Tick(4))), [None, None, None, long.clone(), Some("Not recorded.".to_owned())]);
        assert_eq!(reasons(Some(Tick(5))), [None, None, None, long, None]);
    }

    #[test]
    fn a_host_without_a_timeline_offers_no_moment() {
        let choices = Offer::default().choices(Some(Tick(1)));
        assert!(choices.iter().all(|c| matches!(c.what, Chosen::Scale(_))));
    }
}
