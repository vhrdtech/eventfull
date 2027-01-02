//! What a keep rule lets go of a track, piece by piece (CORE-277): the arithmetic of its window, of what kept stretches may
//! hold and of a batch, without the project's locks or entries.
//!
//! A piece is past the window when each rule over it lets it go: the items after it fill the window's bytes, or its newest item
//! is older than the window's age, counted back from the track's newest item. So an idle track loses nothing.
//!
//! A piece past the window that a judge ([super::judges]) has not passed waits for it, unless a kept stretch has it. At more than
//! [KeepRule::wait_max](eventfull_core::KeepRule::wait_max) of such bytes the oldest go unjudged, or the run stops recording,
//! as the rule in force says.
//!
//! Of the pieces past the window those go that no kept stretch touches, wherever they lie. The others stay, up to
//! [KeepRule::kept_max](eventfull_core::KeepRule::kept_max): past it the newest or the oldest of them go, as the rule in
//! force says. That is decided by pieces, so a stretch at the edge may be kept in part. A stretch let go holds its pieces
//! for one more window.
//!
//! Due pieces go in batches ([Keeping::batch]): once there are [DROP_BATCH_PIECES] of them, once one more could pass a quarter
//! of the window's bytes, or [DROP_BATCH_TIME] after the first came due. So a track holds at most its window, what is kept, the
//! piece partly in the window, what waits for a judge, one batch, the piece being written and the open chunk.

use std::collections::{BTreeMap, VecDeque};

use eventfull_core::{DROP_BATCH_PIECES, DROP_BATCH_TIME, FactRef, KeepOnDisk, KeepRule, KeepWindow, OnHungJudge, OnKeptFull, RuleSince};
use eventfull_time::{Clock, Tick, TickSpan};
use exact_units::{Bytes, Rounding};

use super::judges::Judges;
use super::keep_apply::dropped_span;
use super::own_chains::{Items, OwnPiece, join_span};

/// Least and most bytes a piece of a track with a rule is cut at, past its definitions: 1/32 of its window between them.
pub(crate) const KEPT_PIECE_BYTES_MIN: u64 = 1 << 20;
pub(crate) const KEPT_PIECE_BYTES_MAX: u64 = 4 << 20;
/// The most bytes of a piece that is a file: a window of hundreds of GiB is some thousand files, not a hundred thousand.
pub(crate) const FILE_PIECE_BYTES_MAX: u64 = 64 << 20;
/// Pieces a window is cut into, within those bytes.
const PIECES_OF_WINDOW: u64 = 32;
/// A batch holds at most this part of a window's bytes, but one piece at least.
const BATCH_OF_WINDOW: u64 = 4;

/// Kept spans after which [Keeping::keep] asks for all of them anew, so that those whose data is gone are forgotten.
const SPANS_MAX: usize = 4096;

/// The rules of one track as its writer applies them.
#[derive(Debug, Default)]
pub(crate) struct Keeping {
    clock: Option<Clock>,
    /// The track's pieces are files
    in_files: bool,
    /// As the run's state has them ([KeepState::rules](eventfull_core::KeepState::rules))
    rules: Vec<RuleSince>,
    /// The first piece written under each rule: a number alone does not tell whether one without an item was before it
    from_piece: BTreeMap<FactRef, u64>,
    /// The ticks kept stretches hold, in order and apart
    held: Vec<TickSpan>,
    /// How many of them [Self::keep] may add up before they are asked for anew
    held_max: usize,
    /// The ticks of stretches let go less than a window ago
    let_go: Vec<LetGo>,
    /// The wall time at which the oldest piece due was seen so
    due_since: Option<Tick>,
    settled: Settled,
    /// Bytes past the window that wait for a judge, those that go unjudged next among them
    waiting: u64,
}

/// Ticks that a stretch held until the track had `written` bytes and `newest` as its newest start.
#[derive(Debug, Clone, Copy)]
struct LetGo {
    span: TickSpan,
    at: Reached,
}

/// How far a track is written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Reached {
    /// Bytes of all its pieces ever
    pub written: u64,
    /// Its newest start; none before its first item
    pub newest: Option<i64>,
}

