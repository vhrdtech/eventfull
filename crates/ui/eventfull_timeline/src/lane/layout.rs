//! How one lane is laid out: what a frame asks of it, what draws its body, and the reads its layout is made from.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_store::{LaneTrack, Store, StoreError, TrackFacts, TrackShape, Tracks};
use eventfull_time::{Clock, ClockKey, ClockMap, Tick};
use eventfull_view::decode::{Decoders, ItemLooks, LaneDecoder, LayerDecoders};
use eventfull_view::events::{
    BinCache, CountScale, EventLane, EventLaneError, EventLaneInput, EventLayer, EventLayers, FlagTable, GroupGlyph, ItemTime, KeyOf,
    LaneRows, RowIndex, Severity, StateLaneInput,
};
use eventfull_view::heatmap::{AxisDirection, HeatmapBudget, HeatmapFloor, HeatmapLane, HeatmapLaneInput};
use eventfull_view::icons::{IconKey, IconLane, IconLaneInput, IconRenderer, IconSource, IconStates, IconTrack, LaneForm};
use eventfull_view::packets::{LaneLook, PacketLane, PacketLaneInput, RowRule};
use eventfull_view::series::{
    AutoRange, Channels, CursorReadout, Digits, DigitsFrom, DisplayUnit, NumberBlocks, NumberWidth, RangeRule, SeriesBudget, SeriesLane,
    SeriesLaneError, SeriesLaneInput, ValueAxisState,
};
use eventfull_view::{LaneDef, LaneMap, Orientation, ROWS_SHOWN_DEFAULT, TimeAxis};

use super::number;
use super::reads::{LaneError, Readers, StateReads};
use crate::widget::clips::{self, ClipAsk, ClipInput, ClipLane};
use crate::widget::pictures::Pictured;

/// One lane a frame asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LaneAsk {
    /// The track.
    pub track: LaneTrack,
    /// The lane body's thickness across the axis, in points.
    pub across_px: f32,
    /// Where its part starts across its lane's body, in points: after an icon row or the layers before it.
    pub at_px: f32,
    /// The value range it shares with the other asks of this key: an overlay lane's series of one value type, drawn
    /// as one lane of channels (TRK-18): the lane's host and which of its ranges. None follows its own track.
    pub range: Option<RangeKey>,
    /// The clock of its lane group when that clock has no map to the view's (TL-23): the lane is laid out on that
    /// clock's own axis. None is the view's axis.
    pub clock: Option<ClockKey>,
    /// How an events track draws: glyphs or packet rows (E14).
    pub look: LaneLook,
    /// How its glyph lane draws a merged group: a histogram, a block or hatched (TL-30).
    pub glyph: GroupGlyph,
    /// The count its groups and packet rows draw at full height (S31).
    pub scale: CountScale,
    /// Which way a heat-map lane's fixed axis runs across it (TL-270).
    pub direction: AxisDirection,
    /// Where a heat-map lane's colours start and how wide they span (TL-294, TL-368).
    pub floor: HeatmapFloor,
    /// How a growing series track's value range follows its samples.
    pub follow: RangeRule,
    /// Whether a series lane's value range follows the samples the window shows (TL-308).
    pub auto: AutoRange,
    /// Its value range keeps zero in its middle (TL-308).
    pub symmetric: bool,
    /// Its value range always has zero in it (TRK-9).
    pub with_zero: bool,
    /// Where its packet rows merge (S8).
    pub rows: RowRule,
    /// Where its glyph lane draws an item alone: where it shows, or at its start (TL-142).
    pub time: ItemTime,
    /// The significant digits it writes values with, its readout one more (TL-45).
    pub digits: Digits,
    /// Where a series lane counts them: at its range's larger bound, or over its span (TL-45).
    pub digits_from: DigitsFrom,
    /// What a series lane writes at the cursor between two samples (TRK-2).
    pub readout: CursorReadout,
    /// How a series lane draws its channels (TL-292): Auto follows the host's look of the track, else its count.
    pub channels: Channels,
    /// How wide a series lane writes its numbers (TL-157).
    pub width: NumberWidth,
    /// How the lane draws its track: as its kind draws it, or as icons (TL-162).
    pub form: LaneForm,
    /// The thickness of its icon row in points, drawn before its body across the axis (TL-186): a lane drawn as icons
    /// and data; 0 for any other.
    pub icons_px: f32,
    /// The host handed frames for its track: the lane shows them as tiles (TL-38).
    pub pictures: bool,
    /// How many rows of overlapping items its event lane shows before the rest fold, and whether the fold is open
    /// (TL-199).
    pub fold: (u16, bool),
}

impl LaneAsk {
    /// The lane of `track` drawn as its entry of the layout `def` says, no size given yet; a power's or a level's heat
    /// map without a choice shows what `floor` says, one with a choice that choice alone, however narrow.
    pub(crate) fn of(track: LaneTrack, def: Option<&LaneDef>, floor: HeatmapFloor) -> Self {
        Self {
            track,
            across_px: 0.0,
            at_px: 0.0,
            range: None,
            clock: None,
            look: def.map_or(LaneLook::Auto, |d| d.look),
            glyph: def.map_or_else(GroupGlyph::default, |d| d.glyph),
            scale: def.map_or_else(CountScale::default, |d| d.scale),
            direction: def.map_or_else(AxisDirection::default, |d| d.fixed_axis),
            floor: def.and_then(LaneDef::levels).map_or(floor, |levels| HeatmapFloor { levels, least: None, ..floor }),
            follow: def.map_or_else(RangeRule::default, |d| d.range),
            auto: def.map_or(AutoRange::Off, |d| d.auto_range),
            symmetric: def.is_some_and(|d| d.symmetric),
            with_zero: def.is_some_and(|d| d.with_zero),
            rows: def.map_or(RowRule::Line, |d| d.rows),
            time: def.map_or(ItemTime::Shown, |d| d.time),
            digits: def.map_or(Digits::DEFAULT, LaneDef::digits),
            digits_from: def.map_or(DigitsFrom::Span, |d| d.digits_from),
            readout: def.map_or(CursorReadout::Held, |d| d.cursor_readout),
            channels: def.map_or(Channels::Auto, |d| d.channels),
            width: def.map_or(NumberWidth::Natural, |d| d.width),
            form: def.map_or(LaneForm::Auto, |d| d.form),
            icons_px: 0.0,
            pictures: false,
            fold: def.map_or((ROWS_SHOWN_DEFAULT, false), |d| (d.rows_shown_max(), d.rows_open)),
        }
    }
}

