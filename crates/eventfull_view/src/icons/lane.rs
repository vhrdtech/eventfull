//! An icon lane's layout: where its icons sit along the axis and the value each shows.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use eventfull_store::{PieceSources, StoreError};
use eventfull_time::{Clock, Rounding, Tick};

use super::{IconRenderer, IconSource, IconTrack, IconValue};
use crate::events::{EventLayers, value_category};
use crate::frames::along_of;
use crate::series::read::RawBufs;
use crate::series::{SeriesChains, SeriesLaneError, SeriesTrack, ValueScale, held_values};
use crate::{Text, Texts, TimeAxis};

/// The smallest side of an icon, in points, however thin the lane.
pub const ICON_MIN_PX: f64 = 10.0;
/// The largest side of an icon, in points, however thick the lane.
pub const ICON_MAX_PX: f64 = 64.0;
/// The room between two icons along the axis, in points; and between an icon and the lane's edges across it.
pub const ICON_GAP_PX: f64 = 4.0;
/// The most icons a lane lays out, whatever the window holds.
pub const ICONS_MAX: usize = 512;

/// What an icon lane is laid out from, besides its track's data.
#[derive(Debug, Clone, Copy)]
pub struct IconLaneInput<'a> {
    /// The view's axis.
    pub axis: &'a TimeAxis,
    /// The track's clock, the axis' clock.
    pub clock: &'a Clock,
    /// The lane's thickness across the axis, in points: an icon's side, within [ICON_MIN_PX] and [ICON_MAX_PX].
    pub across_px: f64,
    /// The cursor: the icon nearest it shows the value there, highlighted.
    pub cursor: Option<Tick>,
    /// Where the run ends on the track's clock, a live run's newest tick: the last sample or state holds up to it.
    /// None holds a series' last sample one period and a state to the window's end.
    pub end: Option<Tick>,
    /// What the renderers know of the track: its label, names, unit and type. A series lane fills in its source and,
    /// where none is given, its range.
    pub track: &'a IconTrack,
}

/// A state track's decoder, for the label and colour of each state an icon shows.
#[derive(Clone, Copy)]
pub struct IconStates<'a> {
    /// Lists an item's labels, longest first, from its ordinal and flags into the texts given.
    pub look: &'a dyn Fn(u64, u32, &mut Texts),
    /// The decoder's colour category of an item by its ordinal; none colours a state by its bytes.
    pub category: &'a dyn Fn(u64) -> Option<u8>,
}

/// What an icon read: where, and its value in the lane's buffers.
#[derive(Debug, Clone, PartialEq)]
struct Read {
    at: Tick,
    held: Tick,
    values: Range<usize>,
    label: Option<Text>,
    category: Option<u8>,
    payload: Range<usize>,
}

/// One icon of a lane: a sample of its track at a multiple of the lane's step.
#[derive(Debug, Clone, PartialEq)]
pub struct Icon {
    /// The tick it samples, a multiple of the lane's step.
    pub tick: Tick,
    /// Where its centre lies along the axis, points: at its tick, past the window's ends for an icon cut by one.
    pub along: f64,
    /// Whether it is the icon nearest the cursor: it shows the value at the cursor, highlighted.
    pub at_cursor: bool,
    read: Option<Read>,
}

/// An icon lane laid out (TL-162): its icons in time order, the value each shows and the renderer that draws them.
/// Keep it between frames: a layout into the same lane reuses its room.
#[derive(Default)]
pub struct IconLane {
    /// The icons, in time order.
    pub icons: Vec<Icon>,
    /// The ticks between two icons: 1, 2 or 5 times a power of ten.
    pub step: i64,
    /// An icon's side, in points.
    pub side_px: f64,
    /// What the renderer knows of the track.
    pub track: IconTrack,
    /// What draws the icons: the host's or a default, set by whoever lays the lane out; none draws none.
    pub renderer: Option<Arc<dyn IconRenderer>>,
    values: Vec<f64>,
    payloads: Vec<u8>,
    texts: Texts,
    labels: Texts,
    scratch: Vec<f64>,
    raw: RawBufs,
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

/// The ticks between two icons `spacing_px` points apart on `axis` of `clock`: the least of 1, 2 or 5 times a power
/// of ten that is at least that far; none where it passes i64.
pub fn step_ticks(axis: &TimeAxis, clock: &Clock, spacing_px: f64) -> Option<i64> {
    let (n, d) = clock.ticks_per_second().parts();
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
    /// The value `icon` shows; none where its track has no data there.
    pub fn value(&self, icon: &Icon) -> Option<IconValue<'_>> {
        let r = icon.read.as_ref()?;
        Some(IconValue {
            tick: r.at,
            held: r.held,
            values: self.values.get(r.values.clone()).unwrap_or_default(),
            label: r.label.map(|t| self.texts.get(t)),
            category: r.category,
            payload: self.payloads.get(r.payload.clone()).unwrap_or_default(),
        })
    }

    /// The icon nearest the cursor, if one is laid out.
    pub fn at_cursor(&self) -> Option<&Icon> {
        self.icons.iter().find(|i| i.at_cursor)
    }

