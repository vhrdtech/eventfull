//! Labels by fitting (TL-43): each glyph's longest text that fits clear of the lane's edges, the next glyph and the
//! labels placed before it; error labels first, and an error that finds no room still shows its shortest label on
//! a backing.

use std::fmt;

use crate::axis::Orientation;
use crate::digits::Grouped;
use crate::texts::{Text, TextList, Texts};

use super::merge;
use super::{
    COUNT_INSIDE_KEEP_PX, Checked, EDGE_PAD_PX, EventLaneInput, Glyph, LABEL_GAP_PX, LABEL_REACH_PX, Label, LabelKind, Mark, Severity,
};

/// A count of 1000 or more in thousands or millions: "23k", "~2.3k"; `~` when rounded.
struct Compact(u64);

impl Compact {
    /// `n` written short; None under 1000.
    fn of(n: u64) -> Option<Self> {
        (n >= 1000).then_some(Self(n))
    }
}

impl fmt::Display for Compact {
    #[expect(clippy::cast_precision_loss, reason = "a short count, marked ~ when rounded")]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.0;
        let (unit, suffix) = if n < 1_000_000 { (1e3, "k") } else { (1e6, "M") };
        let v = n as f64 / unit;
        let (back, places) = if v >= 10.0 {
            (v.round(), 0)
        } else {
            ((v * 10.0).round() / 10.0, 1)
        };
        let rounded = (back * unit - n as f64).abs() > 0.5;
        write!(f, "{}{back:.places$}{suffix}", if rounded { "~" } else { "" })
    }
}

/// Names joined by ", ".
#[derive(Clone)]
struct Joined<I>(I);

impl<'k, I: Iterator<Item = &'k str> + Clone> fmt::Display for Joined<I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, k) in self.0.clone().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            f.write_str(k)?;
        }
        Ok(())
    }
}

/// Lists a group's count texts in `out`, each ending in `tail`: "×23 430", "23 430", "~23k".
fn count_variants(count: u64, tail: &str, out: &mut Texts) {
    let g = Grouped(count);
    out.list_fmt(format_args!("×{g}{tail}"));
    out.list_fmt(format_args!("{g}{tail}"));
    if let Some(c) = Compact::of(count) {
        out.list_fmt(format_args!("{c}{tail}"));
    }
}

/// Lists a group's count texts in `out`, longest first: "×23 430", "23 430", "~23k".
pub fn count_texts(count: u64, out: &mut Texts) {
    count_variants(count, "", out);
}

/// Lists a group's count texts in `out`, longest first: the count of the whole group wherever the window cuts it.
///
/// Marked "flags unread" when some of its items' flags are unknown ("×4 096 · flags unread", "×4 096 ?", ..., "?"),
/// "unchecked" when some of its chunks were counted with no read checking them ("×4 096 · unchecked", ..., "?").
pub fn group_texts(count: u64, checked: Checked, out: &mut Texts) {
    let why = match checked {
        Checked::Read => return count_texts(count, out),
        Checked::Unchecked => "unchecked",
        Checked::FlagsUnread => "flags unread",
    };
    out.list_fmt(format_args!("×{} \u{b7} {why}", Grouped(count)));
    count_variants(count, " ?", out);
    out.list_str("?");
}

/// Lists an error mark's texts in `out`, longest first, from the names of the error bits in its flags.
///
/// Where its items were read (`exact`), with their count: "3 errors · CRC, form", "3 errors", "3 err", "3". Else the
/// kinds without a number: "CRC, form", "2 kinds", "!"; "errors", "err", "!" when no bit has a name.
pub fn error_texts<'k, K>(count: u64, exact: bool, kinds: K, out: &mut Texts)
where
    K: IntoIterator<Item = &'k str>,
    K::IntoIter: Clone,
{
    let names = Joined(kinds.into_iter());
    let n = names.0.clone().count();
    if exact {
        let g = Grouped(count);
        if n > 0 {
            out.list_fmt(format_args!("{g} errors \u{b7} {names}"));
        }
        out.list_fmt(format_args!("{g} errors"));
        out.list_fmt(format_args!("{g} err"));
        out.list_fmt(format_args!("{g}"));
        return;
    }
    match n {
        0 => {
            out.list_str("errors");
            out.list_str("err");
        }
        1 => out.list_fmt(format_args!("{names}")),
        k => {
            out.list_fmt(format_args!("{names}"));
            out.list_fmt(format_args!("{k} kinds"));
        }
    }
    out.list_str("!");
}

