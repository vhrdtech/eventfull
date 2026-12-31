//! The late items' index against a sorted list, past the sizes of its blocks of summaries.

use std::sync::Arc;

use proptest::prelude::*;

use super::index::{LateIndex, LateItem, LateItems};

/// `n` items of source `source` from a multiplicative sequence: starts collide, some items are long.
fn items(source: usize, n: usize, seed: u64) -> Vec<LateItem> {
    let mut x = seed | 1;
    (0..n as u64)
        .map(|ordinal| {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let start = i64::try_from(x >> 40).expect("24 bits") % i64::try_from(n + 1).expect("a few");
            let len = if (x >> 33).trailing_zeros() >= 6 {
                5000
            } else {
                i64::try_from(x >> 36 & 7).expect("3 bits")
            };
            let flags = u32::from((x >> 50).trailing_zeros() >= 8) << (x >> 60);
            LateItem { source, ordinal, start, end: start + len, flags }
        })
        .collect()
}

fn sorted(mut all: Vec<LateItem>) -> Vec<LateItem> {
    all.sort_by_key(|i| (i.start, i.source, i.ordinal));
    all
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    #[test]
    fn an_index_answers_as_a_sorted_list(
        (n, m) in (0usize..9000, 0usize..300),
        seed in any::<u64>(),
        cuts in prop::collection::vec((0.0f64..=1.0, 0.0f64..=1.0), 1..20),
    ) {
        let (sealed, open) = (items(0, n, seed), items(1, m, seed ^ 0x55));
        let (a, b) = sealed.split_at(n / 3);
        let whole = LateItems {
            sealed: Arc::new(LateIndex::new(a.to_vec()).merge(&LateIndex::new(b.to_vec()))),
            open: Arc::new(LateIndex::new(open.clone())),
        };
        let want = sorted(sealed.iter().chain(&open).copied().collect());
        prop_assert_eq!(whole.len(), want.len());
        prop_assert_eq!(whole.iter(0..want.len()).collect::<Vec<_>>(), want.clone());
        for (x, y) in cuts {
            let at = |f: f64| ((want.len() as f64 * f) as usize).min(want.len());
            let r = at(x.min(y))..at(x.max(y));
            let part = want.get(r.clone()).expect("within");
            let mut back: Vec<_> = whole.iter(r.clone()).rev().collect();
            back.reverse();
            prop_assert_eq!(&back[..], part);
            prop_assert_eq!(whole.get(r.start), want.get(r.start).copied());
            let node = whole.node(r.clone()).map(|s| (s.first_tick, s.last_tick, s.latest_end, s.flags));
            let naive = part.first().zip(part.last()).map(|(f, l)| {
                (f.start, l.start, part.iter().map(|i| i.end).max().unwrap_or(0), part.iter().fold(0, |f, i| f | i.flags))
            });
            prop_assert_eq!(node, naive);
            let Some(i) = want.get(r.start) else { continue };
            prop_assert_eq!(whole.below(i.start), want.partition_point(|w| w.start < i.start));
            prop_assert_eq!(whole.through(i.start), want.partition_point(|w| w.start <= i.start));
            prop_assert_eq!(whole.find(i.source, i.ordinal, (i.start, i.start)), Some(r.start));
            let mut late = Vec::new();
            whole.ending_after(r.clone(), i.start + 4000, &mut late);
            prop_assert_eq!(late, r.clone().filter(|p| want.get(*p).is_some_and(|w| w.end > i.start + 4000)).collect::<Vec<_>>());
        }
        // one item gone: they differ from its start on, whichever index holds the others
        if let Some(gone) = sealed.last() {
            let less = LateItems { sealed: Arc::new(whole.sealed.retain(|i| i != gone)), open: Arc::clone(&whole.open) };
            let from = less.differs_from(&whole);
            prop_assert!(from.is_some_and(|t| t >= gone.start), "{:?} for {:?}", from, gone);
            let same = LateItems { sealed: Arc::new(whole.sealed.merge(&whole.open)), open: Arc::default() };
            prop_assert_eq!(same.differs_from(&whole), None);
        }
    }
}
