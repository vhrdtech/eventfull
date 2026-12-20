//! A stream's format as the device delivers it: rate, channels and their mask, container and valid bits, kind.

use core::fmt;

use exact_units::prefix::One;
use exact_units::units::{Bit, Channel, Hertz};
use exact_units::{Count, Fixed, OneOf, ValueSet};
use shrink_wrap::prelude::*;

/// Frames a second.
pub type Rate = Fixed<Hertz, One, u32>;

/// Most channels of a format: the WAVE_FORMAT_EXTENSIBLE mask names 18 positions, a multichannel card may carry more.
pub const CHANNELS_MAX: u16 = 1024;

/// The containers a sample comes in, in bits: what WAVE_FORMAT_EXTENSIBLE's `wBitsPerSample` takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Containers;

impl ValueSet<u8> for Containers {
    const VALUES: &'static [u8] = &[8, 16, 24, 32, 64];
}

/// Bits a sample takes in a frame: 8, 16, 24, 32 or 64; construction and the wire read refuse any other.
pub type Container = Count<Bit, u8, OneOf<Containers>>;

/// What a sample is: an integer in two's complement or an IEEE float.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord), ww_repr = u4)]
pub enum SampleKind {
    /// Signed integer, little endian, the valid bits at the top of the container.
    Int,
    /// IEEE 754 float, little endian, full scale at 1.0.
    Float,
}

/// Speaker positions of the channels, as WAVE_FORMAT_EXTENSIBLE's `dwChannelMask` gives them; 0 names none.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default))]
pub struct ChannelMask {
    /// One bit per position, from bit 0 (front left) up.
    pub bits: u32, // spirit-level: allow(C0033) a set of flags, not a number of bits
}

/// The format of a capture stream exactly as the device delivers it: nothing in it is chosen by the host.
///
/// `valid` bits of each `container` hold the sample, at its top; the rest are whatever the device sends (usually 0).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord))]
pub struct Format {
    /// Frames a second.
    pub rate: Rate,
    /// Channels of a frame, interleaved.
    pub channels: Count<Channel, u16>,
    /// Their speaker positions as the device declared them.
    pub mask: ChannelMask,
    /// Bits a sample takes in a frame.
    pub container: Container,
    /// Bits of the container that carry the sample, as the device declares them.
    pub valid: Count<Bit, u8>,
    /// Integer or float.
    pub kind: SampleKind,
}

/// Why a format cannot describe any stream; checked before a device is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatError {
    /// Zero frames a second.
    NoRate,
    /// Zero channels, or more than [CHANNELS_MAX].
    Channels(u16),
    /// More valid bits than the container has, or none.
    Valid {
        /// Valid bits given.
        valid: u8,
        /// The container's bits.
        container: u8,
    },
    /// A sample kind of a newer wire revision than this build knows.
    Kind,
    /// A float that is not a full 32 or 64-bit container.
    Float {
        /// The container's bits.
        container: u8,
        /// Valid bits given.
        valid: u8,
    },
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::NoRate => write!(f, "a rate of 0 Hz"),
            Self::Kind => write!(f, "a sample kind this build does not know"),
            Self::Channels(n) => write!(f, "{n} channels, not 1 to {CHANNELS_MAX}"),
            Self::Valid { valid, container } => write!(f, "{valid} valid bits in a {container}-bit container"),
            Self::Float { container, valid } => write!(f, "a float of {valid} valid bits in a {container}-bit container"),
        }
    }
}

impl core::error::Error for FormatError {}

impl Format {
    /// An integer format of `channels` at `rate` Hz, `valid` bits in a `container`, no speaker positions named.
    pub const fn int(rate: u32, channels: u16, container: Container, valid: u8) -> Self {
        Self {
            rate: Rate::new(rate),
            channels: Count::new(channels),
            mask: ChannelMask { bits: 0 },
            container,
            valid: Count::new(valid),
            kind: SampleKind::Int,
        }
    }

