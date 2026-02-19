use crate::dispatcher::TrackCommand;
use crate::segmentation::{SegmentedTrackIter, force_new_segmented_piece, segment_track};
use crate::time::Instant;
use crate::ty::Ty;
use crate::util::{clamp_to_range, range_bounds_to_range};
use crate::{Duration, TrackSink};
use human_repr::HumanCount;
use std::any::Any;
use std::cmp::Ordering;
use std::fmt::{Debug, Formatter};
use std::ops::{RangeBounds, RangeInclusive};
use std::sync::Arc;
use tokio::sync::{OwnedRwLockWriteGuard, RwLock, RwLockReadGuard, RwLockWriteGuard, mpsc};

/// Track is a collection of time ranges and associated data.
/// Track can be iterated with a time range query, yielding respective time ranges and data.
///
/// Track keeps metadata pinned to time instants, that can hold comments and other things.
/// Additionally, Track keeps track of active ranges, to distinguish empty regions vs disabled regions.
///
/// Time range can be zero length (start == end), in which case only start instants are held in memory.
///
/// Data can be "primitive" - arrays of fixed size, for example holding u32 or a struct with fixed size.
/// Data can also be "complex" - arrays of variable size, in which case additional array of lengths is kept.
pub struct Track {
    header: TrackHeader,
    inner: TrackInner,

    /// Regions when this track was active, to distinguish no data vs not recording.
    active_ranges: Vec<(Instant, bool)>,
    is_track_active: bool,

    segmented: Vec<(Duration, TrackInner)>,

    /// Comments, flags, colors.
    /// NonPeriodicComplex with built-in data type.
    _metadata: Box<TrackInner>,

    stats: TrackStats,

    user_data: Option<Box<dyn Any + Send + Sync>>,

    /// Command sender to the dispatcher task, created once when [SharedTrack::sink_blocking] is called
    dispatcher_cmd_tx: Option<mpsc::UnboundedSender<TrackCommand>>,
}

// pub type SharedTrack = Arc<RwLock<Track>>;

#[derive(Clone)]
pub struct SharedTrack {
    pub(crate) inner: Arc<RwLock<Track>>,
    pub(crate) header: TrackHeader,
}

impl SharedTrack {
    pub fn blocking_write(&mut self) -> RwLockWriteGuard<'_, Track> {
        self.inner.blocking_write()
    }

    pub async fn write(&mut self) -> RwLockWriteGuard<'_, Track> {
        self.inner.write().await
    }

    pub async fn write_owned(self) -> OwnedRwLockWriteGuard<Track> {
        self.inner.write_owned().await
    }

    pub fn blocking_read(&self) -> RwLockReadGuard<'_, Track> {
        self.inner.blocking_read()
    }

    pub async fn read(&self) -> RwLockReadGuard<'_, Track> {
        self.inner.read().await
    }

    pub fn header(&self) -> &TrackHeader {
        &self.header
    }

    /// Returns a command channel for this track that can be used to asynchronously submit data to it.
    /// Data sources that only commit data to a track, can use [TrackSink] to avoid holding locks.
    ///
    /// NOTE: Starts a dispatcher tokio task that processes asynchronous commands when called for the first time.
    /// Must be called from the context of a Tokio runtime.
    pub fn sink_blocking(&self) -> TrackSink {
        let cmd_tx = self.inner.blocking_read().dispatcher_cmd_tx.clone();
        let cmd_tx = if let Some(cmd_tx) = cmd_tx {
            cmd_tx
        } else {
            let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
            let self_clone = self.clone();
            self.inner.blocking_write().dispatcher_cmd_tx = Some(cmd_tx.clone());
            tokio::spawn(async move { crate::dispatcher::dispatcher(cmd_rx, self_clone) });
            cmd_tx
        };
        TrackSink::new(cmd_tx)
    }
}

#[derive(Clone)]
pub struct TrackHeader {
    pub id: TrackId,
    pub ty: Ty,
    pub user_type_id: Option<&'static str>,
    // user_marker: String,
    // or kv: HashMap<String, String/Value>?
    // parent_track: Option<TrackId>,
}

