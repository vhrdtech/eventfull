//! A reader of a made format, served as the contract.
//!
//! A file starts with `MADE`, a version of 16 bits, then has blocks: a tag of 4 letters, their length in 32 bits, the bytes.
//! `CURV` is a curve: a name, the exposure in seconds, the laser line in nm, then rows of a shift (64-bit float) and a count
//! (16 bits). `CUBE` is a map of 2 axes with 32-bit counts. All numbers are little-endian, a name is a byte and its text.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use eventfull_feed_api::NoFeed;
use eventfull_module_api::{GrantedOwned, Module as ModuleLevel, NeedsOwned, ReportOwned, ServedOwned, ShapeOwned};
use eventfull_reader_api::{
    Ask, AxisOwned, AxisPlacesOwned, CONTRACT, Extent, FileHeadOwned, FoundOwned, GuessOwned, JobCheck, LeftOutOwned, NextOwned, PartOwned,
    PartShapeOwned, QuantityOwned, ReaderInfoOwned, ReaderModule, ReadersOwned, RecognisedOwned, RequestOwned, RestOwned, SignatureOwned,
    StepOwned, Sure, VERSION, WantedOwned,
};
use eventfull_table_api::{
    BlockOwned, CellsOwned, ColumnOwned, ConditionOwned, ConditionValueOwned, JobErrorOwned, JobId, KindOwned, NoteLevel, NoteOwned, Place,
    Role, Stored, ValuesOwned, name,
};
use shrink_wrap::prelude::*;
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error, ItemStream};
use ww_version::{FullVersionOwned, VersionOwned};

/// The bytes of a head of a block.
const HEAD: u32 = 8;
const CURVE_ROW: u64 = 10;
/// The rows of a curve read at once.
const ROWS_MAX: u64 = 1000;

/// What the module says of its reader.
pub fn info() -> ReaderInfoOwned {
    ReaderInfoOwned {
        id: "made".to_owned(),
        label: "Made curves".to_owned(),
        about: "Reads curves and maps of a format made for this test. Pictures are left out.".to_owned(),
        extensions: vec!["made".to_owned()],
        signatures: vec![SignatureOwned { at: 0, bytes: b"MADE".to_vec() }],
        settings: Vec::new(),
    }
}

#[derive(Default)]
pub struct Module {
    jobs: Mutex<BTreeMap<u32, Job>>,
}

/// A file being read: where the reader is, and what it found so far.
struct Job {
    size: u64,
    check: JobCheck,
    at: At,
    found: FoundOwned,
    /// Where the numbers of each part start.
    starts: Vec<u64>,
    /// The parts still to read, the next one last.
    wanted: Vec<u16>,
}

#[derive(Clone, Copy)]
enum At {
    /// The first bytes of the file.
    Start,
    /// The head of the block that starts here.
    Head(u64),
    /// What a block of this tag says before its numbers.
    Block { tag: [u8; 4], start: u64, end: u64 },
    /// The host chooses.
    Chosen,
    /// The cells of a part from this one on.
    Cells { part: u16, from: u64 },
}

fn damaged(at: u64) -> JobErrorOwned {
    JobErrorOwned::Unfit {
        place: Place::All,
        reason: format!("The file is damaged at byte {at}."),
    }
}

/// Takes numbers and names off the front of some bytes.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (first, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*first)
    }

    fn name(&mut self) -> Option<String> {
        let [len] = self.take()?;
        let (text, rest) = self.0.split_at_checked(usize::from(len))?;
        self.0 = rest;
        Some(name(&String::from_utf8_lossy(text)))
    }

    fn number(&mut self) -> Option<f64> {
        self.take().map(f64::from_le_bytes)
    }

    fn count(&mut self) -> Option<u32> {
        self.take().map(u32::from_le_bytes)
    }
}

impl Job {
    fn ask(at: u64, len: u64) -> StepOwned {
        StepOwned { block: None, next: NextOwned::Give(Ask { at, len: len as u32 }) }
    }

