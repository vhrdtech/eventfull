//! What a format does not hold exactly, said before the export.

use core::fmt;

/// One thing an export does not keep exactly, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loss {
    /// The column it is in, from 0, or the channel of samples; `None`: the whole export.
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
    /// Times are given in steps of so much, such as `1 µs`.
    TimeSteps(&'static str),
    /// Decimals are written as text: their number of decimals differs from row to row.
    DecimalAsText,
    /// Not a number and infinity are written as text.
    NotFiniteAsText,
    /// Whole numbers beyond 2^53 are written in full, but many programs read them rounded.
    ReadRounded,
    /// Frames not recorded are written as silence: how many, where the source knows.
    MissingAsSilence(Option<u64>),
    /// The format has no place for this, such as `the unit`.
    NotHeld(&'static str),
    /// The format asks for this, which is not recorded; it is written as 0. Such as `the checksum`.
    AskedAsZero(&'static str),
    /// Names are changed to what the format allows.
    NamesChanged,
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
            Self::TimeSteps(step) => write!(f, "Times are given in steps of {step}."),
            Self::DecimalAsText => write!(f, "Decimal numbers are written as text: the number of decimals differs from row to row."),
            Self::NotFiniteAsText => write!(f, "Infinity and NaN are written as text."),
            Self::ReadRounded => write!(f, "Whole numbers beyond 2^53 are written in full, but many programs read them rounded."),
            Self::MissingAsSilence(None) => write!(f, "Frames that were not recorded are written as silence."),
            Self::MissingAsSilence(Some(1)) => write!(f, "1 frame that was not recorded is written as silence."),
            Self::MissingAsSilence(Some(n)) => write!(f, "{n} frames that were not recorded are written as silence."),
            Self::NotHeld(what) => write!(f, "The format has no place for {what}."),
            Self::AskedAsZero(what) => write!(f, "The format asks for {what}, which is not recorded. It is written as 0."),
            Self::NamesChanged => write!(f, "Names are changed where the format does not allow their characters or length."),
        }
    }
}
