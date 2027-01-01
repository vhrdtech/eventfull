//! The work's end of the app.

use std::collections::BTreeMap;

use eventfull_module_kit::{Line, Result, failed, too_large, unfit};
use eventfull_reader_api::{Ask, FoundOwned, WantedOwned, WantedRecordingOwned};
use eventfull_table_api::{BlockOwned, CellsOwned, JobErrorOwned, Place, blocks};
use exact_units::Ppm;
use ww_tape::TrackNum;

use crate::ahead::Ahead;
use crate::feed::{Holds, Written};
use crate::recording::Recording;

/// What a work asks.
#[derive(Debug)]
pub(crate) enum Question {
    /// For bytes of the file.
    Bytes(Ask),
    /// What is wanted of it.
    Choose(FoundOwned),
    /// To take these rows.
    Give(BlockOwned),
    /// To go on.
    Rest(Option<Ppm<u32>>),
    /// To begin the recording at this place.
    Open(u16),
    /// To take this for a track of the recording that is open.
    Write(TrackNum, Written),
    /// To end the work: the author wrote something wrong.
    Wrong(JobErrorOwned),
    /// To end the recording that is open.
    Finish,
}

/// What it is answered.
#[derive(Debug)]
pub(crate) enum Answer {
    /// The bytes, as many as were asked for.
    Bytes(Vec<u8>),
    /// What is wanted.
    Wanted(WantedOwned),
    /// The tracks of the recording, and what each that is wanted holds.
    Opened(BTreeMap<TrackNum, Option<Holds>>),
    /// Go on.
    GoOn,
}

/// The desk of a running reader: bytes come in, rows go out.
#[derive(Debug)]
pub struct Desk {
    line: Line<Question, Answer>,
    size: u64,
    ahead: Ahead,
}

impl Desk {
    pub(crate) const fn new(size: u64, line: Line<Question, Answer>) -> Self {
        Self { line, size, ahead: Ahead::new(size) }
    }

    /// Asks what only lets the work go on.
    pub(crate) async fn ask(&mut self, question: Question) -> Result<()> {
        match self.line.ask(question).await {
            Answer::GoOn => Ok(()),
            _ => Err(failed("The module is faulty: an answer came to another question.")),
        }
    }

    /// The bytes of the file.
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// The `len` bytes at `at`. More than [ASK_BYTES_MAX](crate::api::ASK_BYTES_MAX) are asked for in pieces.
    ///
    /// The kit keeps what was read last and reads ahead where reads follow each other, so many small reads are few calls of
    /// the app.
    ///
    /// # Errors
    ///
    /// They do not lie within the file. So an offset read from the file can be used as it is.
    pub async fn bytes(&mut self, at: u64, len: u64) -> Result<Vec<u8>> {
        let end = at.checked_add(len).filter(|end| *end <= self.size);
        let end = end.ok_or_else(|| {
            let size = self.size;
            unfit(
                Place::All,
                format!("The file is damaged or cut short: it names {len} bytes at {at}, and has {size}."),
            )
        })?;
        self.ahead.begin(len);
        let mut bytes = Vec::new();
        let mut from = at;
        while from < end {
            let kept = self.ahead.take(from, end, &mut bytes);
            if kept > 0 {
                from += kept;
                continue;
            }
            let ask = self.ahead.ask(from, end - from);
            let Answer::Bytes(more) = self.line.ask(Question::Bytes(ask)).await else {
                return Err(failed("The module is faulty: no bytes came."));
            };
            let wanted = usize::try_from(end - from).unwrap_or(usize::MAX).min(more.len());
            from += wanted as u64;
            if bytes.is_empty() && wanted == more.len() && from == end {
                self.ahead.keep(ask.at, &more);
                return Ok(more);
            }
            bytes.extend_from_slice(more.get(..wanted).unwrap_or_default());
            self.ahead.keep(ask.at, &more);
        }
        Ok(bytes)
    }

    /// The whole file, for a format that is small.
    ///
    /// # Errors
    ///
    /// It has more than `size_max` bytes.
    pub async fn all(&mut self, size_max: u64) -> Result<Vec<u8>> {
        if self.size > size_max {
            let reason = format!("The file has {} bytes, and the reader takes at most {size_max}.", self.size);
            return Err(too_large(reason));
        }
        self.bytes(0, self.size).await
    }

    /// Says what the file holds, once, and gives what is wanted of it: the places of its parts and of its recordings, each
    /// rising, at least one in all. Where the person only looks, the work ends here.
    pub async fn choose(&mut self, found: FoundOwned) -> WantedOwned {
        match self.line.ask(Question::Choose(found)).await {
            Answer::Wanted(wanted) => wanted,
            _ => WantedOwned::default(),
        }
    }

    /// Begins `recording`, one of those that are [wanted](Self::choose). They come in their order, after the last row. Its
    /// clocks, types and tracks go to the app as they were found.
    ///
    /// # Errors
    ///
    /// None that the author can mend: one that is not due ends the work.
    pub async fn open(&mut self, recording: &WantedRecordingOwned) -> Result<Recording<'_>> {
        match self.line.ask(Question::Open(recording.recording)).await {
            Answer::Opened(tracks) => Ok(Recording::new(self, tracks)),
            _ => Err(failed("The module is faulty: an answer came to another question.")),
        }
    }

    /// Gives the next rows of the part at `part` of what was found, a list of cells per column. Any number of rows: the kit
    /// cuts them. Parts come whole and in their order.
    pub async fn give(&mut self, part: u16, columns: Vec<CellsOwned>) {
        for block in blocks(part, columns) {
            self.line.ask(Question::Give(block)).await;
        }
    }

    /// Rests, with how much of the work is done where that is known. The app shows it, and may stop the work here.
    pub async fn rest(&mut self, done: Option<Ppm<u32>>) {
        self.line.ask(Question::Rest(done)).await;
    }
}
