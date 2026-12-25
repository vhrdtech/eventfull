//! The chain a track was made through, as boxes in columns: a producer, the track it wrote, the producers that read it.
//!
//! The column of a box counts from the track looked at, which is in column 0: what it was made from lies before it,
//! what was made from it after. A producer reads tracks of columns before its own only. A line over several columns
//! has a [BoxKind::Pass] in each between, so it never runs through a box.

use std::collections::{BTreeMap, VecDeque};

use eventfull_core::{RunId, TrackId};

use super::{Derived, Input, Maker, Runs, TrackAt};
use crate::digits::group_digits;
use crate::status::StaleWhy;

/// The most boxes of a chain: past them the farthest are left out, and [Chain::cut] says so.
pub const CHAIN_BOXES_MAX: usize = 64;

/// The producers and tracks around a track.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Chain {
    /// The boxes, in order of column, then of place.
    pub boxes: Vec<ChainBox>,
    /// What each producer read and wrote.
    pub lines: Vec<ChainLine>,
    /// The box of the track looked at.
    pub at: usize,
    /// Whether [CHAIN_BOXES_MAX] left boxes out: the inspector of a track at the edge shows them.
    pub cut: bool,
}

/// A box of a [Chain].
#[derive(Debug, Clone, PartialEq)]
pub struct ChainBox {
    /// Its column, from the track looked at.
    pub column: i32,
    /// Its place down its column, in rows, from the topmost box of the chain; a box may lie between two rows.
    pub place: f32,
    /// What it is.
    pub kind: BoxKind,
}

/// What a box of a [Chain] stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoxKind {
    /// A producer, by the run it wrote.
    Maker(Maker),
    /// A track of a run.
    Track(TrackAt),
    /// No box: a line passes here.
    Pass,
}

/// A line of a [Chain] from a box to one in the next column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainLine {
    /// The box it leaves.
    pub from: usize,
    /// The box it reaches.
    pub to: usize,
    /// The part of the track read, on the line that leaves it; None on the others.
    pub part: Option<String>,
    /// How the track changed since it was read.
    pub stale: Option<StaleWhy>,
}

/// What names a box while a chain is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Maker(RunId),
    Track(RunId, TrackId),
}

/// The boxes found so far and the lines between them.
#[derive(Default)]
struct Found {
    boxes: Vec<(Key, i32, BoxKind)>,
    index: BTreeMap<Key, usize>,
    lines: Vec<ChainLine>,
    cut: bool,
}

impl Found {
    /// The box of `key`, made by `kind` when it is new; None when no more fit.
    fn add(&mut self, key: Key, column: i32, kind: impl FnOnce() -> BoxKind) -> Option<usize> {
        if let Some(at) = self.index.get(&key) {
            return Some(*at);
        }
        if self.boxes.len() >= CHAIN_BOXES_MAX {
            self.cut = true;
            return None;
        }
        let at = self.boxes.len();
        self.boxes.push((key, column, kind()));
        self.index.insert(key, at);
        Some(at)
    }

    /// Adds the line between two boxes; `reads` are all the reads it stands for, none for a producer's own track.
    fn join(&mut self, from: usize, to: usize, reads: &[Input]) {
        if self.lines.iter().any(|l| (l.from, l.to) == (from, to)) {
            return;
        }
        let part = match reads {
            [] => None,
            [one] => Some(one.part_text().to_owned()),
            many => Some(format!("{} parts", group_digits(many.len() as u64))),
        };
        // a change known goes before one that only may be
        let whys = || reads.iter().filter_map(|i| i.stale);
        let stale = whys().find(|w| *w != StaleWhy::Unknown).or_else(|| whys().next());
        self.lines.push(ChainLine { from, to, part, stale });
    }

