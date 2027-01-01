//! A bank of digital signals of an author on its way into a feed.

use std::collections::VecDeque;
use std::sync::Arc;

use eventfull_feed_api::{Gap, GapCause, Mark, Next};
use eventfull_time::Tick;
use ww_tape::ItemNum;

use super::error::{Misuse, WriteError};
use super::written::Direction;
use crate::cut::{CutPart, Cutter, Look};
use crate::form::TrackForm;
use crate::levels::LevelsBatch;
use crate::source::Supply;

/// What a bank did that the other side did not take yet.
///
/// Every batch is kept whole, as the tape chunk it makes. It is cut and the signals wanted are picked as it is supplied, so
/// another side with other limits gets what it takes.
#[derive(Debug, Default)]
pub(super) struct Bank {
    pieces: VecDeque<Piece>,
    /// How many of them were supplied over this link
    supplied: usize,
    /// What the piece supplied last was cut into, not given yet
    cut: VecDeque<CutPart>,
    /// The author wrote everything before it
    known_to: Option<i64>,
    /// Its levels hold up to there: no gap was written since the last batch
    holds: bool,
    /// The furthest that was supplied over any link
    sent_to: Option<i64>,
    /// Everything before it was taken and is not kept
    kept_from: Option<i64>,
    /// What the first change is numbered where the other side has nothing
    first_item: ItemNum,
    /// Where the other side goes on over this link
    from: Option<i64>,
    /// The number of the next change supplied: as the other side counts them
    next_item: ItemNum,
    wanted: Option<Vec<u32>>,
}

#[derive(Debug)]
enum Piece {
    /// A levels chunk
    Chunk {
        from: i64,
        to: i64,
        bytes: Arc<[u8]>,
    },
    Gap(GapCause),
    /// The levels hold up to there
    Mark(i64),
}

impl Piece {
    fn size(&self) -> u64 {
        let content = match self {
            Self::Chunk { bytes, .. } => bytes.len(),
            Self::Gap(_) | Self::Mark(_) => 0,
        };
        u64::try_from(content.saturating_add(size_of::<Self>())).unwrap_or(u64::MAX)
    }

    /// Up to where the bank is known after it.
    fn to(&self) -> Option<i64> {
        match self {
            Self::Chunk { to, .. } | Self::Mark(to) => Some(*to),
            Self::Gap(_) => None,
        }
    }
}

impl Bank {
    /// Takes `batch`; the bytes it keeps more.
    pub fn push(&mut self, form: &TrackForm, batch: &LevelsBatch, direction: Direction, cutter: &mut Cutter) -> Result<u64, WriteError> {
        let misuse = |why| WriteError::Track { track: form.number, item: batch.first_item, why };
        let (from, to) = (batch.from.0, batch.to.0);
        let follows = self.known_to.is_none_or(|known_to| if self.holds { from == known_to } else { from >= known_to });
        let inside = |tick: i64| (from..to).contains(&tick);
        let happens = |run: &crate::LevelsRun| {
            let ends = [run.changes.ticks().first(), run.changes.ticks().last()];
            ends.into_iter().flatten().all(|t| inside(*t)) && run.gap.is_none_or(|(at, _)| inside(at.0))
        };
        if !follows || from >= to || !batch.runs.iter().all(happens) {
            return Err(misuse(Misuse::Order));
        }
        let mut grown = 0_u64;
        for part in cutter.levels(form, batch.clone(), None).map_err(WriteError::Cut)? {
            let piece = match part {
                CutPart::Block(block) => {
                    let (from, to) = (self.kept_to().unwrap_or(from).max(from), block.known_to.map_or(to, |t| t.0));
                    Piece::Chunk { from, to, bytes: block.bytes }
                }
                CutPart::TooLarge { .. } if direction == Direction::Output => return Err(misuse(Misuse::TooLarge)),
                CutPart::TooLarge { .. } => Piece::Gap(GapCause::TooLarge),
            };
            grown = grown.saturating_add(piece.size());
            self.pieces.push_back(piece);
        }
        self.known_to = Some(to);
        // what is too large at the very end leaves a gap behind it
        self.holds = !matches!(self.pieces.back(), Some(Piece::Gap(_)));
        Ok(grown)
    }

    /// Up to where the last piece goes that says so.
    fn kept_to(&self) -> Option<i64> {
        self.pieces.iter().rev().find_map(Piece::to)
    }

    /// The levels are unknown from where the bank is known up to. The bytes it keeps more.
    pub fn gap(&mut self, cause: GapCause) -> u64 {
        self.holds = false;
        if matches!(self.pieces.back(), Some(Piece::Gap(_))) {
            return 0;
        }
        let piece = Piece::Gap(cause);
        let size = piece.size();
        self.pieces.push_back(piece);
        size
    }