    /// Places the icons over `input`'s window, their values not read: answers whether any is placed.
    fn place(&mut self, input: &IconLaneInput<'_>) -> bool {
        self.icons.clear();
        self.values.clear();
        self.payloads.clear();
        self.texts.clear();
        self.track.clone_from(input.track);
        self.side_px = (input.across_px - 2.0 * ICON_GAP_PX).clamp(ICON_MIN_PX, ICON_MAX_PX);
        let (axis, clock) = (input.axis, input.clock);
        let Some(step) = step_ticks(axis, clock, self.side_px + ICON_GAP_PX) else {
            return false;
        };
        self.step = step;
        let anchor = axis.anchor();
        let (Some(t0), Some(t1)) = (
            anchor.tick_at(clock, axis.start_s(), Rounding::Floor),
            anchor.tick_at(clock, axis.end_s(), Rounding::Ceil),
        ) else {
            return false;
        };
        // an icon centred up to a step past either end shows in part
        let (k0, k1) = (t0.0.div_euclid(step), t1.0.div_euclid(step).saturating_add(1));
        let nearest = input.cursor.map(|c| c.0.div_euclid(step) + i64::from(c.0.rem_euclid(step) * 2 >= step));
        for k in k0..=k1 {
            if self.icons.len() >= ICONS_MAX {
                break;
            }
            let Some(tick) = k.checked_mul(step).map(Tick) else { break };
            let Some(along) = axis.seconds_of(clock, tick).map(|s| along_of(axis, s)) else {
                continue;
            };
            self.icons.push(Icon { tick, along, at_cursor: nearest == Some(k), read: None });
        }
        !self.icons.is_empty()
    }

    /// The tick icon `i` reads at: its own, or the cursor's for the icon at the cursor.
    fn read_at(&self, i: usize, cursor: Option<Tick>) -> Option<Tick> {
        let icon = self.icons.get(i)?;
        Some(cursor.filter(|_| icon.at_cursor).unwrap_or(icon.tick))
    }

    /// Lays the lane out over `input`'s window from series `track`, its samples read from `chains`: each icon holds
    /// the last sample at or before its tick, as a series lane's cursor does.
    ///
    /// # Errors
    ///
    /// The store failed a read; the lane is left without values.
    pub fn layout_series<P: PieceSources, C: SeriesChains<P> + ?Sized>(
        &mut self,
        chains: &C,
        track: &SeriesTrack,
        input: &IconLaneInput<'_>,
    ) -> Result<(), SeriesLaneError> {
        let placed = self.place(input);
        self.track.source = IconSource::Series { element: track.element(), channels: track.channels() };
        if self.track.range.is_none() {
            self.track.range = Some(if let Some(w) = self.track.wrap {
                (w.lo(), w.hi())
            } else {
                let r = track.axis(ValueScale::Linear).range;
                (r.lo.value(), r.hi.value())
            });
        }
        if !placed {
            return Ok(());
        }
        let end = input.end.map(|t| t.0);
        for i in 0..self.icons.len() {
            let Some(t) = self.read_at(i, input.cursor) else { continue };
            let held = held_values(chains, track, (t.0, end), (&mut self.scratch, &mut self.raw))?;
            let from = self.values.len();
            self.values.extend_from_slice(&self.scratch);
            let read = held.map(|held| Read {
                at: t,
                held,
                values: from..self.values.len(),
                label: None,
                category: None,
                payload: 0..0,
            });
            if let Some(icon) = self.icons.get_mut(i) {
                icon.read = read;
            }
        }
        Ok(())
    }

    /// Lays the lane out over `input`'s window from the state events track over `layers`: each icon shows the state
    /// at its tick, from the state's start to the next state's, the last up to the run's end. `states` gives each
    /// state's label, the shortest its decoder lists, and its colour category, else one from its bytes.
    ///
    /// # Errors
    ///
    /// The store failed a read; the lane is left without values.
    pub fn layout_states(
        &mut self,
        layers: EventLayers<'_, '_>,
        input: &IconLaneInput<'_>,
        states: IconStates<'_>,
    ) -> Result<(), StoreError> {
        let placed = self.place(input);
        self.track.source = IconSource::States;
        let Some(first) = layers.first_ordinal().filter(|_| placed) else {
            return Ok(());
        };
        for i in 0..self.icons.len() {
            let Some(t) = self.read_at(i, input.cursor) else { continue };
            if input.end.is_some_and(|end| t > end) {
                continue;
            }
            let after = layers.lower_bound(t.0.saturating_add(1))?;
            let Some(o) = after.checked_sub(1).filter(|o| *o >= first) else {
                continue;
            };
            let Some(times) = layers.times(o)? else { continue };
            self.labels.clear();
            let start = self.labels.list_start();
            (states.look)(o, times.flags, &mut self.labels);
            let shortest = self.labels.list_texts(self.labels.list_since(start)).next_back();
            let label = shortest.map(|s| self.texts.push(self.labels.get(s)));
            let from = self.payloads.len();
            layers.with_payload(o, |p| self.payloads.extend_from_slice(p))?;
            let payload = from..self.payloads.len();
            let category = (states.category)(o).or_else(|| self.payloads.get(payload.clone()).map(value_category));
            if let Some(icon) = self.icons.get_mut(i) {
                icon.read = Some(Read {
                    at: t,
                    held: Tick(times.start),
                    values: 0..0,
                    label,
                    category,
                    payload,
                });
            }
        }
        Ok(())
    }
}