/// The oldest pieces that stay until a rule or a stretch changes: a write does not look at them again.
#[derive(Debug, Clone, Copy, Default)]
struct Settled {
    /// Those before this one
    seq: u64,
    bytes: u64,
    /// Of [Self::bytes], those that count as kept
    kept: u64,
}

/// Why a piece goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Why {
    PastWindow,
    /// What is kept holds all it may, and stays
    KeptFull,
    /// It was kept, and newer pieces take its place
    LetGo,
    /// More waits for a judge than may
    Unjudged,
}

/// How much of a track waits for a judge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Waits {
    pub bytes: u64,
    /// Of the rule in force
    pub max: u64,
    /// More waits than may, and the rule says to stop the run then
    pub stops: bool,
}

/// A piece to go, by which rule and why.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Goes<'a> {
    pub piece: &'a OwnPiece,
    pub rule: &'a RuleSince,
    pub why: Why,
}

/// What a track holds that the window of its rule in force does not.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Past {
    /// Bytes of pieces that kept stretches hold
    pub kept: u64,
    /// The ticks of the oldest of them
    pub oldest: Option<TickSpan>,
    /// Bytes that no rule covers
    pub without_rule: u64,
    /// Bytes of pieces that wait for a judge
    pub waiting: u64,
}

/// The pieces of a track and how far it is written.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Held<'a> {
    pub pieces: &'a VecDeque<OwnPiece>,
    /// Bytes of [Self::pieces]
    pub bytes: u64,
    pub reached: Reached,
    pub judges: &'a Judges,
}

/// The ticks that the items of `piece` lie in, up to the piece after it; None for one without an item.
fn ticks_of(piece: &OwnPiece) -> Option<TickSpan> {
    Some(dropped_span(piece.items?, piece.bytes, piece.next_start)?.span)
}

impl Keeping {
    pub(crate) fn new(clock: Option<Clock>, in_files: bool) -> Self {
        Self { clock, in_files, ..Self::default() }
    }

    /// The track's rules are `rules` and its kept stretches hold `held`, in order and apart, from now on; the next piece is
    /// `next_piece`, and the track is written up to `reached`. Whether another rule is in force.
    pub(crate) fn set(&mut self, rules: &[RuleSince], held: Vec<TickSpan>, next_piece: u64, reached: Reached) -> bool {
        let in_force = |rules: &[RuleSince]| rules.last().map(|r| r.by);
        let changed = in_force(&self.rules) != in_force(rules);
        self.rules = rules.to_vec();
        self.from_piece.retain(|by, _| rules.iter().any(|r| r.by == *by));
        for r in rules.iter().filter(|r| r.next.is_some()) {
            // its writer cut a piece just before it said so
            self.from_piece.entry(r.by).or_insert(next_piece);
        }
        let covered = |s: &TickSpan| held.iter().any(|h| h.start() <= s.start() && s.end() <= h.end());
        let gone = self.held.iter().filter(|s| !covered(s));
        self.let_go.extend(gone.map(|span| LetGo { span: *span, at: reached }));
        if rules.is_empty() {
            self.let_go.clear();
        }
        self.held_max = SPANS_MAX.max(held.len() * 2);
        self.held = held;
        self.settled = Settled::default();
        changed
    }

    /// Stretches over `spans` were let go before the track, written up to `reached` by now, was taken up again.
    pub(crate) fn let_go_before(&mut self, spans: impl Iterator<Item = TickSpan>, reached: Reached) {
        self.let_go.extend(spans.map(|span| LetGo { span, at: reached }));
        self.settled = Settled::default();
    }

    /// A stretch keeps the ticks `span` too. False once every span is to be given anew ([Self::set]).
    pub(crate) fn keep(&mut self, span: TickSpan) -> bool {
        join_span(&mut self.held, span);
        self.settled = Settled::default();
        self.held.len() <= self.held_max.max(SPANS_MAX)
    }

    /// Pieces went, by a batch or the project's bound.
    pub(crate) fn went(&mut self) {
        self.settled = Settled::default();
    }

    /// The batch went, or its entry was refused: the next one is timed anew.
    pub(crate) fn batch_done(&mut self) {
        self.due_since = None;
    }

