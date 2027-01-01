//! The honest reader of recordings: files of takes, a made-up format.
//!
//! After four letters come the number of takes and the number of levels as one byte each, and the levels of two bytes: a table.
//! Each take has the bytes of its pieces and its samples as four bytes each, the time between two samples in microseconds
//! as two, and its channels as one, whose highest bit says that it has digital signals. A piece is a letter and a number of four
//! bytes, and what that letter has behind it.

use eventfull_reader_module::api::{
    Amount, FileHeadOwned, FoundClockOwned, FoundOwned, FoundTrackOwned, LeftOutOwned, PartOwned, PartShapeOwned, ReaderInfoOwned,
    RecordingOwned, RequestOwned, RestOwned, Short, SignatureOwned, Sure,
};
use eventfull_reader_module::tables::{CellsOwned, ColumnOwned, KindOwned, Place, Role, Stored, ValuesOwned};
use eventfull_reader_module::{
    Desk, Group, Item as _, Module, Reader, Recording, Result as ReadResult, Work, definition, items, settings, unfit,
};
use eventfull_time::{ClockDefOwned, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Micros, Nanos};
use shrink_wrap::prelude::*;
use ww_tape::samples::Scalar;
use ww_tape::{
    ClockNum, ElementDesc, Ends, EventsDef, GridDefOwned, ItemsOwned, Magnitude, MagnitudeOf, Ratio64, TrackDefOwned, TrackKey,
    TrackKindOwned, TrackNum, TrackRepeat,
};

use crate::logic::{Logic, bank};

/// The letters such a file starts with.
const MAGIC: &[u8] = b"TAKE";
/// The bytes before the pieces of a take.
const HEAD_LEN: u64 = 11;
/// The bytes of the letter and the number of a piece.
const PIECE_LEN: u64 = 5;
/// The bit of the channels that says that a take has digital signals.
const HAS_SIGNALS: u8 = 0x80;
/// The track of the samples.
pub const SOUND: TrackNum = TrackNum::new(1);
/// The track of the notes.
pub const NOTES: TrackNum = TrackNum::new(2);

/// What was noted during a take.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Note {
    /// A number.
    pub value: u32,
}

items!(Note);

/// Settings of the reader of takes. They change how it works, never what comes out.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct TakesSettings {
    /// The samples it reads and writes at once.
    pub batch: u32,
}

impl Default for TakesSettings {
    fn default() -> Self {
        Self { batch: 4096 }
    }
}

impl Group for TakesSettings {
    const ID: &'static str = "tech.vhrd.trial-takes.work";
    const LABEL: &'static str = "Work";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::TakesSettings);

    fn check(&self) -> Result<(), (&'static str, String)> {
        if self.batch > 0 {
            Ok(())
        } else {
            Err(("batch", "A batch has at least one sample.".to_owned()))
        }
    }
}

/// A take of a made file.
#[derive(Debug, Clone)]
pub struct Take {
    /// The channels, 1 to 127.
    pub channels: u8,
    /// The time between two samples.
    pub period: Micros<u16>,
    /// What was recorded, in order.
    pub pieces: Vec<Piece>,
}

/// A piece of a take.
#[derive(Debug, Clone)]
pub enum Piece {
    /// Samples, the channels interleaved.
    Samples(Vec<i16>),
    /// So many samples are lost.
    Lost(u32),
    /// A note at a time in nanoseconds.
    Note(i64, u32),
    /// So many notes are lost.
    NotesLost(u32),
    /// A digital signal changes.
    Change {
        /// Which one.
        signal: u32,
        /// When, in nanoseconds.
        at: i64,
        /// Its level: the plane `value`.
        value: u64,
        /// The plane `other`, 0 for levels of 0 and 1.
        other: u64,
    },
    /// Nobody knows a digital signal from a time on.
    SignalLost {
        /// Which one.
        signal: u32,
        /// From when on, in nanoseconds.
        at: i64,
    },
    /// Every change before this time is written.
    Reached(i64),
    /// So many changes are lost, and nobody knows any signal until its next one.
    ChangesLost(u32),
}

