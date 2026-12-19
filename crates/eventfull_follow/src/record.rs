//! The record of a producer's run over one track: the producer, its settings and the input read.

use eventfull_core::{ClockSpan, InputReadOwned, ProducerOwned, RunId, RunRecordOwned, TrackIdentityOwned, TrackReadOwned};
use shrink_wrap::prelude::*;
use ww_tape::TrackDefOwned;
use ww_version::{FullVersionOwned, VersionOwned};

/// Why a record is not made.
#[derive(Debug)]
pub enum RecordError {
    /// The settings did not encode.
    Settings(shrink_wrap::Error),
    /// The input's dimensions are not unique: no identity.
    Dimensions,
}

impl core::fmt::Display for RecordError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Settings(e) => write!(f, "the settings did not encode: {e:?}"),
            Self::Dimensions => f.write_str("the input's dimensions are not unique"),
        }
    }
}

impl std::error::Error for RecordError {}

/// The record of producer `producer`'s run over the track `input` defines, of run `input_run`: a series or an events
/// track, read over `range` of it, or all of it when none.
///
/// `settings` are the type `Settings` of crate `krate`: the same input with the same settings is the same run, other
/// settings another.
pub fn record<S: SerializeShrinkWrapOwned>(
    producer: &str,
    krate: FullVersionOwned,
    settings: &S,
    (input_run, input): (RunId, &TrackDefOwned),
    range: Option<ClockSpan>,
) -> Result<RunRecordOwned, RecordError> {
    let settings_type = ww_tape::TypeRefOwned {
        bundle: Vec::new(),
        krate: krate.clone(),
        path: "Settings".into(),
        wire: None,
    };
    let value = settings.to_ww_bytes_owned().map_err(RecordError::Settings)?;
    let dims = input.dimensions.iter().map(|d| (d.name.clone(), d.value.clone()));
    let identity = TrackIdentityOwned::new(input.key.0, dims).ok_or(RecordError::Dimensions)?;
    Ok(RunRecordOwned {
        producer: ProducerOwned { id: producer.into(), version: krate, git_sha: String::new() },
        settings: Some(ww_tape::TypedItemOwned { ty: settings_type, value }),
        inputs: vec![InputReadOwned {
            run: input_run,
            tracks: vec![TrackReadOwned { identity, range }],
            last_close: None,
        }],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    })
}

/// A producer's crate `name` of version `major.minor.patch`, as cargo gives them: the record's type crate of its
/// settings. [producer_crate!](crate::producer_crate!) gives the calling crate's.
///
/// # Panics
///
/// When a part of the version is not a number: cargo gives numbers.
pub fn producer_crate(name: &str, [major, minor, patch]: [&str; 3]) -> FullVersionOwned {
    let version = |s: &str| s.parse::<u32>().expect("cargo's version numbers");
    FullVersionOwned::new(name.into(), VersionOwned::new(version(major), version(minor), version(patch)))
}

/// The calling crate as the record's type crate of its settings: its name and version from cargo.
#[macro_export]
macro_rules! producer_crate {
    () => {
        $crate::producer_crate(
            env!("CARGO_PKG_NAME"),
            [
                env!("CARGO_PKG_VERSION_MAJOR"),
                env!("CARGO_PKG_VERSION_MINOR"),
                env!("CARGO_PKG_VERSION_PATCH"),
            ],
        )
    };
}
