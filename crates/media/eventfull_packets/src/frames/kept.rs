//! The groups of frames read and kept, the least recently used dropped past a bound.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::Frame;

/// Groups kept read. A picture lane that tiles frames between keys touches fewer groups than it lays tiles, 1024 at
/// most (`eventfull_view`'s `TILES_MAX`); a player touches a few about its playhead.
pub(super) const GROUPS_KEPT_MAX: usize = 1280;

/// One group kept.
#[derive(Debug)]
struct Group {
    frames: Arc<[Frame]>,
    /// The use count at its last use
    used: u64,
}

/// The groups read, each by the ordinal of the anchor after it.
#[derive(Debug, Default)]
pub(super) struct Kept {
    groups: BTreeMap<u64, Group>,
    /// Uses so far: each get and put counts one
    uses: u64,
}

impl Kept {
    /// Group `g`'s frames, where it is kept: a use.
    pub(super) fn get(&mut self, g: u64) -> Option<Arc<[Frame]>> {
        self.uses += 1;
        let group = self.groups.get_mut(&g)?;
        group.used = self.uses;
        Some(Arc::clone(&group.frames))
    }

    /// Whether group `g` is kept; not a use.
    pub(super) fn contains(&self, g: u64) -> bool {
        self.groups.contains_key(&g)
    }

    /// Keep group `g`, the least recently used dropped past [GROUPS_KEPT_MAX].
    pub(super) fn put(&mut self, g: u64, frames: Arc<[Frame]>) {
        self.uses += 1;
        self.groups.insert(g, Group { frames, used: self.uses });
        if self.groups.len() > GROUPS_KEPT_MAX
            && let Some(oldest) = self.groups.iter().min_by_key(|(_, k)| k.used).map(|(g, _)| *g)
        {
            self.groups.remove(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use eventfull_time::Ticks;

    use super::{GROUPS_KEPT_MAX, Kept};
    use crate::frames::Frame;

    fn group() -> Arc<[Frame]> {
        Arc::new([Frame { start: 0, keyframe: true, duration: Ticks(1) }])
    }

    #[test]
    fn the_least_recently_used_group_goes_first() {
        let mut kept = Kept::default();
        let past = GROUPS_KEPT_MAX as u64;
        for g in 0..past {
            kept.put(g, group());
        }
        assert!(kept.get(0).is_some(), "group 0 used again");
        kept.put(past, group());
        assert!(kept.contains(0) && !kept.contains(1), "group 1 was the least recently used");
        assert!(kept.contains(past));
    }
}
