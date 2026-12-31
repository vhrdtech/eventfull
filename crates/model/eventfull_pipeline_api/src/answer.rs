//! What a pipeline answers.

use eventfull_feed_api::Position;
use eventfull_time::Tick;
use exact_units::{Micros, Permille};
use shrink_wrap::prelude::*;
use ww_tape::{ClockDef, ItemNum, TrackDef, TrackNum};
#[cfg(feature = "std")]
use ww_tape::{ClockDefOwned, TrackDefOwned};

/// What comes out of a job.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Plan<'i> {
    /// The tracks known before it runs, those of the first output first. An output that is off is here too.
    pub tracks: RefVec<'i, Planned<'i>>,
    /// Whether more tracks may appear while it runs, such as one for each address.
    pub more: bool,
    /// What the person should know before the start, each a sentence.
    pub notes: RefVec<'i, &'i str>,
    /// The clocks of the tracks of a [source](crate::SourceInfo), each once. A track that appears later is on one of them.
    /// None for any other pipeline.
    pub clocks: RefVec<'i, ClockDef<'i>>,
    /// The options of what the app opens for a source, each place once. A place without options is not here.
    pub options: RefVec<'i, OpenOptions<'i>>,
}

/// Options for an opener, such as a capture filter.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct OpenOptions<'i> {
    /// The place in [SourceInfo::opens](crate::SourceInfo::opens).
    pub opens: u16,
    /// The bytes of a type that the opener defines. The opener checks them: they come from the module, and never become a
    /// command line.
    pub options: RefVec<'i, u8>,
}

/// A track that comes out.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Planned<'i> {
    /// Which output it is of: its place in the pipeline's list.
    pub output: u16,
    /// Its definition, with its number in the feed that comes back. Its clock is one of the inputs' clocks, for a source one
    /// of [Plan::clocks].
    pub def: TrackDef<'i>,
}

/// From when on an output is on or off.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Switched {
    /// Items of the output that start from here on follow the switch, in ticks of the clock of its first track. None: the
    /// job has not begun, and all of them do.
    pub from: Option<Tick>,
}

/// How a job goes.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Status<'i> {
    /// For each input track that brought something: the item after the last one worked off.
    pub done: RefVec<'i, Position>,
    /// The items that did not read as their type and were left out.
    pub refused: u64,
    /// Why the last of them did not read.
    pub last_refused: Option<&'i str>,
    /// The share of the last second that went into the work.
    pub busy: Permille<u16>,
    /// How long the batch in work takes so far. None between two batches.
    pub working: Option<Micros<u64>>,
    /// The items that came out of the order of time, after waiting too long for a silent input.
    pub out_of_order: u64,
    /// What a source lost.
    pub lost: Lost,
    /// Why the job ended before its input did. It does not go on.
    pub error: Option<PipelineError<'i>>,
}

/// What a source lost before it could put it out. Each loss is a gap of its outputs too.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Default))]
pub struct Lost {
    /// The items that were counted.
    pub items: u64,
    /// The losses of which nobody knows how many items they took.
    pub uncounted: u64,
}

/// Why a pipeline cannot work, or stopped.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum PipelineError<'i> {
    /// The module has no pipeline of this id.
    NoEntry,
    /// It runs a job already.
    Busy,
    /// No job runs.
    NoJob,
    /// It can't work on this track.
    Track {
        /// Its number in the feed.
        number: TrackNum,
        /// Why, in a sentence that names a way out where there is one.
        reason: &'i str,
    },
    /// A setting cannot be used.
    Setting {
        /// The id of its group.
        group: &'i str,
        /// The name of the field, empty for the whole group.
        field: &'i str,
        /// Why, in a sentence.
        reason: &'i str,
        /// The place in a text setting, such as a script.
        spot: Option<Spot>,
    },
    /// There is no such output, or it can't be off.
    Output(u16),
    /// The request is not what the pipeline said it takes: a fault of the host.
    BadCall {
        /// What is wrong with it.
        reason: &'i str,
    },
    /// The work stopped.
    Failed {
        /// Why, in a sentence.
        reason: &'i str,
        /// The first item of the batch it stopped at.
        at: Option<At>,
        /// The setting whose text was at work, such as a script.
        script: Option<Script<'i>>,
    },
}

/// An item of an input.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct At {
    /// The number of its track in the feed.
    pub track: TrackNum,
    /// Its number in the track.
    pub item: ItemNum,
}

/// A place in the text of a setting.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Spot {
    /// The line, 1 and up.
    pub line: u32,
    /// The character in the line, 1 and up; 0 where only the line is known.
    pub column: u32,
}

/// A place in a text setting that was at work.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Script<'i> {
    /// The id of its group.
    pub group: &'i str,
    /// The name of the field.
    pub field: &'i str,
    /// The place in it.
    pub spot: Spot,
}

#[cfg(feature = "std")]
mod owned {
    use std::fmt;

    use eventfull_table_api::sentence;

    use super::{At, PipelineErrorOwned, Spot};

    impl fmt::Display for PipelineErrorOwned {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::NoEntry => f.write_str("the module has no such pipeline"),
                Self::Busy => f.write_str("the module runs a job already"),
                Self::NoJob => f.write_str("no job runs"),
                Self::Track { number, reason } => write!(f, "track {}: {reason}", number.get()),
                Self::Setting { field, reason, spot: Some(at), .. } => write!(f, "{field}, line {}: {reason}", at.line),
                Self::Setting { field, reason, .. } => write!(f, "{field}: {reason}"),
                Self::Output(output) => write!(f, "there is no output {output} that can be switched"),
                Self::BadCall { reason } | Self::Failed { reason, script: None, .. } => f.write_str(reason),
                Self::Failed { reason, script: Some(script), .. } => write!(f, "{}, line {}: {reason}", script.field, script.spot.line),
                Self::Unknown(_) => f.write_str("an error that this version does not know"),
            }
        }
    }

    impl std::error::Error for PipelineErrorOwned {}

    impl PipelineErrorOwned {
        /// A setting that can't be used: `reason` is a sentence, `spot` the place in a text.
        pub fn setting(group: &str, field: &str, reason: impl Into<String>, spot: Option<Spot>) -> Self {
            Self::Setting {
                group: group.to_owned(),
                field: field.to_owned(),
                reason: reason.into(),
                spot,
            }
        }

        /// The work stopped for `reason`, a sentence.
        pub fn failed(reason: impl Into<String>) -> Self {
            Self::Failed { reason: reason.into(), at: None, script: None }
        }

        /// The same, with the first item of the batch it stopped at.
        #[must_use]
        pub fn at(self, item: At) -> Self {
            match self {
                Self::Failed { reason, at: None, script } => Self::Failed { reason, at: Some(item), script },
                other => other,
            }
        }

        /// The error with texts fit to be shown. For both sides: a kit that sends it, and a host that trusts no module.
        #[must_use]
        pub fn shown(self) -> Self {
            match self {
                Self::Track { number, reason } => Self::Track { number, reason: sentence(&reason) },
                Self::Setting { group, field, reason, spot } => Self::Setting {
                    group: sentence(&group),
                    field: sentence(&field),
                    reason: sentence(&reason),
                    spot,
                },
                Self::BadCall { reason } => Self::BadCall { reason: sentence(&reason) },
                Self::Failed { reason, at, script } => Self::Failed {
                    reason: sentence(&reason),
                    at,
                    script: script.map(|script| super::ScriptOwned {
                        group: sentence(&script.group),
                        field: sentence(&script.field),
                        spot: script.spot,
                    }),
                },
                other => other,
            }
        }
    }
}
