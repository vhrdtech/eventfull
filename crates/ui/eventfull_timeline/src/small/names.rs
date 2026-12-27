//! The names a host gives exact values of a small lane, said in place of their numbers.

/// The names of a lane's values, as its host lends them.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Names<'a>(pub &'a [(f64, &'a str)]);

impl<'a> Names<'a> {
    /// The name of exactly `value`.
    pub(super) fn of(self, value: f64) -> Option<&'a str> {
        self.0.iter().find(|(v, _)| *v == value).map(|(_, name)| *name)
    }

    /// Every name.
    pub(super) fn all(self) -> impl Iterator<Item = &'a str> {
        self.0.iter().map(|(_, name)| *name)
    }

    /// Whether `kept` holds the same names of the same values.
    pub(super) fn are(self, kept: &[(f64, String)]) -> bool {
        let same = |((a, name), (b, kept)): (&(f64, &str), &(f64, String))| a.to_bits() == b.to_bits() && name == kept;
        self.0.len() == kept.len() && self.0.iter().zip(kept).all(same)
    }

    /// Them, to keep.
    pub(super) fn to_kept(self) -> Vec<(f64, String)> {
        self.0.iter().map(|(v, name)| (*v, (*name).to_owned())).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_value_has_a_name() {
        let names = Names(&[(0.0, "low"), (1.0, "high")]);
        assert_eq!([0.0, 1.0, 0.999, f64::NAN].map(|v| names.of(v)), [Some("low"), Some("high"), None, None]);
    }

    #[test]
    fn names_that_change_are_told_from_those_kept() {
        let kept = Names(&[(0.0, "low")]).to_kept();
        assert!(Names(&[(0.0, "low")]).are(&kept));
        assert!(!Names(&[(0.0, "off")]).are(&kept) && !Names(&[(1.0, "low")]).are(&kept) && !Names::default().are(&kept));
    }
}
