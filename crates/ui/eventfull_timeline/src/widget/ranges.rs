//! The value ranges lanes share: an overlay's series on one range, by the rules of its lanes (TL-45, TL-308).

use eventfull_store::{Store, Tracks};
use eventfull_view::series::{Extents, RangeRule, ValueAxisState};

use crate::lane::layout::{LaneAsk, RangeKey};
use crate::lane::reads::Readers;
use crate::widget::list::away::Remotes;

/// Holds each value range the lanes `asks` share at the bounds of its first lane defined with some
/// ([RangeRule::Bounds]): every lane on the range follows that rule. A range follows the window as its first lane that
/// does, and is symmetric, or has zero in it, where one of its lanes is (TL-308).
pub(crate) fn hold_shared(asks: &mut [LaneAsk]) {
    for i in 0..asks.len() {
        if let Some(LaneAsk { range: Some(key), auto, symmetric, with_zero, .. }) = asks.get(i)
            && (auto.follows() || *symmetric || *with_zero)
        {
            let (key, auto, symmetric, with_zero) = (*key, *auto, *symmetric, *with_zero);
            for a in asks.iter_mut().filter(|a| a.range == Some(key)) {
                a.symmetric |= symmetric;
                a.with_zero |= with_zero;
                if !a.auto.follows() {
                    a.auto = auto;
                }
            }
        }
    }
    for i in 0..asks.len() {
        let Some(LaneAsk { range: Some(key), follow: rule @ RangeRule::Bounds(_), .. }) = asks.get(i) else {
            continue;
        };
        let (key, rule) = (*key, *rule);
        for a in asks.iter_mut().filter(|a| a.range == Some(key)) {
            a.follow = rule;
        }
    }
}

/// Fills `ranges` with the value range of each key `asks` share: the data of every series track of the key, merged.
/// A key's room is kept while the request asks for it; a track that does not open adds nothing. A range held at bounds
/// ([hold_shared]) is fitted to no data: each track's own axis is at them. One that follows the window is fitted by
/// [share_shown].
///
/// Of the lanes `all` those of `due` are laid out now, each with every lane of its range: the other ranges stay. `kept`
/// has the view each lane reads for.
pub(crate) fn share_ranges(
    store: &Store,
    readers: &mut Readers,
    tracks: &Tracks,
    (all, due, kept): (&[LaneAsk], &[LaneAsk], Option<&Remotes>),
    ranges: &mut Vec<(RangeKey, ValueAxisState)>,
) {
    ranges.retain(|(k, _)| all.iter().any(|a| a.range == Some(*k)));
    for (_, v) in ranges.iter_mut().filter(|(k, _)| due.iter().any(|a| a.range == Some(*k))) {
        v.fitted.get_or_insert_with(Extents::default).clear();
    }
    for ask in due {
        let (Some(key), Some(facts)) = (ask.range, tracks.get(ask.track)) else {
            continue;
        };
        let at = ranges.iter().position(|(k, _)| *k == key).unwrap_or_else(|| {
            ranges.push((key, ValueAxisState { fitted: Some(Extents::default()), ..ValueAxisState::default() }));
            ranges.len() - 1
        });
        if let Some((_, v)) = ranges.get_mut(at) {
            (v.auto, v.symmetric, v.with_zero) = (ask.auto, ask.symmetric, ask.with_zero);
        }
        if ask.auto.follows() {
            continue;
        }
        if matches!(ask.follow, RangeRule::Bounds(_)) {
            if let Some((_, v)) = ranges.get_mut(at) {
                v.fitted = None;
            }
            continue;
        }
        let extents = Remotes::read(kept, ask.track, || readers.series_extents(store, facts));
        if let (Ok(extents), Some((_, v))) = (extents, ranges.get_mut(at)) {
            v.fitted.get_or_insert_with(Extents::default).merge(extents);
            if let (Some(gone), Some(all)) = (readers.gone_extents(facts), &mut v.fitted) {
                all.merge(&gone);
            }
        }
    }
}

/// Fits each shared range that follows the window (TL-308) to the samples its lanes show, together: each series lane laid
/// out on its own first, by `lay`, which answers the data it drew. A range of no lane of `asks` stays.
pub(crate) fn share_shown(asks: &[LaneAsk], ranges: &mut [(RangeKey, ValueAxisState)], mut lay: impl FnMut(&LaneAsk, &mut Extents)) {
    let is_asked = |key: RangeKey| asks.iter().any(|a| a.range == Some(key));
    for (key, v) in ranges.iter_mut().filter(|(k, v)| v.auto.follows() && is_asked(*k)) {
        let mut shown = v.fitted.take().unwrap_or_default();
        for ask in asks.iter().filter(|a| a.range == Some(*key)) {
            lay(ask, &mut shown);
        }
        v.fitted = Some(shown);
    }
}