    /// Bytes and ticks a piece is cut at: a part of the window of the rule in force, `piece_bytes` where it has no bytes or
    /// there is no rule.
    pub(crate) fn piece_max(&self, piece_bytes: u64) -> (u64, i64) {
        let Some(rule) = self.rules.last() else {
            return (piece_bytes, i64::MAX);
        };
        let holds_in_memory = self.holds_in_memory();
        let max = if self.in_files && !holds_in_memory {
            FILE_PIECE_BYTES_MAX
        } else {
            KEPT_PIECE_BYTES_MAX
        };
        let piece_bytes = if holds_in_memory { piece_bytes.min(max) } else { piece_bytes };
        let of_window = |b: u64| (b / PIECES_OF_WINDOW).clamp(KEPT_PIECE_BYTES_MIN, max);
        let window = rule.rule.window;
        let bytes = window.bytes.map_or(piece_bytes, |b| of_window(b.get()));
        (bytes, self.age_ticks(&window).unwrap_or(i64::MAX))
    }

    /// The age of `window` in the track's ticks, rounded up; None without one, and on a clock that counts no time.
    pub(crate) fn age_ticks(&self, window: &KeepWindow) -> Option<i64> {
        let age = window.age?;
        let seconds = exact_units::Exact::checked_new(i128::from(age.get()), 1_000_000_000)?;
        // an age past the ticks there are lets nothing go
        Some(self.clock.as_ref()?.ticks_in(seconds, Rounding::Ceil)?.0.max(1))
    }

    /// The rules `piece` of `items` is under ([KeepState::rules_over](eventfull_core::KeepState::rules_over)); one without an item
    /// that was written before a rule is not under it, though the rule starts at its number.
    fn over(&self, piece: &OwnPiece, items: Items) -> &[RuleSince] {
        let was_before = |r: &RuleSince, n: u64| {
            n == items.first && items.first == items.end && self.from_piece.get(&r.by).is_some_and(|from| piece.seq < *from)
        };
        let from = self.rules.iter().rposition(|r| r.next.is_some_and(|n| n <= items.first && !was_before(r, n)));
        from.and_then(|i| self.rules.get(i..)).unwrap_or_default()
    }

    /// Whether the window of `rule` lets go of a piece of `items`, `after` bytes being held after it.
    fn lets_go(&self, rule: &RuleSince, items: Items, after: u64, newest: i64) -> bool {
        let window = &rule.rule.window;
        let by_bytes = window.bytes.is_some_and(|b| after >= b.get());
        by_bytes || self.age_ticks(window).is_some_and(|age| newest.saturating_sub(items.starts.1) > age)
    }

    /// The rule a piece goes by, given the bytes held after it and the track's newest start: the one that keeps the most of
    /// those over it, so neighbours go by one rule. None where a rule keeps it.
    fn goes(&self, piece: &OwnPiece, after: u64, newest: i64) -> Option<&RuleSince> {
        let items = piece.items?;
        let over = self.over(piece, items);
        if over.is_empty() || !over.iter().all(|r| self.lets_go(r, items, after, newest)) {
            return None;
        }
        let most = |r: &&RuleSince| {
            let w = r.rule.window;
            (w.bytes.map_or(u64::MAX, Bytes::get), w.age.map_or(u64::MAX, exact_units::Nanos::get))
        };
        over.iter().max_by_key(most)
    }

    /// Whether a stretch let go at `at` holds its ticks no more, the track being written up to `now`: one window of the rule in
    /// force passed since.
    fn is_over(&self, at: Reached, now: Reached) -> bool {
        let Some(rule) = self.rules.last() else { return false };
        let window = &rule.rule.window;
        let by_bytes = window.bytes.is_some_and(|b| now.written.saturating_sub(at.written) >= b.get());
        let passed = now.newest.zip(at.newest).map_or(0, |(now, at)| now.saturating_sub(at));
        by_bytes || self.age_ticks(window).is_some_and(|age| passed > age)
    }

    /// Whether a stretch kept, or let go less than a window ago, touches `piece`.
    fn is_kept(&self, piece: &OwnPiece) -> bool {
        let Some(span) = ticks_of(piece) else { return false };
        self.is_held(span) || self.let_go.iter().any(|l| l.span.overlaps(span))
    }

    /// Whether a stretch kept now names some of `piece`: it is written before the others at a close.
    pub(crate) fn is_named(&self, piece: &OwnPiece) -> bool {
        ticks_of(piece).is_some_and(|s| self.is_held(s))
    }