/// A label's box: along, then across.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Bx {
    a0: f64,
    a1: f64,
    c0: f64,
    c1: f64,
}

/// Where a label goes by its glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spot {
    /// Inside the glyph: a span's bar, a group with room to spare.
    Inside,
    /// After the glyph along the axis, or beside an instant across it with time running down.
    After,
}

/// The lane's room.
struct Room<'a> {
    o: Orientation,
    len: f64,
    across: f64,
    band: (f64, f64),
    line: f64,
    width: &'a dyn Fn(&str) -> f64,
}

impl Room<'_> {
    fn mid(&self) -> f64 {
        f64::midpoint(self.band.0, self.band.1)
    }

    /// The box of a text `w` points wide starting at `a` along, centred across the band with time across, from `c`
    /// across with time down.
    fn at(&self, w: f64, a: f64, c: f64) -> Bx {
        match self.o {
            Orientation::Horizontal => Bx {
                a0: a,
                a1: a + w,
                c0: self.mid() - self.line / 2.0,
                c1: self.mid() + self.line / 2.0,
            },
            Orientation::Vertical => Bx { a0: a, a1: a + self.line, c0: c, c1: c + w },
        }
    }

    /// Clear of the lane's edges across. Along, a label is anchored to its whole glyph and cut by the lane's ends as
    /// the glyph is, so what it says never depends on where the window starts.
    fn clear(&self, b: &Bx) -> bool {
        b.c0 >= EDGE_PAD_PX && b.c1 <= self.across - EDGE_PAD_PX
    }

    /// The box of a text `text` points wide for mark `m` at `spot`, held inside the glyph where it goes inside; `None`
    /// where it cannot go.
    fn place(&self, m: &Mark, text: f64, spot: Spot) -> Option<Bx> {
        let v = self.o == Orientation::Vertical;
        let (b0, b1) = self.band;
        let (r0, r1) = m.reach;
        let b = match (&m.glyph, spot) {
            (Glyph::Instant { .. }, Spot::Inside) => return None,
            (Glyph::Instant { half_px }, Spot::After) if v => {
                let mid = f64::midpoint(r0, r1);
                self.at(text, mid - self.line / 2.0, self.mid() + half_px + LABEL_GAP_PX)
            }
            (Glyph::Span, Spot::Inside) => {
                let b = self.at(text, r0 + LABEL_GAP_PX, b0 + LABEL_GAP_PX);
                let fits = b.a1 <= r1 - LABEL_GAP_PX && (!v || b.c1 <= b1 - LABEL_GAP_PX);
                return fits.then_some(b);
            }
            (Glyph::Group(_), Spot::Inside) => {
                let mut b = self.at(text, r0 + LABEL_GAP_PX, b0 + LABEL_GAP_PX);
                if !v {
                    b.c0 = b0 + 1.0;
                    b.c1 = b.c0 + self.line;
                }
                let fits = b.a1 <= r1 - COUNT_INSIDE_KEEP_PX && (!v || b.c1 <= b1 - LABEL_GAP_PX);
                return fits.then_some(b);
            }
            (_, Spot::After) => self.at(text, r1 + LABEL_GAP_PX, b0),
        };
        Some(b)
    }
}

/// Glyph extents of one pass in along order, whole past the lane's edges, for "is anything drawn here"; `next` is
/// where what follows the marks read starts (the next cell's first item), infinity when nothing does.
struct Obstacles<'m> {
    marks: &'m [Mark],
    /// The furthest end along of the marks before each index.
    reach: &'m [f64],
    next: f64,
}

impl<'m> Obstacles<'m> {
    /// The obstacles of `marks`, their reach written into `reach`.
    fn new(marks: &'m [Mark], next: f64, reach: &'m mut Vec<f64>) -> Self {
        reach.clear();
        let mut r = f64::NEG_INFINITY;
        reach.push(r);
        for m in marks {
            r = r.max(m.reach.1);
            reach.push(r);
        }
        let reach: &'m Vec<f64> = reach;
        Obstacles { marks, reach: reach.as_slice(), next }
    }

