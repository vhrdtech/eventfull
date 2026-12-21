//! ALSA's sample formats against the contract's: the ones carried as they are, and why each other one is left out.
//!
//! The contract's integer sample is little endian with its valid bits at the top of the container. ALSA's `S32_LE`
//! with 24 significant bits is that shape; its `S24_LE` keeps the sample in the low three bytes instead, which would
//! have to be shifted, so it is left out like every format that would need converting.

use alsa::pcm::Format as AlsaFormat;
use eventfull_audio_in::{Container, Format, Rate, SampleKind};

/// A format the contract carries as it is: its container and kind. The valid bits are the card's own (`msbits`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Carried {
    /// ALSA's format.
    pub(crate) alsa: AlsaFormat,
    /// Its container.
    pub(crate) container: Container,
    /// Integer or float.
    pub(crate) kind: SampleKind,
}

/// The formats carried as they are.
pub(crate) const CARRIED: [Carried; 6] = [
    Carried {
        alsa: AlsaFormat::S8,
        container: Container::bounded(8),
        kind: SampleKind::Int,
    },
    Carried {
        alsa: AlsaFormat::S16LE,
        container: Container::bounded(16),
        kind: SampleKind::Int,
    },
    Carried {
        alsa: AlsaFormat::S243LE,
        container: Container::bounded(24),
        kind: SampleKind::Int,
    },
    Carried {
        alsa: AlsaFormat::S32LE,
        container: Container::bounded(32),
        kind: SampleKind::Int,
    },
    Carried {
        alsa: AlsaFormat::FloatLE,
        container: Container::bounded(32),
        kind: SampleKind::Float,
    },
    Carried {
        alsa: AlsaFormat::Float64LE,
        container: Container::bounded(64),
        kind: SampleKind::Float,
    },
];

/// The formats left out, each with why.
pub(crate) const LEFT_OUT: [(AlsaFormat, &str, &str); 34] = [
    (AlsaFormat::U8, "U8", UNSIGNED),
    (AlsaFormat::U16LE, "U16_LE", UNSIGNED),
    (AlsaFormat::U24LE, "U24_LE", UNSIGNED),
    (AlsaFormat::U243LE, "U24_3LE", UNSIGNED),
    (AlsaFormat::U32LE, "U32_LE", UNSIGNED),
    (AlsaFormat::U20LE, "U20_LE", UNSIGNED),
    (AlsaFormat::U203LE, "U20_3LE", UNSIGNED),
    (AlsaFormat::U183LE, "U18_3LE", UNSIGNED),
    (AlsaFormat::S24LE, "S24_LE", LOW_BITS),
    (AlsaFormat::S20LE, "S20_LE", LOW_BITS),
    (AlsaFormat::S203LE, "S20_3LE", LOW_BITS),
    (AlsaFormat::S183LE, "S18_3LE", LOW_BITS),
    (AlsaFormat::S16BE, "S16_BE", BIG_ENDIAN),
    (AlsaFormat::S24BE, "S24_BE", BIG_ENDIAN),
    (AlsaFormat::S243BE, "S24_3BE", BIG_ENDIAN),
    (AlsaFormat::S32BE, "S32_BE", BIG_ENDIAN),
    (AlsaFormat::S20BE, "S20_BE", BIG_ENDIAN),
    (AlsaFormat::S203BE, "S20_3BE", BIG_ENDIAN),
    (AlsaFormat::S183BE, "S18_3BE", BIG_ENDIAN),
    (AlsaFormat::U16BE, "U16_BE", BIG_ENDIAN),
    (AlsaFormat::U24BE, "U24_BE", BIG_ENDIAN),
    (AlsaFormat::U32BE, "U32_BE", BIG_ENDIAN),
    (AlsaFormat::FloatBE, "FLOAT_BE", BIG_ENDIAN),
    (AlsaFormat::Float64BE, "FLOAT64_BE", BIG_ENDIAN),
    (AlsaFormat::IEC958SubframeLE, "IEC958_SUBFRAME_LE", FRAMED),
    (AlsaFormat::IEC958SubframeBE, "IEC958_SUBFRAME_BE", FRAMED),
    (AlsaFormat::MuLaw, "MU_LAW", COMPANDED),
    (AlsaFormat::ALaw, "A_LAW", COMPANDED),
    (AlsaFormat::ImaAdPCM, "IMA_ADPCM", COMPRESSED),
    (AlsaFormat::DSDU8, "DSD_U8", DSD),
    (AlsaFormat::DSDU16LE, "DSD_U16_LE", DSD),
    (AlsaFormat::DSDU32LE, "DSD_U32_LE", DSD),
    (AlsaFormat::DSDU16BE, "DSD_U16_BE", DSD),
    (AlsaFormat::DSDU32BE, "DSD_U32_BE", DSD),
];

