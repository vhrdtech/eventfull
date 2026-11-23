//! Labels by fitting (TL-43): each glyph's longest text that fits clear of the lane's edges, the next glyph and the
//! labels placed before it; error labels first, and an error that finds no room still shows its shortest label on
//! a backing.

use crate::axis::Orientation;
use crate::digits::group_digits;

use super::merge;
use super::{
    COUNT_INSIDE_KEEP_PX, Checked, EDGE_PAD_PX, EventLaneInput, Glyph, LABEL_GAP_PX, LABEL_REACH_PX, Label, LabelKind, Mark, Severity,
};

/// `n` in thousands or millions: "23k", "~2.3k"; `~` when rounded; `None` under 1000.
#[expect(clippy::cast_precision_loss, reason = "a short count, marked ~ when rounded")]
fn compact(n: u64) -> Option<String> {
    let (unit, suffix) = match n {
        0..1000 => return None,
        1000..1_000_000 => (1e3, "k"),
        _ => (1e6, "M"),
    };
    let v = n as f64 / unit;
    let (text, back) = if v >= 10.0 {
        (format!("{:.0}", v.round()), v.round())
    } else {
        (format!("{:.1}", (v * 10.0).round() / 10.0), (v * 10.0).round() / 10.0)
    };
    let rounded = (back * unit - n as f64).abs() > 0.5;
    Some(format!("{}{text}{suffix}", if rounded { "~" } else { "" }))
}

/// A group's count texts, longest first: "×23 430", "23 430", "~23k".
pub fn count_texts(count: u64) -> Vec<String> {
    let g = group_digits(count);
    let mut v = vec![format!("×{g}"), g];
    v.extend(compact(count));
    v
}

/// A group's count texts, longest first: the count of the whole group wherever the window cuts it.
///
/// Marked "flags unread" when some of its items' flags are unknown ("×4 096 · flags unread", "×4 096 ?", ..., "?"),
/// "unchecked" when some of its chunks were counted with no read checking them ("×4 096 · unchecked", ..., "?").
pub fn group_texts(count: u64, checked: Checked) -> Vec<String> {
    let v = count_texts(count);
    let why = match checked {
        Checked::Read => return v,
        Checked::Unchecked => "unchecked",
        Checked::FlagsUnread => "flags unread",
    };
    let mut out = Vec::with_capacity(v.len() + 2);
    out.extend(v.first().map(|t| format!("{t} \u{b7} {why}")));
    out.extend(v.iter().map(|t| format!("{t} ?")));
    out.push("?".to_owned());
    out
}

