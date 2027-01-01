//! Levels of all wires at once and lists of changes, on planes of words: [Levels], [Changes] and their buffers.

use alloc::vec::Vec;

use exact_units::Index;

use crate::level::{Level, LevelSet};
use crate::window::Turn;
use crate::{Alphabet, Wire};

/// The words a value of `width` wires takes on one plane.
pub(crate) fn words_for(width: u32) -> usize {
    width.div_ceil(64) as usize
}

/// The planes of the strong and the special levels, both or neither.
#[derive(Debug, Clone, Copy)]
pub struct Strength<'a> {
    /// Set for L, H, W and `-`.
    pub weak: &'a [u64],
    /// Set for U and `-`.
    pub special: &'a [u64],
}

/// The levels of all wires of a signal at one time.
///
/// Each plane is `width.div_ceil(64)` words, wire 0 in bit 0 of the first; bits past the width are 0. See [Level] for
/// what the planes say together.
#[derive(Debug, Clone, Copy)]
pub struct Levels<'a> {
    /// The plane `value`.
    pub value: &'a [u64],
    /// The plane `other`; None where every wire is 0, 1, L or H.
    pub other: Option<&'a [u64]>,
    /// The planes `weak` and `special`; None where no wire is L, H, W, U or `-`.
    pub strength: Option<Strength<'a>>,
}

impl<'a> Levels<'a> {
    /// The levels 0 and 1 of `value`, bit by bit.
    pub fn of_bits(value: &'a [u64]) -> Self {
        Self { value, other: None, strength: None }
    }

    /// The four planes, a missing one as None.
    fn planes(&self) -> [Option<&'a [u64]>; PLANES] {
        [
            Some(self.value),
            self.other,
            self.strength.map(|s| s.weak),
            self.strength.map(|s| s.special),
        ]
    }

    /// The code of wire `wire`; None past the words held.
    fn code(&self, wire: u32) -> Option<u8> {
        let (word, bit) = ((wire / 64) as usize, wire % 64);
        self.value.get(word)?;
        let bit_of = |plane: Option<&[u64]>| plane.and_then(|p| p.get(word)).map_or(0, |w| (w >> bit & 1) as u8);
        let codes = self.planes().map(bit_of);
        Some(codes.iter().rev().fold(0, |code, bit| code << 1 | bit))
    }

    /// The level of wire `wire`; None past the words held, and for a code no level has.
    pub fn level(&self, wire: Index<Wire, u32>) -> Option<Level> {
        Level::of_code(self.code(wire.get())?)
    }

    /// The levels its first `width` wires have.
    pub fn seen(&self, width: u32) -> LevelSet {
        let mut seen = LevelSet::EMPTY;
        for (word, value) in self.value.iter().enumerate() {
            let left = width.saturating_sub(word as u32 * 64);
            let mask = if left >= 64 { u64::MAX } else { (1 << left) - 1 };
            let at = |plane: Option<&[u64]>| plane.and_then(|p| p.get(word)).copied().unwrap_or(0);
            let [_, other, weak, special] = self.planes().map(at);
            for level in Level::ALL {
                let code = level.code();
                let of = |plane: u64, bit: u8| if code >> bit & 1 == 1 { plane } else { !plane };
                if of(*value, 0) & of(other, 1) & of(weak, 2) & of(special, 3) & mask != 0 {
                    seen = seen.with(level);
                }
            }
        }
        seen
    }

    /// Whether these are levels of `alphabet` for a signal of `width` wires: the words fit, no bit is set past the
    /// width, and every code is a level the alphabet has.
    pub fn are_valid(&self, width: u32, alphabet: Alphabet) -> bool {
        let words = words_for(width);
        let past = |plane: &[u64]| !width.is_multiple_of(64) && plane.last().is_some_and(|w| w >> (width % 64) != 0);
        if self.planes().into_iter().flatten().any(|p| p.len() != words || past(p)) {
            return false;
        }
        let at = |plane: Option<&[u64]>, word: usize| plane.and_then(|p| p.get(word)).copied().unwrap_or(0);
        (0..words).all(|word| {
            let [value, other, weak, special] = self.planes().map(|p| at(p, word));
            // the codes no level has: `weak` and `other` without `value`, `special` without `value` and `other`
            let none = (weak & other & !value) | (special & !(value & other));
            let past = match alphabet {
                Alphabet::Two => other | weak | special,
                Alphabet::Four => weak | special,
                Alphabet::Nine => 0,
            };
            none == 0 && past == 0
        })
    }
}