pub(crate) struct TrackInner {
    /// Actual data stored in this track.
    pub(crate) pieces: Vec<(TrackPiece, PieceStableKey)>,
    data_capacity: usize,
    max_events_per_piece: u32,
    is_complex_ty: bool,
    primitive_ty_len: usize, // 0 if complex
    enable_pieces: bool,     // if false - do not create new pieces even if Vec is going to be reallocated
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct TrackId(pub String);

// TODO: count with saturating_add, show warning when exceeds?
// TODO: calculate stats lazily if insert performance is affected?
#[derive(Default)]
pub struct TrackStats {
    pub event_count: usize,
    pub data_size_bytes: usize,
    pub insert_errors: usize,
    pub segmented_tracks_size_bytes: usize,
    pub pieces_count: usize,
    pub only_starts_in_memory: bool,
}

/// Index that uniquely identifies an entry on a Track, even if multiple entries have the same time range.
#[derive(Copy, Clone, PartialEq, Eq)]
pub struct EntryKey {
    piece_stable_key: PieceStableKey,
    entry_idx: u32,
}

/// Index that doesn't change even if more track pieces are pushed to the front (i.e. older data load).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct PieceStableKey(u32);

pub(crate) enum TrackPiece {
    /// Frames, packets, events with complex variable length data.
    NonPeriodicVariableSize {
        /// i64 timestamps in ns of event starts in case of non-periodic.
        starts: Vec<Instant>,
        /// i64 timestamps in ns of event ends in case of non-periodic.
        ends: Option<Vec<Instant>>,

        /// Binary data in one chunk, treated differently depending on data_size:
        /// * collection of binary arrays of variable length
        data: Vec<u8>,
        /// Monotonically increasing offsets in bytes.
        data_offsets: Vec<u32>,

        flags: Option<Vec<u32>>,
    },
    /// Bit transitions, event IDs, on demands samples.
    NonPeriodicFixedSize {
        /// i64 timestamps in ns of event starts in case of non-periodic.
        starts: Vec<Instant>,
        /// i64 timestamps in ns of event ends in case of non-periodic.
        ends: Option<Vec<Instant>>,

        /// Binary data in one chunk, treated differently depending on data_size:
        /// * collection of fixed size arrays (for example u32 or f32 samples)
        /// * collection of bits, 8 bit per byte
        /// * u2 - u7, u9 and others are not supported
        data: Vec<u8>,

        flags: Option<Vec<u32>>,
    },
}

impl Track {
    /// Creates a new empty track with specified id and type. Type determines whether this track
    /// works with slices of fixed or variable size.
    ///
    /// Internally Track consists of multiple pieces, to keep array sizes reasonable and allow
    /// partial offloading to disk.
    ///
    /// `max_events_per_piece` determines maximum amount of events per piece, when reached, new
    /// piece is created, unused data bytes at this point might be reclaimed (shrink_to_fit is called).
    /// If 0, no splits will be performed based on event count.
    ///
    /// `data_capacity` determines maximum amount of bytes that can be stored in one piece, when reached,
    /// new piece is created. This amount is pre-allocated when creating a piece.
    pub fn new(id: TrackId, ty: Ty, max_events_per_piece: u32, data_capacity: usize) -> Self {
        // Set data_capacity to zero for Unit type to not waste any memory.
        let data_capacity = match ty.fixed_len() {
            Some(len) => {
                if len == 0 {
                    0
                } else {
                    data_capacity
                }
            }
            None => data_capacity,
        };
        let inner = TrackInner {
            pieces: vec![],
            data_capacity,
            max_events_per_piece,
            is_complex_ty: ty.is_variable_size(),
            primitive_ty_len: ty.fixed_len().unwrap_or(0),
            enable_pieces: true,
        };
        Self {
            header: TrackHeader { id, ty, user_type_id: None },
            inner,
            active_ranges: vec![],
            is_track_active: false,
            segmented: vec![],
            _metadata: Box::new(TrackInner {
                pieces: vec![],
                data_capacity: 1024,
                max_events_per_piece: 0, // TODO: meta track pieces should track main pieces?
                is_complex_ty: true,
                primitive_ty_len: 0,
                enable_pieces: false,
            }),
            stats: Default::default(),
            user_data: None,
            dispatcher_cmd_tx: None,
        }
    }

    /// Convert self into SharedTrack (Arc<tokio::sync::RwLock<Track>>).
    pub fn into_shared(self) -> SharedTrack {
        let header = self.header.clone();
        let shared = SharedTrack { inner: Arc::new(RwLock::new(self)), header };
        shared
    }

    /// Insert time range with associated data onto this Track. Only two cases are supported:
    /// * appending to the end;
    /// * appending to the end of a chunk of events that is not at the end.
    ///
    /// Second case example: appending real time data to the end, while simultaneously loading old
    /// data from disk. I.e. no insertions in the middle of chunks of events are allowed.
    ///
    /// Range with 0 duration is when start == end (only starts stored in memory in this case).
    ///
    /// In case of a primitive type being stored, value must be of the same and correct length for each event,
    /// otherwise insert will be ignored.
    pub fn insert(&mut self, range: RangeInclusive<Instant>, value: &[u8], set_flags: u32) {
        if let Some(primitive_len) = self.header.ty.fixed_len() {
            if primitive_len != value.len() {
                self.stats.insert_errors += 1;
                return;
            }
        }
        self.stats.data_size_bytes += value.len();
        self.stats.event_count += 1;
        if !self.is_track_active {
            self.is_track_active = true;
            self.active_ranges.push((*range.start(), true));
        }
        if range.start() != range.end() {
            self.stats.only_starts_in_memory = false;
        }
        let is_new_piece_created = self.inner.insert(range.clone(), value, set_flags);
        let added_bytes = if is_new_piece_created {
            force_new_segmented_piece(range, set_flags, &mut self.segmented);
            self.stats.pieces_count += 1;
            self.segmented.len() * (4 + 16)
        } else {
            segment_track(range, set_flags, &mut self.segmented)
        };
        self.stats.segmented_tracks_size_bytes += added_bytes;
    }

    /// Same as insert, but use current time as delta range and uses std::time::Instant.
    pub fn insert_now_std(&mut self, t0: std::time::Instant, value: &[u8], set_flags: u32) {
        let now = std::time::Instant::now().duration_since(t0);
        let now = now.as_nanos() as i64;
        self.insert(Instant(now)..=Instant(now), value, set_flags);
    }

    /// Insert with a range from last event end (or 0) till now using std::time::Instant.
    pub fn insert_till_now_std(&mut self, t0: std::time::Instant, value: &[u8], set_flags: u32) {
        let last_end = self.last().map(|(r, _, _)| *r.end()).unwrap_or(Instant(0));
        let now = std::time::Instant::now().duration_since(t0);
        let now = now.as_nanos() as i64;
        self.insert(last_end..=Instant(now), value, set_flags);
    }

    /// Same as insert, but use range of std::time::Instant.
    pub fn insert_std(&mut self, t0: std::time::Instant, range: RangeInclusive<std::time::Instant>, value: &[u8], set_flags: u32) {
        let start = range.start().duration_since(t0).as_nanos() as i64;
        let end = range.end().duration_since(t0).as_nanos() as i64;
        self.insert(Instant(start)..=Instant(end), value, set_flags);
    }

    /// Returns full time span of this track (first event start till last event end).
    pub fn range(&self) -> Option<RangeInclusive<Instant>> {
        self.inner.range()
    }

    /// Set this track active or not, to distinguish between periods of no data and no sampling.
    pub fn set_active(&mut self, now: Instant, is_active: bool) {
        if self.is_track_active == is_active {
            return;
        }
        let now = if let Some(range) = self.range() {
            if now < *range.end() { *range.end() } else { now }
        } else {
            now
        };
        self.is_track_active = is_active;
        self.active_ranges.push((now, is_active));
    }

