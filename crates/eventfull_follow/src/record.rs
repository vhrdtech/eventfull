//! The record of a producer's run over one series track: the producer, its settings and the input read.

use eventfull_core::{InputReadOwned, ProducerOwned, RunId, RunRecordOwned, TrackIdentityOwned, TrackReadOwned};
use shrink_wrap::prelude::*;
use ww_version::FullVersionOwned;

use crate::{InputError, SeriesInput};

/// Why a record is not made.
#[derive(Debug)]
pub enum RecordError {
    /// The settings did not encode.
    Settings(shrink_wrap::Error),
    /// The input's dimensions do not make an identity.
    Input(InputError),
}

impl core::fmt::Display for RecordError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Settings(e) => write!(f, "the settings did not encode: {e:?}"),
            Self::Input(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RecordError {}

/// The record of producer `producer`'s run over `input` of run `input_run`.
///
/// `settings` are the type `Settings` of crate `krate`: the same input with the same settings is the same run, other
/// settings another.
pub fn record<S: SerializeShrinkWrapOwned>(
    producer: &str,
    krate: FullVersionOwned,
    settings: &S,
    input_run: RunId,
    input: &SeriesInput,
) -> Result<RunRecordOwned, RecordError> {
    let settings_type = ww_tape::TypeRefOwned {
        bundle: Vec::new(),
        krate: krate.clone(),
        path: "Settings".into(),
        wire: None,
    };
    let value = settings.to_ww_bytes_owned().map_err(RecordError::Settings)?;
    let def = &input.def;
    let dims = def.dimensions.iter().map(|d| (d.name.clone(), d.value.clone()));
    let identity = TrackIdentityOwned::new(def.key.0, dims).ok_or(RecordError::Input(InputError::Dimensions))?;
    Ok(RunRecordOwned {
        producer: ProducerOwned { id: producer.into(), version: krate, git_sha: String::new() },
        settings: Some(ww_tape::TypedItemOwned { ty: settings_type, value }),
        inputs: vec![InputReadOwned {
            run: input_run,
            tracks: vec![TrackReadOwned { identity, range: None }],
            last_close: None,
        }],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    })
}
