use crate::time::Instant;
use std::ops::RangeInclusive;

pub struct Track {
    /// Actual data stored in this track.
    data: Vec<TrackPiece>,
    /// Type of binary data stored.
    ty: Ty,
    data_capacity: usize,
    is_periodic: bool,

    /// Regions when this track was active, to distinguish no data vs not recording.
    /// NonPeriodicPrimitive with no data
    active_ranges: Vec<(Instant, bool)>,
    is_track_active: bool,

    /// Comments, flags, colors.
    /// NonPeriodicComplex with built-in data type.
    _metadata: Vec<TrackPiece>,
}

enum TrackPiece {
    /// Frames, packets, events with complex variable length data.
    NonPeriodicComplex {
        /// i64 timestamps in ns of event starts in case of non-periodic.
        starts: Vec<Instant>,
        /// i64 timestamps in ns of event ends in case of non-periodic.
        ends: Option<Vec<Instant>>,

        /// Binary data in one chunk, treated differently depending on data_size:
        /// * collection of binary arrays of variable length
        /// * collection of fixed size arrays (for example u32 or f32 samples)
        /// * collection of bits, 8 bit per byte
        /// * u2 - u7, u9 and others are not supported
        data: Vec<u8>,
        /// Monotonically increasing offsets in bytes.
        data_size: Vec<u32>,
    },
    /// Bit transitions, event IDs, on demands samples.
    NonPeriodicPrimitive {
        /// i64 timestamps in ns of event starts in case of non-periodic.
        starts: Vec<Instant>,
        /// i64 timestamps in ns of event ends in case of non-periodic.
        ends: Option<Vec<Instant>>,

        data: Vec<u8>,
    },
    // PeriodicComplex {
    //
    // },
    /// ADC samples, bit samples.
    /// sampling_regions is used to determine
    PeriodicPrimitive { data: Vec<u8>, bit_idx: u8 },
}

pub enum Ty {
    Unit,
    Number {
        is_signed: bool,
        bits: u8,
        // unit: Option<SI>
    },
    // FloatingPoint {
    //     bits: u8,
    //     unit: Option<SI>
    // },
    Utf8String,
    ByteBuffer,
    // FixedByteBuffer,
    // Option(Box<Ty>),
    // Result(Box<Ty>, Box<Ty>),
    // Struct {},
    // Map {},
    // Array {},
    // Vec {},
}

impl Track {
    pub fn new(ty: Ty, is_periodic: bool, data_capacity: usize) -> Self {
        Self {
            data: vec![],
            ty,
            data_capacity,
            is_periodic,
            active_ranges: vec![],
            is_track_active: false,
            _metadata: vec![],
        }
    }

    /// Range with 0 duration (start == end): 0..=0
    pub fn insert(&mut self, range: RangeInclusive<Instant>, value: &[u8]) {
        if let Some(primitive_len) = self.ty.len() {
            if primitive_len != value.len() {
                // TODO: Log or count
                return;
            }
        }
        if !self.is_track_active {
            self.is_track_active = true;
            self.active_ranges.push((*range.start(), true));
        }
        let Some(last_piece) = self.data.last_mut() else {
            self.insert_piece(range, value, self.data.len());
            return;
        };
        match last_piece {
            TrackPiece::NonPeriodicComplex {
                starts, ends, data, ..
            }
            | TrackPiece::NonPeriodicPrimitive { starts, ends, data } => {
                let is_append_to_latest = if let Some(latest_start) = starts.last() {
                    range.end().0 >= latest_start.0
                } else {
                    true
                };
                if is_append_to_latest {
                    let will_fit = data.capacity() - data.len() >= value.len();
                    if will_fit {
                        // most common case - simply append
                        starts.push(*range.start());
                        if range.start() != range.end() {
                            match ends {
                                None => {
                                    *ends = Some(Self::populate_ends(starts, *range.end()));
                                }
                                Some(ends) => {
                                    ends.push(*range.end());
                                }
                            }
                        }
                        data.extend_from_slice(value);
                        if let TrackPiece::NonPeriodicComplex { data_size, .. } = last_piece {
                            data_size.push(value.len() as u32);
                        }
                    } else {
                        // finish with this piece and append a new one
                        starts.shrink_to_fit();
                        if let Some(ends) = ends {
                            ends.shrink_to_fit();
                        }
                        self.insert_piece(range, value, self.data.len());
                    }
                } else {
                    // TODO: find another piece, where we can append, but not in the middle
                }
            }
            TrackPiece::PeriodicPrimitive { .. } => unimplemented!(),
        }
    }

