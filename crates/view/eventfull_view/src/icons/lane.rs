//! An icon lane's layout: where its icons sit along the axis, the value each shows and its inputs' values.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use eventfull_store::{NumberBufs, PieceSources, StoreError};
use eventfull_time::{Clock, ClockMap, Rounding, Tick, TickSpan};

use super::through::Along;
use super::{IconRenderer, IconSource, IconTrack, IconValue};
use crate::events::{EventLaneError, EventLayers, known_from, value_category};
use crate::lane_map::Unplaced;
use crate::series::{RangeRule, SeriesChains, SeriesLaneError, SeriesTrack, ValueScale, held_values, next_values};
use crate::{AxisMove, LaneMap, Text, Texts, TimeAxis};

/// The smallest side of an icon, in points, however thin the lane.
pub const ICON_MIN_PX: f64 = 10.0;
/// The largest side of an icon, in points, however thick the lane.
pub const ICON_MAX_PX: f64 = 64.0;
/// The room between two icons along the axis, in points; and between an icon and the lane's edges across it.
pub const ICON_GAP_PX: f64 = 4.0;
/// The most icons a lane lays out, whatever the window holds.
pub const ICONS_MAX: usize = 512;
/// The most room beside an event's icon, in points, however far the next icon lies (TL-203).
pub const ICON_ROOM_MAX_PX: f64 = 4.0 * ICON_MAX_PX;

/// What an icon lane is laid out from, besides its track's data.
#[derive(Debug, Clone, Copy)]
pub struct IconLaneInput<'a> {
    /// The view's axis.
    pub axis: &'a TimeAxis,
    /// The track's clock: the axis' clock, or the source of [Self::map].
    pub clock: &'a Clock,
    /// The map from the track's clock to the axis' clock, when they differ: a route of the store's clock graph. A lane needs a
    /// two-way map, as an event lane does; where it puts no tick of the track, no icon is drawn.
    pub map: Option<LaneMap<'a>>,
    /// The lane's thickness across the axis, in points: an icon's side, within [ICON_MIN_PX] and [ICON_MAX_PX].
    pub across_px: f64,
    /// The cursor, on the axis' clock: the icon nearest it shows the value there, highlighted.
    pub cursor: Option<Tick>,
    /// Where the run ends on the track's clock, a live run's newest tick: the last sample or state holds up to it.
    /// None holds a series' last sample one period and a state to the window's end.
    pub end: Option<Tick>,
    /// The icon at the cursor shows the way between two samples there ([IconValue::next]), as the lane's readout does where
    /// it is set to interpolate ([CursorReadout](crate::series::CursorReadout)). Else, and everywhere else, the held one.
    pub smooth: bool,
    /// What the renderers know of the track: its label, names, unit and type. A series lane fills in its source and,
    /// where none is given, its range.
    pub track: &'a IconTrack,
}

/// Reads the numbers of an item's fields: the index of its layer, its payload, and the list to add them to.
pub type FieldNumbers<'a> = dyn Fn(usize, &[u8], &mut Vec<f64>) + 'a;

/// An events track's decoder, for the label and colour of each state or event an icon shows.
#[derive(Clone, Copy)]
pub struct IconStates<'a> {
    /// Lists an item's labels, longest first, from its ordinal and flags into the texts given.
    pub look: &'a dyn Fn(u64, u32, &mut Texts),
    /// The decoder's colour category of an item by its ordinal; none colours a state by its bytes.
    pub category: &'a dyn Fn(u64) -> Option<u8>,
    /// Adds the numbers of the fields the renderer reads ([IconRenderer::fields]) in an item, by the index of its layer and
    /// its payload, to the list given.
    pub numbers: &'a FieldNumbers<'a>,
    /// Where a state track's state is unknown, on its clock, in order and apart: its gaps, where an icon shows none.
    pub unknown: &'a [TickSpan],
}

/// What an icon read of a track: where, and its value in the lane's buffers.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Read {
    at: Tick,
    held: Tick,
    values: Range<usize>,
    /// The next sample's values and how far the tick is towards it.
    next: Option<(Range<usize>, f64)>,
    label: Option<Text>,
    category: Option<u8>,
    payload: Range<usize>,
}