/// Decoders compared by identity: a request changes when they are replaced.
#[derive(Debug, Clone, Default)]
pub(crate) struct DecodersRef(pub Arc<Decoders>);

impl PartialEq for DecodersRef {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// A lane body laid out, its room kept between frames.
#[derive(Debug, Default)]
pub(crate) enum LaneBody {
    /// Nothing laid out yet.
    #[default]
    Empty,
    /// An event lane.
    Events(Box<EventLane>),
    /// A series lane.
    Series(Box<SeriesLane>),
    /// A packet lane (E14).
    Packets(Box<PacketLane>),
    /// An icon lane (TL-162).
    Icons(Box<IconLane>),
    /// A picture lane, tiled each frame it is drawn from what the layout found (TL-38).
    Pictures(Box<Pictured>),
    /// An edit track's lane: what each clip shows (TL-163).
    Clips(Box<ClipLane>),
    /// A grid track's heat-map lane (TL-223).
    Heatmap(Box<HeatmapLane>),
    /// Why it could not be laid out.
    Failed(Arc<LaneError>),
}

/// A value range lanes share: an overlay lane's host and which of its two ranges.
pub(crate) type RangeKey = (LaneTrack, u8);

/// No sound source has a series drawn for its clips.
static NO_WAVEFORMS: BTreeMap<TrackId, TrackId> = BTreeMap::new();

/// What a frame says about every lane it lays out, lent for the layout.
#[derive(Clone, Copy)]
pub(crate) struct LaneFrame<'a> {
    /// The view's reference clock, which the axis counts.
    pub clock: &'a Clock,
    /// Where the run ends on [Self::clock], a live run's newest tick.
    pub end: Option<Tick>,
    /// Pixels per point of the screen: a heat map's columns are a pixel wide.
    pub pixels_per_point: f32,
    /// Which way time runs.
    pub orientation: Orientation,
    /// The cursor, for a series lane's value at it.
    pub cursor: Option<Tick>,
    /// Whether event lanes lay out labels.
    pub labels: bool,
    /// The line height of the label font, in points.
    pub line_px: f64,
    /// The series lane under the pointer and the tick there (TL-131).
    pub pointed: Option<(LaneTrack, Tick)>,
    /// The other tracks drawn in that lane (TL-350).
    pub pointed_beside: &'a [LaneTrack],
    /// What decodes the items of event lanes.
    pub decoders: &'a DecodersRef,
    /// The selected item: its packet row is outlined.
    pub selected: Option<(LaneTrack, ItemRef)>,
    /// The most points a frame of the last few moved a time on screen; 0 at rest (TL-197).
    pub moved_px: f64,
    /// A lane shown as its hidden layer of one run, by host (TRK-23).
    pub instead: &'a [(LaneTrack, RunId)],
    /// The clips of each edit track's lane (TL-163).
    pub clips: &'a [ClipAsk],
    /// The tracks the host handed frames for.
    pub framed: &'a [LaneTrack],
    /// The series drawn for a sound source's clips, by source.
    pub waveforms: &'a BTreeMap<TrackId, TrackId>,
}

impl<'a> LaneFrame<'a> {
    /// A still frame on `clock` with time across, its texts `line_px` high: no labels, no cursor and nothing pointed at.
    pub(crate) fn still(clock: &'a Clock, decoders: &'a DecodersRef, line_px: f64) -> Self {
        Self {
            clock,
            end: None,
            pixels_per_point: 1.0,
            orientation: Orientation::Horizontal,
            cursor: None,
            labels: false,
            line_px,
            pointed: None,
            pointed_beside: &[],
            decoders,
            selected: None,
            moved_px: 0.0,
            instead: &[],
            clips: &[],
            framed: &[],
            waveforms: &NO_WAVEFORMS,
        }
    }
}

/// What every lane of a frame is laid out with.
pub(crate) struct Common<'a> {
    /// The view's axis.
    pub(crate) main: &'a TimeAxis,
    /// The catalogue's tracks: an icon lane binds its renderer's inputs among them.
    pub(crate) tracks: &'a Tracks,
    pub(crate) frame: LaneFrame<'a>,
    pub(crate) width: &'a dyn Fn(&str) -> f64,
    pub(crate) flags: &'a FlagTable,
    pub(crate) value: &'a ValueAxisState,
    /// What a series lane may read per point.
    pub(crate) series: SeriesBudget,
}

/// Moves the value range of `ask`'s lane, if it draws a series, on to the one laid out, the shared `value` where it has
/// one (TL-340); whether it is still on its way.
pub(crate) fn ease_range(
    body: &mut LaneBody,
    (ask, value): (&LaneAsk, Option<&ValueAxisState>),
    (dt, length): (Duration, Duration),
) -> bool {
    let LaneBody::Series(lane) = body else { return false };
    // a range a person holds follows their hand
    let held = matches!(ask.follow, RangeRule::Bounds(_));
    lane.ease_range(value.and_then(|v| v.fitted.as_ref()), (dt, if held { Duration::ZERO } else { length }));
    lane.easing()
}

/// How far the run of `facts` holds its tracks' values on the track's clock, as the frame read it: the live
/// edge its writer said ([Readers::edge]), else the run's end the frame gives, which counts the view's clock and
/// serves only a lane on it (`main`). A closed run holds no further than its own end ([Readers::holds_to]): the frame's
/// may lie as far as a later run reaches (TRK-2).
pub(super) fn run_end(readers: &Readers<'_>, c: &Common<'_>, (facts, main): (&TrackFacts, bool)) -> Option<Tick> {
    let frame = readers.edge(facts).or(c.frame.end.filter(|_| main && facts.clock == c.frame.clock.key()));
    if facts.live {
        return frame;
    }
    match (readers.holds_to(facts), frame) {
        (Some(own), Some(f)) => Some(own.min(f)),
        (own, f) => own.or(f),
    }
}

