//! The drive's hour, recorded by example_drive and opened with eventfull's reader.

use eventfull_core::TrackId;
use eventfull_store::describe::track_def_id;
use eventfull_store::{ChainReader, PieceBytes, ReadMode, StoreError};
use eventfull_time::Clock;
use eventfull_view::series::{SeriesLaneError, SeriesTrack};

/// Why the drive's hour could not be made or read.
#[derive(Debug)]
pub enum DriveError {
    /// example_drive could not record the hour.
    Record(example_drive::Error),
    /// eventfull refused the tapes.
    Read(StoreError),
    /// The series track did not open.
    Series(SeriesLaneError),
    /// The recording lacks a clock or track the shots draw.
    Missing(&'static str),
    /// example_rf could not record the RF capture.
    Capture(example_capture::rf::RfError<ww_tape::MemError>),
}

/// Every recording the shots read.
pub struct Tapes {
    /// The drive's hour.
    pub hour: Hour,
    /// The RF capture's minute.
    pub rf: crate::rf::Capture,
}

impl Tapes {
    /// Record and open both.
    ///
    /// # Errors
    /// A recording failed, or eventfull's reader refused it.
    pub fn record() -> Result<Self, DriveError> {
        Ok(Self { hour: Hour::record()?, rf: crate::rf::Capture::record()? })
    }
}

/// The drive's hour at full rate, read from its pieces by eventfull.
pub struct Hour {
    /// The chain of the hour's four pieces.
    pub reader: ChainReader<PieceBytes>,
    /// The board's µs clock, every track's.
    pub clock: Clock,
    /// The mode's state track.
    pub mode: TrackId,
    /// The CAN frames.
    pub can0: TrackId,
    /// The phase current.
    pub phase_a: SeriesTrack,
}

impl Hour {
    /// Record the hour and open it.
    ///
    /// # Errors
    /// The recording failed, or eventfull's reader refused its pieces.
    pub fn record() -> Result<Self, DriveError> {
        let recording = example_drive::Drive::full().record().map_err(DriveError::Record)?;
        let numbers = recording.numbers;
        let reader = ChainReader::from_bytes(recording.pieces, ReadMode::Prefix).map_err(DriveError::Read)?;
        let d = reader.described();
        let clock = d.clocks.get(&numbers.board_clock.get()).cloned().ok_or(DriveError::Missing("the board clock"))?;
        let id = |number: ww_tape::TrackNum, what| d.tracks.get(&number.get()).map(track_def_id).ok_or(DriveError::Missing(what));
        let mode = id(numbers.mode, "mode")?;
        let can0 = id(numbers.can0, "can0")?;
        let phase = id(numbers.phase_a, "phase_a")?;
        let phase_a = SeriesTrack::open(&reader, phase).map_err(DriveError::Series)?;
        Ok(Self { reader, clock, mode, can0, phase_a })
    }
}

/// The labels of CAN frame `payload`, longest first: its identifier and what the drive sends under it.
pub fn frame_labels(payload: &[u8]) -> Vec<String> {
    let Some(id) = payload.first_chunk::<4>().map(|b| u32::from_le_bytes(*b)) else {
        return Vec::new();
    };
    let what = match id {
        0x081 => "emergency",
        0x101 => "command",
        0x181 => "status",
        0x281 => "temperature",
        0x381 => "voltage",
        _ => "",
    };
    let short = format!("{id:03x}");
    if what.is_empty() {
        vec![short]
    } else {
        vec![format!("{short} {what}"), short]
    }
}

/// The labels of a mode item: its text, then its first word.
pub fn mode_labels(payload: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(payload).into_owned();
    match text.split_once(',') {
        Some((word, _)) => vec![text.clone(), word.to_owned()],
        None => vec![text],
    }
}