/// One icon of a lane: a sample of its track at a multiple of the lane's step on the axis' clock, or an item of an events track at its
/// start (TL-203).
#[derive(Debug, Clone, PartialEq)]
pub struct Icon {
    /// The tick of its track it samples: a multiple of the lane's step, through a map the last tick that lands at or before one;
    /// an event's start.
    pub tick: Tick,
    /// Where its centre lies along the axis, points: at its tick, past the window's ends for an icon cut by one.
    pub along: f64,
    /// Whether it is the icon nearest the cursor: it shows the value at the cursor, highlighted. On an events lane,
    /// the icon whose square or item holds the cursor; it shows its own item.
    pub at_cursor: bool,
    /// The items of an events lane it stands for besides its own: those starting too close after it for an icon of
    /// their own (TL-203). 0 on a series or a state lane.
    pub folded: u64,
    /// The items it stands for, in the lane's numbering: an event and those of [Self::folded], or the state in force at
    /// its tick and those that start before the next icon. Empty on a series.
    pub ordinals: Range<u64>,
    /// The room after its square along the axis, in points, up to the gap before the next icon, at most
    /// [ICON_ROOM_MAX_PX]: where a text beside an event's icon goes (TL-203). 0 on a series or a state lane.
    pub room_px: f64,
    /// Its place in the lane, for its inputs' reads.
    n: usize,
    /// The first tick of its track the next sampled icon may hold, none where the track has none after it.
    until: Option<Tick>,
    read: Option<Read>,
}

/// An icon lane laid out (TL-162): its icons in time order, the value each shows and the renderer that draws them.
/// Keep it between frames: a layout into the same lane reuses its room.
#[derive(Default)]
pub struct IconLane {
    /// The icons, in time order.
    pub icons: Vec<Icon>,
    /// The ticks of the axis' clock between two icons: 1, 2 or 5 times a power of ten.
    pub step: i64,
    /// An icon's side, in points.
    pub side_px: f64,
    /// What the renderer knows of the track.
    pub track: IconTrack,
    /// What draws the icons: the host's or a default, set by whoever lays the lane out; none draws none.
    pub renderer: Option<Arc<dyn IconRenderer>>,
    /// A series the icons read has a value range of the samples read so far alone ([SeriesTrack::is_range_whole]).
    pub range_unread: bool,
    /// Why no sample of [Self::range_unread] is read before bytes of another PC come: set by whoever reads the range on.
    pub range_waits: Option<eventfull_store::Missed>,
    /// What the renderer tells of the value at the cursor, else of the first icon it tells something of
    /// ([IconRenderer::note]); filled by [Self::take_note].
    pub note: Option<String>,
    /// Lays out one icon alone, at this tick, as the icon at the cursor: how a card reads what the lane holds there (TL-390).
    /// An events lane's is the last item that starts at or before it. Kept from layout to layout.
    pub only: Option<Tick>,
    values: Vec<f64>,
    payloads: Vec<u8>,
    texts: Texts,
    labels: Texts,
    /// Each icon's read of each input, icon by icon: [IconTrack::inputs] reads an icon.
    input_reads: Vec<Option<Read>>,
    scratch: Vec<f64>,
    raw: NumberBufs,
}

/// The values of an icon's inputs ([IconRenderer::inputs](super::IconRenderer::inputs)), at its tick.
#[derive(Clone, Copy, Default)]
pub struct IconInputs<'a> {
    lane: Option<&'a IconLane>,
    reads: &'a [Option<Read>],
}

impl<'a> IconInputs<'a> {
    /// The inputs of an icon, read or not.
    pub fn len(&self) -> usize {
        self.reads.len()
    }

    /// Whether the icon has no inputs.
    pub fn is_empty(&self) -> bool {
        self.reads.is_empty()
    }

    /// The value of input `k` held at the icon's tick; none where its track was not found or has no data there.
    pub fn get(&self, k: usize) -> Option<IconValue<'a>> {
        let lane = self.lane?;
        let r = self.reads.get(k)?.as_ref()?;
        Some(lane.value_of(r, IconInputs::default()))
    }
}

