//! NumPy archives as a format of [eventfull_export_module] (CORE-229).
//!
//! An export of samples is an `.npz`: a ZIP of `.npy` arrays that `numpy.load` opens. The entries are stored, not deflated, and each
//! array starts at a multiple of 64 bytes, so it can be mapped.
//!
//! | Entry | Array |
//! |---|---|
//! | `samples.npy` | `(frames, channels)` in the type the samples were recorded in; 24 bits in `<i4` |
//! | `rate.npy` | two `<u8`: the frames per second as numerator and denominator |
//! | `missing.npy` | `(gaps, 2)` of `<u8`: the first frame and the length of each gap |
//! | `scale.npy` | only with a scaled channel: a record per channel with the factor and offset |
//! | `facts.npy` | one text: names, units, dates and facts, a line each |
//!
//! A grid, such as a spectrogram, is another archive:
//!
//! | Entry | Array |
//! |---|---|
//! | `values.npy` | `(steps, places)` in the type the values were recorded in |
//! | `time.npy` | an `<i8` for each step: the tick it starts at |
//! | `clock.npy` | two `<u8`: the ticks per second as numerator and denominator |
//! | `axis.npy` | an `<f8` for each place of the second axis: the frequencies of a spectrogram |
//! | `scale.npy` | only with scaled values: one record with the factor and offset |
//! | `facts.npy` | one text: what the axes are, names, units, dates and facts, a line each |
//!
//! A table is an archive with an array for each column:
//!
//! | Entry | Array |
//! |---|---|
//! | `NAME.npy` | the cells of the column `NAME`: `\|b1`, `<i8`, `<u8`, `<f4`, `<f8`, or `<U` for texts |
//! | `NAME_missing.npy` | `\|b1`, true where the cell has no value; only for a column with such cells that holds no floats |
//! | `facts.npy` | one text: the array, unit and type of each column, names, dates and facts, a line each |
//!
//! Times are whole nanoseconds, from the Unix epoch where the clock has a date and else from the start. Decimals and fractions
//! are doubles. A cell without a value is NaN in floats, and 0 or an empty text elsewhere. No array needs `allow_pickle`. Where
//! two names are the same, a number is added to the later one.
//!
//! Frames that were not recorded are 0 in integer arrays and NaN in float arrays; `missing.npy` says where they are, so
//! they differ from a recorded 0. A fact that was not recorded is `n/a`, an empty one has no text. A scaled channel keeps
//! its stored numbers.
//!
//! The arrays follow the format description of [`numpy.lib.format`], version 1.0: the magic `\x93NUMPY`, the version, the
//! header's length in two little-endian bytes, then a Python dictionary with `descr`, `fortran_order` and `shape`, padded
//! with spaces and ended by a newline so that the data starts at a multiple of 64.
//!
//! [`numpy.lib.format`]: https://numpy.org/doc/stable/reference/generated/numpy.lib.format.html

mod grid;
mod table;

use std::fmt::Write as _;
use std::io::Write as _;

// zip deflates with it; the manifest picks its backend
use flate2 as _;

use eventfull_export_module::api::{
    BlockOwned, ChannelOwned, Clock, DataOwned, FactOwned, FilePlanOwned, FormatInfoOwned, LossKind, LossOwned, Place, Preview, Ratio,
    RequestOwned, ScalarOwned, Scale, ShapeKind, ShapeOwned, Stored, Takes, ValuesOwned, VerdictOwned,
};
use eventfull_export_module::settings::{DecimalSign, Group as _, OriginSettings, TimeForm, ValueSettings, read};
use eventfull_export_module::text::{NOT_RECORDED, Wording};
use eventfull_export_module::{Cell, End, Files, Format, OutFile, Result, Writer, bad_block, failed, too_large, unfit};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

pub use grid::STEPS_MAX;
pub use table::{HELD_BYTES_MAX, TEXTS_BYTES_MAX};

/// The most gaps of missing frames that `missing.npy` holds.
pub const GAPS_MAX: usize = 1 << 16;
/// Where the data of an array starts is a multiple of this.
const ALIGNMENT: u16 = 64;
/// The bytes before the dictionary of a header: magic, version and length.
const PREFIX: usize = 10;
/// The bytes of filling written at once.
const FILL_BYTES: usize = 1 << 16;

