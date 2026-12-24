//! The sections of a track's inspector.

/// One section of a track's inspector, in the order of its rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum Section {
    /// What the track is, in one picture and a few lines.
    #[default]
    Overview,
    /// What its items, samples or cells hold.
    Contents,
    /// The type of its items.
    Type,
    /// Its chunks in the file.
    Storage,
    /// Its producer, settings and inputs, and the tracks made from it.
    MadeFrom,
    /// Its clock, the stretches it covers and the holes between them.
    Time,
}

impl Section {
    /// Every section, in the order of the rail.
    pub const ALL: [Self; 6] = [
        Self::Overview,
        Self::Contents,
        Self::Type,
        Self::Storage,
        Self::MadeFrom,
        Self::Time,
    ];

    /// Its name on the screen.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Contents => "Contents",
            Self::Type => "Type",
            Self::Storage => "Storage",
            Self::MadeFrom => "Made from",
            Self::Time => "Time",
        }
    }
}