impl fmt::Debug for IconInputs<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries((0..self.len()).map(|k| self.get(k))).finish()
    }
}

impl PartialEq for IconInputs<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && (0..self.len()).all(|k| self.get(k) == other.get(k))
    }
}

impl fmt::Debug for IconLane {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IconLane")
            .field("icons", &self.icons.len())
            .field("step", &self.step)
            .field("side_px", &self.side_px)
            .field("track", &self.track.label)
            .field("renderer", &self.renderer.as_ref().map(|r| r.name()))
            .finish_non_exhaustive()
    }
}

/// The ticks between two icons `spacing_px` points apart on `axis` of `clock`.
///
/// The least of 1, 2 or 5 times a power of ten that is at least that far; none where it passes i64, and on a clock that counts places.
pub fn step_ticks(axis: &TimeAxis, clock: &Clock, spacing_px: f64) -> Option<i64> {
    let (n, d) = clock.ticks_per_second()?.parts();
    #[expect(clippy::cast_precision_loss, reason = "a step's least length in ticks")]
    let needed = (spacing_px * axis.s_per_px() * n as f64 / d as f64).ceil().max(1.0);
    if !needed.is_finite() {
        return None;
    }
    let mut power: i64 = 1;
    loop {
        for m in [1, 2, 5] {
            let step = power.checked_mul(m)?;
            #[expect(clippy::cast_precision_loss, reason = "a step against its least length")]
            if step as f64 >= needed {
                return Some(step);
            }
        }
        power = power.checked_mul(10)?;
    }
}

impl IconLane {
    /// Moves the icons as `by` says, to be drawn on another axis than the one they were laid out on. None is at the
    /// cursor any more.
    pub fn move_along(&mut self, by: &AxisMove<'_>) {
        for i in &mut self.icons {
            by.point(&mut i.along);
            i.at_cursor = false;
            i.room_px *= by.scale().min(1.0);
        }
    }

    /// Asks the renderer what is wrong with the values shown: the cursor's first, then the others' in order.
    pub fn take_note(&mut self) {
        let Some(renderer) = self.renderer.clone() else { return };
        let told = |icon: &Icon| renderer.note(&self.track, &self.value(icon)?);
        let note = self.at_cursor().and_then(told).or_else(|| self.icons.iter().find_map(told));
        self.note = note;
    }

