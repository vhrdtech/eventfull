//! Event lanes of a host's own items (TL-213): items a host holds in memory, such as labels a person edits, laid out
//! as a track's items are, at every zoom.
//!
//! A host that draws its items itself has to decide, at each scale, what to do with more items than points: it stops
//! drawing, or it draws a mess. A track's event lane already solves that: neighbours too close to tell apart merge
//! into a group with its count, a window of many items a point is read from bins, labels show where they fit, and rows
//! hold overlapping items. [HostEvents] gives a host's items the same layout. The host hands its items, each with its
//! own id; they are written into an events track of a store kept in memory, and laid out by [super::layout_into] over
//! the host's axis. What the pointer points at comes back as the host's ids ([HostEvents::ids]).
//!
//! Rows are the host's to give: one row, packed rows that the layout asks for once items overlap, or a row for each
//! item with a head for each row ([HostRows::Given]). Given rows never depend on the window or the scale, so an item
//! keeps its row while the person zooms and pans: each row is a track of its own, laid out alone in its band, so a
//! group zoomed out holds the items of one row and is drawn in that row.
//!
//! For example, a host holds ten thousand words over two hours. Zoomed in on a minute, each word is a span with its
//! text; zoomed out to the whole broadcast, the words merge into groups with their counts, and nothing is left out.
//!
//! The items are written again only when the host says they changed ([HostEvents::set] with a new revision): a frame
//! that only lays them out writes nothing. Writing costs a store's run in memory; a host of a few items a lane, or of
//! many that rarely change, pays it seldom.

use core::ops::Range;

use eventfull_core::{Ends, EventsDef, ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, HeldRun, JoinedReads, MEMORY_BYTES_MIN, MemoryBound, RunOptions, Store, StoreError, StoreOptions};
use eventfull_time::{Clock, Tick};
use ww_tape::{TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use super::{
    BinCache, CountScale, EventLane, EventLaneError, EventLaneInput, EventLayers, FlagTable, Focus, GroupGlyph, LaneRows, RowIndex, RowMark,
};
use crate::{Orientation, Texts, TimeAxis};

/// Bytes the store of a host's items holds at most: far more than the items of a lane a person edits take.
pub const HOST_BYTES_MAX: u64 = 1 << 26;

/// One item of a host: a span or, start and end equal, an instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostItem {
    /// Its start on the host's clock.
    pub start: Tick,
    /// Its end; the start for an instant.
    pub end: Tick,
    /// Its flag bits, as the lane's [FlagTable] reads them: its severity and its colour's category.
    pub flags: u32,
    /// The host's id of it: what pointing at it answers.
    pub id: u64,
    /// Its row with [HostRows::Given], an index into the heads; ignored otherwise.
    pub row: u16,
}

/// How a host's lane draws items that overlap.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum HostRows {
    /// In one row, over each other.
    #[default]
    One,
    /// Packed: an item takes the lowest row free at its start, once the lane's items overlap (TL-199).
    Packed,
    /// The row each item names, with these heads in order across: a speaker's turns in the speaker's row, whatever
    /// the window shows.
    Given(Vec<String>),
}

/// What laying out a host's items takes, besides the items.
pub struct HostLaneInput<'a> {
    /// The view's axis, on the host's clock.
    pub axis: &'a TimeAxis,
    /// Which way time runs.
    pub orientation: Orientation,
    /// The lane's thickness across the axis, in points.
    pub across_px: f64,
    /// What the items' flag bits mean.
    pub flags: &'a FlagTable,
    /// How groups are drawn.
    pub glyph: GroupGlyph,
    /// The count a group draws at full height.
    pub scale: CountScale,
    /// Whether to lay out labels.
    pub labels: bool,
    /// A label's width in points, in the label font.
    pub width: &'a dyn Fn(&str) -> f64,
    /// A label line's height in points.
    pub line_px: f64,
    /// Lists an item's labels from its host id and flags, longest first, as [EventLaneInput::look] does.
    pub look: &'a dyn Fn(u64, u32, &mut Texts),
    /// The most rows drawn: past it the rest fold into the last; at least 1.
    pub rows_max: u16,
    /// Every row drawn, none folded.
    pub rows_open: bool,
}

