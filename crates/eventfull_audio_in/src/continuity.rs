//! Gaps in a stream, found from the device positions of its blocks and the device's own flag, and where the positions
//! start.

use exact_units::{Count, Nanos};

use crate::format::Rate;
use crate::ring::BlockMeta;
use crate::stream::EventOwned;

/// Follows a stream's device positions and names every gap: frames missing between blocks, a jump back, or the
/// device's discontinuity flag.
///
/// A first block that does not stand at 0 is frames lost, unless its times prove that the device reports positions at a
/// block's end. Then the first block's length is the stream's [EventOwned::StartOffset]. Either proof is enough, each
/// with half a block to spare:
/// - The host had read the block less than a block's duration after its host time. That time is then not the first
///   frame's, which was captured a block's duration earlier.
/// - The time since the start is too short for the device to have captured the frames up to `position` and the block
///   after them.
#[derive(Debug, Clone)]
pub struct Continuity {
    rate: Rate,
    started: Nanos<u64>,
    next: Option<u64>,
}

impl Continuity {
    /// A tracker before the first block of a stream at `rate`, the device told to start at `started` by the
    /// performance counter.
    pub const fn new(rate: Rate, started: Nanos<u64>) -> Self {
        Self { rate, started, next: None }
    }

    /// Takes the next block; the start offset and the gap before it, where there are any.
    pub fn block(&mut self, block: &BlockMeta) -> impl Iterator<Item = EventOwned> + use<> {
        let at = block.position.get();
        let frames = u64::from(block.frames.get());
        let offset = (self.next.is_none() && self.stamped_at_end(block)).then_some(frames);
        let expected = self.next.or(offset).unwrap_or(0);
        self.next = Some(at.saturating_add(frames));
        let flagged = block.flags.discontinuity;
        let gap = (at != expected || flagged).then(|| EventOwned::Discontinuity {
            at: block.position,
            lost: at.checked_sub(expected).map(Count::new),
            flagged,
        });
        let offset = offset.map(|frames| EventOwned::StartOffset { frames: Count::new(frames) });
        offset.into_iter().chain(gap)
    }

    /// Whether the first block's times prove that its position is that of its end.
    fn stamped_at_end(&self, block: &BlockMeta) -> bool {
        let at = block.position.get();
        let frames = u64::from(block.frames.get());
        if frames == 0 || at < frames {
            return false;
        }
        let half = self.duration(frames) / 2;
        let read = block.read_time.get();
        let read_too_soon = !block.flags.timestamp_error && read.abs_diff(block.host_time.get()) < half;
        let claimed = self.duration(at.saturating_add(frames));
        let started_too_late = read.checked_sub(self.started.get()).is_some_and(|since| since < claimed.saturating_sub(half));
        read_too_soon || started_too_late
    }

    /// Nanoseconds `frames` frames last.
    fn duration(&self, frames: u64) -> u64 {
        let nanos = u128::from(frames) * 1_000_000_000 / u128::from(self.rate.get().max(1));
        u64::try_from(nanos).unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use exact_units::{Fixed, Index};

    use super::*;
    use crate::stream::BlockFlags;

    const STARTED: u64 = 5_000_000_000;
    const MS: u64 = 1_000_000;

    fn tracker() -> Continuity {
        Continuity::new(Fixed::new(96_000), Nanos::new(STARTED))
    }

    /// A block of 960 frames (10 ms) at `at`, stamped `host` ms and read `read` ms after the start.
    fn timed(at: u64, host: u64, read: u64) -> BlockMeta {
        BlockMeta {
            position: Index::new(at),
            frames: Count::new(960),
            host_time: Nanos::new(STARTED + host * MS),
            read_time: Nanos::new(STARTED + read * MS),
            flags: BlockFlags::default(),
            queued: None,
        }
    }

    /// A block at `at` of a device that stamps a block's first frame.
    fn at(at: u64) -> BlockMeta {
        timed(at, at / 96, at / 96 + 10)
    }

    fn events(c: &mut Continuity, block: &BlockMeta) -> Vec<EventOwned> {
        c.block(block).collect()
    }

    fn gap(at: u64, lost: Option<u64>, flagged: bool) -> EventOwned {
        EventOwned::Discontinuity { at: Index::new(at), lost: lost.map(Count::new), flagged }
    }

    fn offset(frames: u64) -> EventOwned {
        EventOwned::StartOffset { frames: Count::new(frames) }
    }

    #[test]
    fn contiguous_blocks_raise_nothing() {
        let mut c = tracker();
        assert_eq!(events(&mut c, &at(0)), []);
        assert_eq!(events(&mut c, &at(960)), []);
    }

    #[test]
    fn a_skip_names_the_frames_lost() {
        let mut c = tracker();
        assert_eq!(events(&mut c, &at(0)), []);
        assert_eq!(events(&mut c, &at(2880)), [gap(2880, Some(1920), false)]);
        assert_eq!(events(&mut c, &at(3840)), []);
    }

    #[test]
    fn a_flag_without_a_skip_is_kept() {
        let mut block = at(0);
        block.flags.discontinuity = true;
        assert_eq!(events(&mut tracker(), &block), [gap(0, Some(0), true)]);
    }

    #[test]
    fn a_jump_back_cannot_count_frames() {
        let mut c = tracker();
        assert_eq!(events(&mut c, &at(0)), []);
        assert_eq!(events(&mut c, &at(100)), [gap(100, None, false)]);
    }

    #[test]
    fn a_first_buffer_really_lost_is_a_gap() {
        // The first frame captured 10 ms after the start, the block read 20 ms after it: time for two buffers.
        assert_eq!(events(&mut tracker(), &timed(960, 10, 20)), [gap(960, Some(960), false)]);
    }

    #[test]
    fn a_first_block_stamped_at_its_end_is_an_offset() {
        let mut c = tracker();
        assert_eq!(events(&mut c, &timed(960, 10, 10)), [offset(960)]);
        assert_eq!(events(&mut c, &timed(1920, 20, 20)), []);
        // A device slow to start leaves time for two buffers, but the block was still read as it was stamped.
        assert_eq!(events(&mut tracker(), &timed(960, 25, 26)), [offset(960)]);
    }

    #[test]
    fn a_start_too_recent_for_two_buffers_proves_the_offset_without_a_host_time() {
        let mut block = timed(960, 0, 11);
        block.flags.timestamp_error = true;
        assert_eq!(events(&mut tracker(), &block), [offset(960)]);
        block.read_time = Nanos::new(STARTED + 20 * MS);
        assert_eq!(events(&mut tracker(), &block), [gap(960, Some(960), false)]);
    }

    #[test]
    fn a_buffer_lost_before_a_block_stamped_at_its_end_is_still_a_gap() {
        assert_eq!(events(&mut tracker(), &timed(1920, 20, 20)), [offset(960), gap(1920, Some(960), false)]);
    }
}
