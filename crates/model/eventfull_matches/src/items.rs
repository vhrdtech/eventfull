//! A result that names items: which ordinals of a run's track were judged, which of them match and which did not read.
//!
//! Blocks of 4096 ordinals under nodes of 64 children. Each node says in one word which children hold a match and in
//! another which are judged whole, so [ItemMatches::verdict] of any range and the next match take a few steps a level,
//! four levels for a thousand million items. A snapshot shares the tree: what the builder changes later it copies along
//! one path, so a new piece costs by its own length.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;

use eventfull_time::Tick;

use crate::bits::{self, BLOCK, BLOCK_SHIFT, BlockSet};
use crate::{JudgeError, Tally, Verdict};

/// The shift of a node's children: `1 << FAN_SHIFT` of them.
const FAN_SHIFT: u32 = 6;
/// The children of a node.
const FAN: usize = 1 << FAN_SHIFT;
/// The most items one call of [ItemMatchesBuilder::judge] takes: a longer piece is refused, a caller cuts it.
pub const PIECE_ITEMS_MAX: u64 = 1 << 24;
/// The most blocks of 4096 ordinals a result holds judged items in: about 17 thousand million items in a row.
pub const BLOCKS_MAX: usize = 1 << 22;

/// What is known of one block of ordinals.
#[derive(Debug, Clone, Default)]
struct Block {
    judged: BlockSet,
    matches: BlockSet,
    unread: BlockSet,
}

impl Block {
    fn tally(&self) -> Tally {
        Tally {
            matches: self.matches.count().into(),
            judged: self.judged.count().into(),
            unread: self.unread.count().into(),
        }
    }
}

/// A part of the tree: nothing judged, a node, or a block.
#[derive(Debug, Clone, Default)]
enum Part {
    #[default]
    Empty,
    Node(Arc<Node>),
    Block(Arc<Block>),
}

/// Up to [FAN] parts of one size, and what they hold in sum.
#[derive(Debug, Clone)]
struct Node {
    tally: Tally,
    /// The children that hold a match.
    any: u64,
    /// The children judged whole.
    whole: u64,
    parts: [Part; FAN],
}

impl Node {
    fn new() -> Self {
        Self {
            tally: Tally::default(),
            any: 0,
            whole: 0,
            parts: core::array::from_fn(|_| Part::Empty),
        }
    }

    /// Counts its children again, of `child` ordinals each.
    fn sum(&mut self, child: u64) {
        (self.tally, self.any, self.whole) = (Tally::default(), 0, 0);
        for (i, p) in self.parts.iter().enumerate() {
            let t = p.tally();
            self.tally.add(t);
            self.any |= u64::from(t.matches > 0) << i;
            self.whole |= u64::from(t.judged == child) << i;
        }
    }
}

/// What a look at a range found.
#[derive(Debug, Clone, Copy)]
struct Seen {
    any: bool,
    whole: bool,
}

/// The ordinals under a node's child, a node `level` above the blocks: level 0 holds blocks.
fn child_shift(level: u32) -> u32 {
    BLOCK_SHIFT + level * FAN_SHIFT
}

/// Which child holds ordinal `o`.
fn child_of(o: u64, level: u32) -> usize {
    usize::try_from((o >> child_shift(level)) & (FAN as u64 - 1)).unwrap_or(0)
}

/// The ordinals `range` leaves of child `i` of a node at `level` that starts at `base`; None where it leaves none.
fn within(range: &Range<u64>, (base, level, i): (u64, u32, usize)) -> Option<(u64, Range<u64>)> {
    let first = base + ((i as u64) << child_shift(level));
    // the last child of the tallest tree ends at the last ordinal there is
    let last = first + ((1_u64 << child_shift(level)) - 1);
    let part = range.start.max(first)..range.end.min(last.saturating_add(1));
    (part.start < part.end).then_some((first, part))
}

/// The ordinals `part` as they count in the block starting at `base`.
fn in_block(base: u64, part: &Range<u64>) -> (u32, u32) {
    let at = |o: u64| u32::try_from(o.saturating_sub(base)).unwrap_or(BLOCK).min(BLOCK);
    (at(part.start), at(part.end))
}

