//! Labels by fitting (TL-43): each glyph's longest text that fits clear of the row's edges, the next glyph and the
//! labels placed before it; error labels first, and an error that finds no room still shows its shortest label on
//! a backing.

use crate::axis::Orientation;

use super::{COUNT_INSIDE_KEEP_PX, EDGE_PAD_PX, EventRowInput, Glyph, LABEL_GAP_PX, Label, LabelKind, Mark, Severity};

/// The group separator of counts: a narrow no-break space.
const GROUP_SEP: char = '\u{202F}';

/// `n` with its digits grouped by three: "23 430".
pub fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3 * 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(GROUP_SEP);
        }
        out.push(c);
    }
    out
}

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

/// A group's count texts, longest first, marked: "~" when the count holds items outside the window ("~×290 857");
/// "flags unread" when some of its items' flags are unknown ("×4 096 · flags unread", "×4 096 ?", ..., "?").
pub fn group_texts(count: u64, beyond: bool, flags_known: bool) -> Vec<String> {
    let mut v = count_texts(count);
    if beyond {
        for t in &mut v {
            if !t.starts_with('~') {
                t.insert(0, '~');
            }
        }
    }
    if flags_known {
        return v;
    }
    let mut out = Vec::with_capacity(v.len() + 2);
    out.extend(v.first().map(|t| format!("{t} \u{b7} flags unread")));
    out.extend(v.iter().map(|t| format!("{t} ?")));
    out.push("?".to_owned());
    out
}

/// An error mark's texts, longest first, from the names of the error bits in its flags. Where its items were read
/// (`exact`), with their count: "3 errors · CRC, form", "3 errors", "3 err", "3". Else the kinds without a number:
/// "CRC, form", "2 kinds", "!"; "errors", "err", "!" when no bit has a name.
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

/// The row's room.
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
        (self.band.0 + self.band.1) / 2.0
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

    /// Clear of the row's edges.
    fn clear(&self, b: &Bx) -> bool {
        b.a0 >= EDGE_PAD_PX && b.a1 <= self.len - EDGE_PAD_PX && b.c0 >= EDGE_PAD_PX && b.c1 <= self.across - EDGE_PAD_PX
    }

    /// The box of `text` for mark `m` at `spot`, held inside the glyph where it goes inside; `None` where it
    /// cannot go.
    fn place(&self, m: &Mark, text: &str, spot: Spot) -> Option<Bx> {
        let v = self.o == Orientation::Vertical;
        let (b0, b1) = self.band;
        let b = match (&m.glyph, spot) {
            (Glyph::Instant { .. }, Spot::Inside) => return None,
            (Glyph::Instant { half_px }, Spot::After) if v => {
                let mid = (m.along0 + m.along1) / 2.0;
                self.at(text, mid - self.line / 2.0, self.mid() + half_px + LABEL_GAP_PX)
            }
            (Glyph::Span, Spot::Inside) => {
                let b = self.at(text, m.along0.max(0.0) + LABEL_GAP_PX, b0 + LABEL_GAP_PX);
                let fits = b.a1 <= m.along1.min(self.len) - LABEL_GAP_PX && (!v || b.c1 <= b1 - LABEL_GAP_PX);
                return fits.then_some(b);
            }
            (Glyph::Group(_), Spot::Inside) => {
                let mut b = self.at(text, m.along0 + LABEL_GAP_PX, b0 + LABEL_GAP_PX);
                if !v {
                    b.c0 = b0 + 1.0;
                    b.c1 = b.c0 + self.line;
                }
                let fits = b.a1 <= m.along1 - COUNT_INSIDE_KEEP_PX && (!v || b.c1 <= b1 - LABEL_GAP_PX);
                return fits.then_some(b);
            }
            (_, Spot::After) => self.at(text, m.along1 + LABEL_GAP_PX, b0),
        };
        Some(b)
    }
}

/// Glyph extents of one pass in along order, for "is anything drawn here".
struct Obstacles<'m> {
    marks: &'m [Mark],
    /// The furthest end along of the marks before each index.
    reach: Vec<f64>,
}

