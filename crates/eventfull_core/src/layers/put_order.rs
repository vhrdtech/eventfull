//! The puts of a track in order, each with what hides it: one pass per question over the puts and the
//! over-references they reach, so the work grows with their number and not with its square.
//!
//! Put b is above put a when b reaches a through over-references. Every question about all the puts above or below
//! one is asked of its direct neighbours alone, which hold the answer for theirs.
#![expect(
    clippy::indexing_slicing,
    reason = "every index is one Reached::enter gave, and each list here has a value per put"
)]

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::vec;
use std::vec::Vec;

/// One put of a track in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Placed<K> {
    pub at: K,
    /// The unranged put that hides it.
    pub hidden_by: Option<K>,
    /// Another shown put neither reaches it nor is reached by it; false for a hidden one.
    pub concurrent: bool,
}

/// The puts reached from a track's, by index, with the over-references between them.
struct Reached<K> {
    puts: Vec<K>,
    /// The puts each one goes over.
    below: Vec<Vec<usize>>,
    /// The puts that go over each one.
    above: Vec<Vec<usize>>,
    /// Every put after those it reaches.
    upwards: Vec<usize>,
}

impl<K: Copy + Ord> Reached<K> {
    /// Every put reached from `from`, `from` included, and the index of each.
    fn walk<'a>(from: impl Iterator<Item = K>, over: impl Fn(K) -> &'a [K]) -> (Self, BTreeMap<K, usize>)
    where
        K: 'a,
    {
        let mut r = Self {
            puts: Vec::new(),
            below: Vec::new(),
            above: Vec::new(),
            upwards: Vec::new(),
        };
        let mut index = BTreeMap::new();
        // the puts on the way down, each with how many of its over-references were followed
        let mut path: Vec<(usize, usize)> = Vec::new();
        for put in from {
            r.enter(put, &mut index, &mut path);
            while let Some((i, followed)) = path.last_mut() {
                let i = *i;
                let Some(&next) = over(r.puts[i]).get(*followed) else {
                    r.upwards.push(i);
                    path.pop();
                    continue;
                };
                *followed += 1;
                let b = r.enter(next, &mut index, &mut path);
                r.below[i].push(b);
                r.above[b].push(i);
            }
        }
        (r, index)
    }

    /// The index of `put`, put on `path` when it is new.
    fn enter(&mut self, put: K, index: &mut BTreeMap<K, usize>, path: &mut Vec<(usize, usize)>) -> usize {
        *index.entry(put).or_insert_with(|| {
            let i = self.puts.len();
            self.puts.push(put);
            self.below.push(Vec::new());
            self.above.push(Vec::new());
            path.push((i, 0));
            i
        })
    }

    /// What hides each put: of the `unranged` puts above it the lowest by id, then the lowest above that one, up to
    /// one no other hides. Without concurrent puts this is the newest unranged put.
    fn hiders(&self, unranged: &[bool]) -> Vec<Option<usize>> {
        let mut lowest: Vec<Option<usize>> = vec![None; self.puts.len()];
        let mut hiders = lowest.clone();
        for &i in self.upwards.iter().rev() {
            let own = |a: usize| Some(a).filter(|a| unranged[*a]);
            let above = self.above[i].iter().flat_map(|&a| [lowest[a], own(a)]).flatten();
            lowest[i] = above.min_by_key(|a| self.puts[*a]);
            hiders[i] = lowest[i].map(|h| hiders[h].unwrap_or(h));
        }
        hiders
    }

    /// The puts `shown` takes that another of them neither reaches nor is reached by.
    fn concurrent(&self, shown: impl Fn(usize) -> bool) -> Vec<bool> {
        let listed: Vec<usize> = self.upwards.iter().copied().filter(|i| shown(*i)).collect();
        // places in `listed` from 1: 0 is none below, the count and one more is none above
        let none_above = listed.len() + 1;
        let mut place: Vec<Option<usize>> = vec![None; self.puts.len()];
        for (n, &i) in listed.iter().enumerate() {
            place[i] = Some(n + 1);
        }
        let mut first_above = vec![none_above; self.puts.len()];
        for &i in self.upwards.iter().rev() {
            let above = self.above[i].iter().map(|&a| place[a].unwrap_or(none_above).min(first_above[a]));
            first_above[i] = above.min().unwrap_or(none_above);
        }
        let mut last_below = vec![0; self.puts.len()];
        for &i in &self.upwards {
            let below = self.below[i].iter().map(|&b| place[b].unwrap_or(0).max(last_below[b]));
            last_below[i] = below.max().unwrap_or(0);
        }
        let mut concurrent = vec![false; self.puts.len()];
        // a put reaches all those listed before it when each of them has a put above it by then
        let mut covered_by = 0;
        for (n, &i) in listed.iter().enumerate() {
            concurrent[i] = covered_by > n + 1;
            covered_by = covered_by.max(first_above[i]);
        }
        // and all those listed after it reach it when each of them has a put below it from then on
        let mut rests_on = none_above;
        for (n, &i) in listed.iter().enumerate().rev() {
            concurrent[i] |= rests_on < n + 1;
            rests_on = rests_on.min(last_below[i]);
        }
        concurrent
    }

    /// The puts `takes` takes, each after those it reaches, the lowest `key` first among those free to come.
    fn ordered<O: Ord>(&self, takes: impl Fn(usize) -> bool, key: impl Fn(K) -> O) -> Vec<usize> {
        let mut waits: Vec<usize> = self.below.iter().map(Vec::len).collect();
        let mut free: Vec<usize> = (0..self.puts.len()).filter(|i| waits[*i] == 0).collect();
        let mut ready = BinaryHeap::new();
        let mut ordered = Vec::new();
        loop {
            // a put not taken holds nothing up: it is passed before the next one taken is chosen
            let passed = match free.pop() {
                Some(i) if takes(i) => {
                    ready.push(Reverse((key(self.puts[i]), i)));
                    continue;
                }
                Some(i) => i,
                None => {
                    let Some(Reverse((_, i))) = ready.pop() else { break };
                    ordered.push(i);
                    i
                }
            };
            for &a in &self.above[passed] {
                waits[a] -= 1;
                if waits[a] == 0 {
                    free.push(a);
                }
            }
        }
        ordered
    }
}