/// A host's items laid out as an event lane; see the module docs.
pub struct HostEvents {
    clock: Clock,
    /// The items' tracks: one, or with [HostRows::Given] one per row, none for a row of no items.
    held: Option<Held>,
    /// With [HostRows::Given] and rows folded: the rows from this one on in one track, drawn as the last row.
    fold: Option<(u16, Held)>,
    /// The items, by row and start: what a fold is written from.
    items: Vec<HostItem>,
    /// The host's id of each item by the lane's ordinal: a track's ordinal past its base, the fold's after them all.
    ids: Vec<u64>,
    /// Where each track's ordinals start in `ids`.
    bases: Vec<u64>,
    rows_kind: HostRows,
    rows: RowIndex,
    /// Each track's bins, then the fold's.
    bins: Vec<BinCache>,
    lane: EventLane,
    /// A row's lane, laid out before it joins [Self::lane].
    row_lane: EventLane,
    /// The rows' error marks, drawn after every row's normal ones.
    errors: Vec<super::Mark>,
    /// A row's head.
    head: String,
    revision: Option<u64>,
}

/// The store the items are written to, and the run that holds them.
struct Held {
    id: RunId,
    run: HeldRun,
    tracks: Vec<Option<TrackId>>,
    _store: Store,
}

impl Held {
    /// The items of `track`: written in order, so none came late.
    fn reads(&self, track: TrackId) -> Result<JoinedReads<'_>, StoreError> {
        Ok(JoinedReads::new(self.id, self.run.events.event_reads(track)?, None))
    }
}

impl HostEvents {
    /// A lane of no items yet, on the host's `clock`.
    pub fn new(clock: Clock) -> Self {
        Self {
            clock,
            held: None,
            fold: None,
            items: Vec::new(),
            ids: Vec::new(),
            bases: Vec::new(),
            rows_kind: HostRows::One,
            rows: RowIndex::default(),
            bins: Vec::new(),
            lane: EventLane::default(),
            row_lane: EventLane::default(),
            errors: Vec::new(),
            head: String::new(),
            revision: None,
        }
    }

    /// Whether the items of `revision` are the ones held: [Self::set] would write nothing.
    pub fn holds(&self, revision: u64) -> bool {
        self.revision == Some(revision)
    }

    /// Holds `items`, in any order, drawn in rows as `rows` says, as the host's `revision` of them; nothing is written
    /// when that revision is held already. With [HostRows::Given], an item naming a row past the heads goes to the
    /// last.
    ///
    /// # Errors
    ///
    /// The store refused a write: the lane holds no items then.
    pub fn set(&mut self, revision: u64, rows: HostRows, items: impl IntoIterator<Item = HostItem>) -> Result<(), StoreError> {
        if self.holds(revision) && rows == self.rows_kind {
            return Ok(());
        }
        self.held = None;
        self.fold = None;
        self.ids.clear();
        self.bases.clear();
        self.revision = None;
        self.items.clear();
        self.items.extend(items);
        let given = match &rows {
            HostRows::Given(heads) => Some(u16::try_from(heads.len()).unwrap_or(u16::MAX).max(1)),
            HostRows::One | HostRows::Packed => None,
        };
        for i in &mut self.items {
            i.row = given.map_or(0, |n| i.row.min(n - 1));
            i.end = i.end.max(i.start);
        }
        self.items.sort_by_key(|i| (i.row, i.start, i.end, i.id));
        self.rows = match &rows {
            HostRows::Given(heads) => RowIndex::given(self.items.iter().map(|i| i.row), heads.iter().cloned()),
            HostRows::One | HostRows::Packed => RowIndex::default(),
        };
        self.rows_kind = rows;
        let tracks: Vec<&[HostItem]> = match given {
            Some(n) => (0..n).map(|r| row_items(&self.items, r..r + 1)).collect(),
            None => vec![&self.items[..]],
        };
        let mut base = 0;
        for t in &tracks {
            self.bases.push(base);
            base += t.len() as u64;
        }
        self.bins = tracks.iter().map(|_| BinCache::default()).collect();
        self.ids.extend(self.items.iter().map(|i| i.id));
        if !self.items.is_empty() {
            self.held = Some(write(&self.clock, &tracks)?);
        }
        self.revision = Some(revision);
        Ok(())
    }

