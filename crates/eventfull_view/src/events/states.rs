//! A state track's lane (TL-46): each state as a band from its start to the next state's, coloured by its value.
//!
//! An item of a state track is the track's state from its start on ([eventfull_store::ChainReader::state_at]). The
//! lane draws the state in force at the window's start, then each state that follows, as a mark with
//! [Glyph::State]. A state holds only within the stretch of ticks its run owns ([EventLayers::held_to]): a band ends
//! at the next state or at its stretch's end, whichever comes first, so a gap between two runs shows nothing. The
//! last state of a stretch reaching the track's end runs to the run's end ([StateLaneInput::end]). Of items with one
//! start, the last written is in force. Neighbouring states of equal value merge into one band where they touch. A
//! band's colour category comes from the decoder, else from its value's bytes, so a value keeps its colour wherever
//! it shows. A label goes inside its band where it fits.
//!
//! What a frame reads follows the pixels, never the track's length: where several states start within one point, the
//! lane draws one mixed mark for them and goes on at the first state starting in a later point, found by a binary
//! search. Points lie on a grid of ticks from tick 0, so a pan never changes what is mixed. Past
//! [STATE_STEPS_PER_PX_MAX] steps a point, the lane says where it stopped ([EventLane::truncated_at]).

use eventfull_store::StoreError;
use eventfull_time::{Clock, FloatSecs, Rounding, Tick};

use super::layers::EventLayers;
use super::{EDGE_PAD_PX, EventLane, EventLaneError, Glyph, Label, LabelKind, Mark, Severity};
use crate::axis::TimeAxis;
use crate::texts::Texts;

/// The most steps a state lane takes per point of its length: a step is a band or a mixed mark.
pub const STATE_STEPS_PER_PX_MAX: f64 = 4.0;
/// A band gets a label only with this much room inside it, in points.
pub const STATE_LABEL_MIN_PX: f64 = 12.0;

/// What a state lane is laid out from, besides the track's reads.
pub struct StateLaneInput<'a> {
    /// The view's axis.
    pub axis: &'a TimeAxis,
    /// The track's clock, the axis' clock.
    pub clock: &'a Clock,
    /// The lane's thickness across the axis, in points.
    pub across_px: f64,
    /// Whether to lay out labels.
    pub labels: bool,
    /// A label's width in points, in the label font.
    pub width: &'a dyn Fn(&str) -> f64,
    /// A label line's height in points.
    pub line_px: f64,
    /// The decoder: lists an item's labels from its ordinal and flags in the texts given, longest first. Asked for the
    /// state of each band with room for a label.
    pub look: &'a dyn Fn(u64, u32, &mut Texts),
    /// The decoder's colour category of an item by its ordinal; None colours a state by its value's bytes.
    pub category: &'a dyn Fn(u64) -> Option<u8>,
    /// Where the last state of a stretch reaching the track's end ends: the run's end, a live run's newest tick. None
    /// runs it to the window's end. A stretch with an end of its own ends its last state there.
    pub end: Option<Tick>,
}

/// The colour category of a value with no category of its own: its bytes hashed (FNV-1a), the same in every frame.
pub fn value_category(payload: &[u8]) -> u8 {
    let h = payload.iter().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(*b)).wrapping_mul(0x0100_0193));
    let [a, b, c, d] = h.to_le_bytes();
    a ^ b ^ c ^ d
}

