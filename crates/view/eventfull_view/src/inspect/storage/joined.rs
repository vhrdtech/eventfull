//! A list in order that stays within a bound: past it, neighbours are joined two by two.

/// What a [`Joined`] list holds: a stretch that can take the one after it.
pub(super) trait Join: Clone {
    /// Takes `next`, the stretch after this one.
    fn join(&mut self, next: &Self);
}

/// Stretches in order, at most `max` of them, each of up to `per` of those pushed.
#[derive(Debug, Clone)]
pub(super) struct Joined<T> {
    max: usize,
    /// Pushed stretches one entry holds before the next starts: a power of two
    per: u64,
    /// Each with how many were pushed into it
    list: Vec<(T, u64)>,
}

impl<T: Join> Joined<T> {
    /// An empty list of at most `max` entries, 2 and up.
    pub(super) fn new(max: usize) -> Self {
        Self { max: max.max(2), per: 1, list: Vec::new() }
    }

    /// Adds `one` at the end.
    pub(super) fn push(&mut self, one: T) {
        if self.list.len() >= self.max && self.list.last().is_some_and(|(_, n)| *n >= self.per) {
            self.per = self.per.saturating_mul(2);
            self.list = self
                .list
                .chunks(2)
                .filter_map(|pair| {
                    let ((first, n), rest) = pair.split_first()?;
                    let mut joined = (first.clone(), *n);
                    for (next, n) in rest {
                        joined.0.join(next);
                        joined.1 += n;
                    }
                    Some(joined)
                })
                .collect();
        }
        match self.list.last_mut().filter(|(_, n)| *n < self.per) {
            Some((last, n)) => {
                last.join(&one);
                *n += 1;
            }
            None => self.list.push((one, 1)),
        }
    }

    /// The newest entry, with whatever was joined into it.
    pub(super) fn last_mut(&mut self) -> Option<&mut T> {
        self.list.last_mut().map(|(t, _)| t)
    }

    /// The entries in order.
    pub(super) fn iter(&self) -> impl Iterator<Item = &T> {
        self.list.iter().map(|(t, _)| t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Join for std::ops::Range<u32> {
        fn join(&mut self, next: &Self) {
            assert_eq!(self.end, next.start, "neighbours are joined, in order");
            self.end = next.end;
        }
    }

    #[test]
    fn a_list_stays_within_its_bound_and_loses_nothing() {
        for (max, n) in [(2, 1), (2, 1000), (3, 1000), (5, 999), (8, 8), (8, 9)] {
            let mut list = Joined::new(max);
            for i in 0..n {
                list.push(i..i + 1);
            }
            let all: Vec<_> = list.iter().cloned().collect();
            assert!((1..=max).contains(&all.len()), "{n} in {max}: {}", all.len());
            assert_eq!((all.first().map(|r| r.start), all.last().map(|r| r.end)), (Some(0), Some(n)));
            assert!(all.iter().zip(all.iter().skip(1)).all(|(a, b)| a.end == b.start));
            assert!(all.len() * 4 >= max.min(n as usize), "not joined more than the bound asks");
        }
    }
}