impl PartialEq for Levels<'_> {
    /// Equal levels on every wire: a plane left out equals one of zeros.
    fn eq(&self, other: &Self) -> bool {
        let same = |(a, b): (Option<&[u64]>, Option<&[u64]>)| match (a, b) {
            (Some(a), Some(b)) => a == b,
            (Some(p), None) | (None, Some(p)) => p.iter().all(|w| *w == 0),
            (None, None) => true,
        };
        self.planes().into_iter().zip(other.planes()).all(same)
    }
}

impl Eq for Levels<'_> {}

/// Planes a level's code takes.
const PLANES: usize = 4;

/// The levels of all wires of a signal at one time, held.
///
/// [Self::levels] leaves a plane of zeros out.
#[derive(Debug, Clone, Default)]
pub struct LevelsBuf {
    /// `value`, `other`, `weak`, `special`, all of the same length.
    planes: [Vec<u64>; PLANES],
}

impl LevelsBuf {
    /// All wires at 0, `words` words a plane.
    pub(crate) fn zeros(words: usize) -> Self {
        Self { planes: core::array::from_fn(|_| alloc::vec![0; words]) }
    }

    /// The levels held.
    pub fn levels(&self) -> Levels<'_> {
        let [value, other, weak, special] = &self.planes;
        let used = |p: &[u64]| p.iter().any(|w| *w != 0);
        Levels {
            value,
            other: used(other).then_some(other),
            strength: (used(weak) || used(special)).then_some(Strength { weak, special }),
        }
    }

    /// Hold `levels` instead; allocates nothing for a value no wider than one held before.
    pub fn set(&mut self, levels: Levels<'_>) {
        for (held, plane) in self.planes.iter_mut().zip(levels.planes()) {
            held.clear();
            match plane {
                Some(p) => held.extend_from_slice(p),
                None => held.resize(levels.value.len(), 0),
            }
        }
    }

    /// The planes, to write bits into.
    pub(crate) fn planes_mut(&mut self) -> &mut [Vec<u64>; PLANES] {
        &mut self.planes
    }

    /// The first word of `value`, for a signal of at most 64 wires.
    pub(crate) fn first_word(&self) -> u64 {
        let [value, ..] = &self.planes;
        value.first().copied().unwrap_or(0)
    }

    /// Put `word` as the first word of `value`.
    pub(crate) fn set_first_word(&mut self, word: u64) {
        let [value, ..] = &mut self.planes;
        if let Some(w) = value.first_mut() {
            *w = word;
        }
    }
}

impl PartialEq for LevelsBuf {
    fn eq(&self, other: &Self) -> bool {
        self.levels() == other.levels()
    }
}

impl Eq for LevelsBuf {}

/// Changes in time order, as columns.
///
/// A value is `width.div_ceil(64)` words on each plane, wire 0 in bit 0 of the first, one value after the other.
#[derive(Debug, Clone, Copy)]
pub struct Changes<'a> {
    /// When each change was.
    pub ticks: &'a [i64],
    /// The plane `value` of the levels from each change on.
    pub value: &'a [u64],
    /// The plane `other`; None: only 0, 1, L and H in this batch.
    pub other: Option<&'a [u64]>,
    /// The planes `weak` and `special`; None: no L, H, W, U or `-` in this batch.
    pub strength: Option<Strength<'a>>,
}

/// Value `i` of `plane`, of `words` words a value.
fn value_of(plane: &[u64], words: usize, i: usize) -> &[u64] {
    plane.get(i * words..(i + 1) * words).expect("a plane holds a value per change")
}

impl<'a> Changes<'a> {
    /// How many changes.
    pub fn len(&self) -> usize {
        self.ticks.len()
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.ticks.is_empty()
    }

    /// The words of one value.
    fn words(&self) -> usize {
        self.value.len().checked_div(self.ticks.len()).unwrap_or(0)
    }

