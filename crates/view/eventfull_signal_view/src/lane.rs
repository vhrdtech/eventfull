//! A lane of logic levels laid out: [LogicLane].

use std::ops::Range;
use std::sync::Arc;

use eventfull_signal::GapCause;
use eventfull_time::{Clock, FloatSecs, Moment, Rounding, Tick};
use eventfull_view::{Piece, Text, Texts, TimeAxis};

use crate::route::{Ground, Part};
use crate::tile::{COLUMN_SHIFT_MAX, Mark, Place, Room, Tile};
use crate::{LogicRow, LogicScratch, Look, MarkKind, SignalRoute};

/// A row of one wire is at most this thick across, in points.
pub const WIRE_ROW_MAX_PX: f64 = 14.0;
/// A row of a bus is at most this thick across, in points: its value stands in it.
const BUS_ROW_MAX_PX: f64 = 18.0;
/// Between two rows, in points.
pub const ROW_GAP_PX: f64 = 2.0;
/// A mark is at least this long, in points: one tick among millions is still seen.
pub const MARK_MIN_PX: f64 = 3.0;
/// Between a value and the ends of its band, in points.
const VALUE_PAD_PX: f64 = 4.0;
/// Fewest characters a value is cut to; where fewer fit it is left out.
const CUT_CHARS_MIN: usize = 3;

/// What a lane is laid out over.
#[derive(Debug, Clone, Copy)]
pub struct LogicView<'a> {
    /// The time axis.
    pub axis: &'a TimeAxis,
    /// Its clock.
    pub clock: &'a Clock,
    /// How thick the lane is, in points.
    pub across_px: f64,
    /// How long a character of a value is, in points.
    pub char_px: f64,
}

/// Where a row lies across its lane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicRowArea {
    /// Where it starts, in points from the lane's edge.
    pub across0: f64,
    /// Where it ends.
    pub across1: f64,
    /// Whether it is a bus.
    pub is_bus: bool,
    /// Its name, in the lane's texts.
    pub name: Text,
}

/// A stretch of a row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicPiece {
    /// The row.
    pub row: usize,
    /// Where it starts along the axis, in points.
    pub along0: f64,
    /// Where it ends.
    pub along1: f64,
    /// How it looks; never [Look::Nothing].
    pub look: Look,
    /// The value of a bus, in the lane's texts; empty where it has no room.
    pub value: Text,
}

/// A mark over a row: drawn on top of its pieces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicMark {
    /// The row.
    pub row: usize,
    /// Where it starts along the axis, in points.
    pub along0: f64,
    /// Where it ends.
    pub along1: f64,
    /// What it says.
    pub kind: MarkKind,
}

/// What the rows are at the cursor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicCursor {
    /// Where the cursor is along the axis, in points.
    pub along: f64,
}

/// Where the value of a piece is, before it is known to fit.
#[derive(Debug, Clone, Copy, Default)]
struct Held {
    place: Option<Place>,
    value: Text,
}

/// A lane of logic levels laid out over an axis. Kept and laid out again, it allocates nothing.
#[derive(Debug, Default)]
pub struct LogicLane {
    rows: Vec<LogicRowArea>,
    pieces: Vec<LogicPiece>,
    marks: Vec<LogicMark>,
    texts: Texts,
    cursor: Option<LogicCursor>,
    /// Each row's state at the cursor, in the texts; empty where it has none
    at_cursor: Vec<Text>,
    /// The values of the row being laid out
    held: Vec<Held>,
    /// The marks of the row being laid out
    marking: Vec<LogicMark>,
    /// Counts layouts
    used: u64,
    is_away: bool,
    is_failed: bool,
}

impl LogicLane {
    /// Its rows, in order.
    pub fn rows(&self) -> &[LogicRowArea] {
        &self.rows
    }

    /// The pieces of every row, in order of row and time.
    pub fn pieces(&self) -> &[LogicPiece] {
        &self.pieces
    }

    /// The marks over them.
    pub fn marks(&self) -> &[LogicMark] {
        &self.marks
    }

    /// Its texts.
    pub fn texts(&self) -> &Texts {
        &self.texts
    }