/// The levels under the root that hold ordinal `o`.
fn levels_for(o: u64) -> u32 {
    let mut level = 0;
    while child_shift(level + 1) < u64::BITS && (o >> child_shift(level + 1)) > 0 {
        level += 1;
    }
    level
}

impl Part {
    fn tally(&self) -> Tally {
        match self {
            Self::Empty => Tally::default(),
            Self::Node(n) => n.tally,
            Self::Block(b) => b.tally(),
        }
    }

    /// Looks at `range`, which lies in this part starting at `base`; a node of it is at `level`.
    fn look(&self, range: &Range<u64>, (base, level): (u64, u32)) -> Seen {
        match self {
            Self::Empty => Seen { any: false, whole: false },
            Self::Block(b) => {
                let r = in_block(base, range);
                Seen {
                    any: b.matches.count_in(r) > 0,
                    whole: b.judged.count_in(r) == r.1 - r.0,
                }
            }
            Self::Node(n) => {
                let (from, to) = (child_of(range.start, level), child_of(range.end - 1, level));
                let mut seen = Seen { any: false, whole: true };
                let inner = bits_between(from + 1, to);
                if n.any & inner != 0 {
                    return Seen { any: true, whole: false };
                }
                seen.whole &= n.whole & inner == inner;
                let ends = if from == to { &[from][..] } else { &[from, to][..] };
                for &i in ends {
                    let Some((first, part)) = within(range, (base, level, i)) else {
                        continue;
                    };
                    if n.any & (1 << i) == 0 && n.whole & (1 << i) != 0 {
                        continue;
                    }
                    let Some(child) = n.parts.get(i) else { continue };
                    let s = child.look(&part, (first, level.saturating_sub(1)));
                    if s.any {
                        return s;
                    }
                    seen.whole &= s.whole;
                }
                seen
            }
        }
    }

    /// What is known of `range`, which lies in this part.
    fn count(&self, range: &Range<u64>, (base, level): (u64, u32)) -> Tally {
        match self {
            Self::Empty => Tally::default(),
            Self::Block(b) => {
                let r = in_block(base, range);
                Tally {
                    matches: b.matches.count_in(r).into(),
                    judged: b.judged.count_in(r).into(),
                    unread: b.unread.count_in(r).into(),
                }
            }
            Self::Node(n) => {
                let mut all = Tally::default();
                // only the children the range meets: the tallest tree's root has more than there are ordinals for
                let (from, to) = (child_of(range.start, level), child_of(range.end - 1, level));
                for (i, child) in n.parts.iter().enumerate().take(to + 1).skip(from) {
                    let Some((first, part)) = within(range, (base, level, i)) else {
                        continue;
                    };
                    all.add(if part.end - part.start == 1 << child_shift(level) {
                        child.tally()
                    } else {
                        child.count(&part, (first, level.saturating_sub(1)))
                    });
                }
                all
            }
        }
    }

    /// The first match at or after `from`.
    fn after(&self, from: u64, (base, level): (u64, u32)) -> Option<u64> {
        match self {
            Self::Empty => None,
            Self::Block(b) => b.matches.at_or_after(in_block(base, &(from..from)).0).map(|o| base + u64::from(o)),
            Self::Node(n) => {
                let start = if from > base { child_of(from, level) } else { 0 };
                let mut left = n.any & bits_between(start, FAN);
                while left != 0 {
                    let i = left.trailing_zeros() as usize;
                    let first = base + ((i as u64) << child_shift(level));
                    if let Some(o) = n.parts.get(i).and_then(|p| p.after(from.max(first), (first, level.saturating_sub(1)))) {
                        return Some(o);
                    }
                    left &= left - 1;
                }
                None
            }
        }
    }