/// `puts`, each with whether it is unranged, in order: those hidden first, then those shown, each set ordered alone,
/// a put above those it reaches through `over` and otherwise by `key`, which no two puts share.
pub(super) fn place<'a, K, O>(puts: &[(K, bool)], over: impl Fn(K) -> &'a [K], key: impl Fn(K) -> O) -> Vec<Placed<K>>
where
    K: Copy + Ord + 'a,
    O: Ord,
{
    let (reached, index) = Reached::walk(puts.iter().map(|(at, _)| *at), over);
    let mut listed = vec![false; reached.puts.len()];
    let mut unranged = listed.clone();
    for (at, whole) in puts {
        if let Some(&i) = index.get(at) {
            listed[i] = true;
            unranged[i] = *whole;
        }
    }
    let hiders = reached.hiders(&unranged);
    let concurrent = reached.concurrent(|i| listed[i] && hiders[i].is_none());
    let mut placed = Vec::with_capacity(puts.len());
    for hidden in [true, false] {
        let ordered = reached.ordered(|i| listed[i] && hiders[i].is_some() == hidden, &key);
        placed.extend(ordered.into_iter().map(|i| Placed {
            at: reached.puts[i],
            hidden_by: hiders[i].map(|h| reached.puts[h]),
            concurrent: concurrent[i],
        }));
    }
    debug_assert_eq!(placed.len(), puts.len(), "over-references name only earlier entries, so they hold no cycle");
    placed
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::cmp::Ordering;

    use super::*;

    std::thread_local! {
        /// Comparisons of [Counted] ids and lists of over-references asked for.
        static STEPS: Cell<u64> = const { Cell::new(0) };
    }

    fn step() {
        STEPS.with(|s| s.set(s.get() + 1));
    }

    /// An id that counts what is asked of it: every map, set and heap of ids goes through its order.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Counted(usize);

    impl Ord for Counted {
        fn cmp(&self, other: &Self) -> Ordering {
            step();
            self.0.cmp(&other.0)
        }
    }

    impl PartialOrd for Counted {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }

    /// The steps `n` puts take, each over the one before it, every `unranged`-th over its whole run.
    fn steps(n: usize, unranged: usize) -> u64 {
        let over: Vec<Vec<Counted>> = (0..n).map(|i| i.checked_sub(1).map(Counted).into_iter().collect()).collect();
        let puts: Vec<(Counted, bool)> = (0..n).map(|i| (Counted(i), i % unranged == unranged - 1)).collect();
        STEPS.with(|s| s.set(0));
        let placed = place(
            &puts,
            |at| {
                step();
                over[at.0].as_slice()
            },
            |at| at,
        );
        assert_eq!(placed.len(), n, "every put has its place");
        STEPS.with(Cell::get)
    }

    /// Eight times the puts take at most sixteen times the steps: a logarithm on top of the count, never its square,
    /// which would take 64 times as many.
    #[test]
    fn steps_grow_with_the_puts_not_their_square() {
        for unranged in [usize::MAX, 10, 1] {
            let (few, many) = (steps(200, unranged), steps(1600, unranged));
            assert!(many < 16 * few, "one put in {unranged} unranged: {few} steps for 200 puts, {many} for 1600");
        }
    }
}
