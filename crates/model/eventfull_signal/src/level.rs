//! Levels of a wire and their codes on four planes: [Level], [LevelSet], [Alphabet].

use core::fmt;

/// The levels a signal's wires may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Alphabet {
    /// 0 and 1.
    Two,
    /// 0, 1, Z and X.
    Four,
    /// The nine levels of IEEE 1164: U, X, 0, 1, Z, W, L, H and `-`.
    Nine,
}

impl Alphabet {
    /// Whether `level` is one of its levels.
    pub fn holds(self, level: Level) -> bool {
        match self {
            Self::Two => level.code() < 2,
            Self::Four => level.code() < 4,
            Self::Nine => true,
        }
    }
}

/// The level of one wire.
///
/// Its code is four bits, one on each plane: `value` 1, `other` 2, `weak` 4, `special` 8. The planes `value` and
/// `other` alone read a level as 0, 1, Z or X, as `To_X01Z` of IEEE 1164 does: L as 0, H as 1, and W, U and `-` as X.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Level {
    /// 0, driven low.
    Zero = 0b0000,
    /// 1, driven high.
    One = 0b0001,
    /// Z, not driven.
    Z = 0b0010,
    /// X, driven both ways or unknown.
    X = 0b0011,
    /// L, pulled low.
    L = 0b0100,
    /// H, pulled high.
    H = 0b0101,
    /// W, pulled both ways or unknown.
    W = 0b0111,
    /// U, never driven yet.
    U = 0b1011,
    /// `-`, of no interest.
    DontCare = 0b1111,
}

impl Level {
    /// Every level, by code.
    pub const ALL: [Self; 9] = [
        Self::Zero,
        Self::One,
        Self::Z,
        Self::X,
        Self::L,
        Self::H,
        Self::W,
        Self::U,
        Self::DontCare,
    ];

    /// Its code: bit 0 on the plane `value`, bit 1 on `other`, bit 2 on `weak`, bit 3 on `special`.
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// The level of `code`; None for the seven codes no level has, which a reader takes as damage.
    pub fn of_code(code: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.code() == code)
    }

    /// Its letter as VHDL and VCD write it.
    pub const fn letter(self) -> char {
        match self {
            Self::Zero => '0',
            Self::One => '1',
            Self::Z => 'Z',
            Self::X => 'X',
            Self::L => 'L',
            Self::H => 'H',
            Self::W => 'W',
            Self::U => 'U',
            Self::DontCare => '-',
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.letter())
    }
}

/// A set of levels: those seen in a stretch of a signal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct LevelSet(u16);

impl LevelSet {
    /// No level.
    pub const EMPTY: Self = Self(0);

    /// `self` with `level`.
    #[must_use]
    pub const fn with(self, level: Level) -> Self {
        Self(self.0 | 1 << level.code())
    }

    /// The levels of either set.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether `level` is in it.
    pub const fn holds(self, level: Level) -> bool {
        self.0 >> level.code() & 1 == 1
    }

    /// Whether no level is in it.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}