/// A NumPy archive.
#[derive(Debug, Clone, Copy, Default)]
pub struct Npy;

impl Format for Npy {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "npz".to_owned(),
            label: "NumPy".to_owned(),
            about:
                "Samples or a spectrogram as an array for numpy.load, in the type they were recorded in, or a table as an array per column."
                    .to_owned(),
            extensions: vec!["npz".to_owned()],
            media_type: "application/zip".to_owned(),
            takes: [ShapeKind::Samples, ShapeKind::Grid, ShapeKind::Table]
                .map(|shape| Takes { shape, tracks_max: 1 })
                .to_vec(),
            preview: Preview::Arrays,
            settings: vec![OriginSettings::ID.to_owned()],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        let files = vec![FilePlanOwned { suffix: String::new(), extension: "npz".to_owned() }];
        only_one(request)?;
        if is_grid(request) {
            let about = grid::Plan::of(request.clone())?.about()?;
            return Ok(VerdictOwned { losses: vec![], files, about });
        }
        if is_table(request) {
            let plan = table::Plan::of(request.clone())?;
            return Ok(VerdictOwned { losses: plan.losses(), files, about: plan.about() });
        }
        let plan = Plan::of(request.clone())?;
        let shape = [plan.frames, plan.channels.len() as u64];
        Ok(VerdictOwned {
            losses: plan.gap_loss().into_iter().collect(),
            files,
            about: about_array("samples.npy", (element(plan.stored)?, shape)),
        })
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        only_one(&request)?;
        if is_grid(&request) {
            return grid::Plan::of(request)?.begin(ZipWriter::new(files.file(0)));
        }
        if is_table(&request) {
            return Ok(table::Plan::of(request)?.begin(ZipWriter::new(files.file(0))));
        }
        let plan = Plan::of(request)?;
        let mut zip = ZipWriter::new(files.file(0));
        let descr = format!("'{}'", element(plan.stored)?.descr);
        start(&mut zip, "samples.npy", true)?;
        put(&mut zip, &header(&descr, &[plan.frames, plan.channels.len() as u64])?)?;
        Ok(Box::new(Open {
            zip: Some(zip),
            plan,
            written: 0,
            gaps: Vec::new(),
            bytes: Vec::new(),
        }))
    }
}

/// Refuses more than one track: samples and a grid beside each other are two archives.
fn only_one(request: &RequestOwned) -> Result<()> {
    match request.tracks.len() {
        2.. => Err(unfit(Place::Export, "A NumPy archive takes one track.")),
        _ => Ok(()),
    }
}

fn is_grid(request: &RequestOwned) -> bool {
    request.tracks.first().is_some_and(|track| matches!(track.shape, ShapeOwned::Grid { .. }))
}

fn is_table(request: &RequestOwned) -> bool {
    request.tracks.first().is_some_and(|track| matches!(track.shape, ShapeOwned::Table { .. }))
}

/// The fact `name` about an archive.
fn said(name: &str, value: ScalarOwned, unit: &str) -> FactOwned {
    FactOwned { name: name.to_owned(), value, unit: unit.to_owned() }
}

/// What the array `name` of `shape` will be.
fn about_array(name: &str, (element, [rows, columns]): (Element, [u64; 2])) -> Vec<FactOwned> {
    let bytes = i128::from(rows) * i128::from(columns) * i128::from(element.size);
    vec![
        said("Array", ScalarOwned::Text(name.to_owned()), ""),
        said("Shape", ScalarOwned::Text(format!("({rows}, {columns})")), ""),
        said("Type", ScalarOwned::Text(format!("{}, {}", element.descr, element.about)), ""),
        said("Size", ScalarOwned::Int(bytes), "B"),
    ]
}

/// How samples of a stored type are written.
#[derive(Debug, Clone, Copy)]
struct Element {
    /// The NumPy type, little endian.
    descr: &'static str,
    /// Its bytes.
    size: u64,
    /// What it is, for the facts.
    about: &'static str,
}

