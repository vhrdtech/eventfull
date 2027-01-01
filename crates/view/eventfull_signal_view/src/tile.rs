//! A tile: what a signal did over [TILE_COLUMNS] columns of the grid, as stretches in ticks.

use eventfull_signal::{ColumnsBuf, GapCause, Levels, ReadError, Repeats, SignalRead, Step};
use eventfull_time::{Tick, TickSpan};
use eventfull_view::{Text, Texts};

use crate::look::{has_unknown, look_of, marks_of};
use crate::{Look, MarkKind, ValueStyle};

/// Columns a tile holds, as a power of two.
const TILE_SHIFT: u8 = 8;
/// Columns a tile holds.
const TILE_COLUMNS: usize = 1 << TILE_SHIFT;
/// Fewest columns of a gap whose cause is asked: a shorter one has no room to show it.
const CAUSE_COLUMNS_MIN: i64 = 3;
/// Most ticks a column may hold, as a power of two: a tile stays within the clock's range.
pub(crate) const COLUMN_SHIFT_MAX: u8 = 54;

/// A stretch of a tile, up to the next one or the tile's end.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Stretch {
    pub from: i64,
    pub look: Look,
    /// The value of a bus
    pub value: Text,
}

/// A stretch of a tile that has to stay visible.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Mark {
    pub from: i64,
    pub to: i64,
    pub kind: MarkKind,
}

/// Which tile: its columns hold `2^shift` ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Place {
    pub shift: u8,
    pub index: i64,
}

impl Place {
    /// The tile that holds tick `t`.
    pub fn of(t: i64, shift: u8) -> Self {
        Self { shift, index: t >> (shift + TILE_SHIFT) }
    }

    /// Its first tick.
    pub fn from(self) -> i64 {
        self.index << (self.shift + TILE_SHIFT)
    }

    /// The tick behind its last.
    pub fn to(self) -> i64 {
        self.from().saturating_add(1 << (self.shift + TILE_SHIFT))
    }

    fn step(self) -> i64 {
        1 << self.shift
    }
}

/// The signal a tile is read of, and how its values are written.
pub(crate) struct Source<'a> {
    pub signal: &'a dyn SignalRead,
    pub style: &'a ValueStyle,
    /// The tick before which the signal had not begun
    pub begins: i64,
}

/// Room for reading tiles.
#[derive(Debug, Default)]
pub(crate) struct Room {
    bounds: Vec<Tick>,
    columns: ColumnsBuf,
}

/// What a signal did over a stretch of the grid.
#[derive(Debug)]
pub(crate) struct Tile {
    pub place: Place,
    /// How far the signal was told when the tile was read, held to the tile
    pub known_to: i64,
    /// Its first stretch goes on from the tile before
    pub is_continued: bool,
    pub stretches: Vec<Stretch>,
    pub marks: Vec<Mark>,
    pub texts: Texts,
    /// The layout that used it last
    pub used: u64,
}

impl Tile {
    pub fn new(place: Place) -> Self {
        Self {
            place,
            known_to: i64::MIN,
            is_continued: false,
            stretches: Vec::new(),
            marks: Vec::new(),
            texts: Texts::default(),
            used: 0,
        }
    }

    /// Whether the signal, now told up to `known_to`, has nothing new for it.
    pub fn is_up_to_date(&self, known_to: Tick) -> bool {
        self.known_to >= known_to.0.min(self.place.to())
    }

    /// Reads it as the tile at `place`. After an error it holds nothing.
    pub fn read(&mut self, place: Place, of: &Source<'_>, room: &mut Room) -> Result<(), ReadError> {
        self.place = place;
        self.known_to = i64::MIN;
        self.is_continued = false;
        self.stretches.clear();
        self.marks.clear();
        self.texts.clear();
        let known_to = of.signal.known_to().0;
        if place.from() >= known_to || place.to() <= of.begins {
            self.push(place.from(), Look::Nothing);
        } else if place.shift == 0 {
            self.read_changes(of)?;
        } else {
            self.read_columns(of, known_to, room)?;
        }
        self.known_to = known_to.min(place.to());
        Ok(())
    }

    /// The tick where its stretch `i` ends.
    pub fn end_of(&self, i: usize) -> i64 {
        self.stretches.get(i + 1).map_or(self.place.to(), |next| next.from)
    }

    /// From `from` on it looks like `look`; the stretch before goes on where it looks the same and is no level.
    fn push(&mut self, from: i64, look: Look) {
        self.push_value(from, look, Text::EMPTY);
    }

    fn push_value(&mut self, from: i64, look: Look, value: Text) {
        if let Some(last) = self.stretches.last_mut() {
            if last.look == look && !look.is_level() {
                return;
            }
            if last.from >= from {
                (last.look, last.value) = (look, value);
                return;
            }
        }
        self.stretches.push(Stretch { from, look, value });
    }

