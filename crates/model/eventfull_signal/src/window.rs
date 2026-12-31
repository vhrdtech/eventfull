//! Many changes of several parts put in order at once: [Window].

use alloc::vec::Vec;
use core::hint::select_unpredictable;

/// The changes a window holds at most, over all parts.
const WINDOW: usize = 4096;

/// A change of a part: the bits of the joined word it turns over.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Turn {
    pub(crate) tick: i64,
    pub(crate) bits: u64,
}

/// The changes of several parts, merged by pairs of parts.
///
/// Which part comes next can't be foretold, so a merge that branches on it, or that waits for the change before,
/// costs several times as much a change. Since each change turns bits of its own part only, those of a tick may come
/// in any order.
#[derive(Debug, Default)]
pub(crate) struct Window {
    turns: Vec<Turn>,
    /// Where each part's changes end in `turns`
    ends: Vec<usize>,
    /// The turns as the next pass writes them
    merged: Vec<Turn>,
}

impl Window {
    /// The changes to take of each of `parts` parts at most.
    pub(crate) fn part_max(parts: usize) -> usize {
        (WINDOW / parts.max(1)).max(1)
    }

    /// Let every change go.
    pub(crate) fn clear(&mut self) {
        self.turns.clear();
        self.ends.clear();
    }

    /// Append the changes of one part, in order.
    pub(crate) fn push_part(&mut self, turns: impl Iterator<Item = Turn>) {
        self.turns.extend(turns);
        self.ends.push(self.turns.len());
    }

    /// The changes of all parts in order.
    pub(crate) fn merge(&mut self) -> &[Turn] {
        self.merged.resize(self.turns.len(), Turn::default());
        while self.ends.len() > 1 {
            let (mut from, mut pairs) = (0, 0);
            for at in (0..self.ends.len()).step_by(2) {
                let mid = self.ends.get(at).copied().unwrap_or(from);
                let end = self.ends.get(at + 1).copied().unwrap_or(mid);
                let parts = (self.turns.get(from..mid), self.turns.get(mid..end), self.merged.get_mut(from..end));
                if let (Some(a), Some(b), Some(into)) = parts {
                    merge_two(a, b, into);
                }
                if let Some(e) = self.ends.get_mut(pairs) {
                    *e = end;
                }
                (from, pairs) = (end, pairs + 1);
            }
            self.ends.truncate(pairs);
            core::mem::swap(&mut self.turns, &mut self.merged);
        }
        &self.turns
    }
}

/// Put `a` and `b`, each in order, into `into` in order.
///
/// From both ends at once: a step waits for the one before it on its side only, so two go on together.
fn merge_two(a: &[Turn], b: &[Turn], into: &mut [Turn]) {
    debug_assert_eq!(a.len() + b.len(), into.len(), "the room is that of both");
    let mut out = into.iter_mut();
    // what is left of each
    let (mut i, mut j) = (0, 0);
    let (mut a_end, mut b_end) = (a.len(), b.len());
    // each side may take one of either part
    while i + 1 < a_end && j + 1 < b_end {
        let firsts = (a.get(i), b.get(j), out.next());
        let (Some(x), Some(y), Some(first)) = firsts else { return };
        let is_b = y.tick < x.tick;
        first.tick = select_unpredictable(is_b, y.tick, x.tick);
        first.bits = select_unpredictable(is_b, y.bits, x.bits);
        i += usize::from(!is_b);
        j += usize::from(is_b);
        let lasts = (a.get(a_end - 1), b.get(b_end - 1), out.next_back());
        let (Some(x), Some(y), Some(last)) = lasts else { return };
        let is_a = y.tick < x.tick;
        last.tick = select_unpredictable(is_a, x.tick, y.tick);
        last.bits = select_unpredictable(is_a, x.bits, y.bits);
        a_end -= usize::from(is_a);
        b_end -= usize::from(!is_a);
    }
    let mut a = a.get(i..a_end).unwrap_or_default().iter().peekable();
    let mut b = b.get(j..b_end).unwrap_or_default().iter().peekable();
    for o in out {
        let is_b = match (a.peek(), b.peek()) {
            (Some(a), Some(b)) => b.tick < a.tick,
            (first, _) => first.is_none(),
        };
        if let Some(turn) = if is_b { b.next() } else { a.next() } {
            *o = *turn;
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::{Turn, Window};

    #[test]
    fn parts_come_out_in_order() {
        for parts in 0..10_i64 {
            let mut window = Window::default();
            for round in 0..2 {
                window.clear();
                let mut expected = Vec::new();
                for part in 0..parts {
                    let of = (0..part * 3 % 7 + round).map(|i| Turn { tick: i * (part + 1), bits: 1 << part });
                    expected.extend(of.clone().map(|t| (t.tick, t.bits)));
                    window.push_part(of);
                }
                expected.sort_unstable();
                let mut got: Vec<_> = window.merge().iter().map(|t| (t.tick, t.bits)).collect();
                assert!(got.is_sorted_by_key(|t| t.0), "{got:?}");
                got.sort_unstable();
                assert_eq!(got, expected);
            }
        }
    }
}