    /// The levels from change `i` on; None past the last.
    pub fn levels(&self, i: usize) -> Option<Levels<'a>> {
        let words = self.words();
        (i < self.len()).then(|| Levels {
            value: value_of(self.value, words, i),
            other: self.other.map(|p| value_of(p, words, i)),
            strength: self.strength.map(|s| Strength {
                weak: value_of(s.weak, words, i),
                special: value_of(s.special, words, i),
            }),
        })
    }

    /// The changes with their ticks.
    pub fn iter(self) -> impl Iterator<Item = (i64, Levels<'a>)> {
        (0..self.len()).filter_map(move |i| Some((*self.ticks.get(i)?, self.levels(i)?)))
    }
}

/// A list of changes that grows: what [Facts](crate::Facts) append to.
///
/// The planes `other`, `weak` and `special` stay away until a level needs them, and go again at a clear.
#[derive(Debug, Clone, Default)]
pub struct ChangesBuf {
    words: usize,
    ticks: Vec<i64>,
    value: Vec<u64>,
    /// Empty, or a value per change
    other: Vec<u64>,
    /// Both empty, or both a value per change
    weak: Vec<u64>,
    special: Vec<u64>,
}

impl PartialEq for ChangesBuf {
    /// The same levels at the same ticks: a plane left out equals one of zeros.
    fn eq(&self, other: &Self) -> bool {
        self.ticks == other.ticks && (0..self.len()).all(|i| self.changes().levels(i) == other.changes().levels(i))
    }
}

impl Eq for ChangesBuf {}

impl ChangesBuf {
    /// No change yet, of a signal whose values take `words` words a plane.
    pub fn new(words: usize) -> Self {
        Self { words, ..Self::default() }
    }

    /// The words of a value on one plane.
    pub fn words(&self) -> usize {
        self.words
    }

    /// How many changes it holds.
    pub fn len(&self) -> usize {
        self.ticks.len()
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.ticks.is_empty()
    }

    /// Every list that holds a value per change.
    fn planes_mut(&mut self) -> impl Iterator<Item = &mut Vec<u64>> {
        [&mut self.value, &mut self.other, &mut self.weak, &mut self.special]
            .into_iter()
            .filter(|p| !p.is_empty())
    }

    /// Whether only the plane `value` is there.
    pub(crate) fn is_clean(&self) -> bool {
        self.other.is_empty() && self.weak.is_empty()
    }

    pub(crate) fn value(&self) -> &[u64] {
        &self.value
    }

    /// When each change was.
    pub fn ticks(&self) -> &[i64] {
        &self.ticks
    }