    /// From `from` on the signal is at `levels`.
    fn push_levels(&mut self, from: i64, levels: Levels<'_>, of: &Source<'_>) {
        let width = of.signal.info().width.get();
        let value = if width > 1 {
            self.texts.push_with(|out| of.style.write(out, levels, width))
        } else {
            Text::EMPTY
        };
        self.push_value(from, look_of(levels, width), value);
    }

    /// Not known from `from` up to `to` for `cause`: nothing is there before the signal began.
    fn push_gap(&mut self, (from, to): (i64, i64), cause: Option<GapCause>, begins: i64) {
        if from < begins {
            self.push(from, Look::Nothing);
        }
        if to > begins {
            self.push(from.max(begins), Look::Gap(cause));
        }
    }

    fn mark(&mut self, from: i64, to: i64, kind: MarkKind) {
        let same = self.marks.iter_mut().rev().take(2).find(|m| m.kind == kind && m.to >= from);
        match same {
            Some(mark) => mark.to = mark.to.max(to),
            None => self.marks.push(Mark { from, to, kind }),
        }
    }

    /// A column is a tick: every change, where it is.
    fn read_changes(&mut self, of: &Source<'_>) -> Result<(), ReadError> {
        let (from, to) = (self.place.from(), self.place.to());
        let Some(span) = TickSpan::new(Tick(from), Tick(to)) else {
            return Ok(());
        };
        let width = of.signal.info().width.get();
        let mut steps = of.signal.changes(span, Repeats::All)?;
        // the change before, and whether it said nothing certain
        let mut before = None;
        loop {
            match steps.next()? {
                Step::Start { level, .. } => {
                    if let Some(levels) = level {
                        self.push_levels(from, levels, of);
                        self.is_continued = true;
                    }
                }
                Step::Changes(changes) => {
                    for (tick, levels) in changes.iter() {
                        let is_unknown = has_unknown(levels.seen(width));
                        if let Some((_, was_unknown)) = before.replace((tick, is_unknown)).filter(|(at, _)| *at == tick) {
                            self.mark(tick, tick, if was_unknown { MarkKind::Unknown } else { MarkKind::Pulse });
                        }
                        self.is_continued &= tick != from;
                        self.push_levels(tick, levels, of);
                    }
                }
                Step::Gap { span, cause, then } => {
                    self.is_continued &= span.start().0 > from;
                    if span.start() < span.end() {
                        self.push_gap((span.start().0, span.end().0), Some(cause), of.begins);
                    }
                    if let Some(levels) = then {
                        self.push_levels(span.end().0, levels, of);
                    }
                }
                Step::Held(at) | Step::End(at) => {
                    if at.0 < to {
                        self.push(at.0, Look::Nothing);
                    }
                    return Ok(());
                }
            }
        }
    }

    /// By columns of several ticks: a level where a column has one, [Look::Mixed] where it changed more than once.
    fn read_columns(&mut self, of: &Source<'_>, known_to: i64, room: &mut Room) -> Result<(), ReadError> {
        let (place, step) = (self.place, self.place.step());
        // a column before and one behind say how the first and the last go on
        room.bounds.clear();
        let first = place.from().saturating_sub(step);
        room.bounds.push(Tick(first));
        for i in (0..).take(TILE_COLUMNS + 2) {
            room.bounds.push(Tick(place.from().saturating_add(step.saturating_mul(i))));
        }
        of.signal.columns(&room.bounds, &mut room.columns)?;
        let width = of.signal.info().width.get();
        let columns = Columns {
            buf: &room.columns,
            bounds: &room.bounds,
            known_to,
            width,
            begins: of.begins,
        };
        let mut is_level = false;
        for i in 1..=TILE_COLUMNS {
            let Some((from, to)) = columns.ticks(i) else { continue };
            if from >= known_to {
                self.push(from, Look::Nothing);
                break;
            }
            let column = columns.get(i);
            let level = columns.level(i);
            match level {
                At::Same(levels) => {
                    self.is_continued |= i == 1;
                    if !is_level {
                        self.push_levels(from, levels, of);
                    }
                    is_level = true;
                    continue;
                }
                At::Begun(levels) => {
                    self.push_gap((from, of.begins), None, of.begins);
                    self.push_levels(from.max(of.begins), levels, of);
                    is_level = true;
                    continue;
                }
                At::Edge(levels) => {
                    self.push_levels(from, levels, of);
                    is_level = true;
                    continue;
                }
                At::Mixed => self.push(from, Look::Mixed),
                At::Gap => self.push_gap((from, to), None, of.begins),
            }
            is_level = false;
            for kind in marks_of(column.seen) {
                self.mark(from, to, kind);
            }
        }
        self.ask_causes(of)
    }