    /// The last match at or before `to`.
    fn before(&self, to: u64, (base, level): (u64, u32)) -> Option<u64> {
        match self {
            Self::Empty => None,
            Self::Block(b) => {
                let past = in_block(base, &(to..to)).0.saturating_add(1);
                b.matches.before(past).map(|o| base + u64::from(o))
            }
            Self::Node(n) => {
                let last = base + ((1_u64 << child_shift(level)) - 1) + (((FAN - 1) as u64) << child_shift(level));
                let end = if to < last { child_of(to, level) } else { FAN - 1 };
                let mut left = n.any & bits_between(0, end + 1);
                while left != 0 {
                    let i = FAN - 1 - left.leading_zeros() as usize;
                    let first = base + ((i as u64) << child_shift(level));
                    let past = first + ((1_u64 << child_shift(level)) - 1);
                    if let Some(o) = n.parts.get(i).and_then(|p| p.before(to.min(past), (first, level.saturating_sub(1)))) {
                        return Some(o);
                    }
                    left &= !(1 << i);
                }
                None
            }
        }
    }

    /// Its bytes on the heap.
    fn heap_bytes(&self) -> usize {
        // an Arc's two counts lie before what it holds
        let counts = 2 * size_of::<usize>();
        match self {
            Self::Empty => 0,
            Self::Block(b) => counts + size_of::<Block>() + b.judged.heap_bytes() + b.matches.heap_bytes() + b.unread.heap_bytes(),
            Self::Node(n) => counts + size_of::<Node>() + n.parts.iter().map(Self::heap_bytes).sum::<usize>(),
        }
    }
}

/// The bits `from..to` of a word.
fn bits_between(from: usize, to: usize) -> u64 {
    if from >= to {
        return 0;
    }
    (u64::MAX >> (FAN - (to - from))) << from
}

/// The tree: its root node and how many levels it has under it.
#[derive(Debug, Clone, Default)]
struct Tree {
    root: Part,
    level: u32,
    /// Of a state track, or of [Self::settled]'s open items, three items and where each starts: the first judged, the first
    /// of those at the last tick judged, and the last judged.
    starts: Option<[(u64, Tick); 3]>,
    /// Without the open items judged last, whose numbers may still change
    settled: Option<ItemMatches>,
}

impl Tree {
    /// The ordinals of `range` the tree reaches.
    fn held(&self, range: &Range<u64>) -> Option<Range<u64>> {
        let last = u64::MAX.checked_shr(u64::BITS.saturating_sub(child_shift(self.level + 1))).unwrap_or(u64::MAX);
        let end = range.end.min(last.saturating_add(1));
        (range.start < end).then_some(range.start..end)
    }
}

/// Which items of one run's track match, as a filter judged them so far; ordinals as an
/// [ItemRef](eventfull_core::ItemRef) names them.
///
/// It never changes: a clone shares it, and a newer one comes from the [builder](ItemMatchesBuilder::snapshot). Two are
/// equal when they are the same snapshot.
#[derive(Debug, Clone, Default)]
pub struct ItemMatches {
    tree: Arc<Tree>,
}

impl PartialEq for ItemMatches {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.tree, &other.tree)
    }
}

impl ItemMatches {
    /// Whether any of the items `ordinals` matches; else whether some are not judged yet; else none matches.
    ///
    /// Exact, never from a sample. No items at all do not match.
    pub fn verdict(&self, ordinals: &Range<u64>) -> Verdict {
        if ordinals.is_empty() {
            return Verdict::NoMatch;
        }
        let Some(held) = self.tree.held(ordinals) else {
            return Verdict::NotJudged;
        };
        let seen = self.tree.root.look(&held, (0, self.tree.level));
        match seen {
            Seen { any: true, .. } => Verdict::Match,
            Seen { whole: true, .. } if held == *ordinals => Verdict::NoMatch,
            Seen { .. } => Verdict::NotJudged,
        }
    }

    /// How many of the items `ordinals` match, were judged, and did not read.
    pub fn count(&self, ordinals: &Range<u64>) -> Tally {
        self.tree
            .held(ordinals)
            .map_or_else(Tally::default, |held| self.tree.root.count(&held, (0, self.tree.level)))
    }

    /// How many of all its items match, were judged, and did not read.
    pub fn tally(&self) -> Tally {
        self.tree.root.tally()
    }

    /// How many matches lie before item `ordinal`.
    pub fn rank(&self, ordinal: u64) -> u64 {
        self.count(&(0..ordinal)).matches
    }