    /// The cursor, where [Self::tell_cursor] told of it since the last layout.
    pub fn cursor(&self) -> Option<LogicCursor> {
        self.cursor
    }

    /// What row `row` is at the cursor, as [Self::tell_cursor] found it: empty where its signal is not known there.
    pub fn at_cursor(&self, row: usize) -> &str {
        self.at_cursor.get(row).map_or("", |t| self.texts.get(*t))
    }

    /// Takes what each of `rows` is settled at on `tick` of the axis' clock, `along` the axis. A row is asked once for a tick.
    pub fn tell_cursor(&mut self, tick: Tick, along: f64, rows: &mut [LogicRow]) {
        self.tell_cursor_moment(Moment::at(tick), along, rows);
    }

    /// As [Self::tell_cursor], at an exact place: a row on a finer clock has its state between two ticks of the axis'.
    pub fn tell_cursor_moment(&mut self, m: Moment, along: f64, rows: &mut [LogicRow]) {
        self.at_cursor.clear();
        for row in rows {
            self.at_cursor.push(self.texts.push(row.state_at_moment(m)));
        }
        self.cursor = Some(LogicCursor { along });
    }

    /// Whether a part is still on its way from another place: laid out again later it may be there.
    pub fn is_away(&self) -> bool {
        self.is_away
    }

    /// Whether a part does not read.
    pub fn is_failed(&self) -> bool {
        self.is_failed
    }

    /// The row at `across`; the nearest where it lies between two.
    pub fn row_at(&self, across: f64) -> Option<usize> {
        let away = |r: &LogicRowArea| (r.across0 - across).max(across - r.across1).max(0.0);
        let by_distance = |a: &(usize, &LogicRowArea), b: &(usize, &LogicRowArea)| away(a.1).total_cmp(&away(b.1));
        self.rows.iter().enumerate().min_by(by_distance).map(|(i, _)| i)
    }

    /// Lays `rows` out over `view`, reading what is not kept yet.
    pub fn lay_out(&mut self, view: &LogicView<'_>, rows: &mut [LogicRow], scratch: &mut LogicScratch) {
        self.rows.clear();
        self.pieces.clear();
        self.marks.clear();
        self.texts.clear();
        self.at_cursor.clear();
        self.cursor = None;
        self.used += 1;
        (self.is_away, self.is_failed) = (false, false);
        self.place_rows(view.across_px, rows);
        scratch.ground_of = None;
        let Some(shift) = column_shift(view) else { return };
        for (i, row) in rows.iter_mut().enumerate() {
            let begun = self.pieces.len();
            self.held.clear();
            self.marking.clear();
            if let Some(route) = row.route().cloned() {
                self.lay_out_routed((i, row), view, &route, scratch);
            } else {
                for piece in view.axis.pieces() {
                    let Some(ticks) = ticks_of(view, piece) else { continue };
                    let scale = Scale { view, piece, ticks, part: None };
                    self.lay_out_ticks((i, row), (&scale, shift), false, &mut scratch.room);
                }
            }
            self.place_values((begun, row), view.char_px);
            self.join_marks();
            if let Some(e) = row.failed() {
                self.is_away |= e.is_away();
                self.is_failed |= !e.is_away();
            }
        }
    }

    fn place_rows(&mut self, across_px: f64, rows: &[LogicRow]) {
        let n = rows.len().max(1) as f64;
        let room = (across_px - ROW_GAP_PX * (n - 1.0)) / n;
        let mut across0 = 0.0;
        for row in rows {
            let is_bus = row.is_bus();
            let across1 = across0 + room.clamp(1.0, if is_bus { BUS_ROW_MAX_PX } else { WIRE_ROW_MAX_PX });
            let name = self.texts.push(row.name());
            self.rows.push(LogicRowArea { across0, across1, is_bus, name });
            across0 = across1 + ROW_GAP_PX;
        }
    }