fn element(stored: Stored) -> Result<Element> {
    let of = |descr, size, about| Ok(Element { descr, size, about });
    match stored {
        Stored::I8 => of("|i1", 1, "8-bit signed integer"),
        Stored::U8 => of("|u1", 1, "8-bit unsigned integer"),
        Stored::I16 => of("<i2", 2, "16-bit signed integer"),
        Stored::U16 => of("<u2", 2, "16-bit unsigned integer"),
        Stored::I24 => of("<i4", 4, "24-bit signed integer, held in 32 bits"),
        Stored::I32 => of("<i4", 4, "32-bit signed integer"),
        Stored::U32 => of("<u4", 4, "32-bit unsigned integer"),
        Stored::I64 => of("<i8", 8, "64-bit signed integer"),
        Stored::U64 => of("<u8", 8, "64-bit unsigned integer"),
        Stored::F32 => of("<f4", 4, "32-bit float"),
        Stored::F64 => of("<f8", 8, "64-bit float"),
        Stored::Unknown(_) => Err(unfit(Place::Track(0), "The module is too old for this type of samples.")),
    }
}

/// What every archive says of its track.
struct Head {
    title: String,
    program: String,
    name: String,
    source: String,
    clock: Clock,
    export_facts: Vec<FactOwned>,
    facts: Vec<FactOwned>,
    with_facts: bool,
}

impl Head {
    /// The times of the facts, as dates where the clock has one.
    fn words(&self) -> Wording {
        let dates = ValueSettings { time: TimeForm::Absolute, ..ValueSettings::default() };
        Wording::new(self.clock, dates, DecimalSign::Point)
    }

    /// The lines `facts.npy` begins with.
    fn first_lines(&self) -> String {
        let mut text = String::new();
        line(&mut text, "Title", &self.title, "");
        line(&mut text, "Program", &self.program, "");
        line(&mut text, "Track", &self.name, "");
        if !self.source.is_empty() {
            line(&mut text, "Source", &self.source, "");
        }
        text
    }

    /// Adds a line for each fact, where the settings ask for them.
    fn fact_lines(&self, text: &mut String) {
        if self.with_facts {
            for fact in &self.export_facts {
                fact_line(text, fact, &Wording::of_export());
            }
            for fact in &self.facts {
                fact_line(text, fact, &self.words().exact());
            }
        }
    }
}

/// What `request` says of its first track, and the shape of that; `None` without a track.
fn split(request: RequestOwned) -> Result<Option<(Head, ShapeOwned)>> {
    let origin: OriginSettings = read(&request)?;
    let Some(track) = request.tracks.into_iter().next() else {
        return Ok(None);
    };
    let head = Head {
        title: request.title,
        program: request.program,
        name: track.name,
        source: track.source,
        clock: track.clock,
        export_facts: request.facts,
        facts: track.facts,
        with_facts: origin.facts,
    };
    Ok(Some((head, track.shape)))
}

/// What the archive holds but for its samples.
struct Plan {
    head: Head,
    channels: Vec<ChannelOwned>,
    stored: Stored,
    rate: Ratio,
    first: i64,
    frames: u64,
    /// How many of the frames are missing, where known.
    missing: Option<u64>,
}

impl Plan {
    fn of(request: RequestOwned) -> Result<Self> {
        let Some((head, shape)) = split(request)? else {
            return Err(unfit(Place::Export, "There are no samples to write."));
        };
        let ShapeOwned::Samples { channels, stored, rate, first, frames, missing } = shape else {
            return Err(unfit(Place::Track(0), "The track holds no samples."));
        };
        let Some(frames) = frames else {
            let reason = "NumPy states the number of frames before the data, and this track has none yet. \
                          Export a finished span, or use a format that takes a track without one.";
            return Err(unfit(Place::Track(0), reason));
        };
        let size = element(stored)?.size;
        if frames.checked_mul(channels.len() as u64).and_then(|n| n.checked_mul(size)).is_none() {
            return Err(unfit(Place::Track(0), "The array would be larger than can be counted. Export a shorter span."));
        }
        Ok(Self { head, channels, stored, rate, first, frames, missing })
    }

