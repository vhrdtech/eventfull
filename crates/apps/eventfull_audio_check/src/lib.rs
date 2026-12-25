//! Checks of an audio input backend over `eventfull_audio_in`'s contract, for any [AudioInput].
//!
//! [record] captures a number of frames into a WAVE_FORMAT_EXTENSIBLE file exactly as the device delivers them and
//! reports every block flag, gap, overrun, stall and state change, the device clock fitted against the host's, and a hash
//! and peaks of the samples; [Stats] over a file read back with [parse] gives the same hash, so the file is shown to
//! hold the samples unchanged. [record_run] captures into a run of a store, and [replay] makes the same report from the run
//! alone. [watch] follows a stream's levels, counters and clock fit as the source measures them, tries a gain or mute
//! midway and puts both back. [follow] reports the changes the system tells and the probes taken again after them.
//! [listen] checks levels before a recording, a recording that joins them without a reopen, and how listening ends.
//! [show] turns endpoints, probes, state and reports into text; [choose_endpoint] and [choose_format] pick an endpoint
//! and a format from what the device takes. `eventfull-audio-check` is the command line over it.

mod choose;
mod follow;
mod listen;
mod live;
mod record;
pub mod show;
mod stats;
mod wav;

pub use choose::{ChooseError, FormatAsk, choose_endpoint, choose_format};
pub use eventfull_audio_record::{ClockEstimate, TRUSTED_PPM};
pub use follow::{Followed, follow};
pub use listen::{Checked, Listen, ListenEnd, Listened, Part, listen};
pub use live::{Change, Watch, Watched, watch};
pub use record::{RecordError, Report, Take, record, record_run, replay};
pub use stats::Stats;
pub use wav::{DATA_BYTES_MAX, Wav, WavError, WavWriter, parse};

#[cfg(doc)]
use eventfull_audio_in::AudioInput;
