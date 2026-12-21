//! The operations: what a result's sample is made of.

use shrink_wrap::prelude::*;

/// What the result's samples are made of. Operations over several tracks (sum, product) join as variants; one from a
/// newer version reads as `Unknown` and is refused ([SettingsError::Op](crate::SettingsError::Op)).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq), ww_repr = u4)]
pub enum Op {
    /// Channel `n`, from 0, of a series of several: each sample's element on that channel, of the input's element
    /// type and scale.
    Channel(u32),
}

impl Op {
    /// The inputs the operation takes.
    pub fn inputs(self) -> usize {
        match self {
            Self::Channel(_) => 1,
            Self::Unknown(_) => 0,
        }
    }

    /// The dimension that tells this operation's results over one input apart: its name and value.
    pub(crate) fn dimension(self) -> (&'static str, String) {
        match self {
            Self::Channel(n) => ("channel", n.to_string()),
            Self::Unknown(_) => ("op", "unknown".to_owned()),
        }
    }

    /// The result's label when the settings give none, after the input's label `input`.
    pub(crate) fn label(self, input: &str) -> String {
        match self {
            Self::Channel(n) => format!("{input} channel {n}"),
            Self::Unknown(_) => input.to_owned(),
        }
    }

    /// The values of the result's samples made of `values`, whole samples of an input of `lanes` values a sample, each
    /// element `parts` values, appended to `out`.
    pub(crate) fn apply<T: Copy>(self, (lanes, parts): (usize, usize), values: &[T], out: &mut Vec<T>) {
        match self {
            Self::Channel(n) => {
                let from = usize::try_from(n).map_or(usize::MAX, |n| n.saturating_mul(parts));
                for sample in values.chunks_exact(lanes) {
                    out.extend_from_slice(sample.get(from..from.saturating_add(parts)).unwrap_or_default());
                }
            }
            Self::Unknown(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_takes_its_parts_of_each_sample() {
        let mut out = Vec::new();
        Op::Channel(1).apply((3, 1), &[1, 2, 3, 4, 5, 6], &mut out);
        assert_eq!(out, [2, 5]);
        out.clear();
        // two channels of I/Q pairs
        Op::Channel(1).apply((4, 2), &[1, 2, 3, 4, 5, 6, 7, 8], &mut out);
        assert_eq!(out, [3, 4, 7, 8]);
    }
}