    /// What is said of frames that were not recorded; nothing where there are none.
    fn gap_loss(&self) -> Option<LossOwned> {
        let filled = if matches!(self.stored, Stored::F32 | Stored::F64) {
            "NaN"
        } else {
            "0"
        };
        let frames = match self.missing {
            Some(0) => return None,
            Some(1) => "1 frame that was not recorded is".to_owned(),
            Some(n) => format!("{n} frames that were not recorded are"),
            None => "Frames that were not recorded are".to_owned(),
        };
        Some(LossOwned {
            place: Place::Track(0),
            kind: LossKind::Filled,
            text: format!("{frames} written as {filled}; missing.npy says where."),
        })
    }

    /// The text of `facts.npy`: a line each for what the array holds no place for.
    fn facts_text(&self) -> Result<String> {
        let words = self.head.words();
        let mut text = self.head.first_lines();
        line(&mut text, "Stored as", element(self.stored)?.about, "");
        line(&mut text, "Rate", &fraction(self.rate), "Hz");
        line(&mut text, "Clock", &fraction(self.head.clock.ticks_per_second), "ticks per second");
        line(&mut text, "First frame at tick", &self.first.to_string(), "");
        if words.time_form() == TimeForm::Absolute
            && let Some(date) = words.text(Cell::Time(self.first))
        {
            line(&mut text, "First frame", &date, "UTC");
        }
        for (n, channel) in (1_u32..).zip(&self.channels) {
            channel_lines(&mut text, &format!("Channel {n}"), channel);
        }
        self.head.fact_lines(&mut text);
        Ok(text)
    }
}

/// `ratio` as `48000` or `30000/1001`.
fn fraction(ratio: Ratio) -> String {
    match ratio.den {
        1 => ratio.num.to_string(),
        den => format!("{}/{den}", ratio.num),
    }
}

/// Adds `name: value unit`; what would break the line is written as an escape.
fn line(text: &mut String, name: &str, value: &str, unit: &str) {
    escape(text, name);
    text.push_str(": ");
    escape(text, value);
    if !unit.is_empty() {
        text.push(' ');
        escape(text, unit);
    }
    text.push('\n');
}

fn escape(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            c => out.push(c),
        }
    }
}

/// Adds what `channel`, called `what`, is.
fn channel_lines(text: &mut String, what: &str, channel: &ChannelOwned) {
    line(text, what, &channel.name, "");
    if !channel.unit.is_empty() {
        line(text, &format!("{what} unit"), &channel.unit, "");
    }
    // the unit is that of the scaled value, not of the numbers in the array
    if let Some(Scale { factor_num, factor_den, offset_num, offset_den }) = channel.scale {
        let value = format!("stored * {factor_num}/{factor_den} + {offset_num}/{offset_den}, see scale.npy");
        line(text, &format!("{what} value"), &value, "");
    }
    if !channel.description.is_empty() {
        line(text, &format!("{what} about"), &channel.description, "");
    }
}

fn fact_line(text: &mut String, fact: &FactOwned, words: &Wording) {
    let value = words.text(Cell::from(&fact.value)).unwrap_or_else(|| NOT_RECORDED.to_owned());
    line(text, &fact.name, &value, words.fact_unit(fact));
}

/// The header of an array of `shape` whose type is `descr`, as version 1.0 of the format has it.
fn header(descr: &str, shape: &[u64]) -> Result<Vec<u8>> {
    let mut dict = format!("{{'descr': {descr}, 'fortran_order': False, 'shape': (");
    for (n, side) in shape.iter().enumerate() {
        if n > 0 {
            dict.push(' ');
        }
        write!(dict, "{side},").map_err(failed)?;
    }
    // a tuple of two or more has no comma at its end
    if shape.len() > 1 {
        dict.pop();
    }
    dict.push_str("), }");
    let unpadded = PREFIX + dict.len() + 1;
    let padding = unpadded.next_multiple_of(usize::from(ALIGNMENT)) - unpadded;
    dict.extend(core::iter::repeat_n(' ', padding));
    dict.push('\n');
    let length = u16::try_from(dict.len()).map_err(failed)?;
    let mut out = Vec::with_capacity(PREFIX + dict.len());
    out.extend_from_slice(b"\x93NUMPY\x01\x00");
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(dict.as_bytes());
    Ok(out)
}