    /// The value `icon` shows, with its inputs'; none where its track has no data there.
    pub fn value(&self, icon: &Icon) -> Option<IconValue<'_>> {
        let r = icon.read.as_ref()?;
        let n = self.track.inputs.len();
        let reads = self.input_reads.get(icon.n * n..(icon.n + 1) * n).unwrap_or_default();
        Some(self.value_of(r, IconInputs { lane: Some(self), reads }))
    }

    /// The value read `r` holds.
    fn value_of<'a>(&'a self, r: &Read, inputs: IconInputs<'a>) -> IconValue<'a> {
        IconValue {
            tick: r.at,
            held: r.held,
            values: self.values.get(r.values.clone()).unwrap_or_default(),
            next: r.next.as_ref().and_then(|(at, share)| Some((self.values.get(at.clone())?, *share))),
            label: r.label.map(|t| self.texts.get(t)),
            category: r.category,
            payload: self.payloads.get(r.payload.clone()).unwrap_or_default(),
            inputs,
        }
    }

    /// The icon nearest the cursor, if one is laid out.
    pub fn at_cursor(&self) -> Option<&Icon> {
        self.icons.iter().find(|i| i.at_cursor)
    }

    /// Empties the lane for a layout over `input`'s window and sizes its icons.
    fn reset(&mut self, input: &IconLaneInput<'_>) {
        self.icons.clear();
        self.values.clear();
        self.payloads.clear();
        self.texts.clear();
        self.input_reads.clear();
        self.note = None;
        (self.range_unread, self.range_waits) = (false, None);
        self.track.clone_from(input.track);
        self.side_px = (input.across_px - 2.0 * ICON_GAP_PX).clamp(ICON_MIN_PX, ICON_MAX_PX);
    }

    /// Places the icons over `input`'s window, their values not read: answers the cursor on the track's clock.
    fn place(&mut self, input: &IconLaneInput<'_>) -> Result<Option<Tick>, Unplaced> {
        self.reset(input);
        if let Some(tick) = self.only {
            self.step = 1;
            self.icons.push(Icon {
                tick,
                along: 0.0,
                at_cursor: true,
                folded: 0,
                ordinals: 0..0,
                room_px: 0.0,
                n: 0,
                until: Some(Tick(tick.0.saturating_add(1))),
                read: None,
            });
            self.input_reads.resize(self.track.inputs.len(), None);
            return Ok(None);
        }
        let on = Along::new(input)?;
        // in a hole of the map the track has no value for the icon at the cursor to show
        let cursor = input.cursor.and_then(|c| on.at_or_before(c));
        let Some(step) = step_ticks(input.axis, on.clock, self.side_px + ICON_GAP_PX) else {
            return Ok(cursor);
        };
        self.step = step;
        let len = input.axis.len_px();
        let (Some(t0), Some(t1)) = (on.tick_at(0.0, Rounding::Floor), on.tick_at(len, Rounding::Ceil)) else {
            return Ok(cursor);
        };
        // an icon centred up to a step past either end shows in part
        let (k0, k1) = (t0.0.div_euclid(step), t1.0.div_euclid(step).saturating_add(1));
        let nearest = input.cursor.filter(|_| cursor.is_some());
        let nearest = nearest.map(|c| c.0.div_euclid(step) + i64::from(c.0.rem_euclid(step) * 2 >= step));
        for k in k0..=k1 {
            if self.icons.len() >= ICONS_MAX {
                break;
            }
            let Some(at) = k.checked_mul(step).map(Tick) else { break };
            let Some((tick, along)) = on.at_or_before(at).zip(on.of_axis(at)) else {
                continue;
            };
            let n = self.icons.len();
            self.icons.push(Icon {
                tick,
                along,
                at_cursor: nearest == Some(k),
                folded: 0,
                ordinals: 0..0,
                room_px: 0.0,
                n,
                until: on.at_or_after(Tick(at.0.saturating_add(step))),
                read: None,
            });
        }
        self.input_reads.resize(self.icons.len() * self.track.inputs.len(), None);
        Ok(cursor)
    }

    /// The tick icon `i` reads at: its own, or the cursor's for the icon at the cursor; an event's icon its own.
    fn read_at(&self, i: usize, cursor: Option<Tick>) -> Option<Tick> {
        let icon = self.icons.get(i)?;
        let own = self.track.source == IconSource::Events || self.only.is_some();
        Some(cursor.filter(|_| icon.at_cursor && !own).unwrap_or(icon.tick))
    }

    /// Lays the lane out over `input`'s window from series `track`, its samples read from `chains`: each icon holds
    /// the last sample at or before its tick, as a series lane's cursor does.
    ///
    /// # Errors
    ///
    /// The store failed a read, or the track's ticks don't place on the axis; the lane is left without values.
    pub fn layout_series<P: PieceSources, C: SeriesChains<P> + ?Sized>(
        &mut self,
        chains: &C,
        track: &SeriesTrack,
        input: &IconLaneInput<'_>,
    ) -> Result<(), SeriesLaneError> {
        let cursor = self.place(input)?;
        series_facts(&mut self.track, track);
        self.range_unread |= !track.is_range_whole();
        for i in 0..self.icons.len() {
            let Some(t) = self.read_at(i, cursor) else { continue };
            let mut read = self.read_series(chains, track, t, input.end)?;
            if input.smooth
                && let Some(read) = &mut read
                && self.icons.get(i).is_some_and(|icon| icon.at_cursor)
            {
                read.next = self.read_next(chains, track, t, input.end)?;
            }
            if let Some(icon) = self.icons.get_mut(i) {
                icon.read = read;
            }
        }
        Ok(())
    }

    /// Reads input `k` of the lane ([IconTrack::inputs]) from series `track`, read from `chains`, at each icon's tick,
    /// the cursor's at the cursor: each holds the last sample at or before it, up to `end`, the track's live edge. A track
    /// on another clock is read `through` the map from the lane's clock to its own, and `end` and its ticks are its own.
    /// Call it after the lane's own layout, which places the icons.
    ///
    /// # Errors
    ///
    /// The store failed a read; the input is left without values.
    pub fn read_input_series<P: PieceSources, C: SeriesChains<P> + ?Sized>(
        &mut self,
        k: usize,
        (chains, track): (&C, &SeriesTrack),
        (cursor, end, through): (Option<Tick>, Option<Tick>, Option<&ClockMap>),
    ) -> Result<(), SeriesLaneError> {
        let n = self.track.inputs.len();
        let Some(it) = self.track.inputs.get_mut(k) else { return Ok(()) };
        series_facts(it, track);
        self.range_unread |= !track.is_range_whole();
        for i in 0..self.icons.len() {
            let Some(t) = self.read_at(i, cursor).and_then(|t| onto(through, t)) else {
                continue;
            };
            let read = self.read_series(chains, track, t, end)?;
            if let Some(r) = self.input_reads.get_mut(i * n + k) {
                *r = read;
            }
        }
        Ok(())
    }

    /// The last sample of `track` at or before `t`, up to `end`, into the lane's buffers.
    fn read_series<P: PieceSources, C: SeriesChains<P> + ?Sized>(
        &mut self,
        chains: &C,
        track: &SeriesTrack,
        t: Tick,
        end: Option<Tick>,
    ) -> Result<Option<Read>, StoreError> {
        let held = held_values(chains, track, (t.0, end.map(|e| e.0)), (&mut self.scratch, &mut self.raw))?;
        let from = self.values.len();
        self.values.extend_from_slice(&self.scratch);
        Ok(held.map(|held| Read {
            at: t,
            held,
            values: from..self.values.len(),
            next: None,
            label: None,
            category: None,
            payload: 0..0,
        }))
    }

    /// The sample of `track` after the one held at `t`, where `t` lies between the two in one stretch, into the lane's
    /// buffers, and how far `t` is towards it.
    fn read_next<P: PieceSources, C: SeriesChains<P> + ?Sized>(
        &mut self,
        chains: &C,
        track: &SeriesTrack,
        t: Tick,
        end: Option<Tick>,
    ) -> Result<Option<(Range<usize>, f64)>, StoreError> {
        let share = next_values(chains, track, (t.0, end.map(|e| e.0)), (&mut self.scratch, &mut self.raw))?;
        let from = self.values.len();
        self.values.extend_from_slice(&self.scratch);
        Ok(share.map(|share| (from..self.values.len(), share)))
    }

    /// Lays the lane out over `input`'s window from the state events track over `layers`: each icon shows the state
    /// at its tick, from the state's start to the next state's within the stretch its run owns, the last up to the
    /// run's end; a gap between runs shows none, nor one of the track's own ([IconStates::unknown]). `states` gives each
    /// state's label, the shortest its decoder lists, and its colour category, else one from its bytes.
    ///
    /// # Errors
    ///
    /// The store failed a read, or the track's ticks don't place on the axis; the lane is left without values.
    pub fn layout_states(
        &mut self,
        layers: EventLayers<'_, '_>,
        input: &IconLaneInput<'_>,
        states: IconStates<'_>,
    ) -> Result<(), EventLaneError> {
        let cursor = self.place(input)?;
        self.track.source = IconSource::States;
        for i in 0..self.icons.len() {
            let Some(t) = self.read_at(i, cursor) else { continue };
            let read = self.read_state(layers, t, input.end, states)?;
            if let Some(icon) = self.icons.get_mut(i) {
                icon.read = read;
            }
        }
        // the state in force at each icon and those that start before the next one
        let Some(first) = layers.first_ordinal() else { return Ok(()) };
        let on = self.only.is_none().then(|| Along::new(input)).transpose()?;
        for icon in &mut self.icons {
            let held = layers.lower_bound(icon.tick.0.saturating_add(1))?.saturating_sub(1).max(first);
            let end = match on {
                Some(on) => on.stands_for(layers, held, (icon.tick, icon.until))?.end,
                None => layers.lower_bound(icon.tick.0.saturating_add(1))?.max(held),
            };
            icon.ordinals = held..end;
        }
        Ok(())
    }

    /// Reads input `k` of the lane ([IconTrack::inputs]) from the state events track over `layers` at each icon's
    /// tick, the cursor's at the cursor, up to `end`, the track's live edge, `through` as for [Self::read_input_series];
    /// `states` as [Self::layout_states] takes
    /// it. Call it after the lane's own layout, which places the icons.
    ///
    /// # Errors
    ///
    /// The store failed a read; the input is left without values.
    pub fn read_input_states(
        &mut self,
        k: usize,
        layers: EventLayers<'_, '_>,
        (cursor, end, through): (Option<Tick>, Option<Tick>, Option<&ClockMap>),
        states: IconStates<'_>,
    ) -> Result<(), StoreError> {
        let n = self.track.inputs.len();
        let Some(it) = self.track.inputs.get_mut(k) else { return Ok(()) };
        it.source = IconSource::States;
        for i in 0..self.icons.len() {
            let Some(t) = self.read_at(i, cursor).and_then(|t| onto(through, t)) else {
                continue;
            };
            let read = self.read_state(layers, t, end, states)?;
            if let Some(r) = self.input_reads.get_mut(i * n + k) {
                *r = read;
            }
        }
        Ok(())
    }

    /// The state over `layers` at `t`, up to `end` and within the stretch its run owns, into the lane's buffers.
    fn read_state(
        &mut self,
        layers: EventLayers<'_, '_>,
        t: Tick,
        end: Option<Tick>,
        states: IconStates<'_>,
    ) -> Result<Option<Read>, StoreError> {
        let Some(first) = layers.first_ordinal() else { return Ok(None) };
        let after = layers.lower_bound(t.0.saturating_add(1))?;
        let Some(o) = after.checked_sub(1).filter(|o| *o >= first) else {
            return Ok(None);
        };
        // a state holds only within the stretch its run owns, none in a gap between runs; that of a stretch reaching
        // the track's end up to `end`
        let past = match layers.held_to(o) {
            Some(h) => t.0 >= h,
            None => end.is_some_and(|end| t > end),
        };
        if past {
            return Ok(None);
        }
        let Some(times) = layers.times(o)? else { return Ok(None) };
        let Some(from) = known_from(states.unknown, times.start, t.0) else {
            return Ok(None);
        };
        self.read_item(layers, (o, times.flags), (t, Tick(from)), states).map(Some)
    }

    /// Item `o` of `layers`, of `flags`, read at `at` and held from `held`, into the lane's buffers: its shortest
    /// label, its payload and its colour category.
    fn read_item(
        &mut self,
        layers: EventLayers<'_, '_>,
        (o, flags): (u64, u32),
        (at, held): (Tick, Tick),
        states: IconStates<'_>,
    ) -> Result<Read, StoreError> {
        self.labels.clear();
        let start = self.labels.list_start();
        (states.look)(o, flags, &mut self.labels);
        let shortest = self.labels.list_texts(self.labels.list_since(start)).next_back();
        let label = shortest.map(|s| self.texts.push(self.labels.get(s)));
        let from = self.payloads.len();
        let numbers = self.values.len();
        layers.with_layer_payload(o, |layer, p| {
            self.payloads.extend_from_slice(p);
            (states.numbers)(layer, p, &mut self.values);
        })?;
        let payload = from..self.payloads.len();
        let category = (states.category)(o).or_else(|| self.payloads.get(payload.clone()).map(value_category));
        Ok(Read {
            at,
            held,
            values: numbers..self.values.len(),
            next: None,
            label,
            category,
            payload,
        })
    }

    /// Lays the lane out over `input`'s window from the events track of no states over `layers` (TL-203): an icon at
    /// each item's start, a span's or an instant's, in time order. An item starting within an icon's side and gap
    /// after the icon before it takes none of its own: that icon counts it ([Icon::folded]). Each icon has the room
    /// up to the next ([Icon::room_px]); the icon at the cursor is the nearest whose square holds the cursor, else
    /// the last whose item does. `states` gives each item's label, the shortest its decoder lists, and its colour
    /// category, else one from its bytes.
    ///
    /// Reads one item per icon, at most [ICONS_MAX], however many the window holds.
    ///
    /// # Errors
    ///
    /// The store failed a read, and the lane is left with the icons read before it; or the track's ticks don't place on the
    /// axis.
    pub fn layout_events(
        &mut self,
        layers: EventLayers<'_, '_>,
        input: &IconLaneInput<'_>,
        states: IconStates<'_>,
    ) -> Result<(), EventLaneError> {
        self.reset(input);
        self.track.source = IconSource::Events;
        self.step = 0;
        if let Some(tick) = self.only {
            return Ok(self.only_event(layers, (tick, input.end), states)?);
        }
        let on = Along::new(input)?;
        let (half, pitch) = (self.side_px / 2.0, self.side_px + ICON_GAP_PX);
        // an icon centred up to half its side past either end shows in part
        let ends = (on.tick_at(-half, Rounding::Ceil), on.tick_at(input.axis.len_px() + half, Rounding::Floor));
        let (Some(from), Some(last)) = ends else { return Ok(()) };
        // the whole track lies before the window
        let Some(from) = on.at_or_after(from) else { return Ok(()) };
        let past = last.0.checked_add(1).and_then(|t| on.at_or_after(Tick(t)));
        let cursor = input.cursor.and_then(|c| on.at_or_before(c));
        let end = layers.end_ordinal();
        let mut o = layers.lower_bound(from.0)?;
        let mut cursor_held = None;
        while o < end && self.icons.len() < ICONS_MAX {
            let Some(times) = layers.times(o)? else { break };
            let tick = Tick(times.start);
            if past.is_some_and(|past| tick >= past) {
                break;
            }
            let Some(along) = on.of_track(tick) else {
                // the map puts the item nowhere, nor those up to its next segment
                let Some((_, to)) = on.hole(tick, Tick(i64::MAX)) else { break };
                o = layers.lower_bound(to.0)?.max(o + 1);
                continue;
            };
            let until = on.tick_at(along + pitch, Rounding::Ceil).and_then(|t| on.at_or_after(t));
            let stands = on.stands_for(layers, o + 1, (tick, until))?;
            let read = self.read_item(layers, (o, times.flags), (tick, tick), states)?;
            let n = self.icons.len();
            if cursor.is_some_and(|c| times.start <= c.0 && c.0 <= times.end) {
                cursor_held = Some(n);
            }
            self.icons.push(Icon {
                tick,
                along,
                at_cursor: false,
                folded: stands.count,
                ordinals: o..stands.end,
                room_px: 0.0,
                n,
                until,
                read: Some(read),
            });
            o = stands.next;
        }
        let alongs: Vec<f64> = self.icons.iter().map(|i| i.along).skip(1).collect();
        for (icon, next) in self.icons.iter_mut().zip(alongs.into_iter().map(Some).chain([None])) {
            let room = next.map_or(ICON_ROOM_MAX_PX, |next| next - icon.along - pitch);
            icon.room_px = room.clamp(0.0, ICON_ROOM_MAX_PX);
        }
        let cursor_along = input.cursor.and_then(|c| on.of_axis(c));
        let in_square = cursor_along.and_then(|c| {
            let near = self.icons.iter().filter(|i| (i.along - c).abs() <= half);
            near.min_by(|a, b| (a.along - c).abs().total_cmp(&(b.along - c).abs())).map(|i| i.n)
        });
        if let Some(icon) = in_square.or(cursor_held).and_then(|n| self.icons.get_mut(n)) {
            icon.at_cursor = true;
        }
        self.input_reads.resize(self.icons.len() * self.track.inputs.len(), None);
        Ok(())
    }

    /// The icon of [Self::only] at `tick`: the last item over `layers` that starts at or before it, within the stretch its run
    /// owns and up to `end`. An instant holds until the next item, as a person reads the lane.
    fn only_event(
        &mut self,
        layers: EventLayers<'_, '_>,
        (tick, end): (Tick, Option<Tick>),
        states: IconStates<'_>,
    ) -> Result<(), StoreError> {
        let Some(first) = layers.first_ordinal() else { return Ok(()) };
        let after = layers.lower_bound(tick.0.saturating_add(1))?;
        let Some(o) = after.checked_sub(1).filter(|o| *o >= first) else {
            return Ok(());
        };
        let past = layers.held_to(o).is_some_and(|h| tick.0 >= h) || end.is_some_and(|end| tick > end);
        let Some(times) = layers.times(o)?.filter(|_| !past) else {
            return Ok(());
        };
        let start = Tick(times.start);
        let read = self.read_item(layers, (o, times.flags), (start, start), states)?;
        self.icons.push(Icon {
            tick: start,
            along: 0.0,
            at_cursor: true,
            folded: 0,
            ordinals: o..after,
            room_px: 0.0,
            n: 0,
            until: None,
            read: Some(read),
        });
        self.input_reads.resize(self.track.inputs.len(), None);
        Ok(())
    }

    /// Reads input `k` of the lane ([IconTrack::inputs]) from the events track of no states over `layers` at each
    /// icon's tick (TL-203): the item starting last at or before it that still holds there, a span up to its end,
    /// an instant at its own tick, within the stretch its run owns and up to `end`, the track's live edge, `through` as
    /// for [Self::read_input_series]; `states`
    /// as [Self::layout_events] takes it. Call it after the lane's own layout, which places the icons.
    ///
    /// # Errors
    ///
    /// The store failed a read; the input is left without values.
    pub fn read_input_events(
        &mut self,
        k: usize,
        layers: EventLayers<'_, '_>,
        (cursor, end, through): (Option<Tick>, Option<Tick>, Option<&ClockMap>),
        states: IconStates<'_>,
    ) -> Result<(), StoreError> {
        let n = self.track.inputs.len();
        let Some(it) = self.track.inputs.get_mut(k) else { return Ok(()) };
        it.source = IconSource::Events;
        for i in 0..self.icons.len() {
            let Some(t) = self.read_at(i, cursor).and_then(|t| onto(through, t)) else {
                continue;
            };
            let read = self.read_event(layers, t, end, states)?;
            if let Some(r) = self.input_reads.get_mut(i * n + k) {
                *r = read;
            }
        }
        Ok(())
    }

    /// The item over `layers` that holds at `t`, up to `end` and within the stretch its run owns, into the lane's
    /// buffers.
    fn read_event(
        &mut self,
        layers: EventLayers<'_, '_>,
        t: Tick,
        end: Option<Tick>,
        states: IconStates<'_>,
    ) -> Result<Option<Read>, StoreError> {
        let Some(first) = layers.first_ordinal() else { return Ok(None) };
        let after = layers.lower_bound(t.0.saturating_add(1))?;
        let Some(o) = after.checked_sub(1).filter(|o| *o >= first) else {
            return Ok(None);
        };
        let past = layers.held_to(o).is_some_and(|h| t.0 >= h) || end.is_some_and(|end| t > end);
        let Some(times) = layers.times(o)?.filter(|i| !past && (t.0 == i.start || t.0 < i.end)) else {
            return Ok(None);
        };
        self.read_item(layers, (o, times.flags), (t, Tick(times.start)), states).map(Some)
    }
}

/// Tick `t` of the lane's clock on an input's: the input's last tick not after it.
fn onto(through: Option<&ClockMap>, t: Tick) -> Option<Tick> {
    through.map_or(Some(t), |map| map.segment_at(t)?.map(t, Rounding::Floor))
}

/// Fills in what `it` takes from series `track`: its element and values per sample, and its range where none is
/// declared: the range it wraps in, else its x and y channels' extent for a point or a pose, so a heading channel
/// never widens the box, else the track's axis.
fn series_facts(it: &mut IconTrack, track: &SeriesTrack) {
    it.source = IconSource::Series { element: track.element(), channels: track.channels() };
    if it.range.is_some() {
        return;
    }
    it.range = Some(if let Some(w) = it.wrap {
        (w.lo(), w.hi())
    } else if let RangeRule::Bounds(b) = track.rule() {
        (b.lo(), b.hi())
    } else if let Some(xy) = it.xy().and_then(|xy| track.value_range(&xy)) {
        xy
    } else {
        let r = track.axis(ValueScale::Linear).range;
        (r.lo.value(), r.hi.value())
    });
}