    /// Whether a stretch kept now touches `span`.
    fn is_held(&self, span: TickSpan) -> bool {
        let next = self.held.get(self.held.partition_point(|h| h.end() <= span.start() && !h.is_instant()));
        next.is_some_and(|h| h.overlaps(span))
    }

    /// Whether the rule in force holds the window in memory, and has only what is kept in the track's folder.
    pub(crate) fn holds_in_memory(&self) -> bool {
        self.in_files && self.rules.last().is_some_and(|r| r.rule.disk == KeepOnDisk::KeptWhileRecording)
    }

    /// Whether `piece`, finished, is to be a file now: no piece is made in memory any more, a stretch kept touches it, or no rule
    /// covers it.
    pub(crate) fn is_for_disk(&self, piece: &OwnPiece) -> bool {
        let is_bare = |items| self.over(piece, items).is_empty();
        !self.holds_in_memory() || piece.items.is_some_and(is_bare) || self.is_named(piece)
    }

    /// Whether a judge has not passed `piece` yet.
    fn waits(piece: &OwnPiece, judges: &Judges) -> bool {
        let span = piece.items.and_then(|i| dropped_span(i, piece.bytes, piece.next_start)).map(|s| s.span);
        span.is_some_and(|s| !judges.have_passed(s.end()))
    }