/// Begins the entry `name`, stored; `large` for one that may pass 4 GiB.
fn start(zip: &mut ZipWriter<OutFile>, name: &str, large: bool) -> Result<()> {
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .large_file(large)
        .with_alignment(ALIGNMENT);
    zip.start_file(name, options).map_err(failed)
}

fn put(zip: &mut ZipWriter<OutFile>, bytes: &[u8]) -> Result<()> {
    zip.write_all(bytes).map_err(failed)
}

/// Writes the entry `name` whole.
fn entry(zip: &mut ZipWriter<OutFile>, name: &str, descr: &str, shape: &[u64], data: &[u8]) -> Result<()> {
    start(zip, name, false)?;
    put(zip, &header(descr, shape)?)?;
    put(zip, data)
}

/// An archive being written.
struct Open {
    /// None once it is finished.
    zip: Option<ZipWriter<OutFile>>,
    plan: Plan,
    /// Frames written so far, filled ones included.
    written: u64,
    /// The first frame and length of each gap.
    gaps: Vec<(u64, u64)>,
    /// The samples of a block, kept for their room.
    bytes: Vec<u8>,
}

impl Open {
    /// Counts `frames` more; an error when the request said fewer.
    fn count(&mut self, frames: u64) -> Result<()> {
        self.written = self
            .written
            .checked_add(frames)
            .filter(|written| *written <= self.plan.frames)
            .ok_or_else(|| bad_block("More frames than the request said."))?;
        Ok(())
    }

    /// Notes a gap of `length` frames from the frame written next, and fills it.
    fn gap(&mut self, length: u64) -> Result<()> {
        if length == 0 {
            return Ok(());
        }
        let first = self.written;
        self.count(length)?;
        let full = self.gaps.len() >= GAPS_MAX;
        match self.gaps.last_mut() {
            // blocks may cut a gap in pieces
            Some((start, held)) if *start + *held == first => *held += length,
            _ if full => {
                return Err(too_large(format!("The samples have more than {GAPS_MAX} gaps. Export a shorter span.")));
            }
            _ => self.gaps.push((first, length)),
        }
        self.fill(length)
    }

    /// Writes `frames` frames of 0, or of NaN in a float array.
    fn fill(&mut self, frames: u64) -> Result<()> {
        let size = element(self.plan.stored)?.size;
        let mut left = frames
            .checked_mul(self.plan.channels.len() as u64)
            .and_then(|n| n.checked_mul(size))
            .ok_or_else(|| too_large("A gap is larger than can be counted."))?;
        let one: Vec<u8> = match self.plan.stored {
            Stored::F32 => f32::NAN.to_le_bytes().to_vec(),
            Stored::F64 => f64::NAN.to_le_bytes().to_vec(),
            _ => vec![0],
        };
        let filling = one.repeat(FILL_BYTES / one.len());
        let zip = self.zip.as_mut().ok_or_else(|| failed("The archive is finished."))?;
        while left > 0 {
            let n = usize::try_from(left).unwrap_or(usize::MAX).min(filling.len());
            put(zip, filling.get(..n).unwrap_or_default())?;
            left -= n as u64;
        }
        Ok(())
    }

    /// Writes the recorded samples of `values`.
    fn samples(&mut self, values: &ValuesOwned) -> Result<()> {
        let channels = self.plan.channels.len().max(1);
        self.bytes.clear();
        let n = encode(self.plan.stored, values, &mut self.bytes)?;
        self.count((n / channels) as u64)?;
        let zip = self.zip.as_mut().ok_or_else(|| failed("The archive is finished."))?;
        put(zip, &self.bytes)
    }

