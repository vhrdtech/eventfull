//! Raw IQ with a SigMF description, as a format of [eventfull_export_module] (MOD-24).
//!
//! Two files with one name, as [SigMF] 1.2.6 has them:
//!
//! - `.sigmf-data`: the samples one after the other, little endian, in the type they were recorded in. An I/Q pair is two
//!   numbers, I first. Several channels take turns, a whole sample each.
//! - `.sigmf-meta`: JSON that says what they are.
//!
//! | Recorded | `core:datatype` |
//! |---|---|
//! | I/Q pairs of 8 bits, signed | `ci8` |
//! | I/Q pairs of 16 bits, signed | `ci16_le` |
//! | I/Q pairs of 32-bit floats | `cf32_le` |
//! | one number a sample | the same with `r` in place of `c` |
//! | 24 bits | `ci32_le` or `ri32_le`, the numbers unchanged |
//! | unsigned integers | `cu8`, `cu16_le`, `cu32_le` and with `r` |
//!
//! The recorded track says whether a sample is an I/Q pair or one number. I and Q kept as two channels of one number each are
//! two real channels, and stay so. SigMF has no 64-bit integers, so those are refused.
//!
//! Frames that were not recorded are not filled: each unbroken stretch is a capture of its own, with its place among all
//! frames in `core:global_index` and its time in `core:datetime` where the clock has a date.
//!
//! The scale and the unit have no field of their own. They stand in the description, and the check says so before the start.
//!
//! `core:sha512` is left out. SigMF does not ask for it, and it would take about as long as the rest of the module's work.
//!
//! [SigMF]: https://sigmf.org

mod meta;

use std::io::Write as _;

use eventfull_export_module::api::{
    ChannelOwned, Clock, FactOwned, FilePlanOwned, FormatInfoOwned, FrameGrid, LossKind, LossOwned, Parts, Place, Preview, Ratio,
    RequestOwned, ScalarOwned, ShapeKind, ShapeOwned, Stored, Takes, VerdictOwned,
};
use eventfull_export_module::feed::SampleValues;
use eventfull_export_module::settings::{Group as _, OriginSettings, read};
use eventfull_export_module::text::ratio_ends;
use eventfull_export_module::{BlockFormat, BlockJob, BlockWriting, Result, bad_block, failed, losses, too_large, unfit};

use meta::Capture;

/// The most captures of one file: unbroken stretches of samples.
pub const CAPTURES_MAX: usize = 1 << 16;
/// The highest sample rate that SigMF has, in hertz.
const RATE_MAX: u128 = 1_000_000_000_000;

/// Raw samples with a SigMF description.
#[derive(Debug, Clone, Copy, Default)]
pub struct Iq;

impl BlockFormat for Iq {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "sigmf".to_owned(),
            label: "Raw IQ with SigMF".to_owned(),
            about: "Samples as they were recorded, with a description that radio tools read.".to_owned(),
            extensions: vec!["sigmf-data".to_owned()],
            media_type: "application/octet-stream".to_owned(),
            takes: vec![Takes { shape: ShapeKind::SampleBlocks, tracks_max: 1 }],
            preview: Preview::None,
            settings: vec![OriginSettings::ID.to_owned()],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        let plan = Plan::of(request)?;
        let file = |extension: &str| FilePlanOwned { suffix: String::new(), extension: extension.to_owned() };
        Ok(VerdictOwned {
            losses: plan.losses(),
            files: vec![file("sigmf-data"), file("sigmf-meta")],
            about: plan.about(),
        })
    }

    fn write(&self, job: BlockJob) -> BlockWriting {
        Box::pin(write(job))
    }
}

async fn write(mut job: BlockJob) -> Result<Vec<LossOwned>> {
    let plan = Plan::of(job.request())?;
    let mut data = job.file(0);
    let (mut captures, mut bytes, mut written) = (Vec::<Capture>::new(), Vec::new(), 0_u64);
    while let Some(stretch) = job.samples().await? {
        if stretch.values.is_empty() {
            continue;
        }
        if stretch.missing > 0 || captures.is_empty() {
            if captures.len() >= CAPTURES_MAX {
                let reason = format!("The recording has more than {CAPTURES_MAX} gaps. Choose a shorter span.");
                return Err(too_large(reason));
            }
            captures.push(Capture { sample_start: written, frame: stretch.first_frame });
        }
        written += (stretch.values.len() / plan.numbers) as u64;
        little_endian(&stretch.values, &mut bytes)?;
        data.write_all(&bytes).map_err(failed)?;
    }
    let text = plan.meta(&captures);
    job.file(1).write_all(text.as_bytes()).map_err(failed)?;
    Ok(Vec::new())
}

/// `values` as the file holds them, in `bytes`.
fn little_endian(values: &SampleValues, bytes: &mut Vec<u8>) -> Result<()> {
    macro_rules! each {
        ($($name:ident),*) => {
            match values {
                $(SampleValues::$name(v) => {
                    bytes.clear();
                    bytes.resize(size_of_val(v.as_slice()), 0);
                    for (to, value) in bytes.as_chunks_mut().0.iter_mut().zip(v) {
                        *to = value.to_le_bytes();
                    }
                    Ok(())
                })*
                SampleValues::Bool(_) => Err(bad_block("Samples of one bit, which the request did not say.")),
            }
        };
    }
    each!(I8, I16, I32, I64, U8, U16, U32, U64, F32, F64)
}

