//! The frame-time readout: the last, median and worst of the last frames.

use std::collections::VecDeque;

/// How many frames the readout covers.
pub(crate) const FRAMES_MAX: usize = 240;

/// The last [FRAMES_MAX] values of one time, in seconds.
#[derive(Debug, Default)]
pub(crate) struct Ring {
    values: VecDeque<f32>,
}

/// Last, median and worst of a [Ring], in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Stats {
    pub(crate) last: f32,
    pub(crate) median: f32,
    pub(crate) worst: f32,
}

impl Ring {
    pub(crate) fn push(&mut self, v: f32) {
        if self.values.len() == FRAMES_MAX {
            self.values.pop_front();
        }
        self.values.push_back(v);
    }

    pub(crate) fn len(&self) -> usize {
        self.values.len()
    }

    /// None until the first value.
    pub(crate) fn stats(&self) -> Option<Stats> {
        let last = *self.values.back()?;
        let mut sorted: Vec<f32> = self.values.iter().copied().collect();
        sorted.sort_by(f32::total_cmp);
        let median = *sorted.get(sorted.len() / 2)?;
        let worst = *sorted.last()?;
        Some(Stats { last, median, worst })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_last_frames_only() {
        let mut r = Ring::default();
        assert_eq!(r.stats(), None);
        for i in 0..(FRAMES_MAX + 10) {
            r.push(i as f32);
        }
        assert_eq!(r.len(), FRAMES_MAX);
        let s = r.stats().expect("filled");
        assert_eq!(s.last, (FRAMES_MAX + 9) as f32);
        assert_eq!(s.worst, s.last);
        assert_eq!(s.median, (10 + FRAMES_MAX / 2) as f32);
    }
}
