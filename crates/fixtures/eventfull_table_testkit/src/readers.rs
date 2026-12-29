//! The test every module of readers passes.

use core::cell::Cell;
use core::ops::ControlFlow;
use std::path::Path;

use eventfull_module_api::{GroupValueOwned, Shape, ShapeOwned};
use eventfull_program_testkit::{check_program, check_shape};
use eventfull_reader_api::{
    CONTRACT, FileHeadOwned, FileInfoOwned, FoundOwned, HEAD_BYTES_MAX, NextOwned, ReaderInfoOwned, ReaderModuleDyn, Readers, ReadersOwned,
    RequestOwned, RestOwned, Sure, WantedOwned,
};
use eventfull_table_api::{BlockOwned, JobErrorOwned};
use eventfull_table_client::ReaderClient;
use eventfull_table_host::{NoRecordings, Opening, OwnError, Progress, RunError, recognise};
use exact_units::Bytes;
use futures_lite::future::block_on;
use wire_weaver::CallContext;
use wire_weaver::shrink_wrap::prelude::*;

use crate::refusal::{is_bad_call, is_gone, refusal, rows_as_text};
use crate::steps::given_settings;

/// Calls after which a reader is stopped, each once.
const STOPS_MAX: u32 = 200;
/// Lengths a file is cut to, and places it is damaged at, spread over it.
const DAMAGES_MAX: usize = 300;
/// The same for a program, where each call goes through two pipes.
const PROGRAM_DAMAGES_MAX: usize = 25;
/// The rows a reader may give of a damaged file: a damaged length must not fill the memory.
const RESULT_BYTES_MAX: Bytes<u64> = Bytes::new(256 << 20);

/// A file a reader reads.
#[derive(Debug, Clone, Copy)]
pub struct Sample<'a> {
    /// The id of the reader.
    pub reader: &'a str,
    /// The name of the file.
    pub name: &'a str,
    /// Its bytes. Made by the test, never a file of somebody.
    pub bytes: &'a [u8],
}

/// What a reader made of a file.
type Read = (FoundOwned, Vec<BlockOwned>, RestOwned);

/// Checks that `module` keeps the contract, with each of the `files` of its readers:
///
/// - What it says about itself is what an app accepts, and an app can read the model of every settings group. Every reader
///   has a file here.
/// - The reader knows its file, says what it holds, and gives all rows of it; the same each time. A part alone has the rows
///   it has among the others.
/// - The file cut short at any place or with damaged bytes is refused with a reason or read, never a fault, and never more
///   rows than fit in memory. So is an empty file.
/// - Calls that are not due end the job. A reader stopped at any call is gone, and the next file reads as before.
///
/// Settings are the defaults but for those in `settings`. A reader's own tests check what it reads.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_readers(module: &dyn ReaderModuleDyn, files: &[Sample<'_>], settings: &[GroupValueOwned]) {
    check(module, files, settings, DAMAGES_MAX);
}

fn check(module: &dyn ReaderModuleDyn, files: &[Sample<'_>], settings: &[GroupValueOwned], damages_max: usize) {
    let cx = CallContext::local();
    let shape = block_on(module.module().shape(&cx)).expect("the shape of the module");
    check_shape(&shape);
    let readers = readers_of(&shape).readers;
    for info in &readers {
        assert!(files.iter().any(|file| file.reader == info.id), "no file for the reader {}", info.id);
    }
    for file in files {
        let place = readers.iter().position(|info| info.id == file.reader);
        let place = place.unwrap_or_else(|| panic!("the module has no reader {}", file.reader));
        let settings = given_settings(&shape, &readers[place].settings, settings);
        let checked = Checked {
            module,
            cx: &cx,
            readers: &readers,
            place,
            settings,
            name: file.name,
            damages_max,
        };
        checked.all(file.bytes);
    }
}

/// Checks that the module `program`, a program of its own, keeps the contract.
///
/// It is checked as by [check_readers] with fewer damaged files, over its standard input and output, and as by
/// [check_program] with its shape file and its end.
///
/// Give the program by `Path::new(env!("CARGO_BIN_EXE_my_module"))`.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_readers_program(program: &Path, files: &[Sample<'_>], settings: &[GroupValueOwned]) {
    check_program::<ReaderClient>(program, &CONTRACT, |client| check(client, files, settings, PROGRAM_DAMAGES_MAX));
}