    /// The first match at or after item `ordinal`.
    pub fn match_from(&self, ordinal: u64) -> Option<u64> {
        let held = self.tree.held(&(ordinal..u64::MAX))?;
        self.tree.root.after(held.start, (0, self.tree.level))
    }

    /// The last match before item `ordinal`.
    pub fn match_before(&self, ordinal: u64) -> Option<u64> {
        let held = self.tree.held(&(0..ordinal))?;
        self.tree.root.before(held.end - 1, (0, self.tree.level))
    }

    /// Whether the states of a state track, or the open items of another, still have the numbers they were judged by:
    /// `start_of` gives where an item starts now, on the run's own clock. A judge without a lane asks this of its last
    /// snapshot, and judges the open items again where it says false or where there are more of them.
    ///
    /// A put at an earlier tick moves the first of the items that start with the last one judged, a trim the first item,
    /// so three reads tell. A put at the tick of an item is an item of its own after it. None for a result
    /// judged without starts ([ItemMatchesBuilder::judge_states], [ItemMatchesBuilder::judge_open]).
    pub fn is_numbered_as(&self, start_of: impl Fn(u64) -> Option<Tick>) -> Option<bool> {
        let starts = self.tree.starts?;
        Some(starts.iter().all(|(o, t)| start_of(*o) == Some(*t)))
    }

    /// The result without the open items it was judged with last ([ItemMatchesBuilder::judge_open]); None without any.
    /// What it says stands where the open items are numbered anew ([Self::is_numbered_as]).
    pub fn settled(&self) -> Option<&Self> {
        self.tree.settled.as_ref()
    }

    /// The bytes it takes, what it shares with other snapshots included.
    pub fn heap_bytes(&self) -> usize {
        size_of::<Tree>() + self.tree.root.heap_bytes()
    }
}

/// Builds an [ItemMatches] piece by piece, on a worker's thread.
#[derive(Debug, Default)]
pub struct ItemMatchesBuilder {
    tree: Tree,
    blocks: usize,
    /// The last snapshot, handed out again while nothing was judged after it.
    last: Option<ItemMatches>,
}

/// One piece as it goes into the tree: what is judged, and of it, sorted, what matches and what did not read.
struct Piece<'a> {
    judged: Range<u64>,
    matches: &'a [u64],
    unread: &'a [u64],
}

impl ItemMatchesBuilder {
    /// A result with nothing judged.
    pub fn new() -> Self {
        Self::default()
    }

    /// The items `judged` are judged: those of `matches` match, the rest do not. Pieces come in any order; one judged
    /// again replaces what was said of its items.
    ///
    /// # Errors
    ///
    /// A match outside `judged`, a piece longer than [PIECE_ITEMS_MAX], or a result past [BLOCKS_MAX]; nothing of the
    /// piece is taken in.
    pub fn judge(&mut self, judged: Range<u64>, matches: impl IntoIterator<Item = u64>) -> Result<(), JudgeError> {
        self.judge_unread(judged, matches, [])
    }

    /// As [Self::judge], and the items of `unread` are those whose field did not read: counted apart, never a match,
    /// also where `matches` names them.
    ///
    /// # Errors
    ///
    /// As [Self::judge].
    pub fn judge_unread(
        &mut self,
        judged: Range<u64>,
        matches: impl IntoIterator<Item = u64>,
        unread: impl IntoIterator<Item = u64>,
    ) -> Result<(), JudgeError> {
        let items = judged.end.saturating_sub(judged.start);
        if items == 0 {
            return Ok(());
        }
        if items > PIECE_ITEMS_MAX {
            return Err(JudgeError::PieceTooLong { items });
        }
        let matches = named(&judged, matches)?;
        let unread = named(&judged, unread)?;
        let blocks = usize::try_from(((judged.end - 1) >> BLOCK_SHIFT) - (judged.start >> BLOCK_SHIFT) + 1).unwrap_or(usize::MAX);
        // blocks it has already are few of a piece's: counted exactly only near the limit
        if self.blocks.saturating_add(blocks) > BLOCKS_MAX && self.blocks.saturating_add(self.new_blocks(&judged)) > BLOCKS_MAX {
            return Err(JudgeError::TooManyItems);
        }
        self.settle();
        self.last = None;
        while levels_for(judged.end - 1) > self.tree.level || matches!(self.tree.root, Part::Empty) {
            self.grow();
        }
        let piece = Piece { judged, matches: &matches, unread: &unread };
        self.blocks += put(&mut self.tree.root, &piece, (0, self.tree.level));
        Ok(())
    }