impl Piece {
    /// Whether it is one of the digital signals.
    fn is_of_signals(&self) -> bool {
        matches!(self, Self::Change { .. } | Self::SignalLost { .. } | Self::Reached(_) | Self::ChangesLost(_))
    }
}

/// A module of one reader, which gives recordings.
pub fn takes() -> Module {
    Module::new("tech.vhrd.trial-takes", "Trial takes", "1.0.0", "MIT")
        .reader(Takes)
        .group::<TakesSettings>()
}

/// A file of `levels` and `takes`.
///
/// # Panics
///
/// When a list is longer than the format takes.
pub fn takes_file(levels: &[u16], takes: &[Take]) -> Vec<u8> {
    let byte = |n: usize| u8::try_from(n).expect("a short list");
    let four = |n: usize| u32::try_from(n).expect("a short take").to_le_bytes();
    let mut file = [MAGIC, &[byte(takes.len()), byte(levels.len())]].concat();
    file.extend(levels.iter().flat_map(|level| level.to_le_bytes()));
    for take in takes {
        let (mut pieces, mut samples) = (Vec::new(), 0);
        for piece in &take.pieces {
            let (letter, number) = match piece {
                Piece::Samples(values) => (b'S', four(values.len() / usize::from(take.channels))),
                Piece::Lost(count) => (b'L', count.to_le_bytes()),
                Piece::Note(_, value) => (b'N', value.to_le_bytes()),
                Piece::NotesLost(count) => (b'M', count.to_le_bytes()),
                Piece::Change { signal, .. } => (b'C', signal.to_le_bytes()),
                Piece::SignalLost { signal, .. } => (b'X', signal.to_le_bytes()),
                Piece::Reached(_) => (b'A', [0; 4]),
                Piece::ChangesLost(count) => (b'B', count.to_le_bytes()),
            };
            pieces.push(letter);
            pieces.extend(number);
            match piece {
                Piece::Samples(values) => pieces.extend(values.iter().flat_map(|value| value.to_le_bytes())),
                Piece::Note(at, _) | Piece::SignalLost { at, .. } | Piece::Reached(at) => pieces.extend(at.to_le_bytes()),
                Piece::Change { at, value, other, .. } => {
                    pieces.extend([at.to_le_bytes(), value.to_le_bytes(), other.to_le_bytes()].as_flattened());
                }
                Piece::Lost(_) | Piece::NotesLost(_) | Piece::ChangesLost(_) => {}
            }
            if matches!(piece, Piece::Samples(_) | Piece::Lost(_)) {
                samples += u32::from_le_bytes(number) as usize;
            }
        }
        file.extend(four(pieces.len()));
        file.extend(four(samples));
        file.extend(take.period.get().to_le_bytes());
        let has_signals = take.pieces.iter().any(Piece::is_of_signals);
        file.push(take.channels | if has_signals { HAS_SIGNALS } else { 0 });
        file.extend(pieces);
    }
    file
}

/// Reads files of takes.
struct Takes;

/// Where the pieces of a take are.
struct Pieces {
    at: u64,
    /// That of the file where it is cut short.
    end: u64,
    channels: u64,
    /// The samples that the file states.
    samples: u64,
    /// It has a track of digital signals.
    has_signals: bool,
}

impl Reader for Takes {
    fn info(&self) -> ReaderInfoOwned {
        ReaderInfoOwned {
            id: "takes".to_owned(),
            label: "Takes".to_owned(),
            about: "Reads takes of 16-bit samples with notes, and a table of levels.".to_owned(),
            extensions: vec!["take".to_owned()],
            signatures: vec![SignatureOwned { at: 0, bytes: MAGIC.to_vec() }],
            settings: vec![TakesSettings::ID.to_owned()],
        }
    }

    fn recognise(&self, file: &FileHeadOwned) -> Option<(Sure, String)> {
        file.head.starts_with(MAGIC).then(|| (Sure::Sure, "The file starts with TAKE.".to_owned()))
    }

