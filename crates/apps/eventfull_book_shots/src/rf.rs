//! The RF capture of ww_tape's example_rf, recorded at 1/100 of its rate and opened with eventfull's reader.

use eventfull_core::TrackId;
use eventfull_store::describe::track_def_id;
use eventfull_store::{ChainReader, PieceBytes, ReadMode};
use eventfull_time::Clock;
use eventfull_view::series::SeriesTrack;
use example_capture::rf::Rf;

use crate::drive::DriveError;

/// The capture's rate divisor: 200 kS/s for the minute, the same signal sample for sample as at 20 MS/s.
pub const RATE_DIVISOR: u32 = 100;

/// The RF capture's minute, read from its piece by eventfull.
pub struct Capture {
    /// The capture's one piece.
    pub reader: ChainReader<PieceBytes>,
    /// The front end's ns clock since the capture starts.
    pub clock: Clock,
    /// The IQ samples.
    pub iq: SeriesTrack,
    /// The track's id.
    pub id: TrackId,
}

impl Capture {
    /// Record the minute at 1/[RATE_DIVISOR] of the rate and open it.
    ///
    /// # Errors
    /// The recording failed, or eventfull's reader refused its piece.
    pub fn record() -> Result<Self, DriveError> {
        let rf = Rf::scaled(RATE_DIVISOR).ok_or(DriveError::Missing("a scaled capture"))?;
        let captured = example_rf::record(&rf).map_err(DriveError::Capture)?;
        let reader = ChainReader::from_bytes(vec![captured.bytes], ReadMode::Prefix).map_err(DriveError::Read)?;
        let d = reader.described();
        let clock = d
            .clocks
            .values()
            .find(|c| c.key().0 == example_capture::rf::clock().key.get())
            .cloned()
            .ok_or(DriveError::Missing("the RF clock"))?;
        let id = d
            .tracks
            .values()
            .find(|t| t.key == example_capture::rf::iq_key())
            .map(track_def_id)
            .ok_or(DriveError::Missing("iq"))?;
        let iq = SeriesTrack::open(&reader, id).map_err(DriveError::Series)?;
        Ok(Self { reader, clock, iq, id })
    }
}