    /// A float format of `channels` at `rate` Hz in a `container` of 32 or 64 bits, no speaker positions named.
    pub const fn float(rate: u32, channels: u16, container: Container) -> Self {
        Self {
            rate: Rate::new(rate),
            channels: Count::new(channels),
            mask: ChannelMask { bits: 0 },
            container,
            valid: Count::new(container.get()),
            kind: SampleKind::Float,
        }
    }

    /// The format with speaker positions `mask`.
    #[must_use]
    pub const fn with_mask(mut self, mask: u32) -> Self {
        self.mask = ChannelMask { bits: mask };
        self
    }

    /// Whether the format can describe a stream.
    ///
    /// # Errors
    ///
    /// The first of its fields that cannot, as [FormatError].
    pub fn check(&self) -> Result<(), FormatError> {
        let channels = self.channels.get();
        let container = self.container.get();
        let valid = self.valid.get();
        if self.rate.get() == 0 {
            return Err(FormatError::NoRate);
        }
        if channels == 0 || channels > CHANNELS_MAX {
            return Err(FormatError::Channels(channels));
        }
        if valid == 0 || valid > container {
            return Err(FormatError::Valid { valid, container });
        }
        if matches!(self.kind, SampleKind::Unknown(_)) {
            return Err(FormatError::Kind);
        }
        if self.kind == SampleKind::Float && (!matches!(container, 32 | 64) || valid != container) {
            return Err(FormatError::Float { container, valid });
        }
        Ok(())
    }

    /// Bytes a sample takes.
    // spirit-level: allow(C0033) a length of byte slices, which index by usize
    pub fn sample_bytes(&self) -> usize {
        usize::from(self.container.get() / 8)
    }

    /// Bytes a frame takes: every channel's sample.
    // spirit-level: allow(C0033) a length of byte slices, which index by usize
    pub fn frame_bytes(&self) -> usize {
        self.sample_bytes() * usize::from(self.channels.get())
    }
}

impl fmt::Display for Format {
    /// `96000 Hz 2 ch int 24/32 mask 0x3`: valid bits over container bits.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.kind {
            SampleKind::Int => "int",
            SampleKind::Float => "float",
            SampleKind::Unknown(_) => "unknown-kind",
        };
        write!(
            f,
            "{} Hz {} ch {kind} {}/{} mask {:#x}",
            self.rate.get(),
            self.channels.get(),
            self.valid.get(),
            self.container.get(),
            self.mask.bits
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_names_the_first_bad_field() {
        assert_eq!(Format::int(96_000, 2, Container::bounded(32), 24).check(), Ok(()));
        assert_eq!(Format::int(0, 2, Container::bounded(32), 24).check(), Err(FormatError::NoRate));
        assert_eq!(Format::int(48_000, 0, Container::bounded(16), 16).check(), Err(FormatError::Channels(0)));
        assert_eq!(
            Format::int(48_000, 2, Container::bounded(16), 24).check(),
            Err(FormatError::Valid { valid: 24, container: 16 })
        );
        assert_eq!(
            Format::float(48_000, 2, Container::bounded(24)).check(),
            Err(FormatError::Float { container: 24, valid: 24 })
        );
    }

    #[test]
    fn a_container_off_the_set_is_refused_at_construction_and_on_the_wire() {
        assert_eq!(Container::try_new(20).map(Container::get).ok(), None);
        let mut bytes = Format::int(48_000, 2, Container::bounded(24), 24).to_ww_bytes_owned().expect("encodes");
        let container = bytes.iter_mut().find(|b| **b == 24).expect("the container's byte");
        *container = 20;
        assert!(Format::from_ww_bytes_owned(&bytes).is_err(), "a 20-bit container is no format");
    }

    #[test]
    fn sizes_follow_the_container() {
        let f = Format::int(192_000, 2, Container::bounded(32), 24);
        assert_eq!(f.frame_bytes(), 8);
        assert_eq!(Format::int(44_100, 18, Container::bounded(24), 24).frame_bytes(), 54);
    }

    #[test]
    fn display_shows_valid_over_container() {
        assert_eq!(
            Format::int(96_000, 2, Container::bounded(32), 24).with_mask(3).to_string(),
            "96000 Hz 2 ch int 24/32 mask 0x3"
        );
    }
}