    /// Iterate over (time range - value) pairs of this track in the given window.
    pub fn iter(&self, range: impl RangeBounds<Instant>) -> TrackIter<'_> {
        self.inner.iter(range)
    }

    /// Enable segmentation with provided window widths. Events will be grouped up to width and their
    /// count stored. When blank spots are encountered, internal "bypass" regions are kept on a
    /// respective segmentation level. When iterating with segmentation, "bypass" regions are
    /// transparently resolved using lower segmentation levels or actual Track data.
    pub fn enable_segmentation(&mut self, levels: impl IntoIterator<Item = Duration>) {
        let mut levels = levels.into_iter().collect::<Vec<_>>();
        levels.sort_unstable();
        levels.dedup();
        levels.retain(|l| self.segmented.iter().find(|(existing, _)| l == existing).is_none());
        for l in levels {
            self.segmented.push((
                l,
                TrackInner {
                    pieces: vec![],
                    data_capacity: 1024, // TODO: Tune this? add enable_split and disable it in this case?
                    max_events_per_piece: 0,
                    is_complex_ty: false,
                    primitive_ty_len: 4,
                    enable_pieces: false,
                },
            ));
        }
        self.segmented.sort_unstable_by(|(l1, _), (l2, _)| l1.cmp(l2));
    }

    /// Get an iterator that yields groups of events if more than one event fits inside the window.
    /// Ensure to enable segmentation levels with [enable_segmentation()](Track::enable_segmentation).
    ///
    /// If requested window is smaller than any of the segmentation levels enabled, Track itself will be
    /// transparently iterated.
    ///
    /// If requested window is larger than ano of the segmentation levels enabled, then grouping takes
    /// place while iterating. Both are less performant options, but consumes less memory.
    pub fn segmented_iter(&self, window: Duration, range: impl RangeBounds<Instant>) -> SegmentedTrackIter<'_> {
        let (main_iter, segmented_iter, level_window) = match self.segmented.iter().position(|(w, _)| w.0 <= window.0) {
            Some(idx) => {
                let segmented_iter = self.segmented[idx].1.iter(range);
                let level_window = self.segmented[idx].0;
                (None, Some(segmented_iter), Some(level_window))
            }
            None => {
                let main_iter = self.iter(range);
                (Some(main_iter), None, None)
            }
        };
        SegmentedTrackIter {
            main_track: &self.inner,
            main_iter,
            segmented_iter,
            requested_window: window,
            level_window,
            lookahead: None,
        }
    }

    pub fn get(&self, key: EntryKey) -> Option<(RangeInclusive<Instant>, &[u8], u32)> {
        let piece = self.inner.pieces.iter().find(|(_p, k)| k == &key.piece_stable_key).map(|(p, _k)| p)?;
        Some(get_data(piece, key.entry_idx as usize, self.inner.primitive_ty_len))
    }

    // TODO: check correctness with regards to indexing, after inserting data before start, same for last()
    pub fn first(&self) -> Option<(RangeInclusive<Instant>, &[u8], u32)> {
        let (piece, _) = self.inner.pieces.first()?;
        if piece.len() == 0 {
            return None;
        }
        Some(get_data(piece, 0, self.inner.primitive_ty_len))
    }

    pub fn last(&self) -> Option<(RangeInclusive<Instant>, &[u8], u32)> {
        let (piece, _) = self.inner.pieces.last()?;
        if piece.len() == 0 {
            return None;
        }
        Some(get_data(piece, piece.len() - 1, self.inner.primitive_ty_len))
    }

    pub fn modify_last<F: FnMut(RangeInclusive<Instant>, &mut [u8], &mut u32) -> Option<Instant>>(&mut self, f: F) {
        self.inner.modify_last(f);
    }

    pub fn drag_last_std(&mut self, t0: std::time::Instant, till: std::time::Instant) {
        self.inner.modify_last(|_range, _bytes, _flags| {
            let new_end = till.duration_since(t0);
            let new_end = new_end.as_nanos() as i64;
            Some(Instant(new_end))
        });
    }

    /// Move starts and ends on this track by dt (potentially slow on large tracks), optionally starting from some instant till the end.
    /// TODO: implement offset as well?
    pub fn timeshift(&mut self, starting_from: Option<Instant>, dt: i64) {
        self.inner.timeshift(starting_from, dt);
        // TODO: fix active_ranges timeshift not using starting_from
        for (instant, _) in &mut self.active_ranges {
            instant.0 += dt;
        }
    }

    // #[cfg(test)]
    // fn ek(key: u32, index: usize) -> EntryKey {
    //     EntryKey {
    //         piece_stable_key: PieceStableKey(key),
    //         entry_idx: index,
    //     }
    // }

    pub fn ty(&self) -> Ty {
        self.header.ty.clone()
    }

    /// Get access to various statistics and counter
    pub fn stats(&self) -> &TrackStats {
        &self.stats
    }

    /// Total count of events on this track, shorthand for stats().event_count.
    pub fn len(&self) -> usize {
        self.stats.event_count
    }

    pub fn clear(&mut self) {
        self.inner.clear();
        self.active_ranges.clear();
        self.is_track_active = false;
        for (_, segmented) in self.segmented.iter_mut() {
            segmented.clear();
        }
        self.stats = TrackStats::default();
    }

    pub fn user_data(&self) -> &Option<Box<dyn Any + Send + Sync>> {
        &self.user_data
    }

    pub fn user_data_mut(&mut self) -> &mut Option<Box<dyn Any + Send + Sync>> {
        &mut self.user_data
    }

    pub fn user_type_id(&self) -> Option<&'static str> {
        self.header.user_type_id
    }

    pub fn set_user_type_id(&mut self, id: &'static str) {
        self.header.user_type_id = Some(id);
    }
}