    /// The pieces to go, oldest first. The one being written is never among them.
    fn due<'a>(&mut self, held: &Held<'a>, newest: i64) -> Vec<(&'a OwnPiece, FactRef, Why)> {
        let now = held.reached;
        self.waiting = 0;
        let over: Vec<bool> = self.let_go.iter().map(|l| self.is_over(l.at, now)).collect();
        if over.contains(&true) {
            let mut over = over.into_iter();
            self.let_go.retain(|_| !over.next().unwrap_or(false));
            self.settled = Settled::default();
        }
        let Some(in_force) = self.rules.last().cloned() else {
            return Vec::new();
        };
        let kept_max = in_force.rule.kept_max.get();
        let keep_newest = in_force.rule.full == OnKeptFull::KeepNewest;
        let mut settled = self.settled;
        let mut is_settled = self.let_go.is_empty();
        let (mut after, mut kept) = (held.bytes.saturating_sub(settled.bytes), settled.kept);
        let (mut due, mut kept_pieces, mut waiting) = (Vec::new(), Vec::new(), Vec::new());
        let from = held.pieces.partition_point(|p| p.seq < settled.seq);
        for p in held.pieces.iter().skip(from).take_while(|p| p.finished.is_some()) {
            after = after.saturating_sub(p.bytes);
            if p.items.is_some_and(|items| !self.lets_go(&in_force, items, after, newest)) {
                // what is newer is in the window too
                break;
            }
            let by = self.goes(p, after, newest).map(|r| r.by);
            // one that an older, looser rule holds goes later
            let mut stays = by.is_none() && p.items.is_none_or(|items| self.over(p, items).is_empty());
            if let Some(by) = by {
                if !self.is_kept(p) {
                    if Self::waits(p, held.judges) {
                        self.waiting += p.bytes;
                        waiting.push(p);
                    } else {
                        due.push((p, by, Why::PastWindow));
                    }
                } else if kept + p.bytes > kept_max && !keep_newest {
                    due.push((p, in_force.by, Why::KeptFull));
                } else {
                    kept += p.bytes;
                    kept_pieces.push(p);
                    stays = true;
                }
            }
            is_settled &= stays;
            if is_settled {
                settled = Settled { seq: p.last + 1, bytes: settled.bytes + p.bytes, kept };
            }
        }
        if kept > kept_max && self.settled.seq > 0 {
            // the oldest kept are among those not looked at
            self.settled = Settled::default();
            return self.due(held, newest);
        }
        for p in kept_pieces {
            if kept <= kept_max {
                break;
            }
            kept -= p.bytes;
            due.push((p, in_force.by, Why::LetGo));
            settled = Settled::default();
        }
        let mut left = self.waiting;
        let drops = in_force.rule.hung == OnHungJudge::DropAndTell;
        for p in waiting.into_iter().filter(|_| drops) {
            if left <= in_force.rule.wait_max.get() {
                break;
            }
            left -= p.bytes;
            due.push((p, in_force.by, Why::Unjudged));
        }
        due.sort_by_key(|(p, ..)| p.seq);
        self.settled = settled;
        due
    }

    /// The pieces to go now, the wall time being `now`, oldest first; none before a batch is full or old enough.
    pub(crate) fn batch<'a>(&'a mut self, held: &Held<'a>, now: Tick) -> Vec<Goes<'a>> {
        // most tracks have no rule, and a chunk asks here each time
        let Some(newest) = held.reached.newest.filter(|_| !self.rules.is_empty()) else {
            self.waiting = 0;
            return Vec::new();
        };
        let mut due = self.due(held, newest);
        let full = self.cut_to_batch(&mut due);
        if due.is_empty() {
            self.due_since = None;
            return Vec::new();
        }
        // a wall clock set back starts the wait again
        let since = self.due_since.filter(|s| *s <= now).unwrap_or(now);
        self.due_since = Some(since);
        let waited = u64::try_from(now.0.saturating_sub(since.0)).unwrap_or(0);
        if !full && waited < DROP_BATCH_TIME.get() {
            return Vec::new();
        }
        let this = &*self;
        let rule = |by: FactRef| this.rules.iter().find(|r| r.by == by);
        due.into_iter().filter_map(|(piece, by, why)| Some(Goes { piece, rule: rule(by)?, why })).collect()
    }

    /// Leave of `due` as many of the oldest as one batch takes; whether that batch is full.
    fn cut_to_batch(&self, due: &mut Vec<(&OwnPiece, FactRef, Why)>) -> bool {
        let window = self.rules.last().and_then(|r| r.rule.window.bytes);
        let max = window.map_or(u64::MAX, |b| b.get() / BATCH_OF_WINDOW);
        let (mut count, mut bytes, mut largest) = (0, 0, 0);
        for (p, ..) in due.iter() {
            if count > 0 && bytes + p.bytes > max {
                break;
            }
            count += 1;
            bytes += p.bytes;
            largest = largest.max(p.bytes);
            if count >= DROP_BATCH_PIECES {
                break;
            }
        }
        let more = count < due.len();
        due.truncate(count);
        // one more could pass the part of the window
        more || count >= DROP_BATCH_PIECES || (count > 0 && bytes + largest > max)
    }

    /// How much waits for a judge, as of the last look at what is due; None without a rule.
    pub(crate) fn waits_now(&self) -> Option<Waits> {
        let rule = self.in_force()?;
        let (bytes, max) = (self.waiting, rule.wait_max.get());
        Some(Waits {
            bytes,
            max,
            stops: rule.hung == OnHungJudge::StopRecording && bytes > max,
        })
    }

    /// What is held past the window of the rule in force; none without a rule.
    pub(crate) fn past(&self, held: &Held<'_>) -> Option<Past> {
        let (rule, newest) = (self.rules.last()?, held.reached.newest?);
        let (mut after, mut past) = (held.bytes, Past::default());
        for p in held.pieces.iter().take_while(|p| p.finished.is_some()) {
            after = after.saturating_sub(p.bytes);
            let Some(items) = p.items else { continue };
            if self.over(p, items).is_empty() {
                past.without_rule += if self.lets_go(rule, items, after, newest) { p.bytes } else { 0 };
            } else if self.goes(p, after, newest).is_none() {
                // a rule keeps it
            } else if self.is_kept(p) {
                past.kept += p.bytes;
                past.oldest = past.oldest.or_else(|| Some(dropped_span(items, p.bytes, p.next_start)?.span));
            } else if Self::waits(p, held.judges) {
                past.waiting += p.bytes;
            }
        }
        Some(past)
    }

    /// The rule in force.
    pub(crate) fn in_force(&self) -> Option<KeepRule> {
        self.rules.last().map(|r| r.rule.clone())
    }

    /// Whether a rule covers items: its writer said from which on.
    pub(crate) fn covers_any(&self) -> bool {
        self.rules.iter().any(|r| r.next.is_some())
    }

    /// Whether no rule covers the oldest items of `pieces`; None for pieces without an item.
    pub(crate) fn starts_without_rule(&self, pieces: &VecDeque<OwnPiece>) -> Option<bool> {
        let (piece, items) = pieces.iter().find_map(|p| Some((p, p.items?)))?;
        Some(self.over(piece, items).is_empty())
    }
}