    /// Lays the items out over `input.axis` into [Self::lane]: each given row laid out alone in its band, so a group
    /// never holds items of two rows; packed rows or one row as a track's lane.
    ///
    /// # Errors
    ///
    /// The store failed a read or a write, or the axis is on another clock: the lane is left empty.
    pub fn layout(&mut self, input: &HostLaneInput<'_>) -> Result<(), EventLaneError> {
        if self.held.is_none() {
            self.lane = EventLane::default();
            return Ok(());
        }
        if matches!(self.rows_kind, HostRows::Given(_)) {
            let r = self.given(input);
            if r.is_err() {
                self.lane = EventLane::default();
            }
            return r;
        }
        let Self { clock, held, ids, rows_kind, rows, bins, lane, .. } = self;
        let (Some(held), Some(bins)) = (held.as_ref(), bins.first_mut()) else {
            return Ok(());
        };
        let Some(&Some(track)) = held.tracks.first() else { return Ok(()) };
        let reads = held.reads(track)?;
        if *rows_kind == HostRows::Packed && rows.wanted() {
            rows.walk(EventLayers::One(&reads), None)?;
        }
        let laid_rows =
            (*rows_kind != HostRows::One).then_some(LaneRows { index: rows, max: input.rows_max.max(1), open: input.rows_open });
        let look = looks(ids, 0, input.look);
        let event_input = event_input(input, clock, (input.across_px, &look), laid_rows);
        super::layout_into(&reads, &event_input, Some(bins), lane)?;
        if *rows_kind == HostRows::Packed && lane.overlaps && !rows.wanted() {
            // rows from the next layout on
            rows.want();
        }
        Ok(())
    }

    /// Lays out given rows: each alone over its own track in its band, the rows past the last drawn folded into it.
    fn given(&mut self, input: &HostLaneInput<'_>) -> Result<(), EventLaneError> {
        let n = self.rows.rows().max(1);
        let shown = LaneRows {
            index: &self.rows,
            max: input.rows_max.max(1),
            open: input.rows_open,
        }
        .shown()
        .clamp(1, n);
        let last = shown - 1;
        if shown < n && self.fold.as_ref().is_none_or(|(from, _)| *from != last) {
            self.write_fold(last)?;
        }
        let grid = super::RowGrid { row_px: input.across_px / f64::from(shown) };
        self.lane.clear(input.across_px);
        self.errors.clear();
        let total = self.items.len() as u64;
        for row in 0..shown {
            let folded = row == last && shown < n;
            let (held, k, base, bins) = if folded {
                (self.fold.as_ref().map(|(_, h)| h), 0, total, self.bins.last_mut())
            } else {
                let k = usize::from(row);
                (self.held.as_ref(), k, self.bases.get(k).copied().unwrap_or(total), self.bins.get_mut(k))
            };
            let (Some(held), Some(bins)) = (held, bins) else { continue };
            let Some(&Some(track)) = held.tracks.get(k) else { continue };
            let reads = held.reads(track)?;
            let look = looks(&self.ids, base, input.look);
            let event_input = event_input(input, &self.clock, (grid.row_px, &look), None);
            super::layout_into(&reads, &event_input, Some(bins), &mut self.row_lane)?;
            join(&mut self.lane, &self.row_lane, (row, grid.across(row).0, base), &mut self.errors);
        }
        self.lane.errors_from = self.lane.marks.len();
        self.lane.marks.append(&mut self.errors);
        self.lane.overlaps = true;
        for row in 0..shown {
            let held = if row == last && shown < n { row..n } else { row..row + 1 };
            let head = super::row_head(&self.rows, &held, &mut self.head).then(|| self.lane.texts.push(&self.head));
            self.lane.rows.push(RowMark { across: grid.across(row), band: grid.band(row), rows: held, head });
        }
        Ok(())
    }