    /// Writes the arrays that stand beside the samples.
    fn beside(&self, zip: &mut ZipWriter<OutFile>) -> Result<()> {
        let Ratio { num, den } = self.plan.rate;
        entry(zip, "rate.npy", "'<u8'", &[2], &[num.to_le_bytes(), den.to_le_bytes()].concat())?;
        let gaps: Vec<u8> = self
            .gaps
            .iter()
            .flat_map(|(first, length)| [first.to_le_bytes(), length.to_le_bytes()].concat())
            .collect();
        entry(zip, "missing.npy", "'<u8'", &[self.gaps.len() as u64, 2], &gaps)?;
        scales(zip, &self.plan.channels)?;
        facts(zip, &self.plan.facts_text()?)
    }
}

/// Writes `scale.npy` of `channels` where one is scaled.
fn scales(zip: &mut ZipWriter<OutFile>, channels: &[ChannelOwned]) -> Result<()> {
    if channels.iter().all(|channel| channel.scale.is_none()) {
        return Ok(());
    }
    let descr = "[('factor_num', '<i8'), ('factor_den', '<u8'), ('offset_num', '<i8'), ('offset_den', '<u8')]";
    let records: Vec<u8> = channels.iter().flat_map(|channel| record(channel.scale)).collect();
    entry(zip, "scale.npy", descr, &[channels.len() as u64], &records)
}

/// Writes `text` as `facts.npy`.
fn facts(zip: &mut ZipWriter<OutFile>, text: &str) -> Result<()> {
    let descr = format!("'<U{}'", text.chars().count());
    let utf32: Vec<u8> = text.chars().flat_map(|c| u32::from(c).to_le_bytes()).collect();
    entry(zip, "facts.npy", &descr, &[], &utf32)
}

/// The record of `scale.npy` of a channel; one that is not scaled keeps its numbers.
fn record(scale: Option<Scale>) -> Vec<u8> {
    let Scale { factor_num, factor_den, offset_num, offset_den } =
        scale.unwrap_or(Scale { factor_num: 1, factor_den: 1, offset_num: 0, offset_den: 1 });
    [
        factor_num.to_le_bytes(),
        factor_den.to_le_bytes(),
        offset_num.to_le_bytes(),
        offset_den.to_le_bytes(),
    ]
    .concat()
}

/// Adds `values` of `stored` samples to `out`, little endian and bit for bit; how many there are.
fn encode(stored: Stored, values: &ValuesOwned, out: &mut Vec<u8>) -> Result<usize> {
    macro_rules! le {
        ($v:expr) => {{
            out.extend($v.iter().flat_map(|x| x.to_le_bytes()));
            Ok($v.len())
        }};
    }
    match (stored, values) {
        (Stored::I8, ValuesOwned::I8(v)) => le!(v),
        (Stored::U8, ValuesOwned::U8(v)) => le!(v),
        (Stored::I16, ValuesOwned::I16(v)) => le!(v),
        (Stored::U16, ValuesOwned::U16(v)) => le!(v),
        (Stored::I24 | Stored::I32, ValuesOwned::I32(v)) => le!(v),
        (Stored::U32, ValuesOwned::U32(v)) => le!(v),
        (Stored::I64, ValuesOwned::I64(v)) => le!(v),
        (Stored::U64, ValuesOwned::U64(v)) => le!(v),
        (Stored::F32, ValuesOwned::F32(v)) => le!(v),
        (Stored::F64, ValuesOwned::F64(v)) => le!(v),
        _ => Err(bad_block("Samples of another type than the request said.")),
    }
}

impl Writer for Open {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        let DataOwned::Samples { missing, values } = block.data else {
            return Err(bad_block("The block holds no samples."));
        };
        self.gap(missing)?;
        self.samples(&values)
    }

    fn end(&mut self) -> Result<End> {
        if self.written != self.plan.frames {
            let (written, said) = (self.written, self.plan.frames);
            return Err(bad_block(format!("The samples end after {written} of {said} frames.")));
        }
        let mut zip = self.zip.take().ok_or_else(|| failed("The archive is finished."))?;
        self.beside(&mut zip)?;
        zip.finish().map_err(failed)?;
        Ok(End::Done { losses: vec![] })
    }
}