impl TrackInner {
    /// Find or create a piece and append range, value pair to it. Return true if new piece was created.
    pub(crate) fn insert(&mut self, range: RangeInclusive<Instant>, value: &[u8], set_flags: u32) -> bool {
        let Some((last_piece, _key)) = self.pieces.last_mut() else {
            self.insert_new_piece(range, value, set_flags, self.pieces.len());
            return true;
        };
        match last_piece {
            TrackPiece::NonPeriodicVariableSize { starts, ends, data, flags, .. }
            | TrackPiece::NonPeriodicFixedSize { starts, ends, data, flags, .. } => {
                let is_append_to_latest = if let Some(latest_start) = starts.last() {
                    range.end().0 >= latest_start.0
                } else {
                    true
                };
                if is_append_to_latest {
                    let will_fit = if self.enable_pieces {
                        let will_fit = data.capacity() - data.len() >= value.len();
                        if self.max_events_per_piece > 0 {
                            will_fit & (starts.len() < self.max_events_per_piece as usize)
                        } else {
                            will_fit
                        }
                    } else {
                        true
                    };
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
                        } else if let Some(ends) = ends {
                            ends.push(*range.end());
                        }
                        data.extend_from_slice(value);
                        if set_flags != 0 || flags.is_some() {
                            match flags {
                                None => {
                                    *flags = Some(Self::populate_flags(starts.capacity(), starts.len() - 1, set_flags));
                                }
                                Some(flags) => {
                                    flags.push(set_flags);
                                }
                            }
                        }
                        if let TrackPiece::NonPeriodicVariableSize { data_offsets, .. } = last_piece {
                            let prev = data_offsets.last().cloned().unwrap_or(0);
                            data_offsets.push(prev + value.len() as u32);
                        }
                        false
                    } else {
                        // finish with this piece and append a new one
                        starts.shrink_to_fit();
                        if let Some(ends) = ends {
                            ends.shrink_to_fit();
                        }
                        data.shrink_to_fit();
                        if let TrackPiece::NonPeriodicVariableSize { data_offsets, .. } = last_piece {
                            data_offsets.shrink_to_fit();
                        }
                        self.insert_new_piece(range, value, set_flags, self.pieces.len());
                        true
                    }
                } else {
                    // TODO: find another piece, where we can append, but not in the middle
                    false
                }
            }
        }
    }

    pub(crate) fn insert_new_piece(&mut self, range: RangeInclusive<Instant>, value: &[u8], set_flags: u32, index: usize) {
        let starts = vec![*range.start()];
        let ends = if range.start() != range.end() {
            Some(vec![*range.end()])
        } else {
            None
        };
        let flags = if set_flags != 0 { Some(vec![set_flags]) } else { None };
        let mut data = Vec::with_capacity(self.data_capacity);
        data.extend_from_slice(value);
        let piece = if self.is_complex_ty {
            let data_offsets = vec![data.len() as u32];
            TrackPiece::NonPeriodicVariableSize { starts, ends, data, data_offsets, flags }
        } else {
            TrackPiece::NonPeriodicFixedSize { starts, ends, data, flags }
        };
        self.pieces.insert(index, (piece, PieceStableKey(self.pieces.len() as u32)));
    }

    fn populate_ends(starts: &Vec<Instant>, last_end: Instant) -> Vec<Instant> {
        let mut ends = Vec::with_capacity(starts.capacity());
        for prev_start in starts.iter().take(starts.len() - 1) {
            ends.push(*prev_start);
        }
        ends.push(last_end);
        ends
    }

    fn populate_flags(capacity: usize, zeros: usize, last: u32) -> Vec<u32> {
        let mut flags = Vec::with_capacity(capacity);
        for _ in 0..zeros {
            flags.push(0);
        }
        flags.push(last);
        flags
    }

    pub fn range(&self) -> Option<RangeInclusive<Instant>> {
        let (Some((first_piece, _first_key)), Some((last_piece, _last_key))) = (self.pieces.first(), self.pieces.last()) else {
            return None;
        };
        let start = *first_piece.range()?.start();
        let end = *last_piece.range()?.end();
        Some(start..=end)
    }

    pub fn iter(&self, range: impl RangeBounds<Instant>) -> TrackIter<'_> {
        let Some(full_range) = self.range() else {
            return TrackIter::empty();
        };
        let range = range_bounds_to_range(range, full_range.clone());
        if range.end() < range.start() {
            return TrackIter::empty();
        }
        if range.start() > full_range.end() || range.end() < full_range.start() {
            return TrackIter::empty();
        }
        let range = clamp_to_range(range, full_range);
        // println!("Q: {range:?}");
        let Some((first_piece_idx, first_piece_start_idx)) = self.find_piece_and_idx(*range.start(), true) else {
            return TrackIter::empty();
        };
        // dbg!(first_piece_idx, first_piece_start_idx);
        let Some((last_piece_idx, last_piece_end_idx)) = self.find_piece_and_idx(*range.end(), false) else {
            return TrackIter::empty();
        };
        // dbg!(last_piece_idx, last_piece_end_idx);

        TrackIter {
            pieces: &self.pieces[first_piece_idx..=last_piece_idx],
            last_piece_end_idx: last_piece_end_idx as u32,
            current_piece_idx: first_piece_start_idx as u32,
            primitive_ty_len: self.primitive_ty_len,
        }
    }

    /// Find piece index and then event index inside, which start is within an event's range.
    /// Then move event index to the left, if clamp_down == true, until different start or end of arrays is encountered.
    /// Or to the right if clamp_down == false. This is needed because there could be events with the same start.
    fn find_piece_and_idx(&self, instant: Instant, clamp_down: bool) -> Option<(usize, usize)> {
        let piece_idx = self.pieces.as_slice().binary_search_by(|(piece, _)| {
            let piece_range = piece.range().unwrap();
            if piece_range.contains(&instant) {
                Ordering::Equal
            } else if &instant < piece_range.start() {
                Ordering::Greater
            } else {
                Ordering::Less
            }
        });
        let piece_idx = match piece_idx {
            Ok(idx) => idx,
            Err(idx) => {
                // if query lands after this piece and next one exists, choose it
                if idx < self.pieces.len() {
                    idx
                } else {
                    return None;
                }
            }
        };
        let piece = &self.pieces.get(piece_idx)?.0;
        let idx = match piece {
            TrackPiece::NonPeriodicVariableSize { starts, ends, .. } | TrackPiece::NonPeriodicFixedSize { starts, ends, .. } => {
                match starts.as_slice().binary_search_by(|start| start.cmp(&instant)) {
                    Ok(mut idx) => {
                        // instant landed exactly at the start point of the event at index idx
                        // since there could be duplicate starts, scan left or right
                        if clamp_down {
                            while idx > 0 {
                                if starts[idx - 1] == instant {
                                    idx -= 1;
                                } else {
                                    break;
                                }
                            }
                        } else {
                            while idx < starts.len() - 1 {
                                if starts[idx + 1] == instant {
                                    idx += 1;
                                } else {
                                    break;
                                }
                            }
                        }
                        idx
                    }
                    Err(idx) => {
                        // instant is larger than the start point of the event at index idx - 1
                        // no need to scan in this case, but need to check the ends
                        let idx = idx.saturating_sub(1 /* + overlap_limit */);
                        if clamp_down {
                            // need to check the end if it exists
                            let end = ends.as_ref().map(|ends| ends[idx]).unwrap_or(starts[idx]);
                            if end >= instant { idx } else { idx + 1 }
                        } else {
                            idx
                        }
                    }
                }
            }
        };
        Some((piece_idx, idx))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    // TODO: change to modify by index to be able to modify metadata for example
    pub(crate) fn modify_last<F: FnMut(RangeInclusive<Instant>, &mut [u8], &mut u32) -> Option<Instant>>(&mut self, mut f: F) {
        let Some((last_piece, _)) = self.pieces.last() else {
            return;
        };
        let (time_range, byte_range, idx) = match last_piece {
            TrackPiece::NonPeriodicVariableSize { starts, ends, .. } | TrackPiece::NonPeriodicFixedSize { starts, ends, .. } => {
                let Some(start) = starts.last().cloned() else {
                    return;
                };
                let end = ends.as_ref().and_then(|ends| ends.last().cloned()).unwrap_or(start);

                let idx = starts.len() - 1;
                let byte_range = if let TrackPiece::NonPeriodicVariableSize { data_offsets, .. } = last_piece {
                    let last_byte_idx = data_offsets[idx] as usize;
                    let first_byte_idx = if idx >= 1 { data_offsets[idx - 1] as usize } else { 0 };
                    first_byte_idx..last_byte_idx
                } else {
                    let first_byte_idx = self.primitive_ty_len * idx;
                    let last_byte_idx = first_byte_idx + self.primitive_ty_len;
                    first_byte_idx..last_byte_idx
                };
                (start..=end, byte_range, idx)
            }
        };
        match &mut self.pieces.last_mut().expect("").0 {
            TrackPiece::NonPeriodicVariableSize { starts, ends, data, flags, .. }
            | TrackPiece::NonPeriodicFixedSize { starts, ends, data, flags, .. } => {
                let mut new_flags = 0;
                let is_flags_none = flags.is_none();
                let set_flags = if let Some(flags) = flags { &mut flags[idx] } else { &mut new_flags };
                if let Some(new_end) = f(time_range, &mut data[byte_range], set_flags) {
                    if let Some(ends) = ends {
                        *ends.last_mut().unwrap() = new_end;
                    } else {
                        *ends = Some(Self::populate_ends(starts, new_end));
                    }
                }
                if *set_flags != 0 && is_flags_none {
                    *flags = Some(Self::populate_flags(starts.capacity(), starts.len(), *set_flags));
                }
            }
        }
    }

    fn clear(&mut self) {
        self.pieces.clear();
    }

    fn timeshift(&mut self, starting_from: Option<Instant>, dt: i64) {
        let Some(starting_from) = starting_from else {
            for (piece, _) in &mut self.pieces {
                piece.timeshift(0, dt);
            }
            return;
        };
        let Some((first_piece_idx, first_piece_start_idx)) = self.find_piece_and_idx(starting_from, true) else {
            return;
        };
        let mut first_piece_start_idx = Some(first_piece_start_idx);
        for (piece, _) in &mut self.pieces[first_piece_idx..] {
            piece.timeshift(first_piece_start_idx.take().unwrap_or(0), dt);
        }
    }
}

