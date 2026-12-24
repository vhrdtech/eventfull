//! The record of a producer's run over one track: the producer, its settings and the input read.

use eventfull_core::{ClockSpan, InputReadOwned, ProducerOwned, RunId, RunRecordOwned, TrackIdentityOwned, TrackReadOwned};
use eventfull_store::RunOptions;
use shrink_wrap::prelude::*;
use ww_tape::TrackDefOwned;
use ww_version::{FullVersionOwned, VersionOwned, WireVersion};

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

/// A producer's crate as its runs name it: whose `Settings` their records keep, and which build wrote them.
///
/// [producer_crate!](crate::producer_crate!) makes it of the calling crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProducerCrate {
    /// Name and version, as cargo gives them.
    pub krate: FullVersionOwned,
    /// The API bundle that defines the crate's `Settings`, with every definition in-line, and its hash.
    pub bundle: ([u8; 8], &'static [u8]),
    /// The wire version of the crate's types; None when it declares none.
    pub wire: Option<WireVersion>,
    /// Git commit the crate was built from, hex; empty when the build does not know it ([COMMIT]).
    pub git_sha: &'static str,
}

/// Git commit of this repository the crate was built from, 40 hex digits; empty when the build does not know it.
///
/// Known in a build of a consumer that takes the crates by git: cargo checks a commit out once and nothing edits it.
/// Empty in a build of a working tree, whose files may be no commit's, and in one of a copy without git.
// spirit-level: allow(build-info-env) set only in a checkout cargo made, which never changes: no commit or build recompiles it
pub const COMMIT: &str = env!("EVENTFULL_COMMIT");

/// The record of producer `producer`'s run over the track `input` defines, of run `input_run`: a series or an events
/// track, read over `range` of it, or all of it when none.
///
/// `settings` are the type `Settings` of crate `krate`: the same input with the same settings is the same run of one
/// build, other settings another. Their bundle joins those `options` give the run, so its file alone reads them back.
pub fn record<S: SerializeShrinkWrapOwned>(
    producer: &str,
    krate: &ProducerCrate,
    settings: &S,
    (input_run, input): (RunId, &TrackDefOwned),
    range: Option<ClockSpan>,
    options: &mut RunOptions,
) -> Result<RunRecordOwned, RecordError> {
    let (hash, bundle) = krate.bundle;
    let settings_type = ww_tape::TypeRefOwned {
        bundle: hash.to_vec(),
        krate: krate.krate.clone(),
        path: "Settings".into(),
        wire: krate.wire,
    };
    let value = settings.to_ww_bytes_owned().map_err(RecordError::Settings)?;
    let dims = input.dimensions.iter().map(|d| (d.name.clone(), d.value.clone()));
    let identity = TrackIdentityOwned::new(input.key.0, dims).ok_or(RecordError::Dimensions)?;
    if options.bundles.iter().all(|(held, _)| *held != hash) {
        options.bundles.push((hash.to_vec(), bundle.to_vec()));
    }
    Ok(RunRecordOwned {
        producer: ProducerOwned {
            id: producer.into(),
            version: krate.krate.clone(),
            git_sha: krate.git_sha.into(),
        },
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

/// A crate `name` of version `major.minor.patch`, as cargo gives them.
///
/// # Panics
///
/// When a part of the version is not a number: cargo gives numbers.
pub fn crate_version(name: &str, [major, minor, patch]: [&str; 3]) -> FullVersionOwned {
    let version = |s: &str| s.parse::<u32>().expect("cargo's version numbers");
    FullVersionOwned::new(name.into(), VersionOwned::new(version(major), version(minor), version(patch)))
}

/// The calling crate, given as `crate`, as its runs name it ([ProducerCrate](crate::ProducerCrate)).
///
/// Its name and version come from cargo; the bundle, its hash and the wire version from `ww_api::source_bundle!()` at the
/// crate's root. The commit it was built from is [COMMIT](crate::COMMIT) for a crate of this repository only.
#[macro_export]
macro_rules! producer_crate {
    ($root:tt, $git_sha:expr) => {
        $crate::ProducerCrate {
            krate: $crate::crate_version(
                env!("CARGO_PKG_NAME"),
                [
                    env!("CARGO_PKG_VERSION_MAJOR"),
                    env!("CARGO_PKG_VERSION_MINOR"),
                    env!("CARGO_PKG_VERSION_PATCH"),
                ],
            ),
            bundle: ($root::SOURCE_API_HASH, $root::SOURCE_BUNDLE),
            wire: $root::SOURCE_WIRE,
            git_sha: $git_sha,
        }
    };
}