    /// Asks for the next head, or says what was found.
    fn head(&mut self, at: u64) -> Result<StepOwned, JobErrorOwned> {
        self.at = At::Head(at);
        if at < self.size {
            return Ok(Self::ask(at, u64::from(HEAD).min(self.size - at)));
        }
        if self.found.parts.is_empty() {
            return Err(JobErrorOwned::Unfit {
                place: Place::All,
                reason: "The file has no curve and no map.".to_owned(),
            });
        }
        self.at = At::Chosen;
        Ok(StepOwned { block: None, next: NextOwned::Choose(self.found.clone()) })
    }

    fn give(&mut self, bytes: &[u8]) -> Result<StepOwned, JobErrorOwned> {
        let mut bytes = Bytes(bytes);
        match self.at {
            At::Start => {
                if bytes.take() != Some(*b"MADE") || bytes.take() != Some(1_u16.to_le_bytes()) {
                    return Err(JobErrorOwned::Unfit {
                        place: Place::All,
                        reason: "It is no made file of version 1.".to_owned(),
                    });
                }
                self.head(6)
            }
            At::Head(at) => {
                let (tag, len) = bytes.take().zip(bytes.count()).ok_or_else(|| damaged(at))?;
                let (start, end) = (at + u64::from(HEAD), at + u64::from(HEAD) + u64::from(len));
                if end > self.size || len == 0 {
                    return Err(damaged(at));
                }
                if !matches!(&tag, b"CURV" | b"CUBE") {
                    let tag = name(&String::from_utf8_lossy(&tag));
                    self.found.left_out.push(LeftOutOwned {
                        text: format!("A block of the kind {tag}, which this reader does not know."),
                        at: Some(Extent { at, len: end - at }),
                    });
                    return self.head(end);
                }
                self.at = At::Block { tag, start, end };
                Ok(Self::ask(start, (end - start).min(300)))
            }
            At::Block { tag, start, end } => {
                let len = bytes.0.len();
                let part = if tag == *b"CURV" { curve(&mut bytes) } else { cube(&mut bytes) };
                let numbers = start + (len - bytes.0.len()) as u64;
                let part = part.ok_or_else(|| damaged(start))?;
                let part = match part.shape {
                    PartShapeOwned::Table { columns, .. } if (end - numbers).is_multiple_of(CURVE_ROW) => {
                        let shape = PartShapeOwned::Table { columns, rows: Some((end - numbers) / CURVE_ROW) };
                        PartOwned { shape, ..part }
                    }
                    PartShapeOwned::Grid { .. } if part.rows() == Some((end - numbers) / 4) => part,
                    _ => return Err(damaged(numbers)),
                };
                self.found.parts.push(part);
                self.starts.push(numbers);
                self.head(end)
            }
            At::Cells { part, from } => Ok(self.cells(part, from, bytes)),
            At::Chosen => Err(damaged(0)),
        }
    }

    /// The cells in `bytes` as a block, and the question for the next ones.
    fn cells(&mut self, part: u16, from: u64, mut bytes: Bytes<'_>) -> StepOwned {
        let mut columns = Vec::new();
        let rows = if matches!(self.found.parts[usize::from(part)].shape, PartShapeOwned::Table { .. }) {
            let (mut shifts, mut counts) = (Vec::new(), Vec::new());
            while let Some((shift, count)) = bytes.number().zip(bytes.take()) {
                shifts.push(shift);
                counts.push(u16::from_le_bytes(count));
            }
            let rows = shifts.len();
            columns.push(CellsOwned::numbers(shifts));
            columns.push(CellsOwned { missing: Vec::new(), values: ValuesOwned::U16(counts) });
            rows
        } else {
            let counts: Vec<u32> = core::iter::from_fn(|| bytes.count()).collect();
            let rows = counts.len();
            columns.push(CellsOwned { missing: Vec::new(), values: ValuesOwned::U32(counts) });
            rows
        };
        let next = self.part(part, from + rows as u64);
        StepOwned { block: Some(BlockOwned { table: part, columns }), next }
    }

