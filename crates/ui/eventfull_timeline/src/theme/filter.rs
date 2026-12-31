//! How a lane's filter dims what does not match (TL-387).

use egui::Color32;
use eventfull_view::filter::Verdict;

use super::{Colors, Theme, contrast};

/// The least contrast of a dimmed text against the lanes' background: 4.5 to 1, what WCAG 2.1 asks of text. A colour
/// with less of its own is not dimmed at all.
pub const DIMMED_TEXT_CONTRAST_MIN: f32 = 4.5;

/// The steps a text's dimming is searched in: the most that keeps its contrast.
const TEXT_STEPS: u8 = 8;

/// How far a lane's filter dims what does not match, each a share taken: 0 nothing, 1 all of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilterDim {
    /// Of a mark, a bar or a stretch judged without a match.
    pub no_match: f32,
    /// Of an error or a warning judged without a match: less, so one the filter leaves out is still found.
    pub finding: f32,
    /// Of what is not judged yet, which also has a dashed line along its foot.
    pub not_judged: f32,
    /// Of a text towards the background, held to [DIMMED_TEXT_CONTRAST_MIN].
    pub text: f32,
}

impl FilterDim {
    /// The design's.
    pub const DEFAULT: Self = Self { no_match: 0.75, finding: 0.35, not_judged: 0.45, text: 0.55 };

    /// The share taken of what `verdict` says, plain or an error or a warning.
    fn share(&self, verdict: Verdict, is_finding: bool) -> f32 {
        let share = match verdict {
            Verdict::Match => return 0.0,
            Verdict::NoMatch => self.no_match,
            Verdict::NotJudged => self.not_judged,
        };
        if is_finding { share.min(self.finding) } else { share }
    }
}

impl Default for FilterDim {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The colours of a theme for each verdict: made once for a lane, not for each mark.
#[derive(Debug, Clone, Copy)]
pub struct VerdictThemes {
    no_match: Theme,
    not_judged: Theme,
}

impl VerdictThemes {
    /// Those of `theme`.
    pub fn new(theme: &Theme) -> Self {
        Self {
            no_match: theme.by_verdict(Verdict::NoMatch),
            not_judged: theme.by_verdict(Verdict::NotJudged),
        }
    }

    /// What `verdict` draws with; None for a match, which draws with the theme itself.
    pub fn of(&self, verdict: Verdict) -> Option<&Theme> {
        match verdict {
            Verdict::Match => None,
            Verdict::NoMatch => Some(&self.no_match),
            Verdict::NotJudged => Some(&self.not_judged),
        }
    }
}

impl Theme {
    /// The theme with the inks and fills of marks as faint as `verdict` draws them; backgrounds, sizes and what says a
    /// selection stay.
    #[must_use]
    pub fn by_verdict(&self, verdict: Verdict) -> Self {
        let plain = 1.0 - self.filter.share(verdict, false);
        let finding = 1.0 - self.filter.share(verdict, true);
        let mut out = *self;
        let c = &mut out.colors;
        for k in [
            &mut c.stripe,
            &mut c.grid,
            &mut c.line,
            &mut c.zero_line,
            &mut c.ink,
            &mut c.ink2,
            &mut c.ink3,
            &mut c.ink4,
        ] {
            *k = k.gamma_multiply(plain);
        }
        for k in c.cat.iter_mut().chain(&mut c.cat_bg).chain(&mut c.palette) {
            *k = k.gamma_multiply(plain);
        }
        for k in [&mut c.error, &mut c.error_bg, &mut c.warn, &mut c.warn_bg] {
            *k = k.gamma_multiply(finding);
        }
        c.lane_alpha *= plain;
        out
    }

    /// The colour a text drawn in `colour` over a mark or beside one takes where `verdict` says so: nearer the
    /// background, never under [DIMMED_TEXT_CONTRAST_MIN] against it.
    pub fn text_by_verdict(&self, colour: Color32, verdict: Verdict) -> Color32 {
        let c = &self.colors;
        let is_finding = colour == c.error || colour == c.warn;
        let share = self.filter.text.min(self.filter.share(verdict, is_finding));
        if share <= 0.0 {
            return colour;
        }
        // on a dimmed error's fill the text for a full one would vanish
        if colour == c.on_accent {
            return c.ink;
        }
        (1..=TEXT_STEPS)
            .rev()
            .map(|k| colour.lerp_to_gamma(c.bg, share * f32::from(k) / f32::from(TEXT_STEPS)))
            .find(|dimmed| contrast(*dimmed, c.bg) >= DIMMED_TEXT_CONTRAST_MIN)
            .unwrap_or(colour)
    }

    /// The veil over a stretch of a value lane where `verdict` says so; transparent for a match.
    pub fn veil(&self, verdict: Verdict) -> Color32 {
        self.colors.bg.gamma_multiply(self.filter.share(verdict, false))
    }
}

impl Colors {
    /// `colour` as faint as these colours draw a lane's own.
    pub(super) fn own(&self, colour: Color32) -> Color32 {
        if self.lane_alpha < 1.0 {
            colour.gamma_multiply(self.lane_alpha)
        } else {
            colour
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every ink a lane writes with stays readable once dimmed, in both themes, and a match is not touched.
    #[test]
    fn dimmed_texts_stay_readable() {
        for theme in [Theme::LIGHT, Theme::DARK] {
            let c = &theme.colors;
            for ink in [c.ink, c.ink2, c.ink3, c.error, c.warn, c.on_accent].into_iter().chain(c.cat).chain(c.palette) {
                assert_eq!(theme.text_by_verdict(ink, Verdict::Match), ink);
                for v in [Verdict::NoMatch, Verdict::NotJudged] {
                    let own = if ink == c.on_accent { c.ink } else { ink };
                    let least = DIMMED_TEXT_CONTRAST_MIN.min(contrast(own, c.bg));
                    let got = contrast(theme.text_by_verdict(ink, v), c.bg);
                    assert!(got >= least - 0.01, "{:?} {ink:?} {v:?}: {got}", theme.mode);
                }
            }
            assert_ne!(theme.text_by_verdict(c.ink, Verdict::NoMatch), c.ink);
        }
    }

    /// An error keeps more of its colour than a plain mark, and what is not judged more than what does not match.
    #[test]
    fn errors_and_what_is_not_judged_keep_more() {
        for theme in [Theme::LIGHT, Theme::DARK] {
            let alpha = |v, f: fn(&Colors) -> Color32| f(&theme.by_verdict(v).colors).a();
            assert!(alpha(Verdict::NoMatch, |c| c.error) > alpha(Verdict::NoMatch, |c| c.ink2));
            assert!(alpha(Verdict::NotJudged, |c| c.ink2) > alpha(Verdict::NoMatch, |c| c.ink2));
            assert_eq!(theme.by_verdict(Verdict::Match), theme);
        }
    }
}
