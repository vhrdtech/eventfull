//! What a value was before, under every name it had.

use exact_units::{Count, units};

use super::StoredPathVersion;
use crate::Store;

/// One version on a value's way to where it is now.
#[derive(Debug, Clone, PartialEq)]
pub struct PathStep {
    /// The path it was at
    pub path: String,
    pub version: StoredPathVersion,
}

/// The versions of a value, those before a move under the name it had then ([Store::path_trail]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PathTrail {
    /// The newest first
    pub steps: Vec<PathStep>,
    /// Whether there are older ones
    pub more: bool,
}

impl Store {
    /// At most `count` versions in force of what is at `path`, the newest first, followed back through its moves: before a
    /// move come the versions of the path it was moved from, never those of a value it was moved over
    /// ([Store::path_versions] has them, and says which a store open to read knows).
    pub fn path_trail(&self, path: &str, count: Count<units::Item, u32>) -> PathTrail {
        let count_max = count.get() as usize;
        self.inner.project.inner().with_model(|m| {
            let mut trail = PathTrail::default();
            let mut at = path;
            // each move leads to entries before its own, so names moved in a circle end too
            let mut before: Option<u64> = None;
            loop {
                let versions: Vec<_> = m.path_versions(at).filter(|v| before.is_none_or(|b| v.by.place < b)).collect();
                let mut moved = None;
                for v in versions.into_iter().rev() {
                    if trail.steps.len() == count_max {
                        trail.more = true;
                        return trail;
                    }
                    trail.steps.push(PathStep { path: at.to_owned(), version: v.into() });
                    if let Some(from) = v.moved_from {
                        moved = Some((from, v.by.place));
                        break;
                    }
                }
                let Some((from, place)) = moved else { return trail };
                at = from;
                before = Some(place);
            }
        })
    }
}