const UNSIGNED: &str = "unsigned samples; the contract carries signed ones, and flipping the top bit would convert them";
const LOW_BITS: &str =
    "the sample sits in the low bits of its container; the contract carries it at the top, and shifting it would convert it";
const BIG_ENDIAN: &str = "big-endian samples; the contract carries little-endian ones, and swapping bytes would convert them";
const FRAMED: &str = "S/PDIF subframes with their preamble and status bits, not samples";
const COMPANDED: &str = "companded 8-bit samples, which only expanding would make linear";
const COMPRESSED: &str = "compressed samples";
const DSD: &str = "1-bit DSD samples, not PCM";

/// The contract's format of `carried` at `rate`, `channels` and the card's `msbits`; `None` when the card's valid bits
/// do not fit the container, which a driver never declares.
pub(crate) fn format(carried: &Carried, rate: Rate, channels: u16, msbits: u8) -> Option<Format> {
    let format = match carried.kind {
        SampleKind::Float => Format::float(rate.get(), channels, carried.container),
        SampleKind::Int | SampleKind::Unknown(_) => Format::int(rate.get(), channels, carried.container, msbits),
    };
    format.check().is_ok().then_some(format)
}

/// The ALSA format a stream of `format` runs at; `None` when none carries it.
pub(crate) fn carrying(format: &Format) -> Option<&'static Carried> {
    CARRIED.iter().find(|c| c.container == format.container && c.kind == format.kind)
}

/// The significant bits in the text `snd_pcm_dump_hw_setup` writes (`msbits       : 24`).
pub(crate) fn msbits(setup: &str) -> Option<u8> {
    setup.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == "msbits").then(|| value.trim().parse().ok())?
    })
}

#[cfg(test)]
mod tests {
    use eventfull_audio_in::{Container, Format, Rate, SampleKind};

    use super::{CARRIED, LEFT_OUT, carrying, format, msbits};

    #[test]
    fn reads_msbits() {
        let setup = "  stream       : CAPTURE\n  access       : MMAP_INTERLEAVED\n  format       : S32_LE\n  subformat    : STD\n  channels     : 2\n  rate         : 48000\n  exact rate   : 48000 (48000/1)\n  msbits       : 24\n  buffer_size  : 4096\n";
        assert_eq!(msbits(setup), Some(24));
        assert_eq!(msbits("  stream       : CAPTURE\n"), None);
    }

    #[test]
    fn carries_the_cards_valid_bits() {
        let s32 = &CARRIED[3];
        assert_eq!(format(s32, Rate::new(48_000), 2, 24), Some(Format::int(48_000, 2, Container::bounded(32), 24)));
        assert_eq!(format(s32, Rate::new(48_000), 2, 40), None);
        assert_eq!(
            format(&CARRIED[4], Rate::new(48_000), 2, 32),
            Some(Format::float(48_000, 2, Container::bounded(32)))
        );
        assert_eq!(carrying(&Format::int(44_100, 1, Container::bounded(32), 20)).map(|c| c.alsa), Some(s32.alsa));
        assert_eq!(carrying(&Format::int(44_100, 1, Container::bounded(64), 64)), None);
    }

    #[test]
    fn no_format_is_both_carried_and_left_out() {
        for carried in CARRIED {
            assert!(LEFT_OUT.iter().all(|(alsa, _, _)| *alsa != carried.alsa), "{:?}", carried.alsa);
        }
        let kinds: Vec<SampleKind> = CARRIED.iter().map(|c| c.kind).collect();
        assert!(kinds.contains(&SampleKind::Float), "floats are carried");
    }
}