/// Lays out the lane of the state events track over `layers` into `lane`, its room kept: a warm frame allocates
/// nothing once its lists have grown. On an error the lane is left empty.
///
/// # Errors
///
/// The track's clock is not the axis' clock, or the store failed a read.
pub fn layout_states_into(layers: EventLayers<'_, '_>, input: &StateLaneInput<'_>, lane: &mut EventLane) -> Result<(), EventLaneError> {
    lane.clear(input.across_px);
    let axis = input.axis;
    let aff = axis.anchor().same_clock(input.clock).ok_or(EventLaneError::OtherClock)?;
    let anchor = axis.anchor();
    let (Some(lo), Some(hi)) = (
        anchor.tick_at(input.clock, axis.start(), Rounding::Floor),
        anchor.tick_at(input.clock, axis.end(), Rounding::Ceil),
    ) else {
        return Ok(());
    };
    let len = axis.len_px();
    let (start_s, end_s, s_per_px) = (axis.start().get(), axis.end().get(), axis.s_per_px());
    let beyond = |s: f64| {
        if s < start_s {
            (s - start_s) / s_per_px
        } else if s > end_s {
            len + (s - end_s) / s_per_px
        } else {
            axis.along_clamped(FloatSecs::of(s))
        }
    };
    let along = |t: i64| beyond(aff.x(Tick(t)));
    let walk = Walk {
        layers,
        tpp: s_per_px / aff.per_tick,
        hi: hi.0,
        end: input.end.map_or(hi.0, |t| t.0),
        steps_max: steps_max(len),
    };
    let stopped = walk.bands(lo.0, input, (&along, len), lane)?;
    lane.truncated_at = stopped.map(|t| along(t).clamp(0.0, len));
    lane.marks.retain(|m| m.reach.1 >= 0.0 && m.reach.0 <= len);
    lane.errors_from = lane.marks.len();
    if input.labels {
        labels(input, len, lane);
    }
    lane.dropped = crate::dropped::mark(layers.dropped(), axis, &aff);
    Ok(())
}

/// The most steps a lane `len_px` long takes.
fn steps_max(len_px: f64) -> usize {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a bound from a drawn length")]
    let n = (len_px.max(1.0) * STATE_STEPS_PER_PX_MAX).ceil() as usize + 2;
    n
}

/// One frame's walk over a state track.
struct Walk<'a, 'r> {
    layers: EventLayers<'a, 'r>,
    /// The ticks of a point.
    tpp: f64,
    /// The window's last tick.
    hi: i64,
    /// Where the last state ends.
    end: i64,
    steps_max: usize,
}

impl Walk<'_, '_> {
    /// The point of tick `t` on the grid from tick 0.
    fn point(&self, t: i64) -> f64 {
        #[expect(clippy::cast_precision_loss, reason = "a tick against a drawn scale")]
        let p = (t as f64 / self.tpp).floor();
        p
    }

    /// The first tick of the point after the one of `t`, past `t`.
    fn next_point(&self, t: i64) -> i64 {
        #[expect(clippy::cast_possible_truncation, reason = "a tick from a drawn scale, saturated")]
        let at = ((self.point(t) + 1.0) * self.tpp).ceil() as i64;
        at.max(t.saturating_add(1))
    }

    /// The start of the item at the lane's ordinal `o`.
    fn start(&self, o: u64) -> Result<Option<i64>, StoreError> {
        self.layers.start(o)
    }