    /// Row `i`, whose signal counts the clock of `route`: over each part of its map on that part's own line, and as not
    /// known where the map has no tick for it.
    fn lay_out_routed(
        &mut self,
        (i, row): (usize, &mut LogicRow),
        view: &LogicView<'_>,
        route: &Arc<SignalRoute>,
        scratch: &mut LogicScratch,
    ) {
        let LogicScratch { room, grounds, ground_of } = scratch;
        if !ground_of.as_ref().is_some_and(|of| Arc::ptr_eq(of, route)) {
            grounds.clear();
            for (at, piece) in view.axis.pieces().iter().enumerate() {
                route.grounds((view.axis, view.clock), piece, |g| grounds.push((at, g)));
            }
            *ground_of = Some(Arc::clone(route));
        }
        let mut before = None;
        for (at, ground) in &*grounds {
            let Some(piece) = view.axis.pieces().get(*at) else { continue };
            match ground {
                Ground::Part(part) => {
                    let goes_on = part.goes_on && before == Some(*at);
                    let scale = Scale { view, piece, ticks: part.ticks.clone(), part: Some(part) };
                    let shift = shift_of(view.axis.s_per_px() / part.per_tick.get());
                    let is_told = self.lay_out_ticks((i, row), (&scale, shift), goes_on, room);
                    before = is_told.then_some(*at);
                }
                Ground::Hole(hole) => {
                    before = None;
                    if row.told().is_some_and(|told| hole.is_within(&told)) {
                        let along = |s| piece.along(s).clamp(piece.along0, piece.along1);
                        let (along0, along1) = (along(hole.span.0), along(hole.span.1));
                        let look = Look::Gap(Some(GapCause::NotMapped));
                        self.pieces.push(LogicPiece { row: i, along0, along1, look, value: Text::EMPTY });
                        self.held.push(Held::default());
                    }
                }
            }
        }
    }