    fn insert_piece(&mut self, range: RangeInclusive<Instant>, value: &[u8], index: usize) {
        if self.is_periodic {
            unimplemented!()
        }
        let starts = vec![*range.start()];
        let ends = if range.start() != range.end() {
            Some(vec![*range.start()])
        } else {
            None
        };
        let mut data = Vec::with_capacity(self.data_capacity);
        data.extend_from_slice(value);
        let piece = if self.ty.is_complex() {
            let data_size = vec![0, data.len() as u32];
            TrackPiece::NonPeriodicComplex {
                starts,
                ends,
                data,
                data_size,
            }
        } else {
            TrackPiece::NonPeriodicPrimitive { starts, ends, data }
        };
        self.data.insert(index, piece);
    }

    fn populate_ends(starts: &Vec<Instant>, last_end: Instant) -> Vec<Instant> {
        let mut ends = Vec::with_capacity(starts.capacity());
        for prev_start in starts.iter().take(starts.len() - 1) {
            ends.push(*prev_start);
        }
        ends.push(last_end);
        ends
    }

    pub fn range(&self) -> Option<RangeInclusive<Instant>> {
        let (Some(first_piece), Some(last_piece)) = (self.data.first(), self.data.last()) else {
            return None;
        };
        let start = match first_piece {
            TrackPiece::NonPeriodicComplex { starts, .. }
            | TrackPiece::NonPeriodicPrimitive { starts, .. } => starts.first(),
            TrackPiece::PeriodicPrimitive { .. } => unimplemented!(),
        };
        let Some(start) = start else { return None };
        let end = match last_piece {
            TrackPiece::NonPeriodicComplex { starts, ends, .. }
            | TrackPiece::NonPeriodicPrimitive { starts, ends, .. } => {
                if let Some(ends) = ends {
                    ends.last()
                } else {
                    starts.last()
                }
            }
            TrackPiece::PeriodicPrimitive { .. } => unimplemented!(),
        };
        let Some(end) = end else { return None };
        Some(*start..=*end)
    }

    pub fn set_active(&mut self, now: Instant, is_active: bool) {
        if self.is_track_active == is_active {
            return;
        }
        self.is_track_active = is_active;
        self.active_ranges.push((now, is_active));
    }
}

impl Ty {
    fn u32() -> Self {
        Ty::Number {
            is_signed: false,
            bits: 32,
        }
    }

    fn is_complex(&self) -> bool {
        match self {
            Ty::Unit => false,
            Ty::Number { .. } => false,
            Ty::Utf8String => true,
            Ty::ByteBuffer => true,
        }
    }

    fn len(&self) -> Option<usize> {
        match self {
            Ty::Unit => Some(0),
            Ty::Number { bits, .. } => Some(*bits as usize / 8),
            Ty::Utf8String => None,
            Ty::ByteBuffer => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_periodic_primitive() {
        let mut track = Track::new(Ty::u32(), false, 8);
        track.insert(Instant(0)..=Instant(0), &1u32.to_le_bytes());
        track.insert(Instant(5)..=Instant(5), &2u32.to_le_bytes());
        track.insert(Instant(10)..=Instant(10), &3u32.to_le_bytes());
        assert_eq!(track.data.len(), 2);
        assert_eq!(track.range(), Some(Instant(0)..=Instant(10)));
    }
}
