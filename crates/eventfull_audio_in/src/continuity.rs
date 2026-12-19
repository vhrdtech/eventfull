//! Gaps in a stream, found from the device positions of its blocks and the device's own flag.

use exact_units::units::Frame;
use exact_units::{Count, Index};

use crate::stream::EventOwned;

/// Follows a stream's device positions and names every gap: frames missing between blocks, a jump back, or the
/// device's discontinuity flag.
#[derive(Debug, Clone, Default)]
pub struct Continuity {
    next: Option<u64>,
}

impl Continuity {
    /// A tracker before the first block.
    pub const fn new() -> Self {
        Self { next: None }
    }

    /// Takes the block at `position` of `frames` frames, `flagged` when the device set its discontinuity flag; the
    /// event naming the gap before it, if there is one.
    ///
    /// The first block is expected at position 0.
    pub fn block(&mut self, position: Index<Frame, u64>, frames: Count<Frame, u32>, flagged: bool) -> Option<EventOwned> {
        let at = position.get();
        let expected = self.next.unwrap_or(0);
        self.next = Some(at.saturating_add(u64::from(frames.get())));
        let lost = match at.checked_sub(expected) {
            Some(0) if !flagged => return None,
            Some(lost) => Some(Count::new(lost)),
            None => None,
        };
        Some(EventOwned::Discontinuity { at: position, lost, flagged })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(c: &mut Continuity, at: u64, frames: u32, flagged: bool) -> Option<EventOwned> {
        c.block(Index::new(at), Count::new(frames), flagged)
    }

    #[test]
    fn contiguous_blocks_raise_nothing() {
        let mut c = Continuity::new();
        assert_eq!(block(&mut c, 0, 480, false), None);
        assert_eq!(block(&mut c, 480, 480, false), None);
    }

    #[test]
    fn a_skip_names_the_frames_lost() {
        let mut c = Continuity::new();
        assert_eq!(block(&mut c, 0, 480, false), None);
        assert_eq!(
            block(&mut c, 1440, 480, false),
            Some(EventOwned::Discontinuity {
                at: Index::new(1440),
                lost: Some(Count::new(960)),
                flagged: false
            })
        );
        assert_eq!(block(&mut c, 1920, 480, false), None);
    }

    #[test]
    fn a_flag_without_a_skip_is_kept() {
        let mut c = Continuity::new();
        assert_eq!(
            block(&mut c, 0, 480, true),
            Some(EventOwned::Discontinuity { at: Index::new(0), lost: Some(Count::new(0)), flagged: true })
        );
    }

    #[test]
    fn a_jump_back_cannot_count_frames() {
        let mut c = Continuity::new();
        assert_eq!(block(&mut c, 0, 480, false), None);
        assert_eq!(
            block(&mut c, 100, 480, false),
            Some(EventOwned::Discontinuity { at: Index::new(100), lost: None, flagged: false })
        );
    }
}
