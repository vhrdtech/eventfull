//! What the owned types answer about themselves.

use eventfull_module_api::misleads;

use crate::{
    CanFramesOwned, CellsOwned, DataOwned, ExportErrorOwned, LevelsOwned, SENTENCE_MAX, ShapeKind, ShapeOwned, StepOwned, Stored,
    ValuesOwned,
};

/// `text` as a dialog can show it: each character that misleads is a space, and what is over [SENTENCE_MAX] is cut.
pub fn sentence(text: &str) -> String {
    // a space is one byte, so the text only gets shorter
    let mut text: String = text.chars().map(|c| if misleads(c) { ' ' } else { c }).collect();
    if text.len() > SENTENCE_MAX {
        text.truncate(text.floor_char_boundary(SENTENCE_MAX - '…'.len_utf8()));
        text.push('…');
    }
    text
}

impl ExportErrorOwned {
    /// The error with every text as [sentence] gives it.
    #[must_use]
    pub fn with_sentences(self) -> Self {
        match self {
            Self::Unfit { place, reason } => Self::Unfit { place, reason: sentence(&reason) },
            Self::Setting { group, field, reason } => Self::Setting {
                group: sentence(&group),
                field: sentence(&field),
                reason: sentence(&reason),
            },
            Self::TooLarge { reason } => Self::TooLarge { reason: sentence(&reason) },
            Self::BadBlock { reason } => Self::BadBlock { reason: sentence(&reason) },
            Self::Failed { reason } => Self::Failed { reason: sentence(&reason) },
            Self::NoFormat | Self::NoJob | Self::Busy { .. } | Self::Unknown(_) => self,
        }
    }
}

impl ShapeOwned {
    /// The kind of track; none for one this version does not know.
    pub const fn kind(&self) -> Option<ShapeKind> {
        match self {
            Self::Table { .. } => Some(ShapeKind::Table),
            Self::Samples { .. } => Some(ShapeKind::Samples),
            Self::CanFrames { .. } => Some(ShapeKind::CanFrames),
            Self::Levels { .. } => Some(ShapeKind::Levels),
            Self::Grid { .. } => Some(ShapeKind::Grid),
            Self::SampleBlocks { .. } => Some(ShapeKind::SampleBlocks),
            Self::SignalBlocks { .. } => Some(ShapeKind::SignalBlocks),
            Self::Unknown(_) => None,
        }
    }

    /// How many columns, channels, buses or signals it has: of a bank those that are written. A grid has one part, its cells.
    pub fn parts(&self) -> usize {
        match self {
            Self::Table { columns, .. } => columns.len(),
            Self::Samples { channels, .. } | Self::SampleBlocks { channels, .. } => channels.len(),
            Self::CanFrames { buses, .. } => buses.len(),
            Self::Levels { signals, .. } => signals.len(),
            Self::Grid { .. } => 1,
            Self::SignalBlocks { signals, picked, .. } => {
                if picked.is_empty() {
                    usize::try_from(*signals).unwrap_or(usize::MAX)
                } else {
                    picked.len()
                }
            }
            Self::Unknown(_) => 0,
        }
    }

    /// How many rows, frames, changes or steps come, where known.
    pub const fn length(&self) -> Option<u64> {
        match self {
            Self::Table { rows, .. } => *rows,
            Self::Samples { frames, .. } | Self::CanFrames { frames, .. } | Self::SampleBlocks { frames, .. } => *frames,
            Self::Levels { changes, .. } => *changes,
            Self::Grid { steps, .. } => *steps,
            // a bank goes by time: how many changes it has in the span is not known beforehand
            Self::SignalBlocks { .. } | Self::Unknown(_) => None,
        }
    }
}

impl Stored {
    /// The bytes a value travels in; none for a type this version does not know.
    pub const fn size(self) -> Option<usize> {
        match self {
            Self::I8 | Self::U8 => Some(1),
            Self::I16 | Self::U16 => Some(2),
            Self::I24 | Self::I32 | Self::U32 | Self::F32 => Some(4),
            Self::I64 | Self::U64 | Self::F64 => Some(8),
            Self::Unknown(_) => None,
        }
    }
}

impl DataOwned {
    /// The bytes of the data, as [BLOCK_BYTES_MAX](crate::BLOCK_BYTES_MAX) counts them: each value in its own type.
    pub fn size(&self) -> usize {
        match self {
            Self::Table(cells) => cells.iter().map(CellsOwned::size).sum(),
            Self::Samples { values, .. } => values.size(),
            Self::CanFrames(frames) => frames.size(),
            Self::Levels(levels) => levels.size(),
            Self::Grid(steps) => steps.ticks.len() * 8 + steps.values.size(),
            Self::Unknown(_) => 0,
        }
    }
}

impl CellsOwned {
    /// The bytes of the cells, one for each state that is written down.
    pub fn size(&self) -> usize {
        self.states.len() + self.values.size()
    }
}

impl CanFramesOwned {
    fn size(&self) -> usize {
        self.ticks.len() * 8
            + self.buses.len() * 2
            + self.ids.len() * 4
            + self.flags.len()
            + self.lens.len()
            + self.ends.len() * 4
            + self.bytes.len()
    }
}

impl LevelsOwned {
    fn size(&self) -> usize {
        self.ticks.len() * 8 + self.signals.len() * 2 + self.levels.len()
    }
}

impl ValuesOwned {
    /// How many values there are. Of a type made of two lists, the length of the first.
    pub fn len(&self) -> usize {
        match self {
            Self::Bool(v) => v.len(),
            Self::I8(v) => v.len(),
            Self::U8(v) => v.len(),
            Self::I16(v) => v.len(),
            Self::U16(v) => v.len(),
            Self::I32(v) => v.len(),
            Self::U32(v) => v.len(),
            Self::I64(v) => v.len(),
            Self::U64(v) => v.len(),
            Self::I128(v) => v.len(),
            Self::F32(v) => v.len(),
            Self::F64(v) => v.len(),
            Self::Decimal { mantissas, .. } => mantissas.len(),
            Self::Ratio { nums, .. } => nums.len(),
            Self::Bytes { ends, .. } => ends.len(),
            Self::Unknown(_) => 0,
        }
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The bytes of the values.
    pub fn size(&self) -> usize {
        match self {
            Self::Bool(_) | Self::I8(_) | Self::U8(_) => self.len(),
            Self::I16(_) | Self::U16(_) => self.len() * 2,
            Self::I32(_) | Self::U32(_) | Self::F32(_) => self.len() * 4,
            Self::I64(_) | Self::U64(_) | Self::F64(_) => self.len() * 8,
            Self::I128(_) => self.len() * 16,
            Self::Decimal { mantissas, exponents } => mantissas.len() * 16 + exponents.len(),
            Self::Ratio { nums, dens } => nums.len() * 16 + dens.len() * 8,
            Self::Bytes { ends, bytes } => ends.len() * 4 + bytes.len(),
            Self::Unknown(_) => 0,
        }
    }
}

impl StepOwned {
    /// The bytes of all pieces.
    pub fn size(&self) -> usize {
        self.pieces.iter().map(|piece| piece.bytes.len()).sum()
    }
}