    fn read(&self, request: RequestOwned, mut desk: Desk) -> Work<ReadResult<RestOwned>> {
        Box::pin(async move {
            let batch = u64::from(settings::<TakesSettings>(&request.settings)?.batch);
            let (found, levels, takes) = find(&mut desk).await?;
            let wanted = desk.choose(found).await;
            for part in wanted.parts {
                let values = ValuesOwned::U16(levels.clone());
                desk.give(part, vec![CellsOwned { missing: vec![], values }]).await;
            }
            let mut rest = RestOwned::default();
            for recording in &wanted.recordings {
                let take = takes.get(usize::from(recording.recording));
                let take = take.ok_or_else(|| unfit(Place::All, "The take is not there."))?;
                let mut out = desk.open(recording).await?;
                let written = write(&mut out, take, batch).await?;
                out.finish().await?;
                if written < take.samples && recording.tracks.contains(&SOUND) {
                    let text = format!("Take {} ends {} samples too early.", recording.recording + 1, take.samples - written);
                    rest.short.push(Short {
                        recording: recording.recording,
                        track: SOUND,
                        left_out: rest.left_out.len() as u16,
                    });
                    rest.left_out.push(LeftOutOwned { text, at: None });
                }
            }
            Ok(rest)
        })
    }
}

/// Writes the pieces of a take as they lie in the file, up to where it is cut short. The number of its samples.
async fn write(out: &mut Recording<'_>, take: &Pieces, batch: u64) -> ReadResult<u64> {
    let (mut at, mut written) = (take.at, 0);
    let mut signals = Logic::default();
    while at + PIECE_LEN <= take.end {
        let head = out.bytes(at, PIECE_LEN).await?;
        let (letter, number) = head.split_first_chunk().map_or((0, 0), |([letter], number)| (*letter, four(number)));
        at += PIECE_LEN;
        if matches!(letter, b'S' | b'L') && written + number > take.samples {
            return Err(unfit(Place::All, format!("The take has more samples than it states, at byte {at}.")));
        }
        match letter {
            b'S' => {
                written += write_samples(out, take, (at, number), batch).await?;
                at += number * take.channels * 2;
            }
            b'L' => {
                out.gap(SOUND, number).await?;
                written += number;
            }
            b'M' => out.gap(NOTES, number).await?,
            b'N' if at + 8 <= take.end => {
                let time = out.bytes(at, 8).await?;
                let time = Tick(i64::from_le_bytes(time.first_chunk().copied().unwrap_or_default()));
                let value = u32::try_from(number).unwrap_or(u32::MAX);
                out.items(NOTES, &[(time, Note { value })]).await?;
                at += 8;
            }
            b'N' => break,
            b'C' | b'X' | b'A' | b'B' if take.has_signals => {
                let len = Logic::len(letter);
                if at + len > take.end {
                    break;
                }
                let bytes = out.bytes(at, len).await?;
                signals.write(out, letter, number as u32, &bytes).await?;
                at += len;
            }
            _ => return Err(unfit(Place::All, format!("The file is damaged at byte {at}."))),
        }
    }
    Ok(written)
}

/// Writes the `number` samples that lie from byte `at` on, `batch` of them at a time. How many of them the file has.
async fn write_samples(out: &mut Recording<'_>, take: &Pieces, (at, number): (u64, u64), batch: u64) -> ReadResult<u64> {
    let sample = take.channels * 2;
    let there = number.min((take.end - at) / sample);
    for from in (0..there).step_by(usize::try_from(batch).unwrap_or(usize::MAX)) {
        let bytes = out.bytes(at + from * sample, (there - from).min(batch) * sample).await?;
        let values: Vec<i16> = bytes.as_chunks().0.iter().map(|two| i16::from_le_bytes(*two)).collect();
        out.samples(SOUND, &values).await?;
    }
    Ok(there)
}