/// An error mark's texts, longest first, from the names of the error bits in its flags.
///
/// Where its items were read (`exact`), with their count: "3 errors · CRC, form", "3 errors", "3 err", "3". Else the
/// kinds without a number: "CRC, form", "2 kinds", "!"; "errors", "err", "!" when no bit has a name.
pub fn error_texts(count: u64, exact: bool, kinds: &[&str]) -> Vec<String> {
    let names = kinds.join(", ");
    let mut v = Vec::new();
    if exact {
        let g = group_digits(count);
        if !kinds.is_empty() {
            v.push(format!("{g} errors \u{b7} {names}"));
        }
        v.extend([format!("{g} errors"), format!("{g} err"), g]);
        return v;
    }
    match kinds.len() {
        0 => v.extend(["errors".into(), "err".into()]),
        1 => v.push(names),
        k => v.extend([names, format!("{k} kinds")]),
    }
    v.push("!".into());
    v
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

    /// The box of `text` starting at `a` along, centred across the band with time across, from `c` across with
    /// time down.
    fn at(&self, text: &str, a: f64, c: f64) -> Bx {
        let w = (self.width)(text);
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

    /// The box of `text` for mark `m` at `spot`, held inside the glyph where it goes inside; `None` where it
    /// cannot go.
    fn place(&self, m: &Mark, text: &str, spot: Spot) -> Option<Bx> {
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
    reach: Vec<f64>,
    next: f64,
}

impl<'m> Obstacles<'m> {
    fn new(marks: &'m [Mark], next: f64) -> Self {
        let mut reach = Vec::with_capacity(marks.len() + 1);
        let mut r = f64::NEG_INFINITY;
        reach.push(r);
        for m in marks {
            r = r.max(m.reach.1);
            reach.push(r);
        }
        Obstacles { marks, reach, next }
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

/// The texts of mark `m`: its decoder's labels for an item alone, asked only when `room` says a label as wide as
/// [CANDIDATE] fits; its count for a group.
fn texts(m: &Mark, input: &EventLaneInput<'_>, room: impl Fn() -> bool) -> (Vec<String>, LabelKind) {
    match &m.glyph {
        Glyph::Group(g) if m.severity == Severity::Error => {
            (error_texts(m.count, g.exact, &input.flags.error_names(m.flags)), LabelKind::Count)
        }
        Glyph::Group(_) => (group_texts(m.count, m.checked()), LabelKind::Count),
        _ if room() => ((input.look)(m.ordinals.start, m.flags), LabelKind::Item),
        _ => (Vec::new(), LabelKind::Item),
    }
}

/// An item alone is asked for its labels only when a label this wide fits by it: an id's width.
const CANDIDATE: &str = "000";

/// The labels of `marks`, every glyph read, the cells at the lane's edges whole: the errors' pass from `errors_from`
/// placed first, normal labels after, avoiding them; `cells[i]` is the cell of `marks[i]`, and `next` is where what
/// follows the last mark starts. A label depends on the glyphs and labels of its own cell alone, never on the lane's
/// ends: labels are placed in order within a cell, none reaches the next cell's first glyph, and those of glyphs
/// starting up to [LABEL_REACH_PX] before the lane and ending in it or after are laid out, those reaching into the lane
/// kept.
pub(super) fn place(
    marks: &[Mark],
    (errors_from, cells, cell_starts): (usize, &[usize], &[f64]),
    input: &EventLaneInput<'_>,
    band: (f64, f64),
) -> Vec<Label> {
    let room = Room {
        o: input.orientation,
        len: input.axis.len_px(),
        across: input.across_px,
        band,
        line: input.line_px,
        width: input.width,
    };
    let near = |m: &Mark| m.reach.1 >= -LABEL_REACH_PX && m.reach.0 <= room.len;
    let next = cell_starts.last().copied().unwrap_or(f64::INFINITY);
    let (normal, errors) = marks.split_at(errors_from.min(marks.len()));
    let (n_obs, e_obs) = (Obstacles::new(normal, next), Obstacles::new(errors, next));
    let (n_cells, e_cells) = cells.split_at(errors_from.min(cells.len()));
    // where the cell after a mark's own starts: no label of a cell reaches it
    let end_of_cell = |c: Option<usize>| match c {
        Some(merge::ALONE) | None => cell_starts.first().copied().unwrap_or(next),
        Some(c) => cell_starts.get(c.saturating_add(1)).copied().unwrap_or(next),
    };
    // which marks get a label laid out: those whose label could meet one in the lane (a label is at most
    // [LABEL_REACH_PX] wide) on either side, the errors' a reach further, as normal labels avoid them, and the one
    // before each, whose label alone theirs avoids
    let span = LABEL_REACH_PX + 2.0 * LABEL_GAP_PX;
    let wanted = |pass: &[Mark], reaches: f64| -> Vec<bool> {
        let reaches = |m: &Mark| m.reach.1 >= -reaches * span && m.reach.0 <= room.len + (reaches - 1.0) * span;
        let mut w: Vec<bool> = pass.iter().map(reaches).collect();
        for i in 0..w.len() {
            if pass.get(i + 1).is_some_and(reaches)
                && let Some(x) = w.get_mut(i)
            {
                *x = true;
            }
        }
        w
    };
    // errors first: each label from its glyph and the glyphs around it, shortened to clear the label the error
    // before it in its cell would have alone, and dropped where it still meets a label chosen before it in its cell
    let mut err_labels = Vec::new();
    let mut err_all: Vec<Bx> = Vec::new();
    let mut prev = Prev::default();
    for (i, (m, want)) in errors.iter().zip(wanted(errors, 3.0)).enumerate() {
        if !want {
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
        let (texts, kind) = texts(m, input, || true);
        // an error is labelled wherever its cell has room, backed where nothing else is free
        let found = |extra: &dyn Fn(&Bx) -> bool| {
            fit(&room, m, &texts, &|b, spot| base(b, spot) && extra(b))
                .map(|(b, t, spot)| (b, t, spot, false))
                .or_else(|| {
                    let t = texts.last()?;
                    let b = room.place(m, t, Spot::After)?;
                    let fits = room.clear(&b) && extra(&b) && b.a1 + LABEL_GAP_PX / 2.0 <= end;
                    fits.then(|| (b, t.clone(), Spot::After, true))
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
    let mut out = Vec::new();
    let mut prev = Prev::default();
    for (i, (m, want)) in normal.iter().zip(wanted(normal, 2.0)).enumerate() {
        if !want {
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
        let (texts, kind) = texts(m, input, || fit(&room, m, &[CANDIDATE.to_owned()], &base).is_some());
        let alone = fit(&room, m, &texts, &base).map(|f| f.0);
        let chosen = fit(&room, m, &texts, &|b, spot| base(b, spot) && !before_alone.is_some_and(|x| overlaps(&x, b)));
        prev.next(c, alone, chosen.as_ref().map(|f| f.0));
        let kept = chosen.filter(|f| f.0.a0 >= taken);
        if let Some((b, text, spot)) = kept.filter(|_| near(m)) {
            out.push(label(m, b, text, (kind, spot), false));
        }
    }
    out.extend(err_labels);
    out.retain(|l| l.along1 > 0.0 && l.along0 < room.len);
    for l in &mut out {
        l.along0 = l.along0.max(0.0);
        l.along1 = l.along1.min(room.len);
    }
    out
}

/// The first text of `texts` that fits inside `m`, else the first that fits after it, with its box.
fn fit(room: &Room<'_>, m: &Mark, texts: &[String], free: &dyn Fn(&Bx, Spot) -> bool) -> Option<(Bx, String, Spot)> {
    let spots: &[Spot] = if matches!(m.glyph, Glyph::Span) {
        &[Spot::Inside]
    } else {
        &[Spot::Inside, Spot::After]
    };
    for &spot in spots {
        // no label is wider than [LABEL_REACH_PX]: a lane lays out the labels that can reach it from before it
        for t in texts.iter().filter(|t| (room.width)(t) <= LABEL_REACH_PX - LABEL_GAP_PX) {
            if let Some(b) = room.place(m, t, spot).filter(|b| free(b, spot)) {
                return Some((b, t.clone(), spot));
            }
        }
    }
    None
}

fn label(m: &Mark, b: Bx, text: String, (kind, spot): (LabelKind, Spot), backed: bool) -> Label {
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
