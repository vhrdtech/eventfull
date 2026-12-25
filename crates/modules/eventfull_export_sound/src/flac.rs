//! FLAC, by RFC 9639, through `flac-codec`.
//!
//! The header's length, MD5 and seek points are completed at the end.
//!
//! 32-bit tracks are refused. RFC 9639 §9.2.7.3 forbids a residual of -2^31, which 32-bit samples can give, and
//! `flac-codec` 1.3 writes it (or panics with overflow checks on). Residuals of up to 24 bits stay far from it.

use eventfull_export_module::api::{
    BlockOwned, DataOwned, FactOwned, FilePlanOwned, FormatInfoOwned, LossOwned, Place, Preview, RequestOwned, ScalarOwned, ShapeKind,
    Stored, Takes, ValuesOwned, VerdictOwned,
};
use eventfull_export_module::settings::{Group as _, OriginSettings};
use eventfull_export_module::{End, Files, Format, OutFile, Result, Writer, bad_block, failed, losses, unfit};
use flac_codec::encode::{FlacSampleWriter, Options};

use crate::{SILENCE_BYTES_MAX, Sound, TAG_BYTES_MAX};

/// Most channels of a FLAC stream (RFC 9639 §8.2).
const CHANNELS_MAX: usize = 8;
/// Highest rate the stream header holds: 20 bits (RFC 9639 §8.2).
const RATE_MAX: u64 = (1 << 20) - 1;

/// A FLAC file.
#[derive(Debug, Clone, Copy, Default)]
pub struct Flac;

impl Format for Flac {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "flac".to_owned(),
            label: "FLAC".to_owned(),
            about: "Integer samples compressed without loss, with title, date and tags.".to_owned(),
            extensions: vec!["flac".to_owned()],
            media_type: "audio/flac".to_owned(),
            takes: vec![Takes { shape: ShapeKind::Samples, tracks_max: 1 }],
            preview: Preview::Sound,
            settings: vec![OriginSettings::ID.to_owned()],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        let sound = Sound::of(request.clone())?;
        let bits = bits(&sound)?;
        let mut told: Vec<LossOwned> = Vec::new();
        if sound.missing != Some(0) {
            told.push(losses::missing_as_silence(Place::Track(0), sound.missing));
        }
        if comments(&sound).1 {
            told.push(crate::tag_cut(TAG_BYTES_MAX));
        }
        Ok(VerdictOwned {
            losses: told,
            files: vec![FilePlanOwned { suffix: String::new(), extension: "flac".to_owned() }],
            about: about(&sound, bits),
        })
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        let sound = Sound::of(request)?;
        let bits = bits(&sound)?;
        let channels = sound.channels.len();
        let samples = sound.frames.map(|frames| {
            frames
                .checked_mul(channels as u64)
                .ok_or_else(|| unfit(Place::Track(0), "The track is too long for FLAC."))
        });
        let options = comments(&sound)
            .0
            .into_iter()
            .fold(Options::default(), |options, (name, value)| options.tag(&name, value));
        let rate = u32::try_from(sound.rate).map_err(|e| failed(format!("The rate does not fit: {e}")))?;
        let channels = u8::try_from(channels).map_err(|e| failed(format!("Too many channels: {e}")))?;
        let out = FlacSampleWriter::new(files.file(0), options, rate, bits, channels, samples.transpose()?).map_err(encoding)?;
        Ok(Box::new(Encoding {
            out: Some(out),
            stored: sound.stored,
            channels: usize::from(channels),
        }))
    }
}

/// What the file will be. How far the samples compress shows only while they are written.
fn about(sound: &Sound, bits: u32) -> Vec<FactOwned> {
    let mut about = crate::about(sound, bits);
    if let Some(frames) = sound.frames {
        let bytes = i128::from(frames) * sound.channels.len() as i128 * i128::from(bits / 8);
        about.push(crate::said("Size before compression", ScalarOwned::Int(bytes), "B"));
    }
    about
}

