//! WAV and FLAC as formats of [eventfull_export_module] (CORE-227).
//!
//! Both take one track of samples and write them as they are stored: nothing is converted or dithered.
//!
//! - A frame that was not recorded is written as silence (0, and 128 in 8-bit WAV), and told before as a loss. A file
//!   does not tell such silence from recorded silence.
//! - A fact that was not recorded is written as `n/a`, an empty one as an empty tag.
//! - A track of no frames is a WAV file with an empty `data` chunk; FLAC refuses it.
//! - FLAC takes signed integers of 8 to 24 bits; 32-bit and float tracks go to WAV.
//! - A scaled channel is written as its stored numbers, and its scale goes into the comment.
//!
//! The facts go into the file unless `eventfull.origin` turns them off; the title, the date, the program and what each
//! channel is are always written.

mod flac;
mod wav;

pub use flac::Flac;
pub use wav::Wav;

// the tests in `tests/it` use them
#[cfg(test)]
use {eventfull_export_testkit as _, eventfull_symphonia as _};

use eventfull_export_module::api::{
    ChannelOwned, FactOwned, LossKind, LossOwned, Place, Ratio, RequestOwned, ScalarOwned, ShapeOwned, Stored, TrackOwned,
};
use eventfull_export_module::settings::{DecimalSign, OriginSettings, ValueSettings, read};
use eventfull_export_module::text::{NOT_RECORDED, Wording};
use eventfull_export_module::{Cell, Result, unfit};
use exact_units::origins::UnixNanos;

/// Most bytes of silence written in one piece.
pub(crate) const SILENCE_BYTES_MAX: usize = 1 << 16;

/// The one track of samples of a request.
pub(crate) struct Sound {
    pub(crate) title: String,
    pub(crate) program: String,
    /// The facts to write: none when the settings leave them out.
    pub(crate) export_facts: Vec<FactOwned>,
    pub(crate) track: TrackOwned,
    pub(crate) channels: Vec<ChannelOwned>,
    pub(crate) stored: Stored,
    /// Frames per second, a whole number.
    pub(crate) rate: u64,
    pub(crate) first: i64,
    pub(crate) frames: Option<u64>,
    pub(crate) missing: Option<u64>,
}

impl Sound {
    pub(crate) fn of(mut request: RequestOwned) -> Result<Self> {
        let origin: OriginSettings = read(&request)?;
        let Some(mut track) = request.tracks.pop() else {
            return Err(unfit(Place::Export, "There is no track to write."));
        };
        let ShapeOwned::Samples { channels, stored, rate, first, frames, missing } = track.shape.clone() else {
            return Err(unfit(Place::Track(0), "The track is not one of samples."));
        };
        if !origin.facts {
            request.facts.clear();
            track.facts.clear();
            track.source.clear();
        }
        Ok(Self {
            title: request.title,
            program: request.program,
            export_facts: request.facts,
            track,
            channels,
            stored,
            rate: whole(rate)?,
            first,
            frames,
            missing,
        })
    }
}

/// The fact `name` about a file.
pub(crate) fn said(name: &str, value: ScalarOwned, unit: &str) -> FactOwned {
    FactOwned { name: name.to_owned(), value, unit: unit.to_owned() }
}

/// What a sound file of samples of `bits` will be, its size left out.
pub(crate) fn about(sound: &Sound, bits: u32) -> Vec<FactOwned> {
    let mut about = Vec::new();
    if let Some(frames) = sound.frames {
        about.push(said("Length", ScalarOwned::Ratio { num: frames.into(), den: sound.rate }, "s"));
    }
    about.push(said("Rate", ScalarOwned::Int(sound.rate.into()), "Hz"));
    about.push(said("Channels", ScalarOwned::Int(sound.channels.len() as i128), ""));
    about.push(said("Bits", ScalarOwned::Int(bits.into()), "per sample"));
    about
}

/// `rate` as a whole number of frames a second.
fn whole(rate: Ratio) -> Result<u64> {
    match (rate.num.checked_div(rate.den), rate.num.checked_rem(rate.den)) {
        (Some(whole @ 1..), Some(0)) => Ok(whole),
        _ => Err(unfit(
            Place::Track(0),
            format!("A sound file takes a whole rate, not {}/{} Hz.", rate.num, rate.den),
        )),
    }
}

