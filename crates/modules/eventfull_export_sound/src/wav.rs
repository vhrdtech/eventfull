//! WAV, by the RIFF structures of Microsoft's "Multimedia Programming Interface and Data Specifications 1.0" and its
//! `WAVE_FORMAT_EXTENSIBLE`, EBU Tech 3285 (`bext`) and EBU Tech 3306 (RF64).
//!
//! A file is RF64 from 4 GiB on. A `JUNK` chunk at the start keeps room for `ds64`, so the length need not be known
//! before.

use std::io::{Cursor, Seek, SeekFrom, Write};

use eventfull_export_module::api::{
    BlockOwned, DataOwned, FactOwned, FilePlanOwned, FormatInfoOwned, LossOwned, Place, Preview, RequestOwned, ScalarOwned, ShapeKind,
    Stored, Takes, ValuesOwned, VerdictOwned,
};
use eventfull_export_module::settings::{Group as _, OriginSettings};
use eventfull_export_module::{End, Files, Format, OutFile, Result, Writer, bad_block, failed, losses, unfit};
use exact_units::Nanos;

use crate::{Date, SILENCE_BYTES_MAX, Sound, TAG_BYTES_MAX};

/// Bytes of a `ds64` chunk without its header: three sizes and the length of an empty table (EBU Tech 3306 §3).
const DS64_LEN: u32 = 28;
/// Where the chunk that becomes `ds64` starts: after `RIFF`, the size and `WAVE`.
const DS64_AT: u64 = 12;
/// What a 32-bit size says when the true one is in `ds64`.
const IN_DS64: u32 = u32::MAX;
/// Bytes of a `bext` chunk without a coding history (EBU Tech 3285 §2.3).
const BEXT_LEN: u32 = 602;
/// `fmt ` tags and the tail of the sub-format GUIDs (`KSDATAFORMAT_SUBTYPE_*`).
const PCM: u16 = 1;
const IEEE_FLOAT: u16 = 3;
const EXTENSIBLE: u16 = 0xFFFE;
const GUID_TAIL: [u8; 14] = [0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71];
/// The facts that have a tag of their own in `LIST INFO`, by name.
const INFO_NAMED: [(&str, &[u8; 4]); 4] = [("artist", b"IART"), ("copyright", b"ICOP"), ("genre", b"IGNR"), ("album", b"IPRD")];

/// A WAV file, RF64 past 4 GiB.
#[derive(Debug, Clone, Copy, Default)]
pub struct Wav;

impl Format for Wav {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "wav".to_owned(),
            label: "WAV".to_owned(),
            about: "Samples as they were recorded, with title, date and tags. Every audio tool opens it.".to_owned(),
            extensions: vec!["wav".to_owned()],
            media_type: "audio/vnd.wave".to_owned(),
            takes: vec![Takes { shape: ShapeKind::Samples, tracks_max: 1 }],
            preview: Preview::Sound,
            settings: vec![OriginSettings::ID.to_owned()],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        let sound = Sound::of(request.clone())?;
        let form = Form::of(&sound)?;
        let mut told: Vec<LossOwned> = Vec::new();
        if sound.missing != Some(0) {
            told.push(losses::missing_as_silence(Place::Track(0), sound.missing));
        }
        if info(&sound).1 {
            // a text of the list ends in a NUL
            told.push(crate::tag_cut(TAG_BYTES_MAX - 1));
        }
        Ok(VerdictOwned {
            losses: told,
            files: vec![FilePlanOwned { suffix: String::new(), extension: "wav".to_owned() }],
            about: about(&sound, form)?,
        })
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        Ok(Box::new(Riff::begin(&Sound::of(request)?, files.file(0))?))
    }
}

/// What the file will be: its size is exact.
fn about(sound: &Sound, form: Form) -> Result<Vec<FactOwned>> {
    let mut about = crate::about(sound, u32::from(form.bits));
    if form.is_float() {
        about.push(crate::said("Samples", ScalarOwned::Text("floating point".to_owned()), ""));
    }
    if let Some(frames) = sound.frames {
        let mut head = Cursor::new(Vec::new());
        Riff::begin(sound, &mut head)?;
        let data = i128::from(frames) * i128::from(form.align);
        about.push(crate::said("Size", ScalarOwned::Int(head.into_inner().len() as i128 + data + data % 2), "B"));
    }
    Ok(about)
}

/// How the samples lie in the file.
#[derive(Debug, Clone, Copy)]
struct Form {
    stored: Stored,
    channels: u16,
    rate: u32,
    bits: u16,
    /// Bytes of a frame.
    align: u16,
    bytes_per_second: u32,
}