    /// Adds the producer of the track in box `at` and what it read; the boxes of the tracks read.
    fn add_maker(&mut self, runs: &mut Runs<'_>, at: usize) -> Vec<usize> {
        let Some((Key::Track(run, track), column, BoxKind::Track(shown))) = self.boxes.get(at).cloned() else {
            return Vec::new();
        };
        if shown.lost.is_some() {
            return Vec::new();
        }
        let Some(known) = runs.known(run) else { return Vec::new() };
        let made = self.add(Key::Maker(run), column - 1, || BoxKind::Maker(Maker::of(run, &known.record)));
        let Some(maker) = made else { return Vec::new() };
        self.join(maker, at, &[]);
        let mut read = Vec::new();
        let mut inputs = runs.inputs(run, track);
        while let Some(first) = inputs.first().map(|i| i.from.clone()) {
            // a track read in parts has a line for all of them
            let of_it = |i: &Input| (i.from.run, i.from.track) == (first.run, first.track);
            let (reads, rest) = inputs.into_iter().partition::<Vec<_>, _>(of_it);
            inputs = rest;
            let key = Key::Track(first.run, first.track);
            if let Some(from) = self.add(key, column - 2, || BoxKind::Track(first)) {
                self.join(from, maker, &reads);
                read.push(from);
            }
        }
        read
    }

    /// Adds the tracks made from the one in box `at`, each with its producer.
    fn add_readers(&mut self, runs: &mut Runs<'_>, derived: &Derived, at: usize) {
        let Some(&(Key::Track(of, track), column, _)) = self.boxes.get(at) else {
            return;
        };
        for (run, made) in derived.from((of, track)) {
            if self.boxes.len() + 2 > CHAIN_BOXES_MAX {
                self.cut |= !self.index.contains_key(&Key::Track(run, made));
                continue;
            }
            let Some(known) = runs.known(run) else { continue };
            let mut reads = runs.inputs(run, made);
            reads.retain(|i| (i.from.run, i.from.track) == (of, track));
            let maker = self.add(Key::Maker(run), column + 1, || BoxKind::Maker(Maker::of(run, &known.record)));
            let wrote = self.add(Key::Track(run, made), column + 2, || BoxKind::Track(runs.track(run, made, None)));
            if let (Some(maker), Some(wrote)) = (maker, wrote) {
                self.join(at, maker, &reads);
                self.join(maker, wrote, &[]);
            }
        }
    }

    /// Moves each box before all it leads to and after all it comes from, so that every line goes on to a later
    /// column. Records that name each other in a ring, which only a broken file has, stop at the box count.
    fn settle(&mut self) {
        for _ in 0..self.boxes.len() {
            let mut moved = false;
            for line in &self.lines {
                let column = |at: usize| self.boxes.get(at).map_or(0, |b| b.1);
                let (from, to) = (column(line.from), column(line.to));
                if from < to {
                    continue;
                }
                moved = true;
                // what the track was made from goes back, what is made of it goes on
                let (at, column) = if to <= 0 { (line.from, to - 1) } else { (line.to, from + 1) };
                if let Some(b) = self.boxes.get_mut(at) {
                    b.1 = column;
                }
            }
            if !moved {
                return;
            }
        }
    }

    /// Breaks each line over several columns into steps of one, a [BoxKind::Pass] in each column between.
    fn break_lines(self) -> (Vec<(i32, BoxKind)>, Vec<ChainLine>) {
        let mut boxes: Vec<(i32, BoxKind)> = self.boxes.into_iter().map(|(_, c, k)| (c, k)).collect();
        let mut lines = Vec::new();
        for mut line in self.lines {
            let column = |at: usize, boxes: &[(i32, BoxKind)]| boxes.get(at).map_or(0, |b| b.0);
            let (first, end) = (column(line.from, &boxes), column(line.to, &boxes));
            for c in first + 1..end {
                let pass = boxes.len();
                boxes.push((c, BoxKind::Pass));
                let next = ChainLine { from: pass, part: None, ..line.clone() };
                line.to = pass;
                lines.push(line);
                line = next;
            }
            lines.push(line);
        }
        (boxes, lines)
    }
}

/// The chain around `at`: all it was made from, the other tracks made of what it read, and those made of it. The boxes
/// go to what is near first: what it read, what reads it, then what lies before.
pub(super) fn build(runs: &mut Runs<'_>, derived: &Derived, at: &TrackAt) -> Chain {
    let mut found = Found::default();
    found.add(Key::Track(at.run, at.track), 0, || BoxKind::Track(at.clone()));
    let direct = found.add_maker(runs, 0);
    found.add_readers(runs, derived, 0);
    let mut read = direct.clone();
    let mut queue = VecDeque::from(direct.clone());
    while let Some(next) = queue.pop_front() {
        for from in found.add_maker(runs, next) {
            if !read.contains(&from) {
                read.push(from);
                queue.push_back(from);
            }
        }
    }
    for input in direct {
        found.add_readers(runs, derived, input);
    }
    found.settle();
    let cut = found.cut;
    let (boxes, lines) = found.break_lines();
    placed(boxes, lines, cut)
}