    /// Says why the signal is not known in each gap of some length.
    fn ask_causes(&mut self, of: &Source<'_>) -> Result<(), ReadError> {
        let least = self.place.step().saturating_mul(CAUSE_COLUMNS_MIN);
        for i in 0..self.stretches.len() {
            let end = self.end_of(i);
            let Some(gap) = self.stretches.get_mut(i).filter(|s| s.look == Look::Gap(None) && end - s.from >= least) else {
                continue;
            };
            gap.look = Look::Gap(cause_at(of.signal, Tick(gap.from.midpoint(end)))?);
        }
        Ok(())
    }
}

/// What a column shows.
enum At<'a> {
    /// The level the column before it ended with, or the first told.
    Same(Levels<'a>),
    /// Another level from here on, between two columns that hold theirs.
    Edge(Levels<'a>),
    /// The signal begins in it, at the level it goes on with.
    Begun(Levels<'a>),
    Mixed,
    Gap,
}

/// The columns read for a tile.
struct Columns<'a> {
    buf: &'a ColumnsBuf,
    bounds: &'a [Tick],
    known_to: i64,
    width: u32,
    begins: i64,
}

impl<'a> Columns<'a> {
    fn get(&self, i: usize) -> eventfull_signal::Column {
        self.buf.columns().get(i).copied().unwrap_or_default()
    }

    /// The ticks of column `i`; None where it holds none.
    fn ticks(&self, i: usize) -> Option<(i64, i64)> {
        let (from, to) = (self.bounds.get(i)?.0, self.bounds.get(i + 1)?.0);
        (from < to).then_some((from, to))
    }

    /// The one level of column `i`; None where it has none.
    fn steady(&self, i: usize) -> Option<Levels<'a>> {
        let column = self.get(i);
        let (from, _) = self.ticks(i)?;
        if column.changed || column.gap || from >= self.known_to {
            return None;
        }
        self.buf.first(i).or_else(|| self.buf.last(i))
    }

    fn level(&self, i: usize) -> At<'a> {
        let column = self.get(i);
        if column.gap {
            // what lies before the signal's start is told as a gap of this column
            let is_begun = self.ticks(i).is_some_and(|(from, to)| from <= self.begins && self.begins < to);
            let level = if is_begun && !column.changed { self.steady(i + 1) } else { None };
            return level.map_or(At::Gap, At::Begun);
        }
        if !column.changed {
            return self.steady(i).map_or(At::Gap, At::Same);
        }
        let Some(before) = self.steady(i - 1) else { return At::Mixed };
        let is_told_behind = self.ticks(i + 1).is_some_and(|(from, _)| from < self.known_to);
        let after = if is_told_behind { self.steady(i + 1) } else { self.buf.last(i) };
        let Some(after) = after else { return At::Mixed };
        let is_edge = before != after && column.seen == before.seen(self.width).union(after.seen(self.width));
        if is_edge { At::Edge(after) } else { At::Mixed }
    }
}

/// Why `signal` is not known at `tick`; None where it is known.
pub(crate) fn cause_at(signal: &dyn SignalRead, tick: Tick) -> Result<Option<GapCause>, ReadError> {
    let Some(span) = TickSpan::new(tick, Tick(tick.0.saturating_add(1))) else {
        return Ok(None);
    };
    let mut steps = signal.changes(span, Repeats::Last)?;
    loop {
        match steps.next()? {
            Step::Gap { span, cause, .. } if span.start() < span.end() => return Ok(Some(cause)),
            Step::End(_) | Step::Held(_) => return Ok(None),
            Step::Gap { .. } | Step::Start { .. } | Step::Changes(_) => {}
        }
    }
}

/// The tick where `signal` begins: what lies before is no gap. The clock's first tick where it does not say.
pub(crate) fn begins(signal: &dyn SignalRead) -> Result<i64, ReadError> {
    let eventfull_signal::Edge::Gap(gap) = signal.next_change(Tick(i64::MIN))? else {
        return Ok(i64::MIN);
    };
    let is_before = |t: i64| Ok(cause_at(signal, Tick(t))? == Some(GapCause::NotStarted));
    // other gaps may lie right behind the signal's start
    let (mut before, mut behind) = (gap.start().0, gap.end().0);
    if before >= behind || !is_before(before)? {
        return Ok(before);
    }
    if is_before(behind.saturating_sub(1))? {
        return Ok(behind);
    }
    while before.abs_diff(behind) > 1 {
        let middle = before.midpoint(behind);
        if is_before(middle)? {
            before = middle;
        } else {
            behind = middle;
        }
    }
    Ok(behind)
}
