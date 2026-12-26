//! The app's side of a pipeline (MOD-20): one job, linked in or in a program of its own.
#![forbid(unsafe_code)]

#[cfg(feature = "program")]
mod ends;
mod error;
mod linked;
mod policy;
#[cfg(feature = "program")]
mod remote;
mod view;

pub use error::HostError;
pub use linked::Linked;
pub use policy::{Policy, Recorded};
#[cfg(feature = "program")]
pub use remote::Remote;
pub use view::{State, View};

use eventfull_feed::Runs;
use eventfull_pipeline_api::{OfferedOwned, RequestOwned};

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