/// Layouts a graph alone takes at most to be read whole: a longer one is a picture of what they read (TRK-9).
const ALONE_LAYOUTS_MAX: usize = 4096;

/// The lane of `facts` alone along the axis `main`, `across_px` thick, for a picture of its track: its marks as glyphs, its
/// channels in one lane, its bins built whole. `width` measures its texts.
pub(crate) fn lay_out_alone(
    store: &Store,
    readers: &mut Readers,
    (frame, main, tracks): (LaneFrame<'_>, &TimeAxis, &Tracks),
    (facts, across_px): (&TrackFacts, f32),
    width: &dyn Fn(&str) -> f64,
) -> Result<LaneBody, LaneError> {
    let ask = LaneAsk {
        across_px,
        look: LaneLook::Glyphs,
        channels: Channels::Overlay,
        fold: (1, false),
        ..LaneAsk::of(facts.lane(), None, HeatmapFloor::default())
    };
    let common = Common {
        main,
        tracks,
        frame,
        width,
        flags: &FlagTable::default(),
        value: &ValueAxisState::default(),
        series: SeriesBudget::default(),
    };
    let (mut body, mut bins, mut budget) = (LaneBody::Empty, BTreeMap::<LaneTrack, LayerBins>::new(), u64::MAX);
    let mut layouts = 0_usize;
    loop {
        lay_out_lane(
            store,
            readers,
            (&common, main, Ok(None)),
            ((facts, f64::from(across_px), None), &ask),
            (&mut body, &mut bins, &mut budget),
        )?;
        // a heat map reads a frame's budget of blocks a layout: no frame waits here, so it goes on until it is whole
        let more = match &body {
            LaneBody::Heatmap(l) => l.pending && l.blocks > 0,
            LaneBody::Series(_) => layouts < ALONE_LAYOUTS_MAX && bins.get(&ask.track).is_some_and(|b| b.number.pending()),
            _ => false,
        };
        if !more {
            return Ok(body);
        }
        layouts += 1;
    }
}

/// Lays out the lane of `facts`, `across_px` thick, into `body`; a series on the shared range `value` draws its
/// channels in one lane; an events track with time down draws packet rows where `ask` or its decoder says so. A series
/// on another clock than its axis' is drawn through `map`, its route to the axis' clock.
pub(crate) fn lay_out_lane(
    store: &Store,
    readers: &mut Readers,
    (c, axis, map): (&Common<'_>, &TimeAxis, Result<Option<&Arc<ClockMap>>, LaneError>),
    ((facts, across_px, value), ask): ((&TrackFacts, f64, Option<&ValueAxisState>), &LaneAsk),
    (body, bins, budget): (&mut LaneBody, &mut BTreeMap<LaneTrack, LayerBins>, &mut u64),
) -> Result<(), LaneError> {
    if let Some(field) = c.tracks.field(ask.track) {
        return number::lay_out_number(store, readers, (c, axis, map), (field, across_px, ask), (value, body, bins));
    }
    let described = readers.described(store, facts.run)?;
    let clock = described.clocks.values().find(|k| k.key() == facts.clock).ok_or(LaneError::NoClock)?;
    let pinned = ask.track.run.or_else(|| c.frame.instead.iter().find(|(t, _)| *t == ask.track).map(|(_, run)| *run));
    if let Some(run) = pinned {
        let through = map?.map(|m| LaneMap { map: m, axis_clock: c.frame.clock });
        return lay_out_peek(store, readers, (c, axis, clock, through), (facts, across_px, ask), (body, run));
    }
    if ask.pictures {
        return lay_out_pictures((clock, map), ask.clock, body);
    }
    let def = described.track_by_id(facts.id);
    if def.is_some_and(eventfull_view::clips::is_clip_track) {
        lay_out_clips(store, readers, (c, axis), (facts, across_px), body);
        return Ok(());
    }
    let states = def.is_some_and(|d| d.repeat.state().is_some());
    if ask.form == LaneForm::Icons
        && let Some(def) = def.filter(|d| IconTrack::drawable(d))
    {
        let decoders = &c.frame.decoders.0;
        let turns = readers.orientation(store, (c.tracks, facts), decoders, None)?;
        if turns.icon.is_some() || icons_fit(decoders, facts, IconTrack::of_def(def)) {
            let through = map?.map(|m| LaneMap { map: m, axis_clock: c.frame.clock });
            return lay_out_icons(store, readers, (c, axis, clock, through), (facts, across_px, value, ask.readout), body);
        }
    }
    match facts.kind {
        TrackShape::Events { .. } if c.frame.orientation == Orientation::Vertical && packets(store, readers, (c, facts), ask.look)? => {
            around_damage(readers, facts.lane(), |readers| {
                lay_out_packets(store, readers, (c, axis, clock), (facts, across_px, ask), (&mut *body, &mut *bins, &mut *budget))
            })
        }
        TrackShape::Events { .. } if states => {
            let through = map?.map(|m| LaneMap { map: m, axis_clock: c.frame.clock });
            around_damage(readers, facts.lane(), |readers| {
                lay_out_states(store, readers, (c, axis, clock, through), (facts, across_px, ask.digits), &mut *body)
            })
        }
        TrackShape::Events { .. } => {
            let through = map?.map(|m| LaneMap { map: m, axis_clock: c.frame.clock });
            around_damage(readers, facts.lane(), |readers| {
                lay_out_events(
                    store,
                    readers,
                    (c, axis, clock, through),
                    (facts, across_px, ask),
                    (&mut *body, &mut *bins, &mut *budget),
                )
            })
        }
        TrackShape::Series { .. } => {
            if !matches!(body, LaneBody::Series(_)) {
                *body = LaneBody::Series(Box::default());
            }
            let LaneBody::Series(lane) = body else {
                unreachable!("set to a series lane above")
            };
            // the cursor and the pointer's tick count the view's clock, which a lane on a clock of its own cannot read
            let main = core::ptr::eq(axis, c.main);
            let cursor = c.frame.cursor.filter(|_| main);
            let reads = |t: LaneTrack| t == facts.lane() || c.frame.pointed_beside.contains(&facts.lane());
            let hover = c.frame.pointed.filter(|(t, _)| main && reads(*t)).map(|(_, tick)| tick);
            // the host's look of the track: its channels' names, unit, how they share the lane, its value scale
            let look = c.frame.decoders.0.series_look(&facts.label);
            let own = ValueAxisState {
                auto: ask.auto,
                symmetric: ask.symmetric,
                with_zero: ask.with_zero,
                ..look.as_ref().map_or_else(|| c.value.clone(), |l| l.value.clone())
            };
            // a stretch laid out alone fits what the rest of its lane fits
            let own = ValueAxisState { fitted: c.value.fitted.clone().or(own.fitted), ..own };
            let input = SeriesLaneInput {
                budget: c.series,
                digits: ask.digits,
                digits_from: ask.digits_from,
                readout: ask.readout,
                width: ask.width,
                end: run_end(readers, c, (facts, main)),
                axis,
                clock,
                map: map?.map(|m| LaneMap { map: m, axis_clock: c.frame.clock }),
                orientation: c.frame.orientation,
                across_px,
                channels: match (value, ask.channels, look.as_ref()) {
                    (Some(_), _, _) => Channels::Overlay,
                    (None, Channels::Overlay | Channels::Lanes, _) => ask.channels,
                    (None, _, Some(l)) => l.channels,
                    (None, _, None) => Channels::Auto,
                },
                unit: look.as_ref().map_or(DisplayUnit::default(), |l| l.unit.display()),
                names: look.as_ref().map_or(&[], |l| l.names.as_slice()),
                value: value.unwrap_or(&own),
                cursor,
                hover,
                wrap: look.as_ref().and_then(|l| l.wrap),
            };
            readers.series(store, facts, &input, lane)?;
            lane.hide_moving_dots(c.frame.moved_px);
            lane.mean = look.as_ref().map_or_else(Default::default, |l| l.mean);
            Ok(())
        }
        TrackShape::Grid { .. } => {
            if !matches!(body, LaneBody::Heatmap(_)) {
                *body = LaneBody::Heatmap(Box::default());
            }
            let LaneBody::Heatmap(lane) = body else {
                unreachable!("set to a heat-map lane above")
            };
            let input = HeatmapLaneInput {
                axis,
                clock,
                map: map?.map(|m| LaneMap { map: m, axis_clock: c.frame.clock }),
                orientation: c.frame.orientation,
                direction: ask.direction,
                across_px,
                pixels_per_point: c.frame.pixels_per_point,
                budget: HeatmapBudget::default(),
                floor: ask.floor,
            };
            readers.heatmap(store, facts, &input, lane)
        }
    }
}

/// Lays out the lane of `facts`, an edit track, `across_px` thick, into `body` (TL-163): what each of its clips in the
/// frame shows. Its clips are on the view's clock, so a lane on another axis shows none.
fn lay_out_clips(
    store: &Store,
    readers: &mut Readers,
    (c, axis): (&Common<'_>, &TimeAxis),
    (facts, across_px): (&TrackFacts, f64),
    body: &mut LaneBody,
) {
    if !matches!(body, LaneBody::Clips(_)) {
        *body = LaneBody::Clips(Box::default());
    }
    let LaneBody::Clips(lane) = body else {
        unreachable!("set to a clip lane above")
    };
    let main = core::ptr::eq(axis, c.main);
    let clips = c
        .frame
        .clips
        .iter()
        .find(|(t, _)| *t == facts.lane() && main)
        .map_or(&[][..], |(_, l)| l.as_slice());
    let input = ClipInput {
        axis,
        view: c.frame.clock,
        tracks: c.tracks,
        framed: c.frame.framed,
        waveforms: c.frame.waveforms,
        across_px,
        orientation: c.frame.orientation,
        budget: c.series,
        decoders: &c.frame.decoders.0,
    };
    clips::lay_out(store, readers, &input, clips, lane);
}

/// Finds what a picture lane is tiled from each frame, into `body` (TL-38): its track's `clock`, which its frames
/// count, the route `map` to the view's clock, and its group's `own` clock when it is laid out on that clock's axis.
fn lay_out_pictures(
    (clock, map): (&Clock, Result<Option<&Arc<ClockMap>>, LaneError>),
    own: Option<ClockKey>,
    body: &mut LaneBody,
) -> Result<(), LaneError> {
    let map = map?.cloned();
    match body {
        LaneBody::Pictures(p) => {
            if p.clock != *clock {
                p.clock.clone_from(clock);
            }
            p.map = map;
            p.own = own;
        }
        _ => *body = LaneBody::Pictures(Box::new(Pictured { clock: clock.clone(), map, own })),
    }
    Ok(())
}

/// An icon lane or row asked for: its track, its thickness across the axis in points, the shared value range, and what it
/// shows at the cursor between two samples.
pub(crate) type IconAsk<'a> = (&'a TrackFacts, f64, Option<&'a ValueAxisState>, CursorReadout);

/// Where an icon lane's input is read: the cursor on the lane's clock, the input's live edge on its own clock, and the map
/// from the lane's clock to that one where they differ.
pub(crate) type InputAt<'a> = (Option<Tick>, Option<Tick>, Option<&'a ClockMap>);

/// Lays out the icon row of `facts`' lane drawn as icons and data, `across_px` thick, into `row` (TL-186): an icon lane
/// where the track draws as icons, else nothing. A track on another clock than its axis' is drawn through `map`.
pub(crate) fn lay_out_icon_row(
    store: &Store,
    readers: &mut Readers,
    (c, axis, map): (&Common<'_>, &TimeAxis, Result<Option<&Arc<ClockMap>>, LaneError>),
    lane: IconAsk<'_>,
    row: &mut LaneBody,
) -> Result<(), LaneError> {
    let facts = lane.0;
    let described = readers.described(store, facts.run)?;
    if !described.track_by_id(facts.id).is_some_and(IconTrack::drawable) {
        *row = LaneBody::Empty;
        return Ok(());
    }
    let clock = described.clocks.values().find(|k| k.key() == facts.clock).ok_or(LaneError::NoClock)?;
    let through = map?.map(|m| LaneMap { map: m, axis_clock: c.frame.clock });
    lay_out_icons(store, readers, (c, axis, clock, through), lane, row)
}

/// Lays out one icon of `lane`'s track into `body`, what it shows with the cursor at `tick` of its clock (TL-390).
pub(crate) fn lay_out_icon_at(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock): (&Common<'_>, &TimeAxis, &Clock),
    lane: IconAsk<'_>,
    tick: Tick,
    body: &mut LaneBody,
) -> Result<(), LaneError> {
    if !matches!(body, LaneBody::Icons(_)) {
        *body = LaneBody::Icons(Box::default());
    }
    if let LaneBody::Icons(alone) = body {
        alone.only = Some(tick);
    }
    lay_out_icons(store, readers, (c, axis, clock, None), lane, body)
}

/// Lays out the icon lane of `facts`, a series or an events track, `across_px` thick, into `body` (TL-162, TL-203): its renderer
/// the one the frame's decoders give it, a series on the shared range `value` read on that range. A track on another clock
/// than its axis' is drawn through the map given (TL-391).
fn lay_out_icons(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock, map): (&Common<'_>, &TimeAxis, &Clock, Option<LaneMap<'_>>),
    (facts, across_px, value, readout): IconAsk<'_>,
    body: &mut LaneBody,
) -> Result<(), LaneError> {
    if !matches!(body, LaneBody::Icons(_)) {
        *body = LaneBody::Icons(Box::default());
    }
    let LaneBody::Icons(lane) = body else {
        unreachable!("set to an icon lane above")
    };
    // the cursor counts the view's clock, which a lane on a clock of its own cannot read
    let main = core::ptr::eq(axis, c.main);
    let decoders = &c.frame.decoders.0;
    let described = readers.described(store, facts.run)?;
    let def = described.track_by_id(facts.id).ok_or(LaneError::NotReadable)?;
    let mut track = icon_track(decoders, facts, IconTrack::of_def(def));
    // an icon stands for a value of the track, never for its place in the window
    if let Some(v) = value.filter(|v| !v.auto.follows()).and_then(|v| v.fitted.as_ref()).and_then(|e| e.whole()) {
        track.range = Some(v);
    }
    let turns = readers.orientation(store, (c.tracks, facts), decoders, None)?.icon.clone();
    let renderer: Arc<dyn IconRenderer> = match turns {
        Some(turns) => turns,
        None => Arc::clone(decoders.icon_renderer(&track)),
    };
    let inputs = bind_inputs(store, readers, (c.tracks, decoders), facts, renderer.inputs());
    track.inputs = inputs.iter().map(|(t, _)| t.clone()).collect();
    let cursor = c.frame.cursor.filter(|_| main);
    let input = IconLaneInput {
        axis,
        clock,
        map,
        across_px,
        cursor,
        end: run_end(readers, c, (facts, main)),
        smooth: readout == CursorReadout::Interpolated,
        track: &track,
    };
    let own = (facts, decoders, renderer.fields(None));
    match (facts.kind, track.source) {
        (TrackShape::Series { .. }, _) => readers.icons(store, facts, &input, lane)?,
        (_, IconSource::Events) => {
            read_states(store, readers, own, |layers, states| lane.layout_events(layers, &input, states))?;
        }
        _ => read_states(store, readers, own, |layers, states| lane.layout_states(layers, &input, states))?,
    }
    // the inputs are read at the lane's ticks
    let cursor = cursor.and_then(|at| map.map_or(Some(at), |m| m.track_tick(at)));
    let mut lost = None;
    for (k, (input_track, bound)) in inputs.iter().enumerate() {
        let Some(f) = bound.and_then(|id| c.tracks.stored(id)) else {
            if matches!(renderer.inputs().get(k), Some(IconKey::Track(_))) {
                lost = lost.or_else(|| Some("a track of its numbers is not here".to_owned()));
            }
            continue;
        };
        let through = if f.clock == facts.clock {
            None
        } else {
            let map = readers.orientations.map(c.tracks.clock_graph(), f.run, (facts.clock, f.clock));
            // the clocks have no map: nothing says which of its values belongs to a tick here
            let Some(map) = map else {
                lost = lost.or_else(|| Some(format!("no map to the clock of {}", f.label)));
                continue;
            };
            Some(map)
        };
        let at = (cursor, run_end(readers, c, (f, main)), through.as_deref());
        let of = (f, decoders, renderer.fields(Some(k)));
        match (f.kind, input_track.source) {
            (TrackShape::Series { .. }, _) => readers.icon_input(store, f, (k, at), lane)?,
            (_, IconSource::Events) => {
                read_states(store, readers, of, |layers, states| lane.read_input_events(k, layers, at, states))?;
            }
            _ => read_states(store, readers, of, |layers, states| lane.read_input_states(k, layers, at, states))?,
        }
        // the lane's light tells of its own track alone
        lost = lost.or_else(|| Some(format!("{}: {}", f.label, readers.late_left(f.lane())?)));
    }
    if !lane.renderer.as_ref().is_some_and(|r| Arc::ptr_eq(r, &renderer)) {
        lane.renderer = Some(renderer);
    }
    lane.take_note();
    if lost.is_some() {
        lane.note = lost;
    }
    Ok(())
}

/// Whether an icon says something of the values of `facts`' track, `base` from its definition. Only a series can have
/// none.
pub(crate) fn icons_fit(decoders: &Decoders, facts: &TrackFacts, base: IconTrack) -> bool {
    !matches!(facts.kind, TrackShape::Series { .. }) || decoders.icons_fit(&icon_track(decoders, facts, base))
}

/// What renderers know of `facts`' track: `base`, from its definition, with its label and its look's names, unit
/// and wrap.
pub(super) fn icon_track(decoders: &Decoders, facts: &TrackFacts, base: IconTrack) -> IconTrack {
    let mut track = IconTrack { label: facts.label.clone(), ..base };
    if let Some(look) = decoders.series_look(&facts.label) {
        track.names.clone_from(&look.names);
        track.unit.clone_from(&look.unit);
        track.wrap = look.wrap;
    }
    track
}

/// Binds each of `keys`, a renderer's inputs, to a track that draws as icons, by label or by type on `facts`' clock, one of
/// `facts`' run first, or that very track on any clock: what renderers know of it, and its id; an input with no such track
/// is empty.
fn bind_inputs(
    store: &Store,
    readers: &mut Readers,
    (tracks, decoders): (&Tracks, &Arc<Decoders>),
    facts: &TrackFacts,
    keys: &[IconKey],
) -> Vec<(IconTrack, Option<LaneTrack>)> {
    if keys.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(IconTrack, Option<LaneTrack>)> = keys.iter().map(|_| (IconTrack::default(), None)).collect();
    // a lane kept apart binds its own project's tracks (TRK-21)
    let mut candidates: Vec<&TrackFacts> = tracks
        .stored_tracks()
        .filter(|f| f.id != facts.id && f.project == facts.project)
        .filter(|f| f.clock == facts.clock || keys.contains(&IconKey::Track(f.id)))
        .collect();
    // a track of the lane's own run before one of another
    candidates.sort_by_key(|f| f.run != facts.run);
    for f in candidates {
        let Ok(described) = readers.described(store, f.run) else { continue };
        let Some(def) = described.track_by_id(f.id).filter(|d| IconTrack::drawable(d)) else {
            continue;
        };
        let track = icon_track(decoders, f, IconTrack::of_def(def));
        for (key, slot) in keys.iter().zip(found.iter_mut()) {
            if slot.1.is_none() && track.is(key) && (f.clock == facts.clock || matches!(key, IconKey::Track(_))) {
                *slot = (track.clone(), Some(f.lane()));
            }
        }
    }
    found
}

/// Reads the events track of `facts`, of states or not, through `read`, its labels and categories from its decoder in
/// `decoders`, its numbers from the fields at `paths`.
fn read_states<E: Into<LaneError>>(
    store: &Store,
    readers: &mut Readers,
    (facts, decoders, paths): (&TrackFacts, &Arc<Decoders>, &[String]),
    read: impl FnOnce(EventLayers<'_, '_>, IconStates<'_>) -> Result<(), E>,
) -> Result<(), LaneError> {
    let fields = readers.field_reads(store, facts, (paths, decoders))?;
    let numbers = |layer: usize, payload: &[u8], out: &mut Vec<f64>| {
        if let Some(fields) = fields.get(layer) {
            fields.read(payload, out);
        }
    };
    let decoders = readers.decoders(store, facts, (decoders, Digits::DEFAULT))?;
    let StateReads { layers: reads, unknown, .. } = readers.state_reads(store, facts)?;
    let lane_decoder = LaneDecoder::new(&*decoders, reads);
    let look = |o: u64, f: u32, out: &mut eventfull_view::Texts| lane_decoder.look(o, f, out);
    let registered = LayerDecoders::Each(&decoders).registered();
    let category = |o: u64| lane_decoder.category(o).ok().flatten().filter(|_| registered);
    read(
        EventLayers::Many(reads),
        IconStates { look: &look, category: &category, numbers: &numbers, unknown },
    )
    .map_err(Into::into)
}

/// Whether the events track `facts` draws packet rows: as `look` says, by its decoder when automatic.
pub(crate) fn packets(
    store: &Store,
    readers: &mut Readers,
    (c, facts): (&Common<'_>, &TrackFacts),
    look: LaneLook,
) -> Result<bool, LaneError> {
    Ok(match look {
        LaneLook::Packets => true,
        LaneLook::Glyphs => false,
        LaneLook::Auto | LaneLook::Unknown(_) => {
            LayerDecoders::Each(&readers.decoders(store, facts, (&c.frame.decoders.0, Digits::DEFAULT))?).packets()
        }
    })
}

/// Lays out the packet lane of the events track `facts`, `across_px` wide, into `body` as `ask` says: its rows merged
/// by its rule, its fields' floats to its digits, its counts on its scale.
fn lay_out_packets(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock): (&Common<'_>, &TimeAxis, &Clock),
    (facts, across_px, ask): (&TrackFacts, f64, &LaneAsk),
    (body, bins, budget): (&mut LaneBody, &mut BTreeMap<LaneTrack, LayerBins>, &mut u64),
) -> Result<(), LaneError> {
    let (rows, digits) = (ask.rows, ask.digits);
    if !matches!(body, LaneBody::Packets(_)) {
        *body = LaneBody::Packets(Box::default());
    }
    let LaneBody::Packets(lane) = body else {
        unreachable!("set to a packet lane above")
    };
    let decoders = readers.decoders(store, facts, (&c.frame.decoders.0, digits))?;
    let runs = bins.entry(facts.lane()).or_default().sync(
        readers.layer_runs(facts),
        (&c.frame.decoders.0, digits, LayerDecoders::Each(&decoders).fault().is_some()),
    );
    let reads = readers.reads(store, facts)?;
    let input = PacketLaneInput {
        axis,
        clock,
        across_px,
        flags: LayerDecoders::Each(&decoders).flags().unwrap_or(c.flags),
        scale: ask.scale,
        rows,
        width: c.width,
        selected: match c.frame.selected.filter(|(t, _)| *t == facts.lane()) {
            Some((_, i)) => EventLayers::Many(reads).ordinal_of(i.run, i.ordinal)?,
            None => None,
        },
    };
    let caches = bins.entry(facts.lane()).or_default().caches(runs, *budget);
    let laid = eventfull_view::packets::layout_layers_into(reads, &input, &*decoders, caches, lane);
    *budget = budget.saturating_sub(caches.iter().map(BinCache::spent).sum());
    laid?;
    if LayerDecoders::Each(&decoders).registered() {
        // a row's id colour from its payload where its flags give none (TL-40)
        let looks = bins.entry(facts.lane()).or_default().take_looks();
        let lane_decoder = LaneDecoder::new(&*decoders, reads).with_looks(&looks);
        for r in lane.rows.iter_mut().filter(|r| r.category.is_none()) {
            r.category = lane_decoder.category(r.ordinal).ok().flatten();
        }
        bins.entry(facts.lane()).or_default().looks = looks;
    }
    Ok(())
}

/// The most damaged chunks a lane's layout finds before it fails on the next (TL-232).
const DAMAGE_FOUND_MAX: usize = 8;

/// `lay_out` of events lane `lane`, again while it fails on a damaged chunk its layers do not read around: taken
/// again, they read around it, the chunk a hole (TL-232). A read finds a chunk damaged the first time it reads it.
pub(super) fn around_damage<'r>(
    readers: &mut Readers<'r>,
    lane: LaneTrack,
    mut lay_out: impl FnMut(&mut Readers<'r>) -> Result<(), LaneError>,
) -> Result<(), LaneError> {
    let mut laid = lay_out(readers);
    for _ in 0..DAMAGE_FOUND_MAX {
        let damage = match &laid {
            Err(
                LaneError::Store(StoreError::Damaged(d))
                | LaneError::Events(EventLaneError::Store(StoreError::Damaged(d)))
                | LaneError::Series(SeriesLaneError::Store(StoreError::Damaged(d))),
            ) => *d,
            _ => break,
        };
        if !readers.forget_damaged(lane, &damage) {
            break;
        }
        laid = lay_out(readers);
    }
    laid
}

/// Lays out the glyph lane of the events track `facts`, `across_px` thick, into `body`, each item alone drawn where
/// `time` says, its labels' floats to `digits`.
fn lay_out_events(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock, map): (&Common<'_>, &TimeAxis, &Clock, Option<LaneMap<'_>>),
    (facts, across_px, ask): (&TrackFacts, f64, &LaneAsk),
    (body, bins, budget): (&mut LaneBody, &mut BTreeMap<LaneTrack, LayerBins>, &mut u64),
) -> Result<(), LaneError> {
    let (time, digits) = (ask.time, ask.digits);
    if !matches!(body, LaneBody::Events(_)) {
        *body = LaneBody::Events(Box::default());
    }
    let LaneBody::Events(lane) = body else {
        unreachable!("set to an event lane above")
    };
    let decoders = readers.decoders(store, facts, (&c.frame.decoders.0, digits))?;
    let runs = bins.entry(facts.lane()).or_default().sync(
        readers.layer_runs(facts),
        (&c.frame.decoders.0, digits, LayerDecoders::Each(&decoders).fault().is_some()),
    );
    let edge = readers.edge(facts).filter(|_| facts.live);
    let (reads, holes) = readers.reads_with_holes(store, facts)?;
    // the lane's kept looks, out of its bins while the bins' caches are lent to the layout
    let looks = bins.entry(facts.lane()).or_default().take_looks();
    let lane_decoder = LaneDecoder::new(&*decoders, reads).with_looks(&looks);
    let look = |o: u64, f: u32, out: &mut eventfull_view::Texts| lane_decoder.look(o, f, out);
    let shown_at = |o: u64| lane_decoder.shown_at(o);
    let moved = time == ItemTime::Shown && lane_decoder.moves();
    // the rows of overlapping items (TL-199), out of the bins as the looks are
    let mut rows = bins.entry(facts.lane()).or_default().take_rows();
    let keyed = lane_decoder.keyed();
    let key = |o: u64, f: u32, out: &mut String| lane_decoder.key(o, f, out);
    let walked = if rows.wanted() || keyed {
        rows.walk(EventLayers::from(reads), keyed.then_some(&key as KeyOf<'_>))
    } else {
        Ok(true)
    };
    let (max, open) = ask.fold;
    let input = EventLaneInput {
        axis,
        clock,
        map,
        orientation: c.frame.orientation,
        across_px,
        flags: LayerDecoders::Each(&decoders).flags().unwrap_or(c.flags),
        glyph: ask.glyph,
        scale: ask.scale,
        labels: c.frame.labels,
        width: c.width,
        line_px: c.frame.line_px,
        look: &look,
        shown_at: moved.then_some(&shown_at as &dyn Fn(u64) -> Option<Tick>),
        explain: false,
        rows: Some(LaneRows { index: &rows, max, open }),
    };
    let caches = bins.entry(facts.lane()).or_default().caches(runs, *budget);
    let laid = eventfull_view::events::layout_layers_into(reads, &input, caches, lane);
    *budget = budget.saturating_sub(caches.iter().map(BinCache::spent).sum());
    if laid.is_ok() {
        lane.mark_holes(holes, &input)?;
        if let Some(edge) = edge {
            lane.settle_labels(edge, &input)?;
        }
        lane.moves = lane_decoder.moves();
        lane.empty = EventLayers::from(reads).is_empty();
        if LayerDecoders::Each(&decoders).registered() {
            // a lone item's category from its payload where its flags give none (TL-40)
            for m in lane.marks.iter_mut().filter(|m| m.count == 1 && m.category.is_none()) {
                m.category = lane_decoder.category(m.ordinals.start).ok().flatten();
            }
        }
        if LayerDecoders::Each(&decoders).marks_severity() {
            lane_decoder.ask_first();
            for m in lane.marks.iter_mut().filter(|m| m.count == 1 && m.severity == Severity::Normal) {
                m.severity = lane_decoder.severity(m.ordinals.start);
            }
        }
    }
    if laid.is_ok() {
        // a lane whose own items overlap asks for rows; the next list draws them once walked
        if lane.overlaps && !rows.wanted() {
            rows.want();
        }
        // a walk that waits for an answer goes on once it is there, not with the next frame
        lane.rows_pending = rows.wanted() && !rows.done() && !rows.waits();
    }
    let lane_bins = bins.entry(facts.lane()).or_default();
    lane_bins.looks = looks;
    lane_bins.rows = rows;
    walked?;
    laid?;
    readers.event_gone((store, facts), (axis, clock, map), ask.scale, lane);
    Ok(())
}

/// Lays out the lane of `facts`' events track in run `run` alone, not merged with its other layers, into `body`: a
/// hidden layer peeked from the sources opener, instead of a lane's top layer or as one of its own (TRK-23). Items
/// show as their flags and times alone, groups by `ask`'s glyph and scale: no decoder, no bins, no folded rows. A run
/// on another clock than the track's reads through its place, its items at their ticks on the track's clock (TL-263).
fn lay_out_peek(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock, map): (&Common<'_>, &TimeAxis, &Clock, Option<LaneMap<'_>>),
    (facts, across_px, ask): (&TrackFacts, f64, &LaneAsk),
    (body, run): (&mut LaneBody, RunId),
) -> Result<(), LaneError> {
    if !matches!(facts.kind, TrackShape::Events { .. }) {
        return Err(LaneError::NotReadable);
    }
    let reads = readers.pinned_reads(store, facts, run)?;
    let place = readers.peek_place(facts, run);
    let look = |_: u64, _: u32, _: &mut eventfull_view::Texts| {};
    let input = EventLaneInput {
        axis,
        clock,
        map,
        orientation: c.frame.orientation,
        across_px,
        flags: c.flags,
        glyph: ask.glyph,
        scale: ask.scale,
        labels: false,
        width: c.width,
        line_px: c.frame.line_px,
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    if !matches!(body, LaneBody::Events(_)) {
        *body = LaneBody::Events(Box::default());
    }
    let LaneBody::Events(lane) = body else {
        unreachable!("set to an event lane above")
    };
    match place {
        // a run on another clock reads through its place, every time on the track's clock as a layer's (TL-263)
        Some(p) => {
            let layer = EventLayer::placed(reads, Some(p), i64::MIN, None)?;
            eventfull_view::events::layout_layers_into(&[layer], &input, &mut [], lane)?;
        }
        None => **lane = eventfull_view::events::layout(&reads, &input)?,
    }
    Ok(())
}

/// Lays out the lane of the state events track `facts`, `across_px` thick, into `body`: each state a band to the next
/// state's start within the stretch its run owns, the last of a stretch reaching the track's end to the run's end on
/// the view's axis (TL-46, TL-180); its labels' floats to `digits`.
fn lay_out_states(
    store: &Store,
    readers: &mut Readers,
    (c, axis, clock, map): (&Common<'_>, &TimeAxis, &Clock, Option<LaneMap<'_>>),
    (facts, across_px, digits): (&TrackFacts, f64, Digits),
    body: &mut LaneBody,
) -> Result<(), LaneError> {
    if !matches!(body, LaneBody::Events(_)) {
        *body = LaneBody::Events(Box::default());
    }
    let LaneBody::Events(lane) = body else {
        unreachable!("set to an event lane above")
    };
    let decoders = readers.decoders(store, facts, (&c.frame.decoders.0, digits))?;
    let end = run_end(readers, c, (facts, core::ptr::eq(axis, c.main)));
    let StateReads { layers: reads, holes, unknown } = readers.state_reads(store, facts)?;
    let lane_decoder = LaneDecoder::new(&*decoders, reads);
    let look = |o: u64, f: u32, out: &mut eventfull_view::Texts| lane_decoder.look(o, f, out);
    let registered = LayerDecoders::Each(&decoders).registered();
    // a state's category from its payload where its decoder gives one (TL-40)
    let category = |o: u64| lane_decoder.category(o).ok().flatten().filter(|_| registered);
    let input = StateLaneInput {
        axis,
        clock,
        map,
        across_px,
        labels: c.frame.labels,
        width: c.width,
        line_px: c.frame.line_px,
        look: &look,
        category: &category,
        end,
        unknown,
    };
    eventfull_view::events::layout_states_into(EventLayers::Many(reads), &input, lane)?;
    lane.mark_state_holes(holes, &input)?;
    Ok(())
}

/// Where an events lane's bins were built whole: a lane laid out in the list before this one at the same scale has
/// its bins but for the tiles a pan or new items add.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Built {
    /// The seconds of a point they were built for.
    pub(crate) s_per_px: f64,
    /// The last list that laid the lane out.
    pub(crate) list: u64,
}

/// An events lane's bins: a cache per layer, each with the run it serves; and its items' looks, kept while its
/// layers keep their runs and the decoders stay the same.
#[derive(Default)]
pub(crate) struct LayerBins {
    runs: Vec<RunId>,
    pub(crate) caches: Vec<BinCache>,
    looks: RefCell<ItemLooks>,
    /// Where its bins were last built whole.
    pub(crate) built: Option<Built>,
    /// The decoders the looks were decoded by.
    decoders: Weak<Decoders>,
    /// The digits the looks' floats were written to.
    digits: Digits,
    /// What shows them had failed then, and they are those of the plain fields (TL-375).
    pub(crate) failed: bool,
    /// Each item's row where the lane's items overlap (TL-199).
    pub(crate) rows: RowIndex,
    /// The numbers read of a lane that graphs one (TRK-9).
    pub(crate) number: NumberBlocks,
}

impl LayerBins {
    /// Takes the runs of the lane's layers, in order, and the decoders of the frame with the lane's digits: a cache
    /// whose layer's run changed is emptied, one per layer kept; the looks are let go when any layer's run, the
    /// decoders or the digits changed, or what shows the items `failed`. Answers how many layers there are.
    pub(crate) fn sync(&mut self, runs: impl Iterator<Item = RunId>, (decoders, digits, failed): (&Arc<Decoders>, Digits, bool)) -> usize {
        let mut n = 0;
        let mut changed = !std::ptr::eq(self.decoders.as_ptr(), Arc::as_ptr(decoders)) || (self.digits, self.failed) != (digits, failed);
        for run in runs {
            match self.runs.get_mut(n) {
                Some(r) if *r == run => {}
                Some(r) => {
                    *r = run;
                    changed = true;
                    self.built = None;
                    if let Some(c) = self.caches.get_mut(n) {
                        c.clear();
                    }
                }
                None => {
                    self.runs.push(run);
                    self.caches.push(BinCache::default());
                    self.built = None;
                }
            }
            n += 1;
        }
        changed |= self.runs.len() != n;
        self.runs.truncate(n);
        self.caches.truncate(n);
        if changed {
            self.looks.get_mut().clear();
            self.rows.clear();
            self.number.clear();
            self.decoders = Arc::downgrade(decoders);
            self.digits = digits;
            self.failed = failed;
        }
        n
    }

    /// The lane's kept looks, taken out to be lent to a layout beside its caches; put back after.
    fn take_looks(&mut self) -> RefCell<ItemLooks> {
        std::mem::take(&mut self.looks)
    }

    /// The lane's row index, taken out to be lent to a layout beside its caches; put back after.
    fn take_rows(&mut self) -> RowIndex {
        std::mem::take(&mut self.rows)
    }

    /// The caches of the first `n` layers, each allowed to spend `budget` building bins; a layout spends it once over
    /// them all.
    fn caches(&mut self, n: usize, budget: u64) -> &mut [BinCache] {
        let caches = self.caches.get_mut(..n).unwrap_or_default();
        for c in caches.iter_mut() {
            c.set_budget(Some(budget));
        }
        caches
    }
}
