//! The formats a probe asks a device about, one by one.

use eventfull_audio_in::Container;
use eventfull_audio_in::{DeclaredRange, Format, SampleKind};

/// Rates asked when a driver declares a range around them.
pub(crate) const RATES: [u32; 17] = [
    8_000, 11_025, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 64_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000, 705_600,
    768_000,
];

/// Container bits, valid bits and kind of the sample shapes asked.
pub(crate) const SHAPES: [(Container, u8, SampleKind); 9] = [
    (Container::bounded(8), 8, SampleKind::Int),
    (Container::bounded(16), 16, SampleKind::Int),
    (Container::bounded(24), 24, SampleKind::Int),
    (Container::bounded(32), 16, SampleKind::Int),
    (Container::bounded(32), 20, SampleKind::Int),
    (Container::bounded(32), 24, SampleKind::Int),
    (Container::bounded(32), 32, SampleKind::Int),
    (Container::bounded(32), 32, SampleKind::Float),
    (Container::bounded(64), 64, SampleKind::Float),
];

/// Most channels a probe asks about: past it a probe of a large card would ask too many formats to finish soon.
pub(crate) const CHANNELS_ASKED_MAX: u16 = 64;

/// Channels asked when a driver declares no range.
pub(crate) const CHANNELS_UNDECLARED: u16 = 8;

/// Whether `range` holds `format`. A range's bits are valid bits for most drivers and the container for some, so
/// either in range will do: a declared 24 asks 24 in 24 and 24 in 32, a declared 32 every shape of a 32-bit container.
fn covers(range: &DeclaredRange, format: &Format) -> bool {
    let bits = |b: u8| range.bits_min.get() <= b && b <= range.bits_max.get();
    range.channels_max >= format.channels
        && (bits(format.valid.get()) || bits(format.container.get()))
        && range.rate_min <= format.rate
        && format.rate <= range.rate_max
        && range.kind.is_none_or(|kind| kind == format.kind)
}

/// Every format to ask, without a channel mask: the shapes at each standard rate and each declared range's end rates,
/// each channel count up to the ranges' most, inside some declared range; with no range declared, every shape at
/// every standard rate up to [CHANNELS_UNDECLARED] channels.
pub(crate) fn candidates(declared: &[DeclaredRange]) -> Vec<Format> {
    let mut rates = RATES.to_vec();
    rates.extend(declared.iter().flat_map(|r| [r.rate_min.get(), r.rate_max.get()]));
    rates.sort_unstable();
    rates.dedup();
    let channels_max = declared
        .iter()
        .map(|r| r.channels_max.get())
        .max()
        .unwrap_or(CHANNELS_UNDECLARED)
        .min(CHANNELS_ASKED_MAX);
    let mut out = Vec::new();
    for &rate in &rates {
        for channels in 1..=channels_max {
            for (container, valid, kind) in SHAPES {
                let format = match kind {
                    SampleKind::Float => Format::float(rate, channels, container),
                    SampleKind::Int | SampleKind::Unknown(_) => Format::int(rate, channels, container, valid),
                };
                if declared.is_empty() && RATES.contains(&rate) || declared.iter().any(|r| covers(r, &format)) {
                    out.push(format);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use exact_units::{Count, Fixed};

    use super::*;

    fn range(channels: u16, bits: (u8, u8), rates: (u32, u32), kind: Option<SampleKind>) -> DeclaredRange {
        DeclaredRange {
            channels_max: Count::new(channels),
            bits_min: Count::new(bits.0),
            bits_max: Count::new(bits.1),
            rate_min: Fixed::new(rates.0),
            rate_max: Fixed::new(rates.1),
            kind,
        }
    }

    #[test]
    fn a_declared_range_bounds_the_formats_asked() {
        let c = candidates(&[range(2, (32, 32), (44_100, 192_000), Some(SampleKind::Int))]);
        assert!(c.iter().all(|f| f.container.get() == 32 && f.kind == SampleKind::Int && f.channels.get() <= 2));
        assert!(c.contains(&Format::int(96_000, 2, Container::bounded(32), 24)));
        assert!(!c.contains(&Format::int(32_000, 2, Container::bounded(32), 24)));
        // 7 standard rates from 44.1 to 192 kHz, 2 channel counts, 4 integer shapes in a 32-bit container
        assert_eq!(c.len(), 7 * 2 * 4);
    }

    #[test]
    fn declared_valid_bits_ask_every_container_that_holds_them() {
        // the UMC202HD's ranges: 2 channels, 24 bits, one rate each
        let ranges: Vec<_> = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000]
            .map(|rate| range(2, (24, 24), (rate, rate), Some(SampleKind::Int)))
            .to_vec();
        let c = candidates(&ranges);
        for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
            assert!(c.contains(&Format::int(rate, 2, Container::bounded(32), 24)), "24 in 32 at {rate}");
            assert!(c.contains(&Format::int(rate, 2, Container::bounded(24), 24)), "24 in 24 at {rate}");
        }
        assert!(!c.contains(&Format::int(96_000, 2, Container::bounded(16), 16)));
        assert!(!c.contains(&Format::int(64_000, 2, Container::bounded(32), 24)), "a rate no range declares");
        assert_eq!(c.len(), 6 * 2 * 2);
    }

    #[test]
    fn an_odd_declared_rate_is_asked() {
        let c = candidates(&[range(1, (16, 16), (12_000, 12_000), None)]);
        assert_eq!(
            c,
            [
                Format::int(12_000, 1, Container::bounded(16), 16),
                Format::int(12_000, 1, Container::bounded(32), 16)
            ]
        );
    }

    #[test]
    fn no_declared_range_asks_every_shape_at_every_standard_rate() {
        assert_eq!(candidates(&[]).len(), RATES.len() * usize::from(CHANNELS_UNDECLARED) * SHAPES.len());
    }
}
