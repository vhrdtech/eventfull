//! A shot painted: per panel a caption, a compact ruler and the lanes under it, from the same painters the timeline
//! uses, the lane bodies drawn on the GPU by a surface provider.

use egui::{Align2, LayerId, Painter, Rect, Ui, Vec2, pos2, vec2};
use eventfull_core::TrackId;
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::surface::{Body, Layer, Surface, SurfaceProvider, paint_lane};
use eventfull_timeline::theme::{self, Theme};
use eventfull_timeline::{events, ruler, series};
use eventfull_view::events::{CountScale, EventLaneInput, FlagTable, GroupGlyph};
use eventfull_view::ruler::{DateStyle, LabelFit, OffsetReference, RulerInput, RulerStyle};
use eventfull_view::series::{Channels, SeriesLaneInput, ValueAxisState};
use eventfull_view::time_text::duration_of;
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

use crate::drive::{Hour, Tapes, frame_labels, mode_labels};
use crate::shots::{Lane, Panel, Shot, Tape};

/// The head column with the lanes' names and value axes.
pub const HEAD_PX: f32 = 120.0;
/// The time axis: the book's text column less the head.
pub const BODY_PX: f32 = 760.0;
const EVENT_LANE_PX: f32 = 40.0;
const SERIES_LANE_PX: f32 = 72.0;
/// The IQ lane: a sub-lane for I and one for Q.
const IQ_LANE_PX: f32 = 112.0;
const CAPTION_PX: f32 = 18.0;
/// Between panels, and after the last.
const GAP_PX: f32 = 8.0;
const ORIENTATION: Orientation = Orientation::Horizontal;

/// Why a shot could not be laid out.
#[derive(Debug)]
pub enum BoardError {
    /// The window or axis was refused.
    Axis(String),
    /// A lane's layout failed.
    Lane(String),
    /// No wgpu to draw the lane bodies with.
    Gpu(eventfull_gpu::NoWgpu),
}

fn lane_px(lane: Lane) -> f32 {
    match lane {
        Lane::Mode | Lane::Can0 => EVENT_LANE_PX,
        Lane::PhaseA => SERIES_LANE_PX,
        Lane::Iq => IQ_LANE_PX,
    }
}

fn panel_px(theme: &Theme, panel: &Panel) -> f32 {
    let caption = if panel.caption.is_some() { CAPTION_PX } else { 0.0 };
    caption + ruler::thickness(theme, RulerStyle::Compact, ORIENTATION) + panel.lanes.iter().map(|r| lane_px(*r)).sum::<f32>() + GAP_PX
}

/// The shot's size in points.
pub fn size(theme: &Theme, shot: &Shot) -> Vec2 {
    vec2(HEAD_PX + BODY_PX, shot.panels.iter().map(|p| panel_px(theme, p)).sum())
}