impl Form {
    fn of(sound: &Sound) -> Result<Self> {
        let bits: u16 = match sound.stored {
            Stored::U8 => 8,
            Stored::I16 => 16,
            Stored::I24 => 24,
            Stored::I32 | Stored::F32 => 32,
            Stored::F64 => 64,
            other => {
                let reason = format!("WAV has no {other:?} samples: it takes U8, I16, I24, I32, F32 and F64.");
                return Err(unfit(Place::Track(0), reason));
            }
        };
        let too_wide = || unfit(Place::Track(0), "So many channels at this rate do not fit a WAV header.");
        let channels = u16::try_from(sound.channels.len()).ok().ok_or_else(too_wide)?;
        let align = channels.checked_mul(bits / 8).ok_or_else(too_wide)?;
        let rate = u32::try_from(sound.rate).ok().ok_or_else(too_wide)?;
        let bytes_per_second = rate.checked_mul(u32::from(align)).ok_or_else(too_wide)?;
        Ok(Self {
            stored: sound.stored,
            channels,
            rate,
            bits,
            align,
            bytes_per_second,
        })
    }

    fn is_float(self) -> bool {
        matches!(self.stored, Stored::F32 | Stored::F64)
    }

    /// The `fmt ` chunk's content: extensible above two channels or 16 bits.
    fn fmt(self) -> Vec<u8> {
        let kind = if self.is_float() { IEEE_FLOAT } else { PCM };
        let extensible = self.channels > 2 || self.bits > 16;
        let mut out = Vec::with_capacity(40);
        out.extend(if extensible { EXTENSIBLE } else { kind }.to_le_bytes());
        out.extend(self.channels.to_le_bytes());
        out.extend(self.rate.to_le_bytes());
        out.extend(self.bytes_per_second.to_le_bytes());
        out.extend(self.align.to_le_bytes());
        out.extend(self.bits.to_le_bytes());
        if extensible {
            out.extend(22_u16.to_le_bytes());
            out.extend(self.bits.to_le_bytes());
            // no speaker positions: the channels are whatever was recorded
            out.extend(0_u32.to_le_bytes());
            out.extend(kind.to_le_bytes());
            out.extend(GUID_TAIL);
        }
        out
    }

    /// The byte that silence is made of: unsigned 8-bit samples rest at 128.
    fn silence(self) -> u8 {
        if self.stored == Stored::U8 { 128 } else { 0 }
    }
}

/// Adds a chunk with its pad byte.
fn chunk(out: &mut Vec<u8>, id: &[u8; 4], content: &[u8]) -> Result<()> {
    let len = u32::try_from(content.len()).map_err(|e| failed(format!("A chunk of the WAV header is too large: {e}")))?;
    out.extend(id);
    out.extend(len.to_le_bytes());
    out.extend(content);
    if len % 2 == 1 {
        out.push(0);
    }
    Ok(())
}

/// The content of the `LIST` `INFO` chunk, and whether a text was cut.
fn info(sound: &Sound) -> (Vec<u8>, bool) {
    let own = [(b"INAM", crate::title(sound)), (b"ISFT", sound.program.as_str())];
    let own = own.into_iter().filter(|(_, value)| !value.is_empty());
    let mut named: Vec<(&[u8; 4], String)> = own.map(|(id, value)| (id, value.to_owned())).collect();
    if let Some(date) = crate::date(sound) {
        named.push((b"ICRD", date.text));
    }
    let mut comment = Vec::new();
    for (name, value) in crate::facts(sound) {
        let tag = INFO_NAMED.iter().find(|(known, _)| known.eq_ignore_ascii_case(&name));
        match tag {
            Some((_, id)) if !named.iter().any(|(taken, _)| taken == id) => named.push((id, value)),
            _ => comment.push(format!("{name}: {value}")),
        }
    }
    comment.extend(crate::channel_lines(&sound.channels));
    if !comment.is_empty() {
        named.push((b"ICMT", comment.join("\n")));
    }
    let mut out = b"INFO".to_vec();
    let mut any_cut = false;
    for (id, value) in named {
        // a NUL ends a text of the list
        let value = value.replace('\0', " ");
        let (value, was_cut) = crate::cut(&value, TAG_BYTES_MAX - 1);
        any_cut |= was_cut;
        // an empty fact is its NUL alone
        let mut content = value.as_bytes().to_vec();
        content.push(0);
        out.extend(id);
        out.extend((content.len() as u32).to_le_bytes());
        out.extend(&content);
        out.resize(out.len() + content.len() % 2, 0);
    }
    (out, any_cut)
}

