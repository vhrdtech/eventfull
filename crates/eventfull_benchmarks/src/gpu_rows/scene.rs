//! The rows both paths draw: series rows of frame 4's phase currents zoomed out (envelopes of min-max columns, one
//! a point) and event rows of frame 2's CAN samples (histograms, blocks, hatching, spans and diamonds, with labels),
//! laid out once and stacked down the target, time across.

use egui::{Pos2, Rect, vec2};
use eventfull_samples::EventsRun;
use eventfull_samples::can::{
    BOARD_SPAN_S, CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, frame2_run, frame2_zooms, glyph_board, name_of, run,
};
use eventfull_samples::series::frame4_phase_run;
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::events;
use eventfull_timeline::theme::Theme;
use eventfull_view::events::{CategoryBits, CountScale, EventRow, EventRowInput, FlagMasks, FlagTable, GroupGlyph};
use eventfull_view::series::{Channels, SeriesRow, SeriesRowInput, SeriesTrack};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// A row's length along time, in points: a column a point.
pub(crate) const ROW_PX: f32 = 2000.0;
/// A series row's thickness: frame 4's 72 points.
pub(crate) const SERIES_ACROSS_PX: f32 = 72.0;
/// An event row's thickness: frame 2's 40 points.
pub(crate) const EVENTS_ACROSS_PX: f32 = 40.0;

/// The kind of row a case draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Series,
    Events,
}

/// One laid-out row.
#[derive(Clone)]
pub(crate) enum Laid {
    Series(SeriesRow),
    Events(EventRow),
}

/// The rows of a frame, each with its body on the target.
pub(crate) struct Scene {
    pub(crate) rows: Vec<(Rect, Laid)>,
    /// The target's size, in points (and pixels: one pixel a point).
    pub(crate) w: u32,
    pub(crate) h: u32,
}

/// The distinct rows a scene cycles through.
pub(crate) struct Layouts {
    pub(crate) series: Vec<SeriesRow>,
    pub(crate) events: Vec<EventRow>,
}

impl Layouts {
    /// Lays out the rows with `painter`'s fonts for label widths.
    pub(crate) fn new(painter: &egui::Painter, theme: &Theme) -> Res<Layouts> {
        Ok(Layouts { series: series_rows()?, events: event_rows(painter, theme)? })
    }

    /// `n` rows of `kind` stacked down, cycling through the distinct layouts.
    pub(crate) fn scene(&self, kind: Kind, n: usize) -> Scene {
        let across = match kind {
            Kind::Series => SERIES_ACROSS_PX,
            Kind::Events => EVENTS_ACROSS_PX,
        };
        let rows = (0..n)
            .map(|k| {
                let body = Rect::from_min_size(Pos2::new(0.0, k as f32 * across), vec2(ROW_PX, across));
                let laid = match kind {
                    Kind::Series => Laid::Series(self.series[k % self.series.len()].clone()),
                    Kind::Events => Laid::Events(self.events[k % self.events.len()].clone()),
                };
                (body, laid)
            })
            .collect();
        Scene { rows, w: ROW_PX as u32, h: (n as f32 * across).ceil() as u32 }
    }
}

fn axis(clock: &eventfull_time::Clock, (start_s, span_s): (f64, f64)) -> Res<TimeAxis> {
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), start_s, span_s)?;
    let vp = Viewport::new(f64::from(ROW_PX)).ok_or("an empty viewport")?;
    Ok(TimeAxis::new(clock, w, vp, NO_SPANS, IdleMode::TrueTime)?)
}

/// Frame 4's phase currents: the whole run overlaid (with its restart), in lanes, and the first load step overlaid.
fn series_rows() -> Res<Vec<SeriesRow>> {
    let run = frame4_phase_run(4)?;
    let track = SeriesTrack::open(run.chain(), run.track())?;
    let clock = run.clock();
    let mut out = Vec::new();
    for (window, channels) in [
        ((0.0, 20.0), Channels::Overlay),
        ((0.0, 20.0), Channels::Lanes),
        ((2.0, 7.0), Channels::Overlay),
    ] {
        let axis = axis(clock, window)?;
        let input = SeriesRowInput {
            axis: &axis,
            clock,
            orientation: Orientation::Horizontal,
            across_px: f64::from(SERIES_ACROSS_PX),
            channels,
            unit: "A",
            cursor: None,
        };
        let row = eventfull_view::series::layout(run.chain(), &track, &input)?;
        if row.envelopes.is_empty() {
            return Err("a zoomed-out series row without envelopes".into());
        }
        out.push(row);
    }
    Ok(out)
}

/// Frame 2's glyph board in each group glyph, then its run's bursts as groups and single frames with labels.
fn event_rows(painter: &egui::Painter, theme: &Theme) -> Res<Vec<EventRow>> {
    let flags = FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })
        .and_then(|t| t.with_category(CategoryBits { shift: CATEGORY_SHIFT, width: CATEGORY_WIDTH }))?;
    let board = run(&glyph_board())?;
    let frame2 = frame2_run(2)?;
    let zooms = frame2_zooms(2);
    let width = events::label_width(painter, theme);
    let lay = |run: &EventsRun, window: (f64, f64), glyph: GroupGlyph| -> Res<EventRow> {
        let reads = run.reads()?;
        let look = |o: u64, _: u32| name_of(&reads, o).map_or_else(|_| Vec::new(), |n| n.labels);
        let axis = axis(run.clock(), window)?;
        let input = EventRowInput {
            axis: &axis,
            clock: run.clock(),
            orientation: Orientation::Horizontal,
            across_px: f64::from(EVENTS_ACROSS_PX),
            flags: &flags,
            glyph,
            scale: CountScale::default(),
            labels: true,
            width: &width,
            line_px: events::line_px(theme),
            look: &look,
            explain: false,
        };
        Ok(eventfull_view::events::layout(&reads, &input)?)
    };
    let mut out = Vec::new();
    for glyph in [GroupGlyph::Histogram, GroupGlyph::Block, GroupGlyph::Hatched] {
        out.push(lay(&board, (0.0, BOARD_SPAN_S), glyph)?);
    }
    for z in [1, 2, 3] {
        let zoom = zooms.get(z).ok_or("frame 2's zooms")?;
        out.push(lay(&frame2, (zoom.start_s, zoom.span_s), GroupGlyph::Histogram)?);
    }
    Ok(out)
}
