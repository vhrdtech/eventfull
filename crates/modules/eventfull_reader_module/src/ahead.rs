//! The bytes of a file that were read last, so that many small reads become few calls of the app.

use std::collections::VecDeque;

use eventfull_reader_api::{ASK_BYTES_MAX, ASK_COST_MIN, ASKED_FREE_MAX, Ask, PASSES_MAX};

/// The most pieces kept.
const PIECES_MAX: usize = 4;
/// The most bytes of a piece that is kept, and of one read ahead. With [PIECES_MAX] it holds 1 MiB.
const PIECE_MAX: u64 = 256 << 10;

/// The pieces read last, and how far reads go ahead of what is needed.
///
/// A read that goes on where the last one ended takes twice as much each time, up to [PIECE_MAX]. One that jumps takes what
/// it needs, or [ASK_COST_MIN], which costs the same.
///
/// A job may ask for a file only so often ([PASSES_MAX](eventfull_reader_api::PASSES_MAX)). What is read ahead is paid
/// with what the kept pieces saved, so at no time a job has asked for more than its reads would have cost one by one.
///
/// A work that reads the same kept bytes for ever would never come back to the app. So once it has read more than a job may
/// ask for, nothing comes from the kept pieces any more: it asks each time, and is stopped as one without them.
#[derive(Debug)]
pub(crate) struct Ahead {
    /// The bytes of the file.
    size: u64,
    /// Where each piece begins, and its bytes. The last one read is the last.
    pieces: VecDeque<(u64, Vec<u8>)>,
    /// Where the last read ended.
    end: u64,
    /// The bytes the next read takes if it goes on there.
    step: u64,
    /// What the reads would have cost one by one, less what was asked for.
    saved: u64,
    /// The bytes that were read, from kept pieces or not.
    read: u64,
}

/// What `len` bytes in one read cost, in asks of at most [ASK_BYTES_MAX].
fn cost(len: u64) -> u64 {
    let rest = len % u64::from(ASK_BYTES_MAX);
    let last = if rest == 0 { 0 } else { rest.max(ASK_COST_MIN) };
    (len - rest).saturating_add(last)
}

impl Ahead {
    pub const fn new(size: u64) -> Self {
        Self {
            size,
            pieces: VecDeque::new(),
            end: 0,
            step: ASK_COST_MIN,
            saved: 0,
            read: 0,
        }
    }

    /// A read of `len` bytes begins.
    pub fn begin(&mut self, len: u64) {
        self.saved = self.saved.saturating_add(cost(len));
        self.read = self.read.saturating_add(len);
    }

    /// Adds to `bytes` what is kept from `at` on, as far as one piece has it and `end` goes. How many bytes that were.
    pub fn take(&self, at: u64, end: u64, bytes: &mut Vec<u8>) -> u64 {
        let max = self.size.saturating_mul(PASSES_MAX).saturating_add(ASKED_FREE_MAX);
        if self.read > max {
            return 0;
        }
        let kept = self.pieces.iter().find_map(|(from, piece)| {
            let skip = usize::try_from(at.checked_sub(*from)?).ok()?;
            piece.get(skip..).filter(|kept| !kept.is_empty())
        });
        let kept = kept.unwrap_or_default();
        let wanted = usize::try_from(end.saturating_sub(at)).unwrap_or(usize::MAX);
        let kept = kept.get(..wanted).unwrap_or(kept);
        bytes.extend_from_slice(kept);
        kept.len() as u64
    }

    /// What to ask for when `need` bytes at `at` are missing, some of the file.
    pub fn ask(&mut self, at: u64, need: u64) -> Ask {
        self.step = if at == self.end {
            self.step.saturating_mul(2).min(PIECE_MAX)
        } else {
            ASK_COST_MIN
        };
        // up to the least cost of an ask more bytes are free
        let free = need.max(ASK_COST_MIN).min(u64::from(ASK_BYTES_MAX));
        self.saved = self.saved.saturating_sub(free);
        let ahead = self.step.saturating_sub(free).min(self.saved);
        let len = free.saturating_add(ahead).min(self.size.saturating_sub(at));
        self.saved = self.saved.saturating_sub(len.saturating_sub(free));
        self.end = at.saturating_add(len);
        Ask { at, len: u32::try_from(len).unwrap_or(ASK_BYTES_MAX) }
    }