/// What the file holds: that as the app is told, the levels, and where the takes are.
async fn find(desk: &mut Desk) -> ReadResult<(FoundOwned, Vec<u16>, Vec<Pieces>)> {
    let head = desk.bytes(0, 6).await?;
    let Some([count, levels]) = head.strip_prefix(MAGIC) else {
        return Err(unfit(Place::All, "The file does not start with TAKE."));
    };
    let bytes = desk.bytes(6, u64::from(*levels) * 2).await?;
    let levels: Vec<u16> = bytes.as_chunks().0.iter().map(|two| u16::from_le_bytes(*two)).collect();
    let mut at = 6 + bytes.len() as u64;
    let (mut recordings, mut takes) = (Vec::new(), Vec::new());
    for n in 1..=*count {
        let head = desk.bytes(at, HEAD_LEN).await?;
        let (sizes, rest) = head.split_at_checked(8).unwrap_or_default();
        let (len, samples) = (four(sizes), four(sizes.get(4..).unwrap_or_default()));
        let &[low, high, channels] = rest else {
            return Err(unfit(Place::All, "The file is cut short."));
        };
        let (has_signals, channels) = (channels & HAS_SIGNALS != 0, channels & !HAS_SIGNALS);
        at += HEAD_LEN;
        // a file cut short still gives what is there
        let end = (at + len).min(desk.size());
        let period = Nanos::new(u64::from(u16::from_le_bytes([low, high])) * 1000);
        if channels == 0 || period.get() == 0 {
            return Err(unfit(Place::All, format!("Take {n} is damaged.")));
        }
        takes.push(Pieces { at, end, channels: channels.into(), samples, has_signals });
        let mut take = recording(n, u32::from(channels), period, samples)?;
        take.tracks.extend(has_signals.then(bank));
        recordings.push(take);
        at = end;
    }
    let parts = if levels.is_empty() {
        vec![]
    } else {
        vec![table(levels.len() as u64)]
    };
    Ok((FoundOwned { parts, recordings, ..FoundOwned::default() }, levels, takes))
}

/// The first four bytes as a number.
fn four(bytes: &[u8]) -> u64 {
    u32::from_le_bytes(bytes.first_chunk().copied().unwrap_or_default()).into()
}

pub fn table(rows: u64) -> PartOwned {
    let column = ColumnOwned {
        name: "level".to_owned(),
        unit: String::new(),
        role: Role::Measured,
        kind: KindOwned::Number { stored: Stored::U16 },
    };
    PartOwned {
        name: "Levels".to_owned(),
        conditions: vec![],
        shape: PartShapeOwned::Table { columns: vec![column], rows: Some(rows) },
    }
}

/// Take `n`: its samples, whose number the file states, and its notes, over a clock of nanoseconds.
pub fn recording(n: u8, channels: u32, period: Nanos<u64>, samples: u64) -> ReadResult<RecordingOwned> {
    let clock = ClockDefOwned {
        key: ClockKey(1),
        origin: ClockOrigin::RunStart,
        rate: Rate::new(Magnitude::pow10(9)),
        resolution: MagnitudeOf::new(Magnitude::pow10(-9)),
        label: "take".to_owned(),
    };
    let grid = GridDefOwned {
        channels: UNib32(channels),
        period: Ratio64::new(period.get(), 1).ok_or_else(|| unfit(Place::All, "The samples have no rate."))?,
        scale: Magnitude::ONE,
        summaries: None,
        media: None,
        axes: vec![],
    };
    let element = ElementDesc::of_scalar(Scalar::I16, 1);
    let sound = track(SOUND, "Sound", ItemsOwned::Numbers { element, unit: None }, TrackKindOwned::Series(grid));
    let notes = EventsDef { ends: Ends::Instants, flags: false };
    let notes = track(NOTES, "Notes", ItemsOwned::ShrinkWrap(Note::ty().reference()), TrackKindOwned::Events(notes));
    Ok(RecordingOwned {
        name: format!("Take {n}"),
        conditions: vec![],
        start: None,
        about: None,
        clocks: vec![FoundClockOwned { number: ClockNum::new(1), clock }],
        bundles: vec![definition::<Note>()],
        tracks: vec![
            FoundTrackOwned { def: sound, amount: Some(Amount::Stated(samples)) },
            FoundTrackOwned { def: notes, amount: None },
        ],
    })
}

pub(crate) fn track(number: TrackNum, label: &str, items: ItemsOwned, kind: TrackKindOwned) -> TrackDefOwned {
    TrackDefOwned {
        number,
        key: TrackKey::new(number.get().into()),
        clock: ClockNum::new(1),
        dimensions: vec![],
        items,
        label: label.to_owned(),
        repeat: TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: vec![],
        defined_twice: false,
    }
}