    /// Whether a mark other than `own` (an index into this pass) lies within `a0..a1 + LABEL_GAP_PX / 2`.
    fn hit(&self, a0: f64, a1: f64, own: Option<usize>) -> bool {
        let end = a1 + LABEL_GAP_PX / 2.0;
        if end > self.next {
            return true;
        }
        let j = self.marks.partition_point(|m| m.reach.0 < end);
        match own.filter(|&o| o < j) {
            None => self.reach.get(j).is_some_and(|&r| r > a0),
            Some(o) => {
                self.reach.get(o).is_some_and(|&r| r > a0)
                    || self.marks.get(o + 1..j).is_some_and(|after| after.iter().any(|m| m.reach.1 > a0))
            }
        }
    }

    /// Where the first mark starting after `along` starts; `next` when none does.
    fn next_start(&self, along: f64) -> f64 {
        let j = self.marks.partition_point(|m| m.reach.0 <= along);
        self.marks.get(j).map_or(self.next, |m| m.reach.0)
    }
}

/// Whether two label boxes meet along.
fn overlaps(a: &Bx, b: &Bx) -> bool {
    a.a0 < b.a1 && b.a0 < a.a1
}

/// What the labels before a mark in its cell leave: the furthest end along of the labels chosen there, and the
/// label the mark just before would have alone.
#[derive(Default)]
struct Prev {
    cell: Option<usize>,
    alone: Option<Bx>,
    taken: f64,
}

impl Prev {
    /// Where the labels chosen before reach to and the label alone of the mark before, for a mark in cell `c`.
    fn at(&self, c: Option<usize>) -> (f64, Option<Bx>) {
        if self.cell == c && self.cell.is_some() {
            (self.taken, self.alone)
        } else {
            (f64::NEG_INFINITY, None)
        }
    }

    /// The mark in cell `c` had `alone` alone and `chosen`.
    fn next(&mut self, c: Option<usize>, alone: Option<Bx>, chosen: Option<Bx>) {
        if self.cell != c {
            *self = Self { cell: c, alone: None, taken: f64::NEG_INFINITY };
        }
        self.alone = alone;
        if let Some(b) = chosen {
            self.taken = self.taken.max(b.a1);
        }
    }
}

/// Lists the texts of mark `m` in `out`: its decoder's labels for an item alone, asked only when `room`, a label as
/// wide as [CANDIDATE] fitting by it; its count for a group.
fn texts(m: &Mark, input: &EventLaneInput<'_>, room: bool, out: &mut Texts) -> (TextList, LabelKind) {
    let start = out.list_start();
    let kind = match &m.glyph {
        Glyph::Group(g) if m.severity == Severity::Error => {
            error_texts(m.count, g.exact, input.flags.error_names(m.flags), out);
            LabelKind::Count
        }
        Glyph::Group(_) => {
            group_texts(m.count, m.checked(), out);
            LabelKind::Count
        }
        _ if room => {
            (input.look)(m.ordinals.start, m.flags, out);
            LabelKind::Item
        }
        _ => LabelKind::Item,
    };
    (out.list_since(start), kind)
}

/// An item alone is asked for its labels only when a label this wide fits by it: an id's width.
const CANDIDATE: &str = "000";

/// What placing labels fills anew each layout, its room kept.
#[derive(Default)]
pub(super) struct Scratch {
    /// The normal pass' obstacles' reach.
    n_reach: Vec<f64>,
    /// The errors' pass' obstacles' reach.
    e_reach: Vec<f64>,
    /// Every error label laid out, drawn or not.
    err_all: Vec<Bx>,
    /// The error labels drawn, added after the normal ones.
    err_labels: Vec<Label>,
    /// The texts of the mark being placed, each with its width.
    sized: Vec<(Text, f64)>,
}