    /// Keeps `piece`, which begins at `at`, unless it is large: a large one is read again by a call.
    pub fn keep(&mut self, at: u64, piece: &[u8]) {
        if piece.len() as u64 <= PIECE_MAX {
            if self.pieces.len() >= PIECES_MAX {
                self.pieces.pop_front();
            }
            self.pieces.push_back((at, piece.to_vec()));
        }
    }
}

#[cfg(test)]
mod tests {
    use eventfull_reader_api::{ASK_BYTES_MAX, ASK_COST_MIN};

    use super::{Ahead, PIECE_MAX, PIECES_MAX};

    const SIZE: u64 = 16 << 20;

    /// Reads `len` bytes at `at` through `ahead` out of a file whose bytes are their place, and gives the bytes asked for.
    fn read(ahead: &mut Ahead, at: u64, len: u64) -> Vec<u64> {
        let (mut bytes, mut asked, mut from) = (Vec::new(), Vec::new(), at);
        let end = at + len;
        ahead.begin(len);
        while from < end {
            let kept = ahead.take(from, end, &mut bytes);
            from += kept;
            if kept == 0 {
                let ask = ahead.ask(from, end - from);
                let piece: Vec<u8> = (ask.at..ask.at + u64::from(ask.len)).map(|at| at as u8).collect();
                let taken = piece.len().min(usize::try_from(end - from).expect("fits"));
                bytes.extend_from_slice(piece.get(..taken).expect("no more than was asked for"));
                from += taken as u64;
                asked.push(u64::from(ask.len));
                ahead.keep(ask.at, &piece);
            }
        }
        assert!(bytes.iter().copied().eq((at..end).map(|at| at as u8)), "other bytes at {at}");
        asked
    }

    #[test]
    fn small_reads_in_a_row_are_few_calls() {
        let mut ahead = Ahead::new(SIZE);
        let asked: Vec<u64> = (0..SIZE / 64).flat_map(|n| read(&mut ahead, n * 64, 64)).collect();
        assert!(asked.len() < 80, "{} calls", asked.len());
        assert_eq!(asked.iter().sum::<u64>(), SIZE, "each byte once");
        assert!(asked.iter().all(|len| *len <= PIECE_MAX));
    }

    #[test]
    fn reads_that_jump_take_no_more_than_the_least_cost() {
        let mut ahead = Ahead::new(SIZE);
        for n in 0..100 {
            let at = (n * 7919 * 4096) % (SIZE - 8);
            assert!(read(&mut ahead, at, 8).iter().all(|len| *len <= ASK_COST_MIN));
        }
    }

    #[test]
    fn what_was_read_last_is_not_asked_for_again() {
        let mut ahead = Ahead::new(SIZE);
        let places: Vec<u64> = (0..PIECES_MAX as u64).map(|n| n * (1 << 20)).collect();
        for (more, calls) in [(0, 1), (50, 0)] {
            for at in &places {
                assert_eq!(read(&mut ahead, at + more, 100).len(), calls);
            }
        }
        assert_eq!(read(&mut ahead, 9 << 20, 100).len(), 1);
        assert_eq!(read(&mut ahead, 0, 100).len(), 1, "only the last ones are kept");
    }

    #[test]
    fn a_job_never_asks_for_more_than_its_reads_cost_one_by_one() {
        let mut ahead = Ahead::new(SIZE);
        let (mut asked, mut alone, mut at, mut random) = (0, 0, 0, 1_u64);
        for _ in 0..20_000 {
            random = random.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
            let len = 1
                + (random >> 40)
                    % match (random >> 33) % 3 {
                        0 => 16,
                        1 => 5000,
                        _ => 300_000,
                    };
            // now and then it jumps, else it goes on
            if (random >> 60) == 0 || at + len > SIZE {
                at = (random >> 20) % (SIZE - len);
            }
            asked += read(&mut ahead, at, len).iter().map(|len| (*len).max(ASK_COST_MIN)).sum::<u64>();
            alone += len.max(ASK_COST_MIN);
            assert!(asked <= alone, "{asked} bytes for reads of {alone}");
            at += len;
        }
    }

    #[test]
    fn a_large_read_goes_in_the_largest_pieces_and_is_not_kept() {
        let mut ahead = Ahead::new(SIZE);
        let most = u64::from(ASK_BYTES_MAX);
        assert_eq!(read(&mut ahead, 100, 2 * most + 5), [most, most, ASK_COST_MIN]);
        assert_eq!(ahead.pieces.len(), 1);
        assert_eq!(read(&mut ahead, SIZE - 3, 3), [3], "no more than the file has");
    }
}
