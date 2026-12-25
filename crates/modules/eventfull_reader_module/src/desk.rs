//! The work's end of the app.

use eventfull_module_kit::{Line, Result, failed, too_large, unfit};
use eventfull_reader_api::{ASK_BYTES_MAX, Ask, FoundOwned};
use eventfull_table_api::{BlockOwned, CellsOwned, Place, blocks};
use exact_units::Ppm;

/// What a work asks.
#[derive(Debug)]
pub(crate) enum Question {
    /// For bytes of the file.
    Bytes(Ask),
    /// Which parts are wanted.
    Choose(FoundOwned),
    /// To take these rows.
    Give(BlockOwned),
    /// To go on.
    Rest(Option<Ppm<u32>>),
}

/// What it is answered.
#[derive(Debug)]
pub(crate) enum Answer {
    /// The bytes, as many as were asked for.
    Bytes(Vec<u8>),
    /// The parts, rising.
    Parts(Vec<u16>),
    /// Go on.
    GoOn,
}

/// The desk of a running reader: bytes come in, rows go out.
#[derive(Debug)]
pub struct Desk {
    line: Line<Question, Answer>,
    size: u64,
}

impl Desk {
    pub(crate) const fn new(size: u64, line: Line<Question, Answer>) -> Self {
        Self { line, size }
    }

    /// The bytes of the file.
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// The `len` bytes at `at`. More than [ASK_BYTES_MAX] are asked for in pieces, so a small `len` is quicker to stop.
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
        let mut bytes = Vec::new();
        let mut from = at;
        while from < end {
            let left = u32::try_from(end - from).unwrap_or(ASK_BYTES_MAX);
            let ask = Ask { at: from, len: left.min(ASK_BYTES_MAX) };
            let Answer::Bytes(more) = self.line.ask(Question::Bytes(ask)).await else {
                return Err(failed("The module is faulty: no bytes came."));
            };
            from += u64::from(ask.len);
            if bytes.is_empty() {
                bytes = more;
            } else {
                bytes.extend_from_slice(&more);
            }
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

    /// Says what the file holds, once, and gives the places of the parts whose rows are wanted, rising, at least one. Where
    /// the person only looks, the work ends here.
    pub async fn choose(&mut self, found: FoundOwned) -> Vec<u16> {
        match self.line.ask(Question::Choose(found)).await {
            Answer::Parts(parts) => parts,
            Answer::Bytes(_) | Answer::GoOn => Vec::new(),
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
