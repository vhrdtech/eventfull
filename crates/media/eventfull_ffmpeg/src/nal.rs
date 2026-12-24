//! Which H.264 and HEVC packets start a closed group of pictures: a decode can start there and give every frame a
//! decode from the file's start gives from there on.
//!
//! The keyframe flag of a packet marks recovery points as well, whose leading pictures refer to frames before them.

/// The codecs whose packets are read here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Codec {
    H264,
    Hevc,
}

/// How a stream's packets hold their NAL units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Nals {
    codec: Codec,
    /// Bytes of each unit's length prefix (MP4's form); `None` for start codes (MPEG-TS's form).
    prefix: Option<usize>,
}

impl Nals {
    /// The form of a stream of the codec named `codec` with the setup bytes `extradata`; `None` for another codec.
    pub(crate) fn of(codec: &str, extradata: &[u8]) -> Option<Self> {
        let codec = match codec {
            "h264" => Codec::H264,
            "hevc" => Codec::Hevc,
            _ => return None,
        };
        // avcC and hvcC both start with version 1; start codes start with 0
        let prefix = match (codec, extradata.first()) {
            (Codec::H264, Some(1)) => extradata.get(4).map(|b| usize::from(b & 3) + 1),
            (Codec::Hevc, Some(1)) => extradata.get(21).map(|b| usize::from(b & 3) + 1),
            _ => None,
        };
        Some(Self { codec, prefix })
    }

    /// Whether `data`, one packet, holds an IDR picture (H.264), or an IDR or a BLA picture without leading pictures
    /// that are skipped (HEVC).
    pub(crate) fn idr(self, data: &[u8]) -> bool {
        let closed = |header: u8| match self.codec {
            Codec::H264 => header & 0x1f == 5,
            Codec::Hevc => (17..=20).contains(&((header >> 1) & 0x3f)),
        };
        match self.prefix {
            Some(n) => prefixed(data, n).any(closed),
            None => start_coded(data).any(closed),
        }
    }
}

/// The first byte of each unit of `data`, each unit after an `n`-byte big-endian length.
fn prefixed(data: &[u8], n: usize) -> impl Iterator<Item = u8> + '_ {
    let mut at = 0_usize;
    std::iter::from_fn(move || {
        let len = data.get(at..at.checked_add(n)?)?.iter().fold(0_usize, |l, b| (l << 8) | usize::from(*b));
        let header = data.get(at + n).copied();
        at = at.checked_add(n)?.checked_add(len)?;
        header
    })
}

/// The first byte of each unit of `data`, each unit after a start code `00 00 01`.
fn start_coded(data: &[u8]) -> impl Iterator<Item = u8> + '_ {
    data.windows(4).filter(|w| w.starts_with(&[0, 0, 1])).filter_map(|w| w.get(3).copied())
}

#[cfg(test)]
mod tests {
    use super::Nals;

    #[test]
    fn idr_units_are_found_in_both_forms() {
        let annex_b = Nals::of("h264", &[]).expect("h264");
        assert!(annex_b.idr(&[0, 0, 0, 1, 0x09, 0xf0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x65, 0x88]));
        assert!(!annex_b.idr(&[0, 0, 0, 1, 0x09, 0xf0, 0, 0, 1, 0x41, 0x9a]));
        let avcc = Nals::of("h264", &[1, 0x64, 0, 0x1f, 0xff]).expect("h264");
        assert!(avcc.idr(&[0, 0, 0, 2, 0x06, 5, 0, 0, 0, 2, 0x65, 0x88]));
        assert!(!avcc.idr(&[0, 0, 0, 2, 0x41, 0x9a]));
        let hevc = Nals::of("hevc", &[]).expect("hevc");
        assert!(hevc.idr(&[0, 0, 1, 19 << 1, 1, 0xaf]));
        assert!(!hevc.idr(&[0, 0, 1, 21 << 1, 1, 0xaf]), "a CRA picture may have skipped leading pictures");
        assert!(Nals::of("aac", &[]).is_none());
    }
}