    /// As [Self::judge_unread], for a state track, whose items are numbered by tick: `start_of` gives where an item
    /// starts on the run's own clock, by the reads this piece was judged from.
    ///
    /// # Errors
    ///
    /// As [Self::judge], and [JudgeError::Renumbered] where the items judged before no longer have the numbers they
    /// had, or an end of the piece has no start: judge the track again with a new builder.
    pub fn judge_states(
        &mut self,
        judged: Range<u64>,
        (matches, unread): (impl IntoIterator<Item = u64>, impl IntoIterator<Item = u64>),
        start_of: impl Fn(u64) -> Option<Tick>,
    ) -> Result<(), JudgeError> {
        if judged.is_empty() {
            return Ok(());
        }
        let at = |o: u64| start_of(o).map(|t| (o, t)).ok_or(JudgeError::Renumbered);
        let (mut first, mut last) = (at(judged.start)?, at(judged.end - 1)?);
        let mut newest = None;
        if let Some(held) = self.tree.starts {
            if held.iter().any(|(o, t)| start_of(*o) != Some(*t)) {
                return Err(JudgeError::Renumbered);
            }
            let [a, b, c] = held;
            if a.0 < first.0 {
                first = a;
            }
            if c.0 >= last.0 {
                (newest, last) = (Some(b), c);
            }
        }
        // the first of the items that start with the last one: a put at any earlier tick moves it, though the last keeps
        // its start where another with the same start moves into its place
        let newest = match newest {
            Some(b) => b,
            None => {
                let (mut below, mut o) = (0, last.0);
                while below < o {
                    let mid = below + (o - below) / 2;
                    if start_of(mid) >= Some(last.1) {
                        o = mid;
                    } else {
                        below = mid + 1;
                    }
                }
                (o, last.1)
            }
        };
        self.judge_unread(judged, matches, unread)?;
        self.tree.starts = Some([first, newest, last]);
        Ok(())
    }

    /// Judges the open items `judged` of a run being written, whose numbers may still change: an item that comes late takes
    /// its place among them. They are all those after the ones that are final, and take the place of the open items of
    /// the call before. Any other piece leaves them out again until the next call.
    ///
    /// The result keeps where they start, by `start_of` as in [Self::judge_states], so a lane tells at once that they
    /// were numbered anew and draws them as not judged, the others as they are.
    ///
    /// # Errors
    ///
    /// As [Self::judge_states]; the open items of the call before are left out then.
    pub fn judge_open(
        &mut self,
        judged: Range<u64>,
        named: (impl IntoIterator<Item = u64>, impl IntoIterator<Item = u64>),
        start_of: impl Fn(u64) -> Option<Tick>,
    ) -> Result<(), JudgeError> {
        self.settle();
        let (settled, blocks) = (self.snapshot(), self.blocks);
        let taken = self.judge_states(judged, named, start_of);
        if taken.is_ok() {
            self.tree.settled = Some(settled);
            self.last = None;
        } else {
            self.tree = Tree::clone(&settled.tree);
        }
        self.blocks = blocks;
        taken
    }

    /// Leaves out the open items judged last.
    fn settle(&mut self) {
        if let Some(settled) = self.tree.settled.take() {
            self.tree = Tree::clone(&settled.tree);
            self.last = Some(settled);
        }
    }

    /// The blocks of `judged` nothing was judged in yet.
    fn new_blocks(&self, judged: &Range<u64>) -> usize {
        let mut n = 0;
        let mut block = judged.start >> BLOCK_SHIFT << BLOCK_SHIFT;
        loop {
            let past = block.saturating_add(u64::from(BLOCK));
            let held = self.tree.held(&(block..past));
            n += usize::from(held.is_none_or(|h| self.tree.root.count(&h, (0, self.tree.level)).judged == 0));
            if past >= judged.end {
                return n;
            }
            block = past;
        }
    }