pub struct TrackIter<'i> {
    pieces: &'i [(TrackPiece, PieceStableKey)],
    last_piece_end_idx: u32,
    current_piece_idx: u32,
    primitive_ty_len: usize,
}

impl<'i> Iterator for TrackIter<'i> {
    type Item = (RangeInclusive<Instant>, EntryKey, &'i [u8], u32);

    fn next(&mut self) -> Option<Self::Item> {
        let Some((piece, piece_stable_key)) = self.pieces.first() else {
            return None;
        };
        match piece {
            TrackPiece::NonPeriodicVariableSize { starts, .. } | TrackPiece::NonPeriodicFixedSize { starts, .. } => {
                let last_idx_plus_1 = if self.pieces.len() == 1 {
                    self.last_piece_end_idx + 1
                } else {
                    starts.len() as u32
                };
                if self.current_piece_idx < last_idx_plus_1 {
                    let r = get_data(piece, self.current_piece_idx as usize, self.primitive_ty_len);
                    let entry_index = EntryKey {
                        piece_stable_key: *piece_stable_key,
                        entry_idx: self.current_piece_idx,
                    };
                    self.current_piece_idx += 1;
                    Some((r.0, entry_index, r.1, r.2))
                } else {
                    if self.pieces.len() == 1 {
                        self.pieces = &[];
                        None
                    } else {
                        self.pieces = &self.pieces[1..];
                        let r = get_data(&self.pieces[0].0, 0, self.primitive_ty_len);
                        let entry_index = EntryKey { piece_stable_key: self.pieces[0].1, entry_idx: 0 };
                        self.current_piece_idx = 1;
                        Some((r.0, entry_index, r.1, r.2))
                    }
                }
            }
        }
    }
}

fn get_data(piece: &TrackPiece, idx: usize, primitive_ty_len: usize) -> (RangeInclusive<Instant>, &[u8], u32) {
    match piece {
        TrackPiece::NonPeriodicVariableSize { starts, ends, data, flags, .. }
        | TrackPiece::NonPeriodicFixedSize { starts, ends, data, flags, .. } => {
            let start = starts[idx];
            let end = if let Some(ends) = ends { ends[idx] } else { start };
            let flags = flags.as_ref().map(|f| f[idx]).unwrap_or(0);
            let value = if let TrackPiece::NonPeriodicVariableSize { data_offsets, .. } = piece {
                let last_byte_idx = data_offsets[idx] as usize;
                let first_byte_idx = if idx >= 1 { data_offsets[idx - 1] as usize } else { 0 };
                &data[first_byte_idx..last_byte_idx]
            } else {
                let first_byte_idx = primitive_ty_len * idx;
                let last_byte_idx = first_byte_idx + primitive_ty_len;
                &data[first_byte_idx..last_byte_idx]
            };
            (start..=end, value, flags)
        }
    }
}

impl TrackPiece {
    fn range(&self) -> Option<RangeInclusive<Instant>> {
        let (start, end) = match self {
            TrackPiece::NonPeriodicVariableSize { starts, ends, .. } | TrackPiece::NonPeriodicFixedSize { starts, ends, .. } => {
                let end = if let Some(ends) = ends { ends.last() } else { starts.last() };
                (starts.first(), end)
            }
        };
        if let (Some(start), Some(end)) = (start, end) {
            Some(*start..=*end)
        } else {
            None
        }
    }