/// The bits of a sample, or why FLAC does not take the track.
fn bits(sound: &Sound) -> Result<u32> {
    let refuse = |reason: String| Err(unfit(Place::Track(0), reason));
    let bits = match sound.stored {
        Stored::I8 => 8,
        Stored::I16 => 16,
        Stored::I24 => 24,
        Stored::I32 => return refuse("32-bit samples cannot always be written to FLAC: WAV takes them as they are.".to_owned()),
        Stored::F32 | Stored::F64 => return refuse("FLAC has no float samples: WAV takes them as they are.".to_owned()),
        other => return refuse(format!("FLAC takes signed integers of up to 24 bits, not {other:?}.")),
    };
    if sound.channels.len() > CHANNELS_MAX {
        return refuse(format!("FLAC takes at most {CHANNELS_MAX} channels; the track has {}.", sound.channels.len()));
    }
    if sound.rate > RATE_MAX {
        return refuse(format!("FLAC takes rates up to {RATE_MAX} Hz, not {} Hz.", sound.rate));
    }
    if sound.frames == Some(0) {
        return refuse("A FLAC file cannot hold a track of no samples.".to_owned());
    }
    Ok(bits)
}

/// The Vorbis comments (RFC 9639 §8.6), and whether a value was cut.
fn comments(sound: &Sound) -> (Vec<(String, String)>, bool) {
    let own = [("TITLE", crate::title(sound)), ("ENCODER", sound.program.as_str())];
    let own = own.into_iter().filter(|(_, value)| !value.is_empty());
    let mut tags: Vec<_> = own.map(|(name, value)| (name.to_owned(), value.to_owned())).collect();
    if let Some(date) = crate::date(sound) {
        tags.push(("DATE".to_owned(), date.text));
    }
    tags.extend(crate::facts(sound).into_iter().map(|(name, value)| (field_name(&name), value)));
    let channels: Vec<_> = crate::channel_lines(&sound.channels).collect();
    if !channels.is_empty() {
        tags.push(("COMMENT".to_owned(), channels.join("\n")));
    }
    let mut any_cut = false;
    for (_, value) in &mut tags {
        let (kept, was_cut) = crate::cut(value, TAG_BYTES_MAX);
        any_cut |= was_cut;
        let kept = kept.len();
        value.truncate(kept);
    }
    (tags, any_cut)
}

/// `name` as a field name: printable ASCII without `=`, in capitals.
fn field_name(name: &str) -> String {
    let held = |c: char| {
        if matches!(c, ' '..='}') && c != '=' {
            c.to_ascii_uppercase()
        } else {
            '_'
        }
    };
    name.chars().map(held).collect()
}

#[expect(clippy::needless_pass_by_value, reason = "handed to map_err")]
fn encoding(error: flac_codec::Error) -> eventfull_export_module::api::ExportErrorOwned {
    failed(format!("The FLAC file cannot be written: {error}"))
}

/// A FLAC file being written.
struct Encoding {
    out: Option<FlacSampleWriter<OutFile>>,
    stored: Stored,
    channels: usize,
}

impl Encoding {
    fn write(&mut self, samples: &[i32]) -> Result<()> {
        let out = self.out.as_mut().ok_or_else(|| bad_block("The file is complete."))?;
        out.write(samples).map_err(encoding)
    }
}

/// The values of a block as the encoder takes them; none for values of another type.
fn widened(stored: Stored, values: ValuesOwned) -> Option<Vec<i32>> {
    Some(match (stored, values) {
        (Stored::I8, ValuesOwned::I8(v)) => v.into_iter().map(i32::from).collect(),
        (Stored::I16, ValuesOwned::I16(v)) => v.into_iter().map(i32::from).collect(),
        (Stored::I24, ValuesOwned::I32(v)) => v,
        _ => return None,
    })
}

impl Writer for Encoding {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        let DataOwned::Samples { missing, values } = block.data else {
            return Err(bad_block("The block holds no samples."));
        };
        let samples = widened(self.stored, values).ok_or_else(|| bad_block("The samples are of another type."))?;
        let silence = vec![0_i32; SILENCE_BYTES_MAX / 4];
        let part = (silence.len() / self.channels.max(1)).max(1) as u64;
        let mut left = missing;
        while left > 0 {
            let frames = left.min(part);
            let zeros = frames as usize * self.channels;
            self.write(silence.get(..zeros).unwrap_or(&silence))?;
            left -= frames;
        }
        self.write(&samples)
    }

    fn end(&mut self) -> Result<End> {
        if let Some(out) = self.out.take() {
            out.finalize().map_err(encoding)?;
        }
        Ok(End::Done { losses: Vec::new() })
    }
}
