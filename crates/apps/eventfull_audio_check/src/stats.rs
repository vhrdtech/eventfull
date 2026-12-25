//! What a stream's samples hold: a hash of their bytes, each channel's peak, and padding bits that are not zero.

use eventfull_audio_in::{Format, SampleKind};

/// FNV-1a's offset basis.
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a's prime.
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// A stream's samples summed up as they pass, with no allocation after [Stats::new].
///
/// The hash covers every byte in order, so a file read back gives the hash of the recording only when it holds the
/// samples unchanged. Padding is the container's bits below the valid ones: a device sends them as zeros, so one that
/// is not zero means the samples were changed on the way (a mixer, dither) or the format is not what it says.
#[derive(Debug, Clone, PartialEq)]
pub struct Stats {
    format: Format,
    hash: u64,
    bytes: u64,
    peaks: Vec<f64>,
    padding_nonzero: u64,
    channel: usize,
}

impl Stats {
    /// Stats of no samples yet at `format`.
    pub fn new(format: &Format) -> Self {
        Self {
            format: *format,
            hash: FNV_OFFSET,
            bytes: 0,
            peaks: vec![0.0; usize::from(format.channels.get())],
            padding_nonzero: 0,
            channel: 0,
        }
    }

    /// Takes the next `samples`, whole samples of the format; a cut sample at the end counts in the hash only.
    pub fn add(&mut self, samples: &[u8]) {
        for &b in samples {
            self.hash = (self.hash ^ u64::from(b)).wrapping_mul(FNV_PRIME);
        }
        self.bytes += samples.len() as u64;
        let width = self.format.sample_bytes();
        let channels = self.peaks.len().max(1);
        for sample in samples.chunks_exact(width.max(1)) {
            let (peak, padding) = self.level(sample);
            if let Some(p) = self.peaks.get_mut(self.channel) {
                *p = p.max(peak);
            }
            self.padding_nonzero += u64::from(padding);
            self.channel = (self.channel + 1) % channels;
        }
    }

    /// The sample's magnitude as a fraction of full scale, and whether its padding bits are not all zero.
    fn level(&self, sample: &[u8]) -> (f64, bool) {
        let container = u32::from(self.format.container.get());
        let valid = u32::from(self.format.valid.get());
        match (self.format.kind, sample) {
            (SampleKind::Float, &[a, b, c, d]) => (f64::from(f32::from_le_bytes([a, b, c, d]).abs()), false),
            (SampleKind::Float, &[a, b, c, d, e, f, g, h]) => (f64::from_le_bytes([a, b, c, d, e, f, g, h]).abs(), false),
            (SampleKind::Int, _) if sample.len() <= 4 => {
                let mut raw = [0u8; 4];
                if let Some(top) = raw.get_mut(4 - sample.len()..) {
                    top.copy_from_slice(sample);
                }
                // 8-bit samples are unsigned around 128, as WAV and the devices store them.
                if let [.., top] = &mut raw
                    && container == 8
                {
                    *top ^= 0x80;
                }
                let value = i32::from_le_bytes(raw);
                let padding_bits = 32 - valid;
                let mask = ((1i32 << (container - valid)) - 1) << (32 - container);
                let padding = container > valid && (value & mask) != 0;
                let scaled = f64::from(value >> padding_bits) / f64::from(1u32 << (valid - 1));
                (scaled.abs(), padding)
            }
            _ => (0.0, false),
        }
    }

    /// FNV-1a over every byte taken, in order.
    pub const fn hash(&self) -> u64 {
        self.hash
    }

    /// Bytes taken.
    // spirit-level: allow(C0033) a length of byte slices
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Each channel's peak, as a fraction of full scale (1.0).
    pub fn peaks(&self) -> &[f64] {
        &self.peaks
    }

    /// Samples whose padding bits are not all zero.
    pub const fn padding_nonzero(&self) -> u64 {
        self.padding_nonzero
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eventfull_audio_in::Container;

    fn stats(format: Format, samples: &[u8]) -> Stats {
        let mut s = Stats::new(&format);
        s.add(samples);
        s
    }

    #[test]
    fn the_hash_is_fnv1a_over_every_byte() {
        let s = stats(Format::int(48_000, 1, Container::bounded(16), 16), b"a");
        assert_eq!(s.hash(), 0xaf63_dc4c_8601_ec8c);
        let mut split = Stats::new(&Format::int(48_000, 2, Container::bounded(16), 16));
        split.add(&[1, 2, 3, 4]);
        split.add(&[5, 6, 7, 8]);
        assert_eq!(
            split.hash(),
            stats(Format::int(48_000, 2, Container::bounded(16), 16), &[1, 2, 3, 4, 5, 6, 7, 8]).hash()
        );
    }

    #[test]
    fn peaks_follow_channels_and_valid_bits() {
        // 24 valid bits in 32: half scale on the left, minus full scale on the right, padding zero.
        let left = (0x40_0000i32 << 8).to_le_bytes();
        let right = (-0x80_0000i32 << 8).to_le_bytes();
        let s = stats(Format::int(96_000, 2, Container::bounded(32), 24), &[left, right].concat());
        assert_eq!(s.peaks(), [0.5, 1.0]);
        assert_eq!(s.padding_nonzero(), 0);
    }

    #[test]
    fn padding_that_is_not_zero_is_counted() {
        let s = stats(Format::int(96_000, 2, Container::bounded(32), 24), &[1, 0, 0, 0, 0, 1, 0, 0]);
        assert_eq!(s.padding_nonzero(), 1);
    }

    #[test]
    fn packed_eight_bit_and_float_samples_read() {
        assert_eq!(stats(Format::int(48_000, 1, Container::bounded(24), 24), &[0, 0, 0x40]).peaks(), [0.5]);
        assert_eq!(stats(Format::int(8_000, 1, Container::bounded(8), 8), &[0]).peaks(), [1.0]);
        assert_eq!(stats(Format::int(8_000, 1, Container::bounded(8), 8), &[128]).peaks(), [0.0]);
        assert_eq!(stats(Format::float(48_000, 1, Container::bounded(32)), &(-0.25f32).to_le_bytes()).peaks(), [0.25]);
    }
}