    fn len(&self) -> usize {
        match self {
            TrackPiece::NonPeriodicVariableSize { starts, .. } | TrackPiece::NonPeriodicFixedSize { starts, .. } => starts.len(),
        }
    }

    fn timeshift(&mut self, start_idx: usize, dt: i64) {
        match self {
            TrackPiece::NonPeriodicVariableSize { starts, ends, .. } => {
                for instant in &mut starts[start_idx..] {
                    instant.0 += dt;
                }
                if let Some(ends) = ends {
                    for instant in &mut ends[start_idx..] {
                        instant.0 += dt;
                    }
                }
            }
            TrackPiece::NonPeriodicFixedSize { starts, ends, .. } => {
                for instant in &mut starts[start_idx..] {
                    instant.0 += dt;
                }
                if let Some(ends) = ends {
                    for instant in &mut ends[start_idx..] {
                        instant.0 += dt;
                    }
                }
            }
        }
    }
}

impl<'i> TrackIter<'i> {
    pub fn empty() -> Self {
        TrackIter {
            pieces: &[],
            last_piece_end_idx: 0,
            current_piece_idx: 0,
            primitive_ty_len: 0,
        }
    }
}

impl Debug for EntryKey {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "EntryKey({}.{})", self.piece_stable_key.0, self.entry_idx)
    }
}

impl Debug for Track {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Track({} of {:?}, {}B, {} events)",
            self.header.id.0, self.header.ty, self.stats.data_size_bytes, self.stats.event_count
        )
    }
}

#[cfg(test)]
pub(crate) fn ek(key: u32, index: u32) -> EntryKey {
    EntryKey { piece_stable_key: PieceStableKey(key), entry_idx: index }
}