/// What is written.
struct Plan {
    title: String,
    program: String,
    track: String,
    source: String,
    facts: Vec<FactOwned>,
    track_facts: Vec<FactOwned>,
    clock: Clock,
    channels: Vec<ChannelOwned>,
    datatype: &'static str,
    /// The numbers of a frame, and the bytes of each.
    numbers: usize,
    size: usize,
    rate: Ratio,
    grid: FrameGrid,
    frames: Option<u64>,
    missing: Option<u64>,
}

impl Plan {
    fn of(request: &RequestOwned) -> Result<Self> {
        let origin: OriginSettings = read(request)?;
        let Some(track) = request.tracks.first() else {
            return Err(unfit(Place::Export, "There is no recording to write."));
        };
        let place = Place::Track(0);
        let ShapeOwned::SampleBlocks { channels, stored, rate, first, frames, missing, recorded } = &track.shape else {
            return Err(unfit(place, "The track holds no samples."));
        };
        let datatype = datatype(recorded.parts, *stored)?;
        if u128::from(rate.num) > RATE_MAX * u128::from(rate.den) {
            return Err(unfit(place, "SigMF has no sample rate above 1 THz."));
        }
        let grid = FrameGrid::new(track.clock.ticks_per_second, *rate, *first);
        let (Some(grid), Some(size), Some(parts)) = (grid, stored.size(), recorded.parts.count()) else {
            return Err(unfit(place, "The sample rate or the type of the samples cannot be used."));
        };
        let facts = |facts: &[FactOwned]| if origin.facts { facts.to_vec() } else { Vec::new() };
        Ok(Self {
            title: request.title.clone(),
            program: request.program.clone(),
            track: track.name.clone(),
            source: track.source.clone(),
            facts: facts(&request.facts),
            track_facts: facts(&track.facts),
            clock: track.clock,
            channels: channels.clone(),
            datatype,
            numbers: channels.len() * parts,
            size,
            rate: *rate,
            grid,
            frames: *frames,
            missing: *missing,
        })
    }

    fn losses(&self) -> Vec<LossOwned> {
        let track = Place::Track(0);
        let mut losses = Vec::new();
        if !ratio_ends(self.rate.den / gcd(self.rate.num, self.rate.den)) {
            let text = "The sample rate has decimals that never end. It is rounded to 17 digits.";
            losses.push(LossOwned { place: track, kind: LossKind::Rounded, text: text.to_owned() });
        }
        for (part, channel) in (0..).zip(&self.channels) {
            let place = Place::Part { track: 0, part };
            if channel.scale.is_some() {
                losses.push(losses::not_held(
                    place,
                    "the scale. The samples are the stored numbers, and the description names it",
                ));
            }
            if !channel.unit.is_empty() {
                losses.push(losses::not_held(place, "the unit, which only the description names"));
            }
        }
        losses
    }

    fn about(&self) -> Vec<FactOwned> {
        let said = |name: &str, value, unit: &str| FactOwned { name: name.to_owned(), value, unit: unit.to_owned() };
        let mut about = vec![said("Type", ScalarOwned::Text(self.datatype.to_owned()), "")];
        if let Some(frames) = self.frames {
            let samples = i128::from(frames) - i128::from(self.missing.unwrap_or(0));
            about.push(said("Samples", ScalarOwned::Int(samples), ""));
            about.push(said("Size", ScalarOwned::Int(samples * (self.numbers * self.size) as i128), "B"));
        }
        about
    }
}

/// The type of SigMF for samples of `parts` recorded as `stored`.
fn datatype(parts: Parts, stored: Stored) -> Result<&'static str> {
    let (real, iq) = match stored {
        Stored::I8 => ("ri8", "ci8"),
        Stored::U8 => ("ru8", "cu8"),
        Stored::I16 => ("ri16_le", "ci16_le"),
        Stored::U16 => ("ru16_le", "cu16_le"),
        Stored::I24 | Stored::I32 => ("ri32_le", "ci32_le"),
        Stored::U32 => ("ru32_le", "cu32_le"),
        Stored::F32 => ("rf32_le", "cf32_le"),
        Stored::F64 => ("rf64_le", "cf64_le"),
        Stored::I64 | Stored::U64 => {
            return Err(unfit(Place::Track(0), "SigMF has no 64-bit integers. Export the samples as NumPy arrays."));
        }
        Stored::Unknown(_) => return Err(unfit(Place::Track(0), "The module is too old for this type of samples.")),
    };
    match parts {
        Parts::Real => Ok(real),
        Parts::Iq => Ok(iq),
        Parts::Unknown(_) => Err(unfit(Place::Track(0), "The module is too old for this kind of channel.")),
    }
}

/// The greatest common divisor.
const fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}