    /// The question for the cells of `part` from `from` on, or for the next part.
    fn part(&mut self, part: u16, from: u64) -> NextOwned {
        let rows = self.found.parts[usize::from(part)].rows().expect("both kinds know it");
        if from == rows {
            return match self.wanted.pop() {
                Some(next) => self.part(next, 0),
                None => NextOwned::Done(RestOwned::default()),
            };
        }
        self.at = At::Cells { part, from };
        let table = matches!(self.found.parts[usize::from(part)].shape, PartShapeOwned::Table { .. });
        let row = if table { CURVE_ROW } else { 4 };
        let len = (rows - from).min(ROWS_MAX) * row;
        NextOwned::Give(Ask { at: self.starts[usize::from(part)] + from * row, len: len as u32 })
    }
}

fn condition(name: &str, value: f64, unit: &str) -> ConditionOwned {
    ConditionOwned {
        name: name.to_owned(),
        value: ConditionValueOwned::Number { value, unit: unit.to_owned() },
    }
}

fn curve(bytes: &mut Bytes<'_>) -> Option<PartOwned> {
    let name = bytes.name()?;
    let conditions = vec![
        condition("Exposure", bytes.number()?, "s"),
        condition("Laser", bytes.number()?, "nm"),
    ];
    let column = |name: &str, unit: &str, role, stored| ColumnOwned {
        name: name.to_owned(),
        unit: unit.to_owned(),
        role,
        kind: KindOwned::Number { stored },
    };
    let columns = vec![
        column("Raman shift", "1/cm", Role::Independent, Stored::F64),
        column("counts", "", Role::Measured, Stored::U16),
    ];
    Some(PartOwned {
        name,
        conditions,
        shape: PartShapeOwned::Table { columns, rows: None },
    })
}

fn cube(bytes: &mut Bytes<'_>) -> Option<PartOwned> {
    let name = bytes.name()?;
    let mut axis = |name: &str| {
        let (count, step) = bytes.count().zip(bytes.number())?;
        let places = AxisPlacesOwned::Regular { first: 0.0, step, count };
        Some(AxisOwned { name: name.to_owned(), unit: "um".to_owned(), places })
    };
    let axes = vec![axis("y")?, axis("x")?];
    let cells = QuantityOwned {
        name: "counts".to_owned(),
        unit: String::new(),
        stored: Stored::U32,
        complex: false,
    };
    Some(PartOwned {
        name,
        conditions: Vec::new(),
        shape: PartShapeOwned::Grid { axes, cells },
    })
}

impl Module {
    fn jobs(&self) -> MutexGuard<'_, BTreeMap<u32, Job>> {
        self.jobs.lock().expect("no test panics with it")
    }

    pub fn running(&self) -> usize {
        self.jobs().len()
    }

    /// Lets a job go on. Its end or an error takes it off the list.
    fn step(&self, job: JobId, act: impl FnOnce(&mut Job) -> Result<StepOwned, JobErrorOwned>) -> Answer<StepOwned> {
        let mut jobs = self.jobs();
        let running = jobs.get_mut(&job.0).ok_or(CallError::Api(JobErrorOwned::NoJob))?;
        let step = act(running).and_then(|step| {
            running.check.step(&step)?;
            Ok(step)
        });
        if step.is_err() || running.check.is_over() {
            jobs.remove(&job.0);
        }
        step.map_err(CallError::Api)
    }
}