/// The boxes in their places: column 0 a row each, by name, every other column's beside what they lead to or come from.
fn placed(boxes: Vec<(i32, BoxKind)>, lines: Vec<ChainLine>, cut: bool) -> Chain {
    let mut places = vec![0.0_f32; boxes.len()];
    let mut columns: BTreeMap<i32, Vec<usize>> = BTreeMap::new();
    for (at, (column, _)) in boxes.iter().enumerate() {
        columns.entry(*column).or_default().push(at);
    }
    let name = |at: usize| match boxes.get(at).map(|b| &b.1) {
        Some(BoxKind::Track(t)) => t.name.clone(),
        Some(BoxKind::Maker(m)) => m.name.clone(),
        Some(BoxKind::Pass) | None => String::new(),
    };
    if let Some(middle) = columns.get(&0) {
        let mut middle = middle.clone();
        middle.sort_by_key(|at| name(*at));
        settle_column(&middle.iter().map(|at| (*at, 0.0)).collect::<Vec<_>>(), &mut places);
    }
    let before = columns.range(..0).rev().map(|(_, c)| (c, true));
    let after = columns.range(1..).map(|(_, c)| (c, false));
    for (column, leads) in before.chain(after) {
        let mut wanted: Vec<(usize, f32)> = column
            .iter()
            .map(|&at| {
                let next = lines.iter().filter_map(|l| {
                    if leads {
                        (l.from == at).then_some(l.to)
                    } else {
                        (l.to == at).then_some(l.from)
                    }
                });
                let near: Vec<f32> = next.filter_map(|n| places.get(n).copied()).collect();
                #[expect(clippy::cast_precision_loss, reason = "a chain has few boxes")]
                let mean = near.iter().sum::<f32>() / near.len().max(1) as f32;
                (at, mean)
            })
            .collect();
        wanted.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| name(a.0).cmp(&name(b.0))));
        settle_column(&wanted, &mut places);
    }
    let top = places.iter().copied().fold(f32::INFINITY, f32::min);
    for p in &mut places {
        *p -= top;
    }

    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_by(|a, b| {
        let key = |at: usize| (boxes.get(at).map_or(0, |x| x.0), places.get(at).copied().unwrap_or(0.0));
        key(*a).0.cmp(&key(*b).0).then(key(*a).1.total_cmp(&key(*b).1))
    });
    let mut now = vec![0; order.len()];
    for (to, from) in order.iter().enumerate() {
        if let Some(n) = now.get_mut(*from) {
            *n = to;
        }
    }
    let moved = |at: usize| now.get(at).copied().unwrap_or(0);
    let mut kept: Vec<Option<(i32, BoxKind)>> = boxes.into_iter().map(Some).collect();
    Chain {
        boxes: order
            .iter()
            .filter_map(|at| {
                let (column, kind) = kept.get_mut(*at)?.take()?;
                Some(ChainBox { column, place: places.get(*at).copied().unwrap_or(0.0), kind })
            })
            .collect(),
        lines: lines.into_iter().map(|l| ChainLine { from: moved(l.from), to: moved(l.to), ..l }).collect(),
        at: moved(0),
        cut,
    }
}

/// Places the boxes of a column, in order, as near to where each is wanted as a row apart allows.
fn settle_column(wanted: &[(usize, f32)], places: &mut [f32]) {
    let mut put: Vec<f32> = Vec::with_capacity(wanted.len());
    for (_, want) in wanted {
        put.push(put.last().map_or(*want, |last: &f32| want.max(last + 1.0)));
    }
    #[expect(clippy::cast_precision_loss, reason = "a chain has few boxes")]
    let off = wanted.iter().zip(&put).map(|((_, w), p)| w - p).sum::<f32>() / wanted.len().max(1) as f32;
    for ((at, _), p) in wanted.iter().zip(put) {
        if let Some(place) = places.get_mut(*at) {
            *place = p + off;
        }
    }
}