impl Debug for TrackStats {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "TrackStats(")?;
        write!(f, "event_count: {}, ", self.event_count)?;
        write!(f, "data_size: {}, ", self.data_size_bytes.human_count_bytes())?;
        let timestamps_size = if self.only_starts_in_memory {
            self.event_count
        } else {
            self.event_count * 2
        };
        let timestamps_size = timestamps_size * 8;
        write!(f, "timestamps_size: {}, ", timestamps_size.human_count_bytes())?;
        write!(f, "only_starts_in_memory: {}, ", self.only_starts_in_memory)?;
        write!(f, "insert_errors: {}, ", self.insert_errors)?;
        write!(f, "pieces_count: {}, ", self.pieces_count)?;
        write!(f, "segmented_tracks_size: {}", self.segmented_tracks_size_bytes.human_count_bytes())?;
        write!(f, ")")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ty::BinaryFormat;

    /// Sanity checks with fixed size data
    #[test]
    fn non_periodic_primitive() {
        let mut track = Track::new(TrackId("test".into()), Ty::u32_be(), 1024, 8);
        track.insert(Instant::delta(0), &1u32.to_le_bytes(), 0);
        track.insert(Instant::delta(5), &2u32.to_le_bytes(), 0);
        track.insert(Instant::delta(10), &3u32.to_le_bytes(), 0);
        assert_eq!(track.inner.pieces.len(), 2);
        assert_eq!(track.range(), Some(Instant::range(0..=10)));
        let mut iter = track.iter(..);
        assert_eq!(iter.next(), Some((Instant::delta(0), ek(0, 0), &[1, 0, 0, 0][..], 0)),);
        assert_eq!(iter.next(), Some((Instant::delta(5), ek(0, 1), &[2, 0, 0, 0][..], 0)));
        assert_eq!(iter.next(), Some((Instant::delta(10), ek(1, 0), &[3, 0, 0, 0][..], 0)));
        assert!(iter.next().is_none());

        assert_eq!(track.get(ek(0, 0)), Some((Instant::delta(0), &[1, 0, 0, 0][..], 0)));
        assert_eq!(track.get(ek(0, 1)), Some((Instant::delta(5), &[2, 0, 0, 0][..], 0)));
        assert_eq!(track.get(ek(1, 0)), Some((Instant::delta(10), &[3, 0, 0, 0][..], 0)));
    }

    /// Sanity checks with variable length data
    #[test]
    fn non_periodic_variable_size() {
        let mut track = Track::new(TrackId("test".into()), Ty::ByteBuffer { format: BinaryFormat::Raw }, 1024, 8);
        track.insert(Instant::delta(0), b"abcdef", 0);
        track.insert(Instant::delta(5), b"ghij", 0);
        track.insert(Instant::delta(10), b"klm", 0);
        assert_eq!(track.inner.pieces.len(), 2);
        let mut iter = track.iter(..);
        assert_eq!(iter.next(), Some((Instant::delta(0), ek(0, 0), &b"abcdef"[..], 0)));
        assert_eq!(iter.next(), Some((Instant::delta(5), ek(1, 0), &b"ghij"[..], 0)));
        assert_eq!(iter.next(), Some((Instant::delta(10), ek(1, 1), &b"klm"[..], 0)));
        assert!(iter.next().is_none());

        assert_eq!(track.get(ek(0, 0)), Some((Instant::delta(0), &b"abcdef"[..], 0)));
        assert_eq!(track.get(ek(1, 0)), Some((Instant::delta(5), &b"ghij"[..], 0)));
        assert_eq!(track.get(ek(1, 1)), Some((Instant::delta(10), &b"klm"[..], 0)));
    }

    /// Sanity check with zero length data
    #[test]
    fn unit() {
        let mut track = Track::new(TrackId("test".into()), Ty::Unit, 1024, 8);
        track.insert(Instant::delta(0), &[], 0);
        track.insert(Instant::delta(1), &[], 0);
        track.insert(Instant::delta(2), &[], 0);
        assert!(matches!(&track.inner.pieces[0].0, TrackPiece::NonPeriodicFixedSize { .. }));
        if let TrackPiece::NonPeriodicFixedSize { data, .. } = &track.inner.pieces[0].0 {
            assert_eq!(data.capacity(), 0);
            assert_eq!(data.len(), 0);
        }
    }

    /// Check that open range iterator yields correct results
    #[test]
    fn iter_open_range() {
        let track = Track::new(TrackId("test".into()), Ty::u8(), 1024, 4);
        let mut iter = track.iter(..);
        assert!(iter.next().is_none());

        let mut track = Track::new(TrackId("test".into()), Ty::u8(), 1024, 4);
        track.insert(Instant::delta(0), &[0], 0);
        let mut iter = track.iter(..);
        assert_eq!(iter.next(), Some((Instant::delta(0), ek(0, 0), &[0][..], 0)));
        assert!(iter.next().is_none());
    }

    /// Check that bigger that Track range iterator yields correct results
    #[test]
    fn iter_bigger_range() {
        let mut track = Track::new(TrackId("test".into()), Ty::u8(), 1024, 4);
        track.insert(Instant::delta(0), &[0], 0);
        let mut iter = track.iter(Instant::range(-10..=10));
        assert_eq!(iter.next(), Some((Instant::delta(0), ek(0, 0), &[0][..], 0)));
        assert!(iter.next().is_none());
    }

    /// Checks various iterator queries
    #[test]
    fn iter_sanity() {
        let mut track = Track::new(TrackId("test".into()), Ty::u8(), 1024, 4);
        track.insert(Instant::delta(0), &[0], 0);
        track.insert(Instant::delta(1), &[1], 0);
        track.insert(Instant::delta(1), &[2], 0);
        track.insert(Instant::range(2..=3), &[3], 0);

        track.insert(Instant::delta(5), &[4], 0);
        track.insert(Instant::delta(10), &[5], 0);
        track.insert(Instant::delta(10), &[6], 0);
        track.insert(Instant::range(15..=20), &[7], 0);

        track.insert(Instant::range(21..=25), &[8], 0);
        track.insert(Instant::range(25..=30), &[9], 0);
        track.insert(Instant::delta(30), &[10], 0);
        track.insert(Instant::delta(31), &[11], 0);

        let mut iter = track.iter(Instant(1)..=Instant(10));
        assert_eq!(iter.next(), Some((Instant::delta(1), ek(0, 1), &[1][..], 0)));
        assert_eq!(iter.next(), Some((Instant::delta(1), ek(0, 2), &[2][..], 0)));
        assert_eq!(iter.next(), Some((Instant::range(2..=3), ek(0, 3), &[3][..], 0)));
        assert_eq!(iter.next(), Some((Instant::delta(5), ek(1, 0), &[4][..], 0)));
        assert_eq!(iter.next(), Some((Instant::delta(10), ek(1, 1), &[5][..], 0)));
        assert_eq!(iter.next(), Some((Instant::delta(10), ek(1, 2), &[6][..], 0)));
        assert!(iter.next().is_none());

        let mut iter = track.iter(Instant::range(-10..=-1));
        assert!(iter.next().is_none());

        let mut iter = track.iter(Instant::range(-10..=0));
        assert_eq!(iter.next(), Some((Instant::delta(0), ek(0, 0), &[0][..], 0)));
        assert!(iter.next().is_none());
    }

    /// Checks with events with same start instants
    #[test]
    fn overlapping_events() {
        let mut track = Track::new(TrackId("test".into()), Ty::u8(), 1024, 4);
        track.insert(Instant::delta(0), &[0], 0);
        track.insert(Instant::delta(1), &[1], 0);
        track.insert(Instant::delta(1), &[2], 0);
        track.insert(Instant::delta(1), &[3], 0);

        track.insert(Instant::delta(5), &[4], 0);
        track.insert(Instant::delta(10), &[5], 0);
        track.insert(Instant::delta(10), &[6], 0);
        track.insert(Instant::delta(15), &[7], 0);
        let iter = track.iter(Instant::range(1..=10));
        assert_eq!(iter.current_piece_idx, 1);
        assert_eq!(iter.last_piece_end_idx, 2);
        assert_eq!(iter.pieces.len(), 2);
    }

    #[test]
    fn iterator_mixed() {
        let mut track = Track::new(TrackId("test".into()), Ty::u8(), 1024, 4);
        track.insert(Instant::range(0..=10), &[0], 0);
        track.insert(Instant::range(10..=20), &[1], 0);
        track.insert(Instant::range(30..=40), &[2], 0);

        let mut iter = track.iter(Instant::range(0..=5));
        assert_eq!(iter.next(), Some((Instant::range(0..=10), ek(0, 0), &[0][..], 0)));
        assert!(iter.next().is_none());

        let mut iter = track.iter(Instant(0)..Instant(10));
        assert_eq!(iter.next(), Some((Instant::range(0..=10), ek(0, 0), &[0][..], 0)));
        assert!(iter.next().is_none());

        let mut iter = track.iter(Instant::range(0..=10));
        assert_eq!(iter.next(), Some((Instant::range(0..=10), ek(0, 0), &[0][..], 0)));
        assert_eq!(iter.next(), Some((Instant::range(10..=20), ek(0, 1), &[1][..], 0)));
        assert!(iter.next().is_none());

        let mut iter = track.iter(Instant::range(5..=15));
        assert_eq!(iter.next(), Some((Instant::range(0..=10), ek(0, 0), &[0][..], 0)));
        assert_eq!(iter.next(), Some((Instant::range(10..=20), ek(0, 1), &[1][..], 0)));
        assert!(iter.next().is_none());

        let mut iter = track.iter(Instant::range(25..=50));
        assert_eq!(iter.next(), Some((Instant::range(30..=40), ek(0, 2), &[2][..], 0)));
        assert!(iter.next().is_none());

        let mut iter = track.iter(Instant::range(25..=30));
        assert_eq!(iter.next(), Some((Instant::range(30..=40), ek(0, 2), &[2][..], 0)));
        assert!(iter.next().is_none());

        let mut iter = track.iter(Instant::range(31..=39));
        assert_eq!(iter.next(), Some((Instant::range(30..=40), ek(0, 2), &[2][..], 0)));
        assert!(iter.next().is_none());
    }

    /// Check queries landing in between pieces
    #[test]
    fn end_is_last_in_piece() {
        let mut track = Track::new(TrackId("test".into()), Ty::u8(), 1024, 4);
        track.insert(Instant::range(0..=10), &[0], 0);
        track.insert(Instant::range(10..=20), &[1], 0);
        track.insert(Instant::range(30..=40), &[2], 0);
        track.insert(Instant::range(50..=55), &[3], 0);
        track.insert(Instant::range(60..=60), &[4], 0);

        let mut iter = track.iter(Instant(54)..);
        assert_eq!(iter.next(), Some((Instant::range(50..=55), ek(0, 3), &[3][..], 0)));
        assert_eq!(iter.next(), Some((Instant::range(60..=60), ek(1, 0), &[4][..], 0)));
        assert!(iter.next().is_none());

        let mut iter = track.iter(Instant(55)..);
        assert_eq!(iter.next(), Some((Instant::range(50..=55), ek(0, 3), &[3][..], 0)));
        assert_eq!(iter.next(), Some((Instant::range(60..=60), ek(1, 0), &[4][..], 0)));
        assert!(iter.next().is_none());

        let mut iter = track.iter(Instant(56)..);
        assert_eq!(iter.next(), Some((Instant::range(60..=60), ek(1, 0), &[4][..], 0)));
        assert!(iter.next().is_none());
    }

    /// Ensure that a new piece is created when max_events_per_piece is reached
    #[test]
    fn max_events_per_piece() {
        let mut track = Track::new(TrackId("test".into()), Ty::u8(), 4, 64);
        track.insert(Instant::range(0..=10), &[0], 0);
        track.insert(Instant::range(10..=20), &[1], 0);
        track.insert(Instant::range(30..=40), &[2], 0);
        track.insert(Instant::range(50..=55), &[3], 0);
        track.insert(Instant::range(60..=60), &[4], 0);
        assert_eq!(track.inner.pieces.len(), 2);
    }

    /// Check modify last, also check that flags vector is only created when some flags are set.
    #[test]
    fn modify_last() {
        let mut track = Track::new(TrackId("test".into()), Ty::u8(), 4, 64);
        track.insert(Instant::range(0..=10), &[0], 0);
        assert!(matches!(track.inner.pieces[0].0, TrackPiece::NonPeriodicFixedSize { .. }));
        if let TrackPiece::NonPeriodicFixedSize { flags, .. } = &track.inner.pieces[0].0 {
            assert!(flags.is_none());
        }
        track.inner.modify_last(|range, value, set_flags| {
            assert_eq!(range, Instant::range(0..=10));
            assert_eq!(value, &[0]);
            value[0] = 1;
            *set_flags = 1;
            Some(Instant(20))
        });
        if let TrackPiece::NonPeriodicFixedSize { flags, .. } = &track.inner.pieces[0].0 {
            assert!(flags.is_some());
        }
        let mut iter = track.iter(..);
        assert_eq!(iter.next(), Some((Instant::range(0..=20), ek(0, 0), &[1][..], 0)));
        assert!(iter.next().is_none());
        // TODO: add modify_last() test that creates ends vector from delta only track
    }

    /// Ensure that segmented tracks get pieced when main Track is pieced.
    #[test]
    fn main_force_splits_segmented() {
        let mut track = Track::new(TrackId("test".into()), Ty::Unit, 4, 0);
        track.enable_segmentation([Duration(10)]);
        for instant in [0, 1, 2, 3, 4, 30, 31, 33] {
            track.insert(Instant::range(instant..=instant), &[], 0);
        }
        assert_eq!(track.segmented[0].1.pieces.len(), 2);
    }

    #[test]
    fn flags() {
        let mut track = Track::new(TrackId("test".into()), Ty::u8(), 4, 64);
        track.insert(Instant::range(0..=10), &[0], 0);
        track.insert(Instant::range(20..=30), &[1], 7);
        track.insert(Instant::range(30..=50), &[2], 8);
        let mut iter = track.iter(..);
        assert_eq!(iter.next(), Some((Instant::range(0..=10), ek(0, 0), &[0][..], 0)));
        assert_eq!(iter.next(), Some((Instant::range(20..=30), ek(0, 1), &[1][..], 7)));
        assert_eq!(iter.next(), Some((Instant::range(30..=50), ek(0, 2), &[2][..], 8)));
        assert!(iter.next().is_none());
    }
}