type Answer<T> = Result<T, CallError<JobErrorOwned>>;

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl ReaderModule for Module {
    type Module<'a> = &'a Self;
    type Feed<'a> = NoFeed;

    fn module(&self) -> &Self {
        self
    }

    fn feed(&self) -> NoFeed {
        NoFeed::default()
    }

    async fn recognise(&self, _: &CallContext, head: FileHeadOwned) -> Answer<RecognisedOwned> {
        let mut bytes = Bytes(&head.head);
        let guess = |sure, reason: &str| GuessOwned { reader: 0, sure, reason: reason.to_owned() };
        let guesses = match (bytes.take(), bytes.take().map(u16::from_le_bytes)) {
            (Some(tag), Some(1)) if tag == *b"MADE" => vec![guess(Sure::Sure, "The file starts as made files do.")],
            (Some(tag), Some(_)) if tag == *b"MADE" => vec![guess(Sure::No, "It is a made file of a newer version.")],
            _ => Vec::new(),
        };
        Ok(RecognisedOwned { guesses })
    }

    async fn begin(&self, _: &CallContext, request: RequestOwned) -> Answer<JobId> {
        if request.reader != info().id {
            return Err(CallError::Api(JobErrorOwned::NoEntry));
        }
        request.check(&info()).map_err(|e| CallError::Api(e.into()))?;
        let size = request.file.size;
        let note = |text: &str| NoteOwned { level: NoteLevel::Told, place: Place::All, text: text.to_owned() };
        let job = Job {
            size,
            check: JobCheck::new(size),
            at: At::Start,
            found: FoundOwned {
                notes: vec![note("Counts are as the detector gave them.")],
                ..FoundOwned::default()
            },
            starts: Vec::new(),
            wanted: Vec::new(),
        };
        let mut jobs = self.jobs();
        let id = jobs.last_key_value().map_or(0, |(id, _)| id + 1);
        jobs.insert(id, job);
        Ok(JobId(id))
    }

    async fn take(&self, _: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.step(job, |job| {
            job.check.take()?;
            // a file too short for its first bytes is asked for whole, and then is none of this format
            if job.size == 0 {
                Err(damaged(0))
            } else {
                Ok(Job::ask(0, job.size.min(6)))
            }
        })
    }

    async fn give(&self, _: &CallContext, job: JobId, bytes: Vec<u8>) -> Answer<StepOwned> {
        self.step(job, |job| {
            job.check.give(bytes.len())?;
            job.give(&bytes)
        })
    }

    async fn read(&self, _: &CallContext, job: JobId, wanted: WantedOwned) -> Answer<StepOwned> {
        self.step(job, |job| {
            job.check.read(&wanted)?;
            job.wanted = wanted.parts.into_iter().rev().collect();
            let first = job.wanted.pop().expect("the check wants one");
            Ok(StepOwned { block: None, next: job.part(first, 0) })
        })
    }

    async fn cancel(&self, _: &CallContext, job: JobId) -> Result<(), Error> {
        self.jobs().remove(&job.0);
        Ok(())
    }
}

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl ModuleLevel for Module {
    async fn shape(&self, _: &CallContext) -> Result<ShapeOwned, Error> {
        let readers = ReadersOwned { readers: vec![info()] };
        Ok(ShapeOwned {
            module: "org.example.made".to_owned(),
            label: "Made files".to_owned(),
            version: "1.0.0".to_owned(),
            licence: "MIT".to_owned(),
            serves: vec![ServedOwned {
                contract: FullVersionOwned {
                    crate_id: CONTRACT.id.to_owned(),
                    version: VersionOwned::new(0, 1, 0),
                },
                wire: VERSION,
                about: readers.to_ww_bytes_owned().expect("encodes"),
            }],
            groups: Vec::new(),
            needs: NeedsOwned::default(),
            entries: vec![],
        })
    }

    async fn granted(&self, _: &CallContext, _: GrantedOwned) -> Result<(), Error> {
        Ok(())
    }

    async fn progress(&self, _: &CallContext) -> Result<ItemStream<ReportOwned>, Error> {
        Ok(Box::pin(futures_lite::stream::pending()))
    }

    async fn settled(&self, _: &CallContext) -> Result<(), Error> {
        Ok(())
    }
}