    /// Adds the bands from the state in force at tick `lo` to the first state past the window to `lane`'s marks; the
    /// tick where the step bound stopped it, if it did.
    fn bands(
        &self,
        lo: i64,
        input: &StateLaneInput<'_>,
        (along, len): (&dyn Fn(i64) -> f64, f64),
        lane: &mut EventLane,
    ) -> Result<Option<i64>, StoreError> {
        let Some(first) = self.layers.first_ordinal() else {
            return Ok(None);
        };
        let end_o = self.layers.end_ordinal();
        let o_lo = self.layers.lower_bound(lo)?;
        let mut o = if o_lo > first { o_lo - 1 } else { o_lo };
        // the value of the band drawn last, while the next may merge into it
        let value = &mut lane.scratch.state_value;
        let mut merging = false;
        let mut steps = 0;
        while o < end_o {
            let Some(s) = self.start(o)? else { break };
            if s > self.hi {
                break;
            }
            if steps >= self.steps_max {
                return Ok(Some(s));
            }
            steps += 1;
            // of the items starting at `s`, the last written is in force
            let past = self.layers.lower_bound(s.saturating_add(1))?.max(o + 1);
            let next = if past < end_o { self.start(past)? } else { None };
            if let Some(n) = next
                && self.point(n) == self.point(s)
            {
                // several states start within this point: one mark for them, on to the last of them
                let later = self.layers.lower_bound(self.next_point(s))?.max(past + 1);
                let last = later - 1;
                let to = self.start(last)?.unwrap_or(s);
                lane.marks.push(state_mark((s, to), (o..last, None, true), (along, lane.band), len));
                merging = false;
                o = last;
                continue;
            }
            let in_force = past - 1;
            // a state holds to the next state, within the stretch its run owns; the last of a stretch reaching the
            // track's end to the run's end
            let held = self.layers.held_to(in_force);
            let reach = next.unwrap_or(held.unwrap_or(self.end));
            let to = held.map_or(reach, |h| reach.min(h)).max(s);
            let same = self
                .layers
                .with_payload(in_force, |p| {
                    let same = merging && value.as_slice() == p;
                    if !same {
                        value.clear();
                        value.extend_from_slice(p);
                    }
                    same
                })?
                .unwrap_or(false);
            if let Some(m) = lane.marks.last_mut().filter(|_| same) {
                m.ordinals.end = past;
                m.count = past - m.ordinals.start;
                m.end = Tick(to);
                m.reach.1 = along(to);
                m.along1 = m.reach.1.clamp(0.0, len);
            } else {
                let category = (input.category)(in_force).or_else(|| Some(value_category(value)));
                lane.marks.push(state_mark((s, to), (o..past, category, false), (along, lane.band), len));
            }
            // a band cut short at its stretch's end leaves a gap the next band does not merge across
            merging = next.is_some_and(|n| to >= n);
            o = past;
        }
        Ok(None)
    }
}

/// The mark of a state from tick `from` to `to`, of items `ordinals` coloured `category`; `mixed` for several states
/// within a point.
fn state_mark(
    (from, to): (i64, i64),
    (ordinals, category, mixed): (std::ops::Range<u64>, Option<u8>, bool),
    (along, band): (&dyn Fn(i64) -> f64, (f64, f64)),
    len: f64,
) -> Mark {
    let reach = (along(from), along(to));
    Mark {
        along0: reach.0.clamp(0.0, len),
        along1: reach.1.clamp(0.0, len),
        reach,
        start: Tick(from),
        end: Tick(to),
        count: ordinals.end - ordinals.start,
        ordinals,
        flags: 0,
        flags_known: true,
        unread: 0,
        unknown: false,
        severity: Severity::Normal,
        category,
        glyph: Glyph::State { mixed },
        band,
        row: 0,
    }
}

/// A label inside each band with room for one: the longest of its state's texts that fits the part of the band the
/// lane shows, from its start.
fn labels(input: &StateLaneInput<'_>, len: f64, lane: &mut EventLane) {
    let mid = f64::midpoint(lane.band.0, lane.band.1);
    let (c0, c1) = (mid - input.line_px / 2.0, mid + input.line_px / 2.0);
    let EventLane { marks, labels, texts, .. } = lane;
    for m in marks.iter().filter(|m| matches!(m.glyph, Glyph::State { mixed: false })) {
        let a0 = m.along0.max(0.0) + EDGE_PAD_PX;
        let room = m.along1.min(len) - EDGE_PAD_PX - a0;
        if room < STATE_LABEL_MIN_PX {
            continue;
        }
        let start = texts.list_start();
        (input.look)(m.ordinals.end - 1, m.flags, texts);
        let list = texts.list_since(start);
        let fits = texts.list_texts(list).map(|t| (t, (input.width)(texts.get(t)))).find(|(_, w)| *w <= room);
        if let Some((text, w)) = fits {
            labels.push(Label {
                along0: a0,
                along1: a0 + w,
                reach: (a0, a0 + w),
                across0: c0,
                across1: c1,
                text,
                severity: Severity::Normal,
                kind: LabelKind::Item,
                inside: true,
                backed: false,
                ordinals: m.ordinals.clone(),
            });
        }
    }
}