/// The content of the `bext` chunk, version 1 with no UMID.
fn bext(sound: &Sound, date: &Date, rate: u32) -> Vec<u8> {
    const DAY: Nanos<i64> = Nanos::new(86_400_000_000_000);
    let since_midnight = date.at.raw().rem_euclid(DAY.get());
    // to the nearest: `date.at` is cut to whole nanoseconds, which must not lose a sample
    let samples = (i128::from(since_midnight) * i128::from(rate) + 500_000_000) / 1_000_000_000;
    let mut out = Vec::with_capacity(BEXT_LEN as usize);
    field(&mut out, crate::title(sound), 256);
    field(&mut out, &sound.program, 32);
    field(&mut out, "", 32);
    field(&mut out, date.text.get(..10).unwrap_or_default(), 10);
    field(&mut out, date.text.get(11..19).unwrap_or_default(), 8);
    out.extend(u64::try_from(samples).unwrap_or(u64::MAX).to_le_bytes());
    out.extend(1_u16.to_le_bytes());
    out.resize(BEXT_LEN as usize, 0);
    out
}

/// Adds `text` in a field of `len` bytes, filled with NULs. The fields of `bext` are ASCII: another character is a `?`
/// here and stays itself in `LIST INFO`.
fn field(out: &mut Vec<u8>, text: &str, len: usize) {
    let end = out.len() + len;
    out.extend(text.chars().take(len).map(|c| if c.is_ascii() { c as u8 } else { b'?' }));
    out.resize(end, 0);
}

/// A WAV file being written.
struct Riff<W> {
    out: W,
    form: Form,
    /// Where the sample count of `fact` lies, in a file of floats.
    fact_at: Option<u64>,
    /// Where the size of `data` lies.
    data_size_at: u64,
    data_len: u64,
}

impl<W: Write + Seek> Riff<W> {
    fn begin(sound: &Sound, out: W) -> Result<Self> {
        let form = Form::of(sound)?;
        let mut head = b"RIFF\0\0\0\0WAVE".to_vec();
        chunk(&mut head, b"JUNK", &[0; DS64_LEN as usize])?;
        if let Some(date) = crate::date(sound) {
            chunk(&mut head, b"bext", &bext(sound, &date, form.rate))?;
        }
        chunk(&mut head, b"fmt ", &form.fmt())?;
        let mut fact_at = None;
        if form.is_float() {
            fact_at = Some(head.len() as u64 + 8);
            chunk(&mut head, b"fact", &[0; 4])?;
        }
        chunk(&mut head, b"LIST", &info(sound).0)?;
        head.extend(b"data\0\0\0\0");
        let data_size_at = head.len() as u64 - 4;
        let mut riff = Self { out, form, fact_at, data_size_at, data_len: 0 };
        riff.put(&head)?;
        Ok(riff)
    }

    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        self.out.write_all(bytes).map_err(|e| failed(format!("The WAV file cannot be written: {e}")))
    }

    fn patch(&mut self, at: u64, bytes: &[u8]) -> Result<()> {
        self.out
            .seek(SeekFrom::Start(at))
            .map_err(|e| failed(format!("The WAV header cannot be completed: {e}")))?;
        self.put(bytes)
    }

    /// Adds `bytes` to the `data` chunk.
    fn data(&mut self, bytes: &[u8]) -> Result<()> {
        self.put(bytes)?;
        self.data_len = self.data_len.saturating_add(bytes.len() as u64);
        Ok(())
    }

    /// Adds `frames` of silence, a piece at a time.
    fn silence(&mut self, frames: u64) -> Result<()> {
        let piece = vec![self.form.silence(); SILENCE_BYTES_MAX];
        let mut left = frames.saturating_mul(u64::from(self.form.align));
        while left > 0 {
            let now = left.min(piece.len() as u64);
            self.data(piece.get(..now as usize).unwrap_or(&piece))?;
            left -= now;
        }
        Ok(())
    }

    /// Completes the sizes in the header: in `ds64` when a 32-bit field cannot hold them.
    fn finish(&mut self) -> Result<()> {
        let pad = self.data_len % 2;
        if pad == 1 {
            self.put(&[0])?;
        }
        let riff_len = (self.data_size_at + 4 - 8).saturating_add(self.data_len).saturating_add(pad);
        let frames = self.data_len / u64::from(self.form.align.max(1));
        let large = riff_len >= u64::from(IN_DS64);
        if large {
            let mut ds64 = b"ds64".to_vec();
            ds64.extend(DS64_LEN.to_le_bytes());
            for size in [riff_len, self.data_len, frames] {
                ds64.extend(size.to_le_bytes());
            }
            ds64.extend(0_u32.to_le_bytes());
            self.patch(DS64_AT, &ds64)?;
            self.patch(0, b"RF64")?;
        }
        let short = |size: u64| if large { IN_DS64 } else { u32::try_from(size).unwrap_or(IN_DS64) };
        self.patch(4, &short(riff_len).to_le_bytes())?;
        if let Some(at) = self.fact_at {
            self.patch(at, &short(frames).to_le_bytes())?;
        }
        self.patch(self.data_size_at, &short(self.data_len).to_le_bytes())
    }
}