impl<'m> Obstacles<'m> {
    fn new(marks: &'m [Mark]) -> Obstacles<'m> {
        let mut reach = Vec::with_capacity(marks.len() + 1);
        let mut r = f64::NEG_INFINITY;
        reach.push(r);
        for m in marks {
            r = r.max(m.along1);
            reach.push(r);
        }
        Obstacles { marks, reach }
    }

    /// Whether a mark other than `own` (an index into this pass) lies within `a0..a1 + LABEL_GAP_PX / 2`.
    fn hit(&self, a0: f64, a1: f64, own: Option<usize>) -> bool {
        let end = a1 + LABEL_GAP_PX / 2.0;
        let j = self.marks.partition_point(|m| m.along0 < end);
        match own.filter(|&o| o < j) {
            None => self.reach.get(j).is_some_and(|&r| r > a0),
            Some(o) => {
                self.reach.get(o).is_some_and(|&r| r > a0)
                    || self.marks.get(o + 1..j).is_some_and(|after| after.iter().any(|m| m.along1 > a0))
            }
        }
    }

    /// Where the first mark starting after `along` starts; infinity when none does.
    fn next_start(&self, along: f64) -> f64 {
        let j = self.marks.partition_point(|m| m.along0 <= along);
        self.marks.get(j).map_or(f64::INFINITY, |m| m.along0)
    }
}

/// Labels placed so far, in along order.
#[derive(Default)]
struct Placed {
    boxes: Vec<Bx>,
}

impl Placed {
    fn hit(&self, b: &Bx) -> bool {
        let j = self.boxes.partition_point(|x| x.a0 < b.a1);
        j > 0 && self.boxes.get(..j).is_some_and(|before| before.iter().rev().take(2).any(|x| x.a1 > b.a0))
    }
}

/// The texts of mark `m`: its decoder's labels for an item alone, asked only when `room` says a label as wide as
/// [CANDIDATE] fits; its count for a group.
fn texts(m: &Mark, input: &EventRowInput<'_>, room: impl Fn() -> bool) -> (Vec<String>, LabelKind) {
    match &m.glyph {
        Glyph::Group(g) if m.severity == Severity::Error => {
            (error_texts(m.count, g.exact, &input.flags.error_names(m.flags)), LabelKind::Count)
        }
        Glyph::Group(g) => (group_texts(m.count, g.beyond, m.flags_known), LabelKind::Count),
        _ if room() => ((input.look)(m.ordinals.start, m.flags), LabelKind::Item),
        _ => (Vec::new(), LabelKind::Item),
    }
}

/// An item alone is asked for its labels only when a label this wide fits by it: an id's width.
const CANDIDATE: &str = "000";

/// The labels of `marks`: the errors' pass from `errors_from` placed first, normal labels after, avoiding them.
pub(super) fn place(marks: &[Mark], errors_from: usize, input: &EventRowInput<'_>, band: (f64, f64)) -> Vec<Label> {
    let room = Room {
        o: input.orientation,
        len: input.axis.len_px(),
        across: input.across_px,
        band,
        line: input.line_px,
        width: input.width,
    };
    let (normal, errors) = marks.split_at(errors_from.min(marks.len()));
    let (n_obs, e_obs) = (Obstacles::new(normal), Obstacles::new(errors));
    let mut err_placed = Placed::default();
    let mut err_labels = Vec::new();
    for (i, m) in errors.iter().enumerate() {
        // an error's label passes over the normal glyph under it, up to the next one starting after it
        let at = if matches!(m.glyph, Glyph::Instant { .. }) {
            (m.along0 + m.along1) / 2.0
        } else {
            m.along0
        };
        let next = n_obs.next_start(at);
        let free = |b: &Bx, spot: Spot| {
            room.clear(b)
                && !err_placed.hit(b)
                && (spot == Spot::Inside || (!e_obs.hit(b.a0, b.a1, Some(i)) && b.a1 + LABEL_GAP_PX / 2.0 <= next))
        };
        // an error is always labelled, backed where nothing is free
        let (texts, kind) = texts(m, input, || true);
        let found = fit(&room, m, &texts, &free).map(|(b, t, spot)| (b, t, spot, false)).or_else(|| {
            let t = texts.last()?;
            let b = room.place(m, t, Spot::After)?;
            (room.clear(&b) && !err_placed.hit(&b)).then(|| (b, t.clone(), Spot::After, true))
        });
        if let Some((b, text, spot, backed)) = found {
            err_placed.boxes.push(b);
            err_labels.push(label(b, text, (m.severity, kind, spot), backed));
        }
    }
    let mut out = Vec::new();
    let mut last_end = f64::NEG_INFINITY;
    for (i, m) in normal.iter().enumerate() {
        let free = |b: &Bx, spot: Spot| {
            room.clear(b)
                && b.a0 >= last_end
                && !err_placed.hit(b)
                && (spot == Spot::Inside || (!n_obs.hit(b.a0, b.a1, Some(i)) && !e_obs.hit(b.a0, b.a1, None)))
        };
        let (texts, kind) = texts(m, input, || fit(&room, m, &[CANDIDATE.to_owned()], &free).is_some());
        if let Some((b, text, spot)) = fit(&room, m, &texts, &free) {
            last_end = b.a1;
            out.push(label(b, text, (m.severity, kind, spot), false));
        }
    }
    out.extend(err_labels);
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
        for t in texts {
            if let Some(b) = room.place(m, t, spot).filter(|b| free(b, spot)) {
                return Some((b, t.clone(), spot));
            }
        }
    }
    None
}

fn label(b: Bx, text: String, (severity, kind, spot): (Severity, LabelKind, Spot), backed: bool) -> Label {
    Label {
        along0: b.a0,
        along1: b.a1,
        across0: b.c0,
        across1: b.c1,
        text,
        severity,
        kind,
        inside: spot == Spot::Inside,
        backed,
    }
}