/// Paint `shot` of `tapes`, its lane bodies through `lanes`; nothing until the theme's fonts are in.
///
/// # Errors
/// A panel's axis or a lane's layout was refused.
pub fn paint(ui: &Ui, theme: &Theme, (tapes, shot): (&Tapes, &Shot), lanes: &mut dyn SurfaceProvider) -> Result<(), BoardError> {
    if !theme::install_fonts(ui.ctx()) {
        return Ok(());
    }
    let p = ui.ctx().layer_painter(LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    let mut y = 0.0;
    for panel in shot.panels {
        paint_panel((&p, lanes), theme, tapes, panel, y)?;
        y += panel_px(theme, panel);
    }
    Ok(())
}

fn paint_panel(
    (p, lanes): (&Painter, &mut dyn SurfaceProvider),
    theme: &Theme,
    tapes: &Tapes,
    panel: &Panel,
    top: f32,
) -> Result<(), BoardError> {
    let mut y = top;
    if let Some(text) = panel.caption {
        p.text(pos2(4.0, y), Align2::LEFT_TOP, text, theme.ui_font(), theme.colors.ink);
        y += CAPTION_PX;
    }
    let cells = |y: f32, h: f32| {
        (
            Rect::from_min_size(pos2(0.0, y), vec2(HEAD_PX, h)),
            Rect::from_min_size(pos2(HEAD_PX, y), vec2(BODY_PX, h)),
        )
    };
    let tape = panel.lanes.first().map_or(Tape::Drive, |r| r.tape());
    if panel.lanes.iter().any(|r| r.tape() != tape) {
        return Err(BoardError::Lane("a panel's lanes come from one recording".to_owned()));
    }
    let (clock, clock_name) = match tape {
        Tape::Drive => (&tapes.hour.clock, "board"),
        Tape::Rf => (&tapes.rf.clock, "capture"),
    };
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), panel.start, panel.span).map_err(|e| BoardError::Axis(format!("{e:?}")))?;
    let view = Viewport::new(f64::from(BODY_PX)).ok_or_else(|| BoardError::Axis("a positive body".to_owned()))?;
    let axis = TimeAxis::new(clock, w, view, NO_SPANS, IdleMode::TrueTime).map_err(|e| BoardError::Axis(format!("{e:?}")))?;
    let thick = ruler::thickness(theme, RulerStyle::Compact, ORIENTATION);
    let (rhead, rbody) = cells(y, thick);
    let input = RulerInput {
        style: RulerStyle::Compact,
        clock,
        cursor: None,
        selection: None,
        markers: &[],
        data: NO_SPANS,
        idle: NO_SPANS,
        reference: OffsetReference::WindowStart,
        played_from: None,
        looping: false,
        date: DateStyle::default(),
        wall_zero: None,
        extent: eventfull_view::HeldExtent::default(),
    };
    let tick_w = ruler::tick_width(p, theme);
    let rl = eventfull_view::ruler::layout(&axis, &input, &LabelFit::new(ORIENTATION, &tick_w));
    ruler::paint(p, rbody, theme, &rl);
    #[expect(clippy::cast_possible_truncation, reason = "a window of at most an hour in ns is far inside i128")]
    let span_ns = (panel.span.get() * 1e9).round() as i128;
    ruler::paint_head(p, rhead, theme, &rl, &format!("{clock_name} · {}", duration_of(span_ns, 1_000_000_000)));
    y += thick;
    for lane in panel.lanes {
        let (head, body) = cells(y, lane_px(*lane));
        p.rect_filled(head, 0.0, theme.colors.surface);
        match lane {
            Lane::Mode | Lane::Can0 => {
                p.text(
                    head.left_center() + vec2(8.0, 0.0),
                    Align2::LEFT_CENTER,
                    lane.name(),
                    theme.label_font(),
                    theme.colors.ink,
                );
                paint_events((p, lanes), theme, (&tapes.hour, &axis), *lane, body)?;
            }
            Lane::PhaseA | Lane::Iq => {
                p.text(
                    head.left_top() + vec2(8.0, 6.0),
                    Align2::LEFT_TOP,
                    lane.name(),
                    theme.label_font(),
                    theme.colors.ink,
                );
                let (reader, track, unit, channels) = match lane {
                    Lane::Iq => (&tapes.rf.reader, &tapes.rf.iq, "", Channels::Auto),
                    _ => (&tapes.hour.reader, &tapes.hour.phase_a, "A", Channels::Overlay),
                };
                let input = SeriesLaneInput {
                    budget: Default::default(),
                    digits: eventfull_view::series::Digits::DEFAULT,
                    digits_from: eventfull_view::series::DigitsFrom::Span,
                    width: eventfull_view::series::NumberWidth::Natural,
                    readout: eventfull_view::series::CursorReadout::Held,
                    end: None,
                    axis: &axis,
                    clock,
                    map: None,
                    orientation: ORIENTATION,
                    across_px: f64::from(lane_px(*lane)),
                    channels,
                    unit: unit.into(),
                    names: &[],
                    value: &ValueAxisState::default(),
                    cursor: None,
                    hover: None,
                    wrap: None,
                };
                let laid = eventfull_view::series::layout(reader, track, &input).map_err(|e| BoardError::Lane(format!("{e:?}")))?;
                if let Some(at) = laid.truncated_at {
                    return Err(BoardError::Lane(format!("{}: the read stopped at {at:?}", lane.name())));
                }
                series::paint_value_axis(p, head, ORIENTATION, theme, &laid);
                paint_lane(p, lanes, theme, &surface(body, Body::Series(&laid), &eventfull_timeline::kept::Kept::default()));
            }
        }
        y += lane_px(*lane);
    }
    Ok(())
}

/// The surface of a lane body over `body`.
fn surface<'a>(body: Rect, lane: Body<'a>, kept: &'a eventfull_timeline::kept::Kept) -> Surface<'a> {
    Surface {
        track: eventfull_store::LaneTrack::of(TrackId(0)),
        rect: body,
        clip: body,
        orientation: ORIENTATION,
        body: lane,
        layer: Layer::default(),
        focus: None,
        highlight: None,
        filter: None,
        kept,
    }
}

fn paint_events(
    (p, lanes): (&Painter, &mut dyn SurfaceProvider),
    theme: &Theme,
    (hour, axis): (&Hour, &TimeAxis),
    lane: Lane,
    body: Rect,
) -> Result<(), BoardError> {
    let track = if lane == Lane::Mode { hour.mode } else { hour.can0 };
    let own = hour.reader.event_reads(track).map_err(|e| BoardError::Lane(format!("{e:?}")))?;
    // the tape is read by itself: nothing names an item by its run
    let run = eventfull_core::RunId { record: [0; 16], nonce: 0 };
    let reads = eventfull_store::JoinedReads::new(run, own, None);
    let labels = |payload: &[u8]| {
        if lane == Lane::Mode {
            mode_labels(payload)
        } else {
            frame_labels(payload)
        }
    };
    let look = |ordinal: u64, _flags: u32, out: &mut eventfull_view::Texts| {
        // an item whose payload does not read has no label
        for l in reads.own().payload(ordinal).ok().flatten().map_or_else(Vec::new, |b| labels(&b)) {
            out.list_str(&l);
        }
    };
    let no_flags = FlagTable::new([]).map_err(|e| BoardError::Lane(format!("{e:?}")))?;
    let width = events::label_width(p, theme);
    let input = EventLaneInput {
        axis,
        clock: &hour.clock,
        map: None,
        orientation: ORIENTATION,
        across_px: f64::from(EVENT_LANE_PX),
        flags: &no_flags,
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: events::line_px(theme),
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    let laid = eventfull_view::events::layout(&reads, &input).map_err(|e| BoardError::Lane(format!("{e:?}")))?;
    if let Some(at) = laid.truncated_at {
        return Err(BoardError::Lane(format!("{}: the read stopped at {at:?}", lane.name())));
    }
    paint_lane(p, lanes, theme, &surface(body, Body::Events(&laid), &eventfull_timeline::kept::Kept::default()));
    Ok(())
}