    /// The levels hold up to `until`. One before the last says nothing new. The bytes it keeps more.
    pub fn mark(&mut self, until: i64) -> u64 {
        if self.known_to.is_some_and(|known_to| until <= known_to) {
            return 0;
        }
        self.known_to = Some(until);
        if let Some(Piece::Mark(to)) = self.pieces.back_mut() {
            *to = until;
            // said again with its new time
            self.supplied = self.supplied.min(self.pieces.len().saturating_sub(1));
            return 0;
        }
        let piece = Piece::Mark(until);
        let size = piece.size();
        self.pieces.push_back(piece);
        size
    }

    /// The first change is number `first_item`, where nothing says yet what it is.
    pub fn begin(&mut self, first_item: ItemNum) {
        if self.sent_to.is_none() && self.from.is_none() && self.next_item == self.first_item {
            self.first_item = first_item;
            self.next_item = first_item;
        }
    }

    /// Whether there is something to supply.
    pub fn waits(&self) -> bool {
        !self.cut.is_empty() || self.supplied < self.pieces.len()
    }

    /// The number that the change after the last one supplied gets.
    pub fn next_item(&self) -> ItemNum {
        self.next_item
    }

    pub fn supply(&mut self, form: &TrackForm, direction: Direction, cutter: &mut Cutter) -> Result<Option<Supply>, WriteError> {
        let track = form.number;
        while self.cut.is_empty() {
            let Some(piece) = self.pieces.get(self.supplied) else {
                return Ok(None);
            };
            match piece {
                Piece::Chunk { from, bytes, .. } => {
                    let from = self.from.map_or(*from, |asked| asked.max(*from));
                    let at = (self.next_item, Tick(from));
                    let cut = cutter.levels_chunk(form, at, bytes, self.wanted.as_deref(), Look::Head).map_err(WriteError::Cut)?;
                    self.cut.extend(cut);
                }
                Piece::Gap(cause) => {
                    let gap = Gap { track, first_item: self.next_item, items: 0, cause: *cause };
                    self.supplied += 1;
                    return Ok(Some(Supply::Gap(gap)));
                }
                Piece::Mark(until) => {
                    let until = *until;
                    self.supplied += 1;
                    self.sent_to = self.sent_to.max(Some(until));
                    return Ok(Some(Supply::Mark(Mark { track, until: Tick(until) })));
                }
            }
            self.supplied += 1;
        }
        Ok(match self.cut.pop_front() {
            Some(CutPart::Block(block)) => {
                self.next_item = block.next_item;
                self.sent_to = self.sent_to.max(block.known_to.map(|t| t.0));
                Some(Supply::Block(block))
            }
            Some(CutPart::TooLarge { .. }) if direction == Direction::Output => {
                return Err(WriteError::Track { track, item: self.next_item, why: Misuse::TooLarge });
            }
            Some(CutPart::TooLarge { .. }) => {
                let gap = Gap {
                    track,
                    first_item: self.next_item,
                    items: 0,
                    cause: GapCause::TooLarge,
                };
                Some(Supply::Gap(gap))
            }
            None => None,
        })
    }

    /// The other side has everything before `known_to`. The bytes it keeps less.
    pub fn taken(&mut self, known_to: Option<Tick>) -> u64 {
        let Some(known_to) = known_to else { return 0 };
        let count = self.pieces.iter().take(self.supplied).rposition(|p| p.to().is_some_and(|to| to <= known_to.0));
        let count = count.map_or(0, |last| last + 1);
        let size = self.pieces.drain(..count).map(|p| p.size()).fold(0, u64::saturating_add);
        self.supplied = self.supplied.saturating_sub(count);
        if count > 0 {
            self.kept_from = self.kept_from.max(Some(known_to.0));
        }
        size
    }

    /// Whether the feed can go on at `asked`, None for its beginning.
    pub fn can_go_on(&self, form: &TrackForm, asked: Option<Next>, direction: Direction) -> Result<(), WriteError> {
        let track = form.number;
        let is_new = self.known_to.is_none() && self.pieces.is_empty();
        if is_new && direction == Direction::Inputs {
            // an input may begin anywhere: its author goes on where the other side says
            return Ok(());
        }
        match asked.and_then(|next| next.known_to) {
            Some(known_to) if self.sent_to.is_none_or(|sent| known_to.0 > sent) => Err(WriteError::AheadInTime { track, asked: known_to }),
            Some(known_to) if self.kept_from.is_some_and(|kept| known_to.0 < kept) => {
                Err(WriteError::GoneInTime { track, asked: Some(known_to) })
            }
            None if self.kept_from.is_some() => Err(WriteError::GoneInTime { track, asked: None }),
            _ => Ok(()),
        }
    }

    /// Goes on over a new link at `asked`, checked before, with the signals `wanted`. The bytes it keeps less.
    pub fn go_on(&mut self, asked: Option<Next>, wanted: Option<Vec<u32>>) -> u64 {
        self.supplied = self.pieces.len();
        self.cut.clear();
        let known_to = asked.and_then(|next| next.known_to);
        let size = self.taken(known_to);
        self.supplied = 0;
        self.from = known_to.map(|t| t.0);
        self.next_item = asked.map_or(self.first_item, |next| next.item);
        self.wanted = wanted;
        size
    }
}
