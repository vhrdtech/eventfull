//! Whose items a track says it has.

use std::error::Error;
use std::fmt;

use eventfull_feed_api::RunId;

/// The owner that names no run: the track belongs to the run it comes in.
const OWN: [u8; 32] = [0; 32];

/// Whether `owner`, that of a track's definition, names no run or `run`.
pub(super) fn is_of(owner: &[u8; 32], run: &RunId) -> bool {
    *owner == OWN || *owner == on_tape(run)
}

/// `run` as `eventfull_core` writes it into a definition: its record, its nonce and zeros.
fn on_tape(run: &RunId) -> [u8; 32] {
    let mut owner = OWN;
    let bytes = run.record.into_iter().chain(run.nonce.to_le_bytes());
    for (to, from) in owner.iter_mut().zip(bytes) {
        *to = from;
    }
    owner
}

/// A track is said to be of a run that the attach does not name for it.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum FalseOwner {
    /// A track of an input names another run than that of the input.
    Input([u8; 32]),
    /// A track of an output names neither the run of the output nor one of the inputs.
    Output([u8; 32]),
}

impl fmt::Display for FalseOwner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::Input(owner) | Self::Output(owner)) = self;
        f.write_str("its owner ")?;
        for byte in owner {
            write!(f, "{byte:02x}")?;
        }
        f.write_str(match self {
            Self::Input(_) => " is not the run of the input",
            Self::Output(_) => " is neither the run of the output nor that of an input",
        })
    }
}

impl Error for FalseOwner {}
