//! The app's side of a pipeline (MOD-20): one job, linked in or in a program of its own.
#![forbid(unsafe_code)]

mod begun;
#[cfg(feature = "program")]
mod ends;
mod error;
#[cfg(feature = "program")]
mod hand;
#[cfg(feature = "program")]
mod job;
mod lag;
mod linked;
mod looks;
#[cfg(feature = "program")]
mod openers;
mod policy;
#[cfg(feature = "program")]
mod remote;
#[cfg(feature = "program")]
mod replace;
mod view;

pub use error::HostError;
#[cfg(feature = "program")]
pub use job::{Ended, Job, JobHandle, Place, Programs, Sleeping, Timer};
pub use lag::lag;
pub use linked::Linked;
#[cfg(feature = "program")]
pub use openers::{OpenRefused, OpenState, OpenView, OpenedStream, Opener, Openers, ToOpen};
pub use policy::{Policy, Recorded};
#[cfg(feature = "program")]
pub use remote::Remote;
#[cfg(feature = "program")]
pub use replace::{CHANGE_WAIT, Change, Replacing, ReplacingHandle, ReplacingView, TooLate, WRITTEN_SMALL_MAX, Waits};
pub use view::{State, View};

use eventfull_feed::{Runs, WriteItems};
use eventfull_feed_api::RunId;
use eventfull_pipeline_api::{OfferedOwned, PipelineInfoOwned, PlanOwned, RequestOwned};

/// Keeps how the outputs are shown in their run `run`, before anything else goes there.
fn keep_looks<W: WriteItems>(run: RunId, (info, plan): (&PipelineInfoOwned, &PlanOwned), writer: &mut W) -> Result<(), HostError>
where
    W::Error: std::error::Error + Send + Sync + 'static,
{
    for look in looks::looks(run, info, plan)? {
        writer.define(&look).map_err(|e| HostError::Items(Box::new(e)))?;
    }
    Ok(())
}

/// What `runs` offers as the tracks of a request: the first `inputs[0]` of them for the first input, and so on.
///
/// # Errors
///
/// They cannot be read, or there are more than `inputs` say.
pub fn offered(runs: &impl Runs, inputs: &[usize]) -> Result<Vec<OfferedOwned>, HostError> {
    let tracks = runs.tracks()?;
    let ports = (0..).zip(inputs).flat_map(|(input, count)| std::iter::repeat_n(input, *count));
    let offered: Vec<OfferedOwned> = ports
        .zip(&tracks)
        .map(|(input, track)| OfferedOwned {
            input,
            def: track.def.clone(),
            clock: track.clock.clone(),
            live: track.live,
        })
        .collect();
    if offered.len() == tracks.len() {
        Ok(offered)
    } else {
        Err(HostError::Tracks)
    }
}

/// Whether `request` offers the tracks that `runs` holds.
fn same_tracks(request: &RequestOwned, runs: &impl Runs) -> Result<(), HostError> {
    let tracks = runs.tracks()?;
    let same = request.tracks.len() == tracks.len() && request.tracks.iter().zip(&tracks).all(|(offered, track)| offered.def == track.def);
    if same { Ok(()) } else { Err(HostError::Tracks) }
}