    /// Writes the rows from `from` on into a track of their own, the fold's, its ids after every row's.
    fn write_fold(&mut self, from: u16) -> Result<(), StoreError> {
        self.fold = None;
        self.ids.truncate(self.items.len());
        self.bins.truncate(self.bases.len());
        let mut items: Vec<HostItem> = row_items(&self.items, from..u16::MAX).to_vec();
        items.sort_by_key(|i| (i.start, i.end, i.id));
        let held = write(&self.clock, &[&items])?;
        self.ids.extend(items.iter().map(|i| i.id));
        self.bins.push(BinCache::default());
        self.fold = Some((from, held));
        Ok(())
    }

    /// The lane laid out last.
    pub fn lane(&self) -> &EventLane {
        &self.lane
    }

    /// The rows the lane lays out: the heads given, the packed rows walked, or none for one row.
    pub fn rows(&self) -> u16 {
        match &self.rows_kind {
            HostRows::Given(heads) => u16::try_from(heads.len()).unwrap_or(u16::MAX),
            HostRows::Packed if self.rows.ready() => self.rows.rows(),
            HostRows::One | HostRows::Packed => 0,
        }
    }

    /// The host's ids of the items at `ordinals`, the lane's: those of a mark, a label or a focus.
    pub fn ids(&self, ordinals: Range<u64>) -> &[u64] {
        let n = self.ids.len() as u64;
        let (a, b) = (ordinals.start.min(n), ordinals.end.min(n));
        let (Ok(a), Ok(b)) = (usize::try_from(a), usize::try_from(b)) else {
            return &[];
        };
        self.ids.get(a..b).unwrap_or_default()
    }

    /// What the pointer at `along` and `across` on the lane laid out last points at, as [EventLane::pointed] says.
    pub fn pointed(&self, (along, across): (f64, f64), pick_min_px: f64) -> Option<Focus> {
        self.lane.pointed((along, across), pick_min_px)
    }

    /// The host's ids the pointer at `along` and `across` points at: one item picked alone, or every item under the
    /// beam; empty off every mark.
    pub fn ids_at(&self, (along, across): (f64, f64), pick_min_px: f64) -> &[u64] {
        self.pointed((along, across), pick_min_px).map_or(&[], |f| self.ids(f.ordinals()))
    }
}

/// The items of `items`, sorted by row, in rows `rows`.
fn row_items(items: &[HostItem], rows: Range<u16>) -> &[HostItem] {
    let a = items.partition_point(|i| i.row < rows.start);
    let b = items.partition_point(|i| i.row < rows.end);
    items.get(a..b).unwrap_or_default()
}

/// An item's labels by its ordinal in a track whose ordinals start at `base` in `ids`.
fn looks<'a>(ids: &'a [u64], base: u64, look: &'a dyn Fn(u64, u32, &mut Texts)) -> impl Fn(u64, u32, &mut Texts) + 'a {
    move |o: u64, flags: u32, out: &mut Texts| {
        if let Some(&id) = usize::try_from(base + o).ok().and_then(|o| ids.get(o)) {
            look(id, flags, out);
        }
    }
}

/// Lists an item's labels by its ordinal and flags.
type Look<'a> = &'a dyn Fn(u64, u32, &mut Texts);