/// The values of a block as the bytes of `stored` samples; none for values of another type.
fn sample_bytes(stored: Stored, values: &ValuesOwned) -> Option<Vec<u8>> {
    Some(match (stored, values) {
        (Stored::U8, ValuesOwned::U8(v)) => v.clone(),
        (Stored::I16, ValuesOwned::I16(v)) => v.iter().flat_map(|s| s.to_le_bytes()).collect(),
        (Stored::I24, ValuesOwned::I32(v)) => v.iter().flat_map(|s| s.to_le_bytes().into_iter().take(3)).collect(),
        (Stored::I32, ValuesOwned::I32(v)) => v.iter().flat_map(|s| s.to_le_bytes()).collect(),
        (Stored::F32, ValuesOwned::F32(v)) => v.iter().flat_map(|s| s.to_le_bytes()).collect(),
        (Stored::F64, ValuesOwned::F64(v)) => v.iter().flat_map(|s| s.to_le_bytes()).collect(),
        _ => return None,
    })
}

impl Writer for Riff<OutFile> {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        let DataOwned::Samples { missing, values } = block.data else {
            return Err(bad_block("The block holds no samples."));
        };
        let samples = sample_bytes(self.form.stored, &values).ok_or_else(|| bad_block("The samples are of another type."))?;
        // the host splits a long gap, so its silence fits what may wait to be taken
        self.silence(missing)?;
        self.data(&samples)
    }

    fn end(&mut self) -> Result<End> {
        self.finish()?;
        Ok(End::Done { losses: Vec::new() })
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Result, Seek, SeekFrom, Write};

    use eventfull_export_module::api::{ChannelOwned, Clock, Ratio, ShapeOwned, Stored, TrackOwned};

    use super::Riff;
    use crate::Sound;

    /// Bytes of the file the sink keeps.
    const KEPT: usize = 4096;

    /// A file of any length of which only the start is kept.
    struct Head {
        kept: Vec<u8>,
        at: u64,
        len: u64,
    }

    impl Write for Head {
        fn write(&mut self, bytes: &[u8]) -> Result<usize> {
            for (to, byte) in (self.at..KEPT as u64).zip(bytes) {
                if let Some(slot) = self.kept.get_mut(to as usize) {
                    *slot = *byte;
                }
            }
            self.at += bytes.len() as u64;
            self.len = self.len.max(self.at);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }

    impl Seek for Head {
        fn seek(&mut self, to: SeekFrom) -> Result<u64> {
            let SeekFrom::Start(at) = to else {
                panic!("the writer seeks from the start")
            };
            self.at = at;
            Ok(at)
        }
    }

    #[test]
    fn a_file_past_4_gib_is_rf64() {
        let rate = Ratio { num: 48_000, den: 1 };
        let channel = ChannelOwned {
            name: "A".to_owned(),
            unit: String::new(),
            description: String::new(),
            scale: None,
        };
        let clock = Clock { ticks_per_second: rate, start: 0, wall_zero: None };
        let shape = ShapeOwned::Samples {
            channels: vec![channel.clone()],
            stored: Stored::I16,
            rate,
            first: 0,
            frames: None,
            missing: None,
        };
        let sound = Sound {
            title: "Long".to_owned(),
            program: "test".to_owned(),
            export_facts: Vec::new(),
            track: TrackOwned {
                name: "Long".to_owned(),
                source: String::new(),
                clock,
                facts: Vec::new(),
                shape,
            },
            channels: vec![channel],
            stored: Stored::I16,
            rate: 48_000,
            first: 0,
            frames: None,
            missing: None,
        };
        let out = Head { kept: vec![0; KEPT], at: 0, len: 0 };
        let mut riff = Riff::begin(&sound, out).expect("a header");
        let frames = u64::from(u32::MAX / 2) + 10;
        riff.silence(frames).expect("silence");
        riff.finish().expect("sizes");

        let head = &riff.out.kept;
        let bytes = |at: usize, len: usize| head.get(at..at + len).expect("kept bytes");
        let u32_at = |at: usize| u32::from_le_bytes(bytes(at, 4).try_into().expect("4 bytes"));
        let u64_at = |at: usize| u64::from_le_bytes(bytes(at, 8).try_into().expect("8 bytes"));
        assert_eq!((bytes(0, 4), u32_at(4), bytes(8, 8)), (&b"RF64"[..], u32::MAX, &b"WAVEds64"[..]));
        assert_eq!(u64_at(20), riff.out.len - 8);
        assert_eq!((u64_at(28), u64_at(36)), (frames * 2, frames));
        let data = head.windows(4).position(|w| w == b"data").expect("a data chunk");
        assert_eq!(u32_at(data + 4), u32::MAX);
        assert_eq!(riff.out.len, data as u64 + 8 + frames * 2);
    }
}