/// Places the labels of `marks` in `out`, their texts in `texts`; every glyph read, the cells at the lane's edges
/// whole: the errors' pass from `errors_from` placed first, normal labels after, avoiding them; `cells[i]` is the cell
/// of `marks[i]`, and the last of `cell_starts` is where what follows the last mark starts. A label depends on the
/// glyphs and labels of its own cell alone, never on the lane's ends: labels are placed in order within a cell, none
/// reaches the next cell's first glyph, and those of glyphs starting up to [LABEL_REACH_PX] before the lane and ending
/// in it or after are laid out, those reaching into the lane kept.
pub(super) fn place(
    marks: &[Mark],
    (errors_from, cells, cell_starts): (usize, &[usize], &[f64]),
    (input, band): (&EventLaneInput<'_>, (f64, f64)),
    scratch: &mut Scratch,
    (texts, out): (&mut Texts, &mut Vec<Label>),
) {
    let room = Room {
        o: input.orientation,
        len: input.axis.len_px(),
        across: input.across_px,
        band,
        line: input.line_px,
        width: input.width,
    };
    let Scratch { n_reach, e_reach, err_all, err_labels, sized: own } = scratch;
    err_all.clear();
    err_labels.clear();
    let near = |m: &Mark| m.reach.1 >= -LABEL_REACH_PX && m.reach.0 <= room.len;
    let next = cell_starts.last().copied().unwrap_or(f64::INFINITY);
    let (normal, errors) = marks.split_at(errors_from.min(marks.len()));
    let (n_obs, e_obs) = (Obstacles::new(normal, next, n_reach), Obstacles::new(errors, next, e_reach));
    let (n_cells, e_cells) = cells.split_at(errors_from.min(cells.len()));
    let candidate = {
        let start = texts.list_start();
        texts.list_str(CANDIDATE);
        texts.list_since(start)
    };
    let candidate: [(Text, f64); 1] = match texts.list_texts(candidate).next() {
        Some(t) => [(t, (room.width)(CANDIDATE))],
        None => return,
    };
    // where the cell after a mark's own starts: no label of a cell reaches it
    let end_of_cell = |c: Option<usize>| match c {
        Some(merge::ALONE) | None => cell_starts.first().copied().unwrap_or(next),
        Some(c) => cell_starts.get(c.saturating_add(1)).copied().unwrap_or(next),
    };
    // which marks get a label laid out: those whose label could meet one in the lane (a label is at most
    // [LABEL_REACH_PX] wide) on either side, the errors' a reach further, as normal labels avoid them, and the one
    // before each, whose label alone theirs avoids
    let span = LABEL_REACH_PX + 2.0 * LABEL_GAP_PX;
    let wanted = |pass: &[Mark], i: usize, reaches: f64| {
        let reaches = |m: &Mark| m.reach.1 >= -reaches * span && m.reach.0 <= room.len + (reaches - 1.0) * span;
        pass.get(i).is_some_and(reaches) || pass.get(i + 1).is_some_and(reaches)
    };
    // errors first: each label from its glyph and the glyphs around it, shortened to clear the label the error
    // before it in its cell would have alone, and dropped where it still meets a label chosen before it in its cell
    let mut prev = Prev::default();
    let mut memo: (Option<(u64, bool, u32)>, LabelKind) = (None, LabelKind::Count);
    for (i, m) in errors.iter().enumerate() {
        if !wanted(errors, i, 3.0) {
            prev = Prev::default();
            continue;
        }
        let c = e_cells.get(i).copied();
        let (taken, before_alone) = prev.at(c);
        // an error's label passes over the normal glyph under it, up to the next one starting after it
        let at = if matches!(m.glyph, Glyph::Instant { .. }) {
            f64::midpoint(m.reach.0, m.reach.1)
        } else {
            m.reach.0
        };
        let end = end_of_cell(c);
        let next = n_obs.next_start(at).min(end);
        let base = |b: &Bx, spot: Spot| {
            room.clear(b) && (spot == Spot::Inside || (!e_obs.hit(b.a0, b.a1, Some(i)) && b.a1 + LABEL_GAP_PX / 2.0 <= next))
        };
        // an error group's texts depend on its count, whether it is exact and its flags alone: those of the error
        // before are kept for it when they match
        let key = match &m.glyph {
            Glyph::Group(g) => Some((m.count, g.exact, m.flags)),
            _ => None,
        };
        if key.is_none() || key != memo.0 {
            let (list, kind) = self::texts(m, input, true, texts);
            sized(&room, texts, list, own);
            memo = (key, kind);
        }
        let (kind, own) = (memo.1, &*own);
        // an error is labelled wherever its cell has room, backed where nothing else is free
        let found = |extra: &dyn Fn(&Bx) -> bool| {
            fit(&room, m, own, &|b, spot| base(b, spot) && extra(b))
                .map(|(b, t, spot)| (b, t, spot, false))
                .or_else(|| {
                    let &(t, w) = own.last()?;
                    let b = room.place(m, w, Spot::After)?;
                    let fits = room.clear(&b) && extra(&b) && b.a1 + LABEL_GAP_PX / 2.0 <= end;
                    fits.then_some((b, t, Spot::After, true))
                })
        };
        let alone = found(&|_| true).map(|f| f.0);
        let chosen = found(&|b| !before_alone.is_some_and(|x| overlaps(&x, b)));
        prev.next(c, alone, chosen.as_ref().map(|f| f.0));
        let kept = chosen.filter(|f| f.0.a0 >= taken);
        // every error label laid out stays clear of the normal labels, drawn or not
        if let Some((b, text, spot, backed)) = kept {
            err_all.push(b);
            if near(m) {
                err_labels.push(label(m, b, text, (kind, spot), backed));
            }
        }
    }
    // normal labels the same way, clear of every error label
    let mut prev = Prev::default();
    for (i, m) in normal.iter().enumerate() {
        if !wanted(normal, i, 2.0) {
            prev = Prev::default();
            continue;
        }
        let c = n_cells.get(i).copied();
        let (taken, before_alone) = prev.at(c);
        let end = end_of_cell(c);
        let base = |b: &Bx, spot: Spot| {
            room.clear(b)
                && b.a1 + LABEL_GAP_PX / 2.0 <= end
                && !err_all.iter().any(|x| overlaps(x, b))
                && (spot == Spot::Inside || (!n_obs.hit(b.a0, b.a1, Some(i)) && !e_obs.hit(b.a0, b.a1, None)))
        };
        let fits = !matches!(m.glyph, Glyph::Group(_)) && fit(&room, m, &candidate, &base).is_some();
        let (list, kind) = self::texts(m, input, fits, texts);
        sized(&room, texts, list, own);
        let alone = fit(&room, m, own, &base).map(|f| f.0);
        let chosen = fit(&room, m, own, &|b, spot| base(b, spot) && !before_alone.is_some_and(|x| overlaps(&x, b)));
        prev.next(c, alone, chosen.as_ref().map(|f| f.0));
        let kept = chosen.filter(|f| f.0.a0 >= taken);
        if let Some((b, text, spot)) = kept.filter(|_| near(m)) {
            out.push(label(m, b, text, (kind, spot), false));
        }
    }
    out.append(err_labels);
    out.retain(|l| l.along1 > 0.0 && l.along0 < room.len);
    for l in out.iter_mut() {
        l.along0 = l.along0.max(0.0);
        l.along1 = l.along1.min(room.len);
    }
}

/// The first text of `sized` (each with its width) that fits inside `m`, else the first that fits after it, with its
/// box.
fn fit(room: &Room<'_>, m: &Mark, sized: &[(Text, f64)], free: &dyn Fn(&Bx, Spot) -> bool) -> Option<(Bx, Text, Spot)> {
    let spots: &[Spot] = if matches!(m.glyph, Glyph::Span) {
        &[Spot::Inside]
    } else {
        &[Spot::Inside, Spot::After]
    };
    for &spot in spots {
        // no label is wider than [LABEL_REACH_PX]: a lane lays out the labels that can reach it from before it
        for &(t, w) in sized {
            if w > LABEL_REACH_PX - LABEL_GAP_PX {
                continue;
            }
            if let Some(b) = room.place(m, w, spot).filter(|b| free(b, spot)) {
                return Some((b, t, spot));
            }
        }
    }
    None
}

/// The texts of `list` with their widths, into `out`, cleared: each measured once.
fn sized(room: &Room<'_>, texts: &Texts, list: TextList, out: &mut Vec<(Text, f64)>) {
    out.clear();
    out.extend(texts.list_texts(list).map(|t| (t, (room.width)(texts.get(t)))));
}

fn label(m: &Mark, b: Bx, text: Text, (kind, spot): (LabelKind, Spot), backed: bool) -> Label {
    Label {
        along0: b.a0,
        along1: b.a1,
        reach: (b.a0, b.a1),
        across0: b.c0,
        across1: b.c1,
        text,
        severity: m.severity,
        kind,
        inside: spot == Spot::Inside,
        backed,
        ordinals: m.ordinals.clone(),
    }
}