/// The input of a track's lane `across_px` thick with `look`, from the host's.
fn event_input<'a>(
    input: &HostLaneInput<'a>,
    clock: &'a Clock,
    (across_px, look): (f64, Look<'a>),
    rows: Option<LaneRows<'a>>,
) -> EventLaneInput<'a> {
    EventLaneInput {
        axis: input.axis,
        clock,
        map: None,
        orientation: input.orientation,
        across_px,
        flags: input.flags,
        glyph: input.glyph,
        scale: input.scale,
        labels: input.labels,
        width: input.width,
        line_px: input.line_px,
        look,
        shown_at: None,
        explain: false,
        rows,
    }
}

/// Joins `from`, a row's lane, into `lane` as row `row`, `offset` across from the lane's edge, its ordinals from `base`:
/// its normal marks and its labels in `lane`, its error marks in `errors`.
fn join(lane: &mut EventLane, from: &EventLane, (row, offset, base): (u16, f64, u64), errors: &mut Vec<super::Mark>) {
    let bins_at = lane.bins.len();
    lane.bins.extend_from_slice(&from.bins);
    lane.bin_items.extend_from_slice(&from.bin_items);
    let shift = |r: &Range<u64>| r.start + base..r.end + base;
    for (i, m) in from.marks.iter().enumerate() {
        let mut m = m.clone();
        m.ordinals = shift(&m.ordinals);
        m.band = (m.band.0 + offset, m.band.1 + offset);
        m.row = row;
        if let super::Glyph::Group(g) = &mut m.glyph {
            g.bins = g.bins.start + bins_at..g.bins.end + bins_at;
        }
        if i < from.errors_from { lane.marks.push(m) } else { errors.push(m) }
    }
    for l in &from.labels {
        let mut l = l.clone();
        l.text = lane.texts.push(from.texts.get(l.text));
        l.ordinals = shift(&l.ordinals);
        l.across0 += offset;
        l.across1 += offset;
        lane.labels.push(l);
    }
    lane.coarse
        .extend(from.coarse.iter().map(|c| super::CoarseMark { ordinals: shift(&c.ordinals), ..c.clone() }));
    lane.truncated_at = match (lane.truncated_at, from.truncated_at) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    lane.segments_read += from.segments_read;
    lane.errors_past += from.errors_past;
    lane.bins_pending |= from.bins_pending;
}

/// Writes each of `tracks`, its items in start order, into an events track of one run of a store of its own in
/// memory, on `clock`; a track of no items is left out.
fn write(clock: &Clock, tracks: &[&[HostItem]]) -> Result<Held, StoreError> {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(HOST_BYTES_MAX.max(MEMORY_BYTES_MIN)))?;
    let mut w = store.begin_run(&record(), RunOptions::deterministic())?;
    let number = w.add_clock(clock)?;
    let mut ids = Vec::with_capacity(tracks.len());
    for (k, items) in tracks.iter().enumerate() {
        if items.is_empty() {
            ids.push(None);
            continue;
        }
        let n = u32::try_from(k)
            .ok()
            .and_then(|k| k.checked_add(1))
            .ok_or_else(|| StoreError::Read("too many rows".into()))?;
        let def = def(number, n);
        let mut events = w.add_events_track(&def)?;
        for i in *items {
            events.push(i.start, i.end, i.flags, &[])?;
        }
        ids.push(Some(track_def_id(&def)));
    }
    let id = w.close(CloseAs::Closed)?.id;
    let run = store.read_run(id)?;
    Ok(Held { id, run, tracks: ids, _store: store })
}

/// The run's record: the host's items, written by eventfull itself.
fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "eventfull.host".into(),
            version: FullVersionOwned::new("eventfull_view".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// Track `number` of the host's items: spans with flags, no payload.
fn def(clock: u32, number: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::track_key(0x0e57, &[ww_tape::Segment::Name("host"), ww_tape::Segment::Index(number)]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: Vec::new(),
        items: ww_tape::ItemsOwned::RawBytes,
        label: "host".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}