    /// Row `i` over the ticks of `scale`, `is_joined` where they go on from those laid out before; true where its last
    /// ones were read.
    fn lay_out_ticks(
        &mut self,
        (i, row): (usize, &mut LogicRow),
        (scale, shift): (&Scale<'_>, u8),
        mut is_joined: bool,
        room: &mut Room,
    ) -> bool {
        let (mut place, last) = (Place::of(scale.ticks.start, shift), Place::of(scale.ticks.end - 1, shift));
        while place.index <= last.index {
            match row.tile(place, self.used, room) {
                Some(tile) => {
                    self.lay_out_tile(i, tile, scale, is_joined);
                    is_joined = true;
                }
                None => is_joined = false,
            }
            place.index += 1;
        }
        is_joined
    }

    fn lay_out_tile(&mut self, row: usize, tile: &Tile, scale: &Scale<'_>, is_joined: bool) {
        let begun = tile.stretches.partition_point(|s| s.from <= scale.ticks.start).saturating_sub(1);
        for (k, stretch) in tile.stretches.iter().enumerate().skip(begun) {
            if stretch.from >= scale.ticks.end {
                break;
            }
            let Some((along0, along1)) = scale.along(stretch.from, tile.end_of(k)) else {
                continue;
            };
            let look = stretch.look;
            if look == Look::Nothing {
                continue;
            }
            let held = Held { place: Some(tile.place), value: stretch.value };
            // a stretch that goes on from the tile before, or from the part of a map before, is one piece with it
            let is_begun = stretch.from < scale.ticks.start;
            let goes_on = is_joined && (is_begun || (k == 0 && (tile.is_continued || !look.is_level())));
            if goes_on
                && let Some(before) = self.pieces.last_mut()
                && before.row == row
                && before.look == look
                && before.along1 >= along0
            {
                before.along1 = along1;
                if let Some(h) = self.held.last_mut().filter(|h| h.value.is_empty()) {
                    *h = held;
                }
            } else {
                self.pieces.push(LogicPiece { row, along0, along1, look, value: Text::EMPTY });
                self.held.push(held);
            }
        }
        for Mark { from, to, kind } in &tile.marks {
            if *to >= scale.ticks.start
                && *from < scale.ticks.end
                && let Some((along0, along1)) = scale.along(*from, *to)
            {
                self.marking.push(LogicMark { row, along0, along1, kind: *kind });
            }
        }
    }

    /// Puts the values of the pieces from `begun` on into the texts where they fit, and marks over narrow pieces.
    fn place_values(&mut self, (begun, row): (usize, &LogicRow), char_px: f64) {
        for (piece, held) in self.pieces.iter_mut().skip(begun).zip(&self.held) {
            let len = piece.along1 - piece.along0;
            if let Some(kind) = piece.look.mark().filter(|_| len < MARK_MIN_PX) {
                let LogicPiece { row, along0, along1, .. } = *piece;
                self.marking.push(LogicMark { row, along0, along1, kind });
            }
            let fit = (len - 2.0 * VALUE_PAD_PX) / char_px;
            if held.value.is_empty() || fit < 1.0 {
                continue;
            }
            let Some(tile) = held.place.and_then(|p| row.kept(p)) else {
                continue;
            };
            let value = tile.texts.get(held.value);
            let fit = fit as usize;
            if value.chars().count() <= fit {
                piece.value = self.texts.push(value);
            } else if fit > CUT_CHARS_MIN {
                let cut = value.char_indices().nth(fit - 1).map_or(value.len(), |(at, _)| at);
                let kept = value.get(..cut).unwrap_or_default();
                piece.value = self.texts.push_fmt(format_args!("{kept}…"));
            }
        }
    }

    /// The marks of a row at least [MARK_MIN_PX] long, those of one kind that touch as one.
    fn join_marks(&mut self) {
        for mark in &mut self.marking {
            let short = (MARK_MIN_PX - (mark.along1 - mark.along0)).max(0.0) / 2.0;
            (mark.along0, mark.along1) = (mark.along0 - short, mark.along1 + short);
        }
        self.marking.sort_unstable_by(|a, b| a.kind.cmp(&b.kind).then(a.along0.total_cmp(&b.along0)));
        let begun = self.marks.len();
        for mark in &self.marking {
            let touched = self.marks.iter_mut().skip(begun).next_back();
            match touched.filter(|m| m.kind == mark.kind && m.along1 >= mark.along0) {
                Some(before) => before.along1 = before.along1.max(mark.along1),
                None => self.marks.push(*mark),
            }
        }
    }
}

/// The ticks a stretch of the axis shows, at least one.
pub(crate) fn ticks_of(view: &LogicView<'_>, piece: &Piece) -> Option<Range<i64>> {
    let at = |offset: FloatSecs, r, past| {
        let tick = view.axis.anchor().tick_at(view.clock, offset, r);
        tick.map_or(past, |t: Tick| t.0)
    };
    let (start, end) = (at(piece.t0, Rounding::Floor, i64::MIN), at(piece.t1, Rounding::Ceil, i64::MAX));
    (start < end).then_some(start..end)
}

/// How many ticks a column holds, as a power of two: the most that are at most a point long. None for a clock without a
/// rate.
pub(crate) fn column_shift(view: &LogicView<'_>) -> Option<u8> {
    let (num, den) = view.clock.ticks_per_second()?.parts();
    Some(shift_of(view.axis.s_per_px() * num as f64 / den as f64))
}

/// As [column_shift], for a clock of `ticks` in a point.
pub(crate) fn shift_of(ticks: f64) -> u8 {
    (ticks.max(1.0).log2().floor().min(f64::from(COLUMN_SHIFT_MAX))) as u8
}

/// Ticks to points over a stretch of the axis.
pub(crate) struct Scale<'a> {
    pub view: &'a LogicView<'a>,
    pub piece: &'a Piece,
    /// The ticks it shows
    pub ticks: Range<i64>,
    /// The line they lie on where they count another clock than the axis'
    pub part: Option<&'a Part>,
}

impl Scale<'_> {
    /// Where ticks `from` to `to` lie, held to the stretch.
    pub fn along(&self, from: i64, to: i64) -> Option<(f64, f64)> {
        let at = |t: i64| {
            let offset = match self.part {
                Some(part) => part.offset(t),
                None => self.view.axis.offset_of(self.view.clock, Tick(t))?,
            };
            Some(self.piece.along(offset).clamp(self.piece.along0, self.piece.along1))
        };
        Some((at(from.max(self.ticks.start))?, at(to.min(self.ticks.end))?))
    }
}