    /// The levels from change `i` on; None past the last.
    pub fn level(&self, i: usize) -> Option<Levels<'_>> {
        self.changes().levels(i)
    }

    /// The tick of its last change.
    pub(crate) fn last_tick(&self) -> Option<i64> {
        self.ticks.last().copied()
    }

    /// Append a change at `tick` to `levels`.
    ///
    /// # Panics
    ///
    /// Where the levels are of another width than the signal's.
    pub fn push(&mut self, tick: i64, levels: Levels<'_>) {
        assert_eq!(levels.value.len(), self.words, "a change is as wide as its signal");
        let held = self.value.len();
        self.ticks.push(tick);
        self.value.extend_from_slice(levels.value);
        let grow = |plane: &mut Vec<u64>, from: Option<&[u64]>, needed: bool| {
            if needed || !plane.is_empty() {
                plane.resize(held, 0);
                match from {
                    Some(p) => plane.extend_from_slice(p),
                    None => plane.resize(held + levels.value.len(), 0),
                }
            }
        };
        grow(&mut self.other, levels.other, levels.other.is_some());
        grow(&mut self.weak, levels.strength.map(|s| s.weak), levels.strength.is_some());
        grow(&mut self.special, levels.strength.map(|s| s.special), levels.strength.is_some());
    }

    /// Append a change at `tick` of a signal of at most 64 wires, none of them above level 1.
    #[inline]
    pub fn push_word(&mut self, tick: i64, value: u64) {
        if self.is_clean() && self.words == 1 {
            self.ticks.push(tick);
            self.value.push(value);
        } else {
            self.push(tick, Levels::of_bits(&[value]));
        }
    }

    /// Append a change for each tick of `turns`, which are in order: `word` with the bits of all until then turned over.
    ///
    /// Of a signal of at most 64 wires, none of them above level 1. A change at the tick of the last one held is written over
    /// it where that is change `begun` or later. Gives the last word.
    pub(crate) fn extend_turned(&mut self, begun: usize, turns: &[Turn], mut word: u64) -> u64 {
        debug_assert!(self.is_clean(), "only the plane `value` is used");
        debug_assert_eq!(self.words, 1, "a change is one word");
        let held = self.len();
        let mut before = self.last_tick().filter(|_| held > begun);
        self.ticks.resize(held + turns.len(), 0);
        self.value.resize(held + turns.len(), 0);
        let mut len = held;
        for turn in turns {
            word ^= turn.bits;
            // a change at the tick of the one before is written over it
            len += usize::from(before != Some(turn.tick));
            before = Some(turn.tick);
            if let (Some(t), Some(v)) = (self.ticks.get_mut(len - 1), self.value.get_mut(len - 1)) {
                (*t, *v) = (turn.tick, word);
            }
        }
        self.truncate(len);
        word
    }

    /// Append the changes `changes`.
    pub fn extend(&mut self, changes: Changes<'_>) {
        if self.is_clean() && changes.other.is_none() && changes.strength.is_none() {
            debug_assert_eq!(changes.value.len(), changes.len() * self.words, "changes are as wide as their signal");
            self.ticks.extend_from_slice(changes.ticks);
            self.value.extend_from_slice(changes.value);
            return;
        }
        for (tick, levels) in changes.iter() {
            self.push(tick, levels);
        }
    }

    /// Put `levels` as the levels from the last change on.
    pub(crate) fn set_last(&mut self, levels: Levels<'_>) {
        if let Some(tick) = self.last_tick() {
            self.truncate(self.len() - 1);
            self.push(tick, levels);
        }
    }

    /// Put `value` as the first word of the last change's value.
    #[inline]
    pub(crate) fn set_last_word(&mut self, value: u64) {
        if let Some(last) = self.value.last_mut() {
            *last = value;
        }
    }

    /// Hold the first `len` changes only.
    pub fn truncate(&mut self, len: usize) {
        self.ticks.truncate(len);
        let end = len * self.words;
        self.planes_mut().for_each(|p| p.truncate(end));
    }

    /// Let the first `n` changes go.
    pub(crate) fn drop_first(&mut self, n: usize) {
        self.ticks.drain(..n);
        let end = n * self.words;
        self.planes_mut().for_each(|p| drop(p.drain(..end)));
    }

    /// Let every change go, and every plane but `value`.
    pub fn clear(&mut self) {
        self.ticks.clear();
        self.planes_mut().for_each(Vec::clear);
    }

    /// Copy change `from` over change `to`.
    pub(crate) fn copy(&mut self, from: usize, to: usize) {
        if from == to {
            return;
        }
        self.ticks.copy_within(from..=from, to);
        let words = self.words;
        self.planes_mut().for_each(|p| p.copy_within(from * words..(from + 1) * words, to * words));
    }

    /// The changes held.
    pub fn changes(&self) -> Changes<'_> {
        self.first(self.len())
    }

    /// The first `n` changes.
    pub(crate) fn first(&self, n: usize) -> Changes<'_> {
        self.range(0..n)
    }

    /// The changes `range`.
    pub(crate) fn range(&self, range: core::ops::Range<usize>) -> Changes<'_> {
        let values = range.start * self.words..range.end * self.words;
        let of = |plane: &'_ Vec<u64>| -> Option<core::ops::Range<usize>> { (!plane.is_empty()).then(|| values.clone()) };
        let cut = |plane, range: Option<_>| range.map(|r| part(plane, r));
        Changes {
            ticks: self.ticks.get(range).expect("a range of the changes held"),
            value: part(&self.value, values.clone()),
            other: cut(&self.other, of(&self.other)),
            strength: of(&self.weak).map(|r| Strength {
                weak: part(&self.weak, r.clone()),
                special: part(&self.special, r),
            }),
        }
    }

    /// The levels from change `i` on.
    pub(crate) fn levels(&self, i: usize) -> Levels<'_> {
        self.range(i..i + 1).levels(0).expect("one change")
    }
}

/// Words `range` of `plane`.
fn part(plane: &[u64], range: core::ops::Range<usize>) -> &[u64] {
    plane.get(range).expect("a plane holds a value per change")
}
