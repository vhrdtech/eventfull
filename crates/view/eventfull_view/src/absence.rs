//! Why a stretch of a lane shows no data, in the one word its lane, its head and its values say (TL-337).

use crate::holes::HoleKind;

/// Why there is no data at a place of a lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Absence {
    /// No run recorded the track there: nothing listened (TL-277).
    NotRecording,
    /// A run recorded the events track, and no event came.
    NoEvents,
    /// Its track is not in the project yet (TL-171).
    NotYet,
    /// The track is computed over a span of its input alone, and this is outside it (TL-363).
    NotComputed,
    /// Data is missing from what a run recorded (TL-230).
    Hole(HoleKind),
}

impl Absence {
    /// The word for it, the only one a view writes.
    pub const fn word(self) -> &'static str {
        match self {
            Self::NotRecording => "not recording",
            Self::NoEvents => "no events",
            Self::NotYet => "no data yet",
            Self::NotComputed => "not computed",
            Self::Hole(HoleKind::Missing) => "missing",
            Self::Hole(HoleKind::Backfill) => "incomplete",
            Self::Hole(HoleKind::Damaged) => "damaged",
            Self::Hole(HoleKind::Pruned) => "pruned",
            Self::Hole(HoleKind::Gap) => "gap",
            Self::Hole(HoleKind::Evicted) => "dropped",
            Self::Hole(HoleKind::PastWindow) => "past the window",
            Self::Hole(HoleKind::Unjudged) => "not judged",
            Self::Hole(HoleKind::KeptFull) => "no room to keep",
            Self::Hole(HoleKind::LetGo) => "let go",
            Self::Hole(HoleKind::NotOnDisk) => "never on disk",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Absence;
    use crate::holes::HoleKind;

    /// Each case has a word of its own, and none says only "no data".
    #[test]
    fn each_case_has_its_own_word() {
        let mut words: Vec<&str> = [Absence::NotRecording, Absence::NoEvents, Absence::NotYet, Absence::NotComputed]
            .into_iter()
            .chain(HoleKind::ALL.map(Absence::Hole))
            .map(Absence::word)
            .collect();
        assert!(!words.contains(&"no data"), "{words:?}");
        let cases = words.len();
        words.sort_unstable();
        words.dedup();
        assert_eq!(words.len(), cases, "{words:?}");
    }
}