/// Most bytes of one tag's value.
pub(crate) const TAG_BYTES_MAX: usize = 1 << 16;

/// Nanoseconds in a second.
const NS_PER_S: i128 = 1_000_000_000;

/// When frame 0 was recorded.
pub(crate) struct Date {
    pub(crate) at: UnixNanos<i64>,
    /// `2026-12-04T10:00:00.25Z`.
    pub(crate) text: String,
}

/// When the first frame of `sound` was recorded; none for a clock without a date, or a year of other than 4 digits.
pub(crate) fn date(sound: &Sound) -> Option<Date> {
    let clock = sound.track.clock;
    let zero = clock.wall_zero?;
    let Ratio { num, den } = clock.ticks_per_second;
    let scaled = i128::from(sound.first).checked_mul(i128::from(den))?.checked_mul(NS_PER_S)?;
    let past = scaled.checked_div_euclid(i128::from(num))?;
    let ns = i64::try_from(past.checked_add(i128::from(zero))?).ok()?;
    let text = Wording::of_export().text(Cell::Time(ns))?;
    (text.get(4..5) == Some("-")).then_some(Date { at: UnixNanos::from_raw(ns), text })
}

/// The title of the export, or else the name of the track.
pub(crate) fn title(sound: &Sound) -> &str {
    if sound.title.is_empty() { &sound.track.name } else { &sound.title }
}

/// Each fact's name and text, those of the export before those of the track.
pub(crate) fn facts(sound: &Sound) -> Vec<(String, String)> {
    let export = Wording::of_export();
    let track = Wording::new(sound.track.clock, ValueSettings::default(), DecimalSign::Point);
    let mut facts: Vec<_> = sound.export_facts.iter().map(|fact| worded(&export, fact)).collect();
    if !sound.track.name.is_empty() && sound.track.name != title(sound) {
        facts.push(("Track".to_owned(), sound.track.name.clone()));
    }
    if !sound.track.source.is_empty() {
        facts.push(("Source".to_owned(), sound.track.source.clone()));
    }
    facts.extend(sound.track.facts.iter().map(|fact| worded(&track, fact)));
    facts
}

fn worded(words: &Wording, fact: &FactOwned) -> (String, String) {
    let value = match words.text(Cell::from(&fact.value)) {
        None => NOT_RECORDED.to_owned(),
        Some(text) => match words.fact_unit(fact) {
            "" => text,
            unit => format!("{text} {unit}"),
        },
    };
    (fact.name.clone(), value)
}

/// A line for each channel: its name, unit, description and scale.
pub(crate) fn channel_lines(channels: &[ChannelOwned]) -> impl Iterator<Item = String> {
    (1_usize..).zip(channels).map(|(number, channel)| {
        let mut line = format!("Channel {number}: {}", channel.name);
        if !channel.unit.is_empty() {
            line = line + " [" + &channel.unit + "]";
        }
        if let Some(scale) = channel.scale {
            let factor = format!("{}/{}", scale.factor_num, scale.factor_den);
            line = line + ", value = sample * " + &factor + &format!(" + {}/{}", scale.offset_num, scale.offset_den);
        }
        if !channel.description.is_empty() {
            line = line + ". " + &channel.description;
        }
        line
    })
}

/// The loss of a tag's value cut at `bytes_max` bytes; the kit's own counts characters.
pub(crate) fn tag_cut(bytes_max: usize) -> LossOwned {
    let text = format!("Text of more than {bytes_max} bytes is cut.");
    LossOwned { place: Place::Export, kind: LossKind::Cut, text }
}

/// The start of `text` in at most `bytes_max` bytes, and whether something was left out.
pub(crate) fn cut(text: &str, bytes_max: usize) -> (&str, bool) {
    if text.len() <= bytes_max {
        return (text, false);
    }
    let end = (0..=bytes_max).rev().find(|at| text.is_char_boundary(*at)).unwrap_or(0);
    (text.get(..end).unwrap_or_default(), true)
}
