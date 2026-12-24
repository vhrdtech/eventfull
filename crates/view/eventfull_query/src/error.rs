//! Why a question has no answer.

use std::fmt;
use std::path::PathBuf;

use eventfull_store::StoreError;

/// Why a question has no answer.
#[derive(Debug)]
pub enum QueryError {
    /// The path does not open as a project or a tape.
    Open {
        /// The path.
        path: PathBuf,
        /// What failed.
        source: Box<StoreError>,
    },
    /// The store refused a read.
    Store(Box<StoreError>),
    /// Nothing has the name or id given.
    NotFound {
        /// What was looked for: a run, a track, a clock, a field or a channel.
        what: &'static str,
        /// What was typed.
        typed: String,
        /// Some that exist.
        near: Vec<String>,
    },
    /// Several have the name or id given.
    Ambiguous {
        /// What was looked for: a run, a track or a clock.
        what: &'static str,
        /// What was typed.
        typed: String,
        /// Those that match, the first of them.
        among: Vec<String>,
        /// How many more match.
        left: usize,
    },
    /// An argument that does not read.
    Argument {
        /// Its name.
        name: &'static str,
        /// What is wrong.
        why: String,
    },
    /// A question about a project, asked of a single tape.
    NeedsProject {
        /// The question.
        question: &'static str,
    },
    /// A question about a file, asked of a store that has none.
    NeedsFile {
        /// The question.
        question: &'static str,
    },
    /// The question was stopped by its [Budget](crate::Budget)'s flag.
    Cancelled,
    /// What was asked for can not be given, in a sentence.
    Nothing(String),
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open { path, source } => write!(f, "{} does not open: {source}", path.display()),
            Self::Store(e) => e.fmt(f),
            Self::NotFound { what, typed, near } => {
                write!(f, "no {what} \"{typed}\"")?;
                if near.is_empty() {
                    Ok(())
                } else {
                    write!(f, "; there is {}", near.join(", "))
                }
            }
            Self::Ambiguous { what, typed, among, left } => {
                write!(f, "\"{typed}\" names several {what}s: {}", among.join(", "))?;
                if *left > 0 { write!(f, " and {left} more") } else { Ok(()) }
            }
            Self::Argument { name, why } => write!(f, "{name}: {why}"),
            Self::NeedsProject { question } => {
                write!(
                    f,
                    "\"{question}\" needs the project: this is a single tape, open the project file beside its folder"
                )
            }
            Self::NeedsFile { question } => write!(f, "\"{question}\" reads a file: this project is only in memory"),
            Self::Cancelled => f.write_str("the question was stopped"),
            Self::Nothing(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for QueryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Open { source, .. } | Self::Store(source) => Some(source.as_ref()),
            _ => None,
        }
    }
}

impl From<StoreError> for QueryError {
    fn from(e: StoreError) -> Self {
        Self::Store(Box::new(e))
    }
}