/// The readers a shape tells of.
fn readers_of(shape: &ShapeOwned) -> ReadersOwned {
    let bytes = shape.to_ww_bytes_owned().expect("the shape as bytes");
    let read = Shape::read(&bytes).expect("a shape an app accepts");
    Readers::of(&read).expect("readers an app accepts");
    let served = shape.serves.iter().find(|served| served.contract.crate_id == CONTRACT.id).expect("the contract");
    ReadersOwned::from_ww_bytes_owned(&served.about).expect("the readers, read before")
}

/// Reads all parts of a file with the reader `info`: what it holds, its rows, and what only they could show.
///
/// # Errors
///
/// As [Opening::found] and [Reading::run](eventfull_table_host::Reading::run).
pub fn read_all(
    module: &dyn ReaderModuleDyn,
    info: &ReaderInfoOwned,
    name: &str,
    bytes: &[u8],
    settings: Vec<GroupValueOwned>,
) -> Result<(FoundOwned, Vec<BlockOwned>, RestOwned), RunError> {
    read_until(module, info, request(info, name, bytes, settings), bytes, None, None)
}

fn request(info: &ReaderInfoOwned, name: &str, bytes: &[u8], settings: Vec<GroupValueOwned>) -> RequestOwned {
    RequestOwned {
        reader: info.id.clone(),
        file: FileInfoOwned { name: name.to_owned(), size: bytes.len() as u64 },
        settings,
    }
}

/// Reads the part at `part`, or all, and stops at the call of the number `stop`.
fn read_until(
    module: &dyn ReaderModuleDyn,
    info: &ReaderInfoOwned,
    request: RequestOwned,
    mut bytes: &[u8],
    part: Option<u16>,
    stop: Option<u32>,
) -> Result<Read, RunError> {
    let cx = CallContext::local();
    let calls = Cell::new(0);
    let pace = |_: Progress| {
        calls.set(calls.get() + 1);
        if stop == Some(calls.get()) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    block_on(async {
        let mut opening = Opening::new(module, &cx, info, request).await?.bytes_max(RESULT_BYTES_MAX);
        let found = opening.found(&mut bytes, &pace).await?;
        let parts = part.map_or_else(|| (0..).take(found.parts.len()).collect(), |part| vec![part]);
        let wanted = WantedOwned { parts, recordings: Vec::new() };
        let mut blocks = Vec::new();
        let mut sink = |block| {
            blocks.push(block);
            Ok::<(), OwnError>(())
        };
        let rest = opening.read(wanted).await?.run(&mut bytes, &mut sink, &mut NoRecordings, &pace).await?;
        Ok((found, blocks, rest))
    })
}

/// A file and its reader.
struct Checked<'a> {
    module: &'a dyn ReaderModuleDyn,
    cx: &'a CallContext,
    readers: &'a [ReaderInfoOwned],
    /// The reader's place.
    place: usize,
    settings: Vec<GroupValueOwned>,
    name: &'a str,
    damages_max: usize,
}

