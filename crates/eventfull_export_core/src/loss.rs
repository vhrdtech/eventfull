//! What a format does not hold exactly, said before the export.

use core::fmt;

/// One thing an export does not keep exactly, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loss {
    /// The column it is in, from 0; `None`: the whole table.
    pub column: Option<usize>,
    /// What is not kept.
    pub kind: LossKind,
}

/// What an export does not keep exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LossKind {
    /// Numbers are rounded to so many decimals, as the options ask.
    Decimals(u8),
    /// Ratios whose decimals never end are rounded to [RATIO_DIGITS](crate::RATIO_DIGITS) digits.
    RatioRounded,
    /// Ratios are rounded to a double-precision number.
    RatioToDouble,
    /// Numbers of more than so many digits are written as text.
    LongNumberAsText(u8),
    /// Not a number, infinity and numbers outside a spreadsheet's range are written as text.
    OutOfRangeAsText,
    /// Text of more than so many characters is cut.
    TextCut(u32),
    /// Text a spreadsheet would run as a formula gets a `'` in front.
    FormulaMark,
    /// The clock has no date: times are written as seconds from the start.
    NoDate,
    /// Times are rounded to the nanosecond.
    TimeRounded,
    /// Dates are written as text, which keeps the nanoseconds.
    DateAsText,
}

impl fmt::Display for LossKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decimals(n) => write!(f, "Numbers are rounded to {n} decimals, as set."),
            Self::RatioRounded => write!(f, "Numbers whose decimals never end are rounded to {} digits.", crate::RATIO_DIGITS),
            Self::RatioToDouble => write!(f, "Numbers whose decimals never end are rounded to about 16 digits."),
            Self::LongNumberAsText(n) => write!(f, "Numbers of more than {n} digits are written as text, to stay exact."),
            Self::OutOfRangeAsText => write!(f, "Infinity, NaN and numbers beyond a spreadsheet's range are written as text."),
            Self::TextCut(n) => write!(f, "Text of more than {n} characters is cut."),
            Self::FormulaMark => write!(f, "Text that a spreadsheet would run as a formula gets a ' in front."),
            Self::NoDate => write!(f, "The clock has no date. Times are written as seconds from the start."),
            Self::TimeRounded => write!(f, "Times are rounded to the nanosecond."),
            Self::DateAsText => write!(f, "Dates are written as text: a spreadsheet's own dates would lose the nanoseconds."),
        }
    }
}
