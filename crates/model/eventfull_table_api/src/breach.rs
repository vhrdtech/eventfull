//! How the other side broke the contract.

use core::fmt;

/// What a [Breach] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum What {
    /// The tables of a message.
    Table,
    /// The columns.
    Column,
    /// The unit of a column, a condition or an axis.
    Unit,
    /// The role of a column.
    Role,
    /// The choices of a column.
    Choice,
    /// The conditions.
    Condition,
    /// The axes of a grid, or their places.
    Axis,
    /// The notes.
    Note,
    /// What a reader left out.
    LeftOut,
    /// The bands of an answer or of a setting.
    Band,
    /// The pairs of bands of an answer.
    BandPair,
    /// The marks of an answer, or the places and regions of a setting.
    Mark,
    /// The figures of an answer.
    Figure,
    /// The limits of numbers in an answer.
    Limit,
    /// The values of the settings groups.
    Setting,
    /// The texts of a message together.
    Texts,
    /// The rows of a table.
    Row,
    /// The bytes of a block.
    Block,
    /// How much of the work is done.
    Progress,
    /// The guesses about a file.
    Guess,
    /// The tracks a chart is told of.
    Track,
    /// The properties a chart is told of.
    Property,
    /// The panes under an overlay.
    Ground,
    /// The size and the zoomed panes of a picture.
    View,
    /// The recordings of a file.
    Recording,
    /// When a recording started.
    Start,
    /// The clocks of a recording.
    Clock,
    /// The bundles with the types of a recording.
    Bundle,
    /// The bytes of these bundles.
    Definition,
    /// The value that tells programs of a recording.
    About,
}

impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Table => "tables",
            Self::Column => "columns",
            Self::Unit => "units",
            Self::Role => "column roles",
            Self::Choice => "choices",
            Self::Condition => "conditions",
            Self::Axis => "axes",
            Self::Note => "notes",
            Self::LeftOut => "things left out",
            Self::Band => "bands",
            Self::BandPair => "pairs of bands",
            Self::Mark => "marks",
            Self::Figure => "figures",
            Self::Limit => "limits",
            Self::Setting => "settings",
            Self::Texts => "bytes of text",
            Self::Row => "rows",
            Self::Block => "bytes of a block",
            Self::Progress => "progress",
            Self::Guess => "guesses",
            Self::Track => "tracks",
            Self::Property => "properties",
            Self::Ground => "panes of the app",
            Self::View => "the size or the zoom",
            Self::Recording => "recordings",
            Self::Start => "start times",
            Self::Clock => "clocks",
            Self::Bundle => "bundles of types",
            Self::Definition => "bytes of definitions",
            Self::About => "bytes that tell of a recording",
        })
    }
}

/// How the other side broke the contract. No variant holds a text of the other side, which nobody has checked.
///
/// A host ends the job, and the module where it goes on. A module answers `BadCall`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Breach {
    /// There are more than allowed.
    TooMany {
        /// Of what.
        what: What,
        /// How many there are, or more than this.
        has: u64,
        /// The most allowed.
        max: u64,
    },
    /// There is none, or fewer than needed.
    TooFew(What),
    /// A text is blank, too long, or has a character that misleads.
    Text(What),
    /// The same is there twice.
    Twice(What),
    /// It names a place that is not there.
    NoPlace(What),
    /// It is not of the kind, the unit or the order it must have.
    Unfit(What),
    /// A pair of bands names the greater place first, or one band twice.
    PairOrder,
    /// It is of a kind that is newer than this version.
    Newer(What),
    /// A number is not finite, or lies outside its bounds.
    Number(What),
    /// The cells of a column are not of its kind, or not as many as the other columns have.
    Cells {
        /// The column's place in its table.
        column: usize,
    },
    /// A table ends with fewer rows than it was to have.
    Short {
        /// The rows that came.
        rows: u64,
        /// The rows it was to have.
        said: u64,
    },
    /// A call or an answer that was not due.
    OutOfTurn,
    /// [IDLE_STEPS_MAX](crate::IDLE_STEPS_MAX) answers in a row gave nothing and got no further.
    Idle,
}

impl fmt::Display for Breach {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooMany { what, has, max } => write!(f, "{has} {what}, at most {max} are allowed"),
            Self::TooFew(what) => write!(f, "too few {what}"),
            Self::Text(what) => write!(f, "a text of the {what} is blank, too long or has an invisible character"),
            Self::Twice(what) => write!(f, "two of the {what} are the same"),
            Self::NoPlace(what) => write!(f, "one of the {what} is named and not there"),
            Self::Unfit(what) => write!(f, "one of the {what} does not go with the rest"),
            Self::PairOrder => f.write_str("a pair of bands names one band twice, or the greater place first"),
            Self::Newer(what) => write!(f, "one of the {what} is of a kind this version does not know"),
            Self::Number(what) => write!(f, "a number of the {what} is not finite or outside its bounds"),
            Self::Cells { column } => write!(f, "the cells of column {} are not what was said", column.saturating_add(1)),
            Self::Short { rows, said } => write!(f, "a table ends after {rows} of {said} rows"),
            Self::OutOfTurn => f.write_str("a call or an answer that was not due"),
            Self::Idle => write!(f, "{} answers in a row gave nothing", crate::IDLE_STEPS_MAX),
        }
    }
}

impl core::error::Error for Breach {}

/// `breach` unless it is `right`.
///
/// # Errors
///
/// It is not.
pub fn require(right: bool, breach: Breach) -> Result<(), Breach> {
    if right { Ok(()) } else { Err(breach) }
}