impl Checked<'_> {
    fn all(&self, bytes: &[u8]) {
        self.known(bytes);
        let whole = self.read("whole", bytes, None);
        let whole = whole.unwrap_or_else(|e| panic!("{}: its own file is refused: {e:?}", self.name));
        self.parts(bytes, &whole);
        self.damaged(bytes);
        self.wrong_calls(bytes);
        self.stopped(bytes);
        assert_eq!(
            as_text(&self.read("again", bytes, None).expect("read before")),
            as_text(&whole),
            "{}: later the same",
            self.name
        );
    }

    fn info(&self) -> &ReaderInfoOwned {
        &self.readers[self.place]
    }

    fn request(&self, bytes: &[u8]) -> RequestOwned {
        request(self.info(), self.name, bytes, self.settings.clone())
    }

    fn read(&self, case: &str, bytes: &[u8], part: Option<u16>) -> Result<Read, JobErrorOwned> {
        let read = read_until(self.module, self.info(), self.request(bytes), bytes, part, None);
        refusal(&format!("{}, {case}", self.name), read)
    }

    /// How sure the reader is of a file with these bytes; none where it does not know it.
    fn guess(&self, case: &str, bytes: &[u8]) -> Option<Sure> {
        let head = FileHeadOwned {
            file: FileInfoOwned { name: self.name.to_owned(), size: bytes.len() as u64 },
            head: bytes[..bytes.len().min(HEAD_BYTES_MAX)].to_vec(),
        };
        let guesses = block_on(recognise(self.module, self.cx, self.readers, &head));
        let guesses = guesses.unwrap_or_else(|e| panic!("{}, {case}: a file it does not know is a fault: {e:?}", self.name));
        guesses.iter().find(|guess| usize::from(guess.reader) == self.place).map(|guess| guess.sure)
    }

    fn known(&self, bytes: &[u8]) {
        let sure = self.guess("whole", bytes);
        assert!(
            matches!(sure, Some(Sure::Sure | Sure::Perhaps)),
            "{}: the reader does not know its file: {sure:?}",
            self.name
        );
    }

    /// Each part alone is as it is among the others.
    fn parts(&self, bytes: &[u8], whole: &Read) {
        let (found, blocks, _) = whole;
        for part in (0_u16..).take(found.parts.len()) {
            let case = format!("part {part} alone");
            let (_, alone, _) = self.read(&case, bytes, Some(part)).unwrap_or_else(|e| panic!("{}, {case}: {e:?}", self.name));
            let among: Vec<_> = blocks.iter().filter(|block| block.table == part).cloned().collect();
            assert_eq!(rows_as_text(&alone), rows_as_text(&among), "{}, {case}: other rows", self.name);
        }
    }

    /// Nothing in a file makes a reader break the contract.
    fn damaged(&self, bytes: &[u8]) {
        let every = bytes.len().div_ceil(self.damages_max).max(1);
        for len in (0..bytes.len()).step_by(every) {
            let case = format!("cut to {len} bytes");
            self.guess(&case, &bytes[..len]);
            self.read(&case, &bytes[..len], None).ok();
        }
        for at in (0..bytes.len()).step_by(every) {
            for change in [0x01, 0x80, 0xFF] {
                let mut damaged = bytes.to_vec();
                damaged[at] ^= change;
                let case = format!("byte {at} changed by {change:#04x}");
                self.guess(&case, &damaged);
                self.read(&case, &damaged, None).ok();
            }
        }
    }

    /// Calls of a host that breaks the contract end the job.
    fn wrong_calls(&self, bytes: &[u8]) {
        let begin = || block_on(self.module.begin(self.cx, self.request(bytes))).expect("the file is taken");
        let job = begin();
        is_bad_call("bytes nobody asked for", &block_on(self.module.give(self.cx, job, vec![0])));
        is_gone("bytes nobody asked for", &block_on(self.module.take(self.cx, job)));
        let job = begin();
        let first = WantedOwned { parts: vec![0], ..WantedOwned::default() };
        is_bad_call("a choice before anything is found", &block_on(self.module.read(self.cx, job, first)));
        let job = begin();
        let first = block_on(self.module.take(self.cx, job)).expect("the first step");
        if let NextOwned::Give(ask) = first.next {
            let more = vec![0; ask.len as usize + 1];
            is_bad_call("more bytes than asked for", &block_on(self.module.give(self.cx, job, more)));
        } else {
            block_on(self.module.cancel(self.cx, job)).expect("a job can be cancelled");
        }
        is_gone("a job that ended", &block_on(self.module.take(self.cx, job)));
        let no_reader = RequestOwned {
            reader: format!("{}-other", self.info().id),
            ..self.request(bytes)
        };
        assert!(block_on(self.module.begin(self.cx, no_reader)).is_err(), "a reader that is not there begins");
    }

    /// A reader stopped at any call leaves nothing behind.
    fn stopped(&self, bytes: &[u8]) {
        for stop in 1..=STOPS_MAX {
            match read_until(self.module, self.info(), self.request(bytes), bytes, None, Some(stop)) {
                Err(RunError::Stopped) => {}
                Ok(_) => return,
                Err(e) => panic!("{}: stopped at call {stop}: {e:?}", self.name),
            }
        }
    }
}

/// The same text for the same bits.
fn as_text((found, blocks, rest): &Read) -> String {
    format!("{found:?}\n{}\n{rest:?}", rows_as_text(blocks).join("\n"))
}
