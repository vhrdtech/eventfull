//! The audio input recorder: what a capture stream delivers, written onto a run of its own in the store, and read back.
//!
//! A [Recorder] takes everything a [CaptureStream](eventfull_audio_in::CaptureStream) gives, in order, and writes one
//! run:
//!
//! - The samples as a series of interleaved channels, in the container the device delivers them in: 16-bit as `i16`,
//!   32-bit as `i32`, floats as floats. Packed 24-bit samples sit at the top of an `i32`, 8-bit ones
//!   (unsigned around 128) in an `i8` less 128. The track's scale makes full
//!   scale 1. Missing frames leave a gap in the series; nothing is filled.
//! - A [BlockMark](eventfull_audio_in::BlockMark) per block: the device position, the performance-counter times and the
//!   flags, so the device's drift against the host is measured from the run.
//! - Every [Event](eventfull_audio_in::Event) as it came. One that tells of missing frames covers them.
//! - The [Source](eventfull_audio_in::Source) as the run's settings: format with valid bits, endpoint, driver, period,
//!   levels, the person's note.
//!
//! The run's clock is the device's: tick 0 is the stream's first frame and a tick is 1 ns by the device's own crystal.
//! When the run finishes it gets a map from that clock to the host's ([RecorderOptions::host]), fitted to every block's
//! host time: a line per stretch whose positions run on, its error bound the farthest any block's host time lies from it
//! ([Finished::host_map], [Recording::host_map]).
//!
//! The capture thread never waits on the store: it fills the stream's ring, and the thread that calls
//! [Recorder::take] empties it. A store slower than the ring is long shows as an overrun event.
//!
//! ```
//! use std::time::Duration;
//!
//! use eventfull_audio_in::{AudioInput, CaptureStream, Container, FakeEndpoint, FakeInput, FakeStep, Format, Period, SourceOwned, UMC202HD_ID};
//! use eventfull_audio_record::{Recorder, RecorderOptions, Recording};
//! use eventfull_store::{MemoryBound, RunOptions, Store, StoreOptions};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let input = FakeInput::new(FakeEndpoint::umc202hd().with_step(5, FakeStep::Gone));
//! let mut stream = input.open(UMC202HD_ID, Format::int(96_000, 2, Container::bounded(32), 24).with_mask(0x3), Period::Default)?;
//! let endpoint = input.endpoints()?.remove(0);
//! let source = SourceOwned::new(stream.info().clone(), endpoint, input.state(UMC202HD_ID)?, "gain knob at 12 o'clock");
//!
//! let store = Store::memory(StoreOptions::deterministic(), MemoryBound::default())?;
//! let mut recorder = Recorder::begin(&store, &source, RecorderOptions::new(RunOptions::live(), 1))?;
//! stream.start()?;
//! while !recorder.stopped() {
//!     match stream.next(Duration::from_millis(50))? {
//!         Some(captured) => recorder.take(&captured)?,
//!         None => recorder.idle()?,
//!     }
//! }
//! let run = recorder.finish()?.run;
//!
//! let recording = Recording::open(&store, run)?;
//! assert_eq!(recording.frames().get(), 5 * 960);
//! assert_eq!(recording.source().note, "gain knob at 12 o'clock");
//! # Ok(())
//! # }
//! ```

mod drift;
mod error;
mod form;
mod host;
mod layout;
mod read;
mod record;

pub use drift::{ClockEstimate, ClockFit, TRUSTED_PPM};
pub use error::RecordError;
pub use host::{HOST, NoMap, host_clock};
pub use layout::{LABEL, RecordingTracks, TICKS_PER_SECOND};
pub use read::{At, Recording, Segment};
pub use record::{FLAG_DISCONTINUITY, FLAG_SILENT, FLAG_TIMESTAMP_ERROR, Finished, Recorder, RecorderOptions, run_record};
