//! How an export is written: the options every format shares.

use core::fmt;

/// Most decimals [Options::decimals] may ask for.
pub const DECIMALS_MAX: u8 = 17;

/// What stands between two cells of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Separator {
    /// `,`
    #[default]
    Comma,
    /// `;`, which spreadsheets expect where the decimal mark is a comma.
    Semicolon,
    /// A tab.
    Tab,
}

impl Separator {
    /// The character.
    pub const fn char(self) -> char {
        match self {
            Self::Comma => ',',
            Self::Semicolon => ';',
            Self::Tab => '\t',
        }
    }
}

/// The mark before a number's decimals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DecimalMark {
    /// `1.5`
    #[default]
    Point,
    /// `1,5`
    Comma,
}

/// How a line ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineEnd {
    /// `\n`
    #[default]
    Lf,
    /// `\r\n`, as RFC 4180 has it.
    CrLf,
}

impl LineEnd {
    /// The characters.
    pub const fn text(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
        }
    }
}

/// Where a column's unit is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Units {
    /// Behind the name: `Frequency (Hz)`.
    #[default]
    Header,
    /// In a row of their own under the names.
    Row,
    /// Nowhere.
    None,
}

/// How a time is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimeForm {
    /// Seconds from the table's start.
    #[default]
    Relative,
    /// A UTC date and time.
    Absolute,
    /// The clock's own ticks.
    Ticks,
}

/// How an export is written. A format uses those its [FormatInfo](crate::FormatInfo) names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// Between two cells.
    pub separator: Separator,
    /// Before a number's decimals.
    pub decimal: DecimalMark,
    /// At the end of a line.
    pub line_end: LineEnd,
    /// Where units go.
    pub units: Units,
    /// How times are written.
    pub time: TimeForm,
    /// Decimals of a number that is not whole, at most [DECIMALS_MAX]; `None`: as many as keep it exact.
    pub decimals: Option<u8>,
    /// Whether the table's facts are written: what it is of, how it was made.
    pub provenance: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            separator: Separator::default(),
            decimal: DecimalMark::default(),
            line_end: LineEnd::default(),
            units: Units::default(),
            time: TimeForm::default(),
            decimals: None,
            provenance: true,
        }
    }
}

impl Options {
    /// Checks that the options agree with each other.
    ///
    /// # Errors
    ///
    /// The first rule they break.
    pub fn check(&self) -> Result<(), OptionsError> {
        if self.separator == Separator::Comma && self.decimal == DecimalMark::Comma {
            return Err(OptionsError::SameMark);
        }
        if self.decimals.is_some_and(|n| n > DECIMALS_MAX) {
            return Err(OptionsError::Decimals);
        }
        Ok(())
    }
}

/// Why options are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionsError {
    /// A comma would separate the cells and stand before the decimals.
    SameMark,
    /// More than [DECIMALS_MAX] decimals.
    Decimals,
}

impl fmt::Display for OptionsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SameMark => write!(f, "a comma cannot be both the separator and the decimal mark"),
            Self::Decimals => write!(f, "at most {DECIMALS_MAX} decimals"),
        }
    }
}

impl core::error::Error for OptionsError {}