    /// A root, or a level more above the one there is.
    fn grow(&mut self) {
        let mut node = Node::new();
        if !matches!(self.tree.root, Part::Empty) {
            self.tree.level += 1;
            if let Some(first) = node.parts.first_mut() {
                *first = core::mem::take(&mut self.tree.root);
            }
            node.sum(1 << child_shift(self.tree.level));
        }
        self.tree.root = Part::Node(Arc::new(node));
    }

    /// The result so far, for the thread that draws. It costs a few bytes: the builder copies what it changes later.
    pub fn snapshot(&mut self) -> ItemMatches {
        self.last.get_or_insert_with(|| ItemMatches { tree: Arc::new(self.tree.clone()) }).clone()
    }
}

/// `ordinals` in order, each once, all of `judged`.
fn named(judged: &Range<u64>, ordinals: impl IntoIterator<Item = u64>) -> Result<Vec<u64>, JudgeError> {
    let mut out = Vec::new();
    for o in ordinals {
        if !judged.contains(&o) {
            return Err(JudgeError::Outside);
        }
        // named twice, an ordinal is one match
        if out.last() != Some(&o) {
            out.push(o);
        }
        if out.len() as u64 > PIECE_ITEMS_MAX {
            return Err(JudgeError::PieceTooLong { items: out.len() as u64 });
        }
    }
    if !out.is_sorted() {
        out.sort_unstable();
    }
    out.dedup();
    Ok(out)
}

/// The ordinals of `sorted` in `part`.
fn slice<'a>(sorted: &'a [u64], part: &Range<u64>) -> &'a [u64] {
    let at = |o: u64| sorted.partition_point(|x| *x < o);
    sorted.get(at(part.start)..at(part.end)).unwrap_or_default()
}

/// Puts `piece` into `part`, a node at `level` starting at `base` or a block: how many blocks are new.
fn put(part: &mut Part, piece: &Piece<'_>, (base, level): (u64, u32)) -> usize {
    let Part::Node(node) = part else { return 0 };
    let node = Arc::make_mut(node);
    let mut new = 0;
    let range = &piece.judged;
    let children = child_of(range.start.max(base), level)..=child_of(range.end - 1, level);
    for i in children {
        let Some((first, within)) = within(range, (base, level, i)) else {
            continue;
        };
        let Some(child) = node.parts.get_mut(i) else { continue };
        let piece = Piece {
            matches: slice(piece.matches, &within),
            unread: slice(piece.unread, &within),
            judged: within,
        };
        if level > 0 {
            if matches!(child, Part::Empty) {
                *child = Part::Node(Arc::new(Node::new()));
            }
            new += put(child, &piece, (first, level - 1));
            continue;
        }
        if matches!(child, Part::Empty) {
            *child = Part::Block(Arc::default());
            new += 1;
        }
        if let Part::Block(b) = child {
            put_block(Arc::make_mut(b), &piece, first);
        }
    }
    node.sum(1 << child_shift(level));
    new
}

/// Puts `piece`, which lies in the block `b` starting at `base`, into it.
fn put_block(b: &mut Block, piece: &Piece<'_>, base: u64) {
    let range = in_block(base, &piece.judged);
    let mut judged = b.judged.words();
    bits::put(&mut judged, range, true);
    let mut unread = b.unread.words();
    bits::put(&mut unread, range, false);
    let mut matches = b.matches.words();
    bits::put(&mut matches, range, false);
    let local = |o: &u64| in_block(base, &(*o..*o)).0;
    piece.unread.iter().map(local).for_each(|o| bits::put_one(&mut unread, o));
    piece.matches.iter().map(local).for_each(|o| bits::put_one(&mut matches, o));
    for (m, u) in matches.iter_mut().zip(&unread) {
        *m &= !u;
    }
    *b = Block {
        judged: BlockSet::of(&judged),
        matches: BlockSet::of(&matches),
        unread: BlockSet::of(&unread),
    };
}
