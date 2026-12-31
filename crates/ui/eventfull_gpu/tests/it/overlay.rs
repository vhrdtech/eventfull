//! The debug overlay (TL-68) over frame 2's event lane and frame 4's series lane, as kittest snapshots in both themes
//! and both orientations: chunk lines, the level strip, the stretch strip and the one-line readout strip beside the
//! lane, no text over the lane's data; in the layout and memory styles (TL-76) the bands under the lane: pieces, chunks,
//! the summary levels, the memory total, with their names and scales in the lane's head and a legend, over a long
//! run of 1 200 000 frames too. The layout
//! pins no time: the boards pass no measured time, so they are the same on every run. The texts are pinned by
//! eventfull_view's tests; these show the looks.

use std::sync::OnceLock;

use egui::{Align2, LayerId, Painter, Rect, Ui, pos2, vec2};
use egui_kittest::SnapshotOptions;
use eventfull_datagen::series::FRAME4_SPAN;
use eventfull_samples::EventsRun;
use eventfull_samples::can::{CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, frame2_run, frame2_zooms};
use eventfull_samples::series::{SeriesRun, frame4_phase_run};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::theme::{self, Theme};
use eventfull_timeline::{events, overlay};
use eventfull_view::events::{CategoryBits, CountScale, EventLaneInput, FlagMasks, FlagTable, GroupGlyph};
use eventfull_view::overlay::{LaneCost, LaneOverlay, OverlaySettings, OverlayStyle};
use eventfull_view::series::{Channels, SeriesLaneInput, SeriesTrack};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

/// The header cell, along a horizontal lane and above a vertical one.
const HEAD_H_PX: f32 = 120.0;
const HEAD_V_PX: f32 = 90.0;
/// The body's length.
const BODY_H_PX: f32 = 1320.0;
const BODY_V_PX: f32 = 600.0;
/// The lane's thickness, the readout strip under a lane with time across included.
const LANE_H_PX: f32 = 110.0;
const LANE_V_PX: f32 = 240.0;
/// A panel's caption, and the gap after a panel.
const CAPTION_PX: f32 = 18.0;
const GAP: f32 = 10.0;

fn can() -> &'static FlagTable {
    static T: OnceLock<FlagTable> = OnceLock::new();
    T.get_or_init(|| {
        FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })
            .and_then(|t| t.with_category(CategoryBits { shift: CATEGORY_SHIFT, width: CATEGORY_WIDTH }))
            .expect("bits under 32")
    })
}

fn frame2() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| frame2_run(2).expect("frame 2's run"))
}

/// A busy bus of 1 200 000 frames, in about 300 chunks; read from a copy of its own, so the boards are the same
/// whether this process wrote the samples cache's copy or found it there.
fn long() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| {
        let cached = eventfull_samples::can::busy_run(10, (0.002, 12.0, 0.0), 1_200_000).expect("the long run");
        cached.copied().expect("the long run copied")
    })
}

/// The long run's length in seconds, its last start included.
fn long_span_s() -> f64 {
    let (_, last) = long().reads().expect("reads").extent().expect("items");
    (last + 1) as f64 / 1e9
}

fn phase() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        let run = frame4_phase_run(4).expect("frame 4's phase run");
        let t = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
        (run, t)
    })
}

/// What a panel shows.
#[derive(Clone, Copy)]
enum Shown {
    /// Frame 2's zoom `k`.
    Events(usize),
    /// The long run whole.
    Long,
    /// Frame 4's phase run from a second for seconds.
    Series(f64, f64),
}

fn on(style: OverlayStyle) -> OverlaySettings {
    OverlaySettings { on: true, style, ..OverlaySettings::default() }
}

/// A panel's lane thickness in `style`: the lane's own and the bands under it.
fn lane_px(theme: &Theme, o: Orientation, style: OverlayStyle) -> f32 {
    let base = match o {
        Orientation::Horizontal => LANE_H_PX,
        Orientation::Vertical => LANE_V_PX,
    };
    base + overlay::lane_bands_px(theme, on(style))
}

fn axis(clock: &eventfull_time::Clock, (start_s, span_s): (f64, f64), len: f64) -> TimeAxis {
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("a window");
    TimeAxis::new(clock, w, Viewport::new(len).expect("positive"), NO_SPANS, IdleMode::TrueTime).expect("an axis")
}

/// The lane of `shown` and its overlay in `style` painted at `origin`; the overlay.
fn panel(p: &Painter, theme: &Theme, (o, style): (Orientation, OverlayStyle), origin: egui::Pos2, shown: Shown) -> LaneOverlay {
    let thick = lane_px(theme, o, style);
    let (head, body) = match o {
        Orientation::Horizontal => (
            Rect::from_min_size(origin, vec2(HEAD_H_PX, thick)),
            Rect::from_min_size(origin + vec2(HEAD_H_PX, 0.0), vec2(BODY_H_PX, thick)),
        ),
        Orientation::Vertical => (
            Rect::from_min_size(origin, vec2(thick, HEAD_V_PX)),
            Rect::from_min_size(origin + vec2(0.0, HEAD_V_PX), vec2(thick, BODY_V_PX)),
        ),
    };
    let (body, strip) = overlay::readout_strip(body, o, theme);
    let (body, under) = overlay::split_lane(body, o, theme, on(style));
    let (head, head_under) = overlay::split_lane(head, o, theme, on(style));
    let (len, across) = match o {
        Orientation::Horizontal => (f64::from(body.width()), f64::from(body.height())),
        Orientation::Vertical => (f64::from(body.height()), f64::from(body.width())),
    };
    p.rect_filled(head, 0.0, theme.colors.surface);
    let name = |t: &str| p.text(head.left_top() + vec2(6.0, 6.0), Align2::LEFT_TOP, t, theme.label_font(), theme.colors.ink);
    // no time measured: the boards are the same on every run
    let cost = |reads, stamp| LaneCost { layout_time: None, reads, stamp };
    let lane = |ov: &LaneOverlay| {
        overlay::paint(p, body, o, theme, ov);
        overlay::paint_lane(p, under, o, theme, on(style), &ov.lane);
        overlay::paint_lane_head(p, head_under, o, theme, on(style), &ov.lane);
        overlay::paint_readout(p, strip, theme, ov);
    };
    match shown {
        Shown::Events(_) | Shown::Long => {
            name("can0");
            let (run, window) = match shown {
                Shown::Events(k) => (frame2(), (frame2_zooms(2)[k].start.get(), frame2_zooms(2)[k].span.get())),
                _ => (long(), (0.0, long_span_s())),
            };
            let a = axis(run.clock(), window, len);
            let reads = run.reads().expect("reads");
            let width = events::label_width(p, theme);
            let none = |_: u64, _: u32, _: &mut eventfull_view::Texts| {};
            let input = EventLaneInput {
                axis: &a,
                clock: run.clock(),
                map: None,
                orientation: o,
                across_px: across,
                flags: can(),
                glyph: GroupGlyph::Histogram,
                scale: CountScale::default(),
                labels: false,
                width: &width,
                line_px: events::line_px(theme),
                look: &none,
                shown_at: None,
                explain: true,
                rows: None,
            };
            let before = reads.own().counters();
            let drawn = eventfull_view::events::layout(&reads, &input).expect("a lane");
            let c = cost(Some(reads.own().counters().since(&before)), None);
            crate::paint_events(p, body, o, theme, &drawn);
            let ov = eventfull_view::overlay::events(reads.own(), &drawn, (&a, run.clock()), on(style), c);
            lane(&ov);
            ov
        }
        Shown::Series(start, span) => {
            name("phase");
            let (run, track) = phase();
            let a = axis(run.clock(), (start, span), len);
            let input = SeriesLaneInput {
                budget: Default::default(),
                digits: eventfull_view::series::Digits::DEFAULT,
                digits_from: eventfull_view::series::DigitsFrom::Span,
                width: eventfull_view::series::NumberWidth::Natural,
                readout: eventfull_view::series::CursorReadout::Held,
                end: None,
                axis: &a,
                clock: run.clock(),
                map: None,
                orientation: o,
                across_px: across,
                channels: Channels::Overlay,
                unit: "A".into(),
                names: &[],
                value: &Default::default(),
                cursor: None,
                hover: None,
                wrap: None,
            };
            let stamp = run.chain().series_reads(track.track()).expect("series").stamp();
            let drawn = eventfull_view::series::layout(run.chain(), track, &input).expect("a lane");
            crate::paint_series(p, body, o, theme, &drawn);
            let ov = eventfull_view::overlay::series(run.chain(), track, &drawn, (&a, run.clock()), on(style), cost(None, Some(stamp)))
                .expect("an overlay");
            lane(&ov);
            ov
        }
    }
}

const PANELS: [(Shown, &str); 5] = [
    (Shown::Events(0), "Event row, whole run: cells from the item tree"),
    (Shown::Events(2), "Event row, zoomed in: sums and items"),
    (Shown::Series(0.0, FRAME4_SPAN.get()), "Series row, zoomed out: summary nodes"),
    (Shown::Series(14.45, 0.003), "Series row, zoomed in: samples"),
    (Shown::Long, "Event lane, a long run of 1 200 000 frames whole"),
];

fn panel_across(theme: &Theme, o: Orientation, style: OverlayStyle) -> f32 {
    CAPTION_PX + GAP + lane_px(theme, o, style)
}

fn board(ui: &Ui, theme: &Theme, o: Orientation, style: OverlayStyle) {
    if !theme::install_fonts(ui.ctx()) {
        return;
    }
    let p = ui.ctx().layer_painter(LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    for (k, (shown, caption)) in PANELS.iter().enumerate() {
        let at = k as f32 * panel_across(theme, o, style);
        let (c, origin) = match o {
            Orientation::Horizontal => (pos2(4.0, at), pos2(0.0, at + CAPTION_PX)),
            Orientation::Vertical => (pos2(at + 4.0, 0.0), pos2(at, CAPTION_PX)),
        };
        p.text(c, Align2::LEFT_TOP, *caption, theme.ui_font(), theme.colors.ink);
        let ov = panel(&p, theme, (o, style), origin, *shown);
        assert!(!ov.texts.is_empty(), "{caption}: facts");
        assert_eq!(ov.lane.is_empty(), style == OverlayStyle::Facts, "{caption}");
    }
}

fn snapshot(theme: &Theme, (o, style): (Orientation, OverlayStyle), name: &str) {
    let theme = *theme;
    let across = PANELS.len() as f32 * panel_across(&theme, o, style);
    let size = match o {
        Orientation::Horizontal => vec2(HEAD_H_PX + BODY_H_PX, across),
        Orientation::Vertical => vec2(across, CAPTION_PX + HEAD_V_PX + BODY_V_PX + overlay::readout_px(&theme)),
    };
    let (builder, render_state) = crate::gpu_harness();
    let mut h = builder
        .with_size(size)
        .build_ui(crate::with_lanes(render_state, move |ui| board(ui, &theme, o, style)));
    h.run();
    h.snapshot_options(name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

#[test]
fn overlay_h_light() {
    snapshot(&Theme::LIGHT, (Orientation::Horizontal, OverlayStyle::Facts), "overlay_h_light");
}

#[test]
fn overlay_h_dark() {
    snapshot(&Theme::DARK, (Orientation::Horizontal, OverlayStyle::Facts), "overlay_h_dark");
}

#[test]
fn overlay_v_light() {
    snapshot(&Theme::LIGHT, (Orientation::Vertical, OverlayStyle::Facts), "overlay_v_light");
}

#[test]
fn overlay_v_dark() {
    snapshot(&Theme::DARK, (Orientation::Vertical, OverlayStyle::Facts), "overlay_v_dark");
}

#[test]
fn overlay_layout_h_light() {
    snapshot(&Theme::LIGHT, (Orientation::Horizontal, OverlayStyle::Layout), "overlay_layout_h_light");
}

#[test]
fn overlay_layout_h_dark() {
    snapshot(&Theme::DARK, (Orientation::Horizontal, OverlayStyle::Layout), "overlay_layout_h_dark");
}

#[test]
fn overlay_layout_v_light() {
    snapshot(&Theme::LIGHT, (Orientation::Vertical, OverlayStyle::Layout), "overlay_layout_v_light");
}

#[test]
fn overlay_layout_v_dark() {
    snapshot(&Theme::DARK, (Orientation::Vertical, OverlayStyle::Layout), "overlay_layout_v_dark");
}

#[test]
fn overlay_memory_h_light() {
    snapshot(&Theme::LIGHT, (Orientation::Horizontal, OverlayStyle::Memory), "overlay_memory_h_light");
}

#[test]
fn overlay_memory_h_dark() {
    snapshot(&Theme::DARK, (Orientation::Horizontal, OverlayStyle::Memory), "overlay_memory_h_dark");
}

#[test]
fn overlay_memory_v_light() {
    snapshot(&Theme::LIGHT, (Orientation::Vertical, OverlayStyle::Memory), "overlay_memory_v_light");
}

#[test]
fn overlay_memory_v_dark() {
    snapshot(&Theme::DARK, (Orientation::Vertical, OverlayStyle::Memory), "overlay_memory_v_dark");
}

/// Off, the overlay is empty and asks the store nothing: the lane's reads count the same as with no overlay at all.
#[test]
fn off_draws_nothing_and_reads_nothing() {
    let run = frame2();
    let reads = run.reads().expect("reads");
    let a = axis(run.clock(), (0.0, 120.0), f64::from(BODY_H_PX));
    let lane = eventfull_view::events::EventLane::default();
    let before = reads.own().counters();
    let ov = eventfull_view::overlay::events(reads.own(), &lane, (&a, run.clock()), OverlaySettings::default(), LaneCost::default());
    assert_eq!(ov, LaneOverlay::default());
    assert_eq!(reads.own().counters(), before);
}

/// Frame 2's whole run in the layout style on a lane `len` long: its overlay, the lane laid out without a painter.
fn layout_overlay(o: Orientation, len: f64, across: f64) -> LaneOverlay {
    let run = frame2();
    let a = axis(run.clock(), (0.0, 120.0), len);
    let reads = run.reads().expect("reads");
    let none = |_: u64, _: u32, _: &mut eventfull_view::Texts| {};
    let input = EventLaneInput {
        axis: &a,
        clock: run.clock(),
        map: None,
        orientation: o,
        across_px: across,
        flags: can(),
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: false,
        width: &|t: &str| t.len() as f64 * 6.6,
        line_px: 14.0,
        look: &none,
        shown_at: None,
        explain: true,
        rows: None,
    };
    let lane = eventfull_view::events::layout(&reads, &input).expect("a lane");
    eventfull_view::overlay::events(reads.own(), &lane, (&a, run.clock()), on(OverlayStyle::Layout), LaneCost::default())
}

/// In both orientations the hover readout under the lane is that of the box under the pointer: a piece's, a chunk's,
/// the top pyramid lane's caption with its block's readout; nothing off the bands.
#[test]
fn lane_hover_reads_the_box_under_the_pointer() {
    let theme = Theme::LIGHT;
    let z = theme.sizes;
    let s = on(OverlayStyle::Layout);
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let thick = lane_px(&theme, o, OverlayStyle::Layout);
        let body = match o {
            Orientation::Horizontal => Rect::from_min_size(pos2(0.0, 0.0), vec2(BODY_H_PX, thick)),
            Orientation::Vertical => Rect::from_min_size(pos2(0.0, 0.0), vec2(thick, BODY_V_PX)),
        };
        let (body, _) = overlay::readout_strip(body, o, &theme);
        let (body, under) = overlay::split_lane(body, o, &theme, s);
        let (len, across) = match o {
            Orientation::Horizontal => (body.width(), body.height()),
            Orientation::Vertical => (body.height(), body.width()),
        };
        let ov = layout_overlay(o, f64::from(len), f64::from(across));
        let at = |along: f64, across: f32| match o {
            Orientation::Horizontal => pos2(under.left() + along as f32, under.top() + across),
            Orientation::Vertical => pos2(under.left() + across, under.top() + along as f32),
        };
        let hover = |along: f64, across: f32| overlay::lane_hover(under, o, &theme, s, &ov.lane, at(along, across));
        let band = ov.lane.chunks.as_ref().expect("the chunk band");
        let b = band.boxes.get(3).expect("a fourth chunk");
        let mid = f64::midpoint(b.along0, b.along1);
        let chunks = z.overlay_piece_px + z.overlay_gap_px;
        assert_eq!(hover(mid, chunks + z.overlay_chunk_px / 2.0), b.readout(), "{o:?}");
        assert!(hover(mid, chunks + z.overlay_chunk_px / 2.0)[0].starts_with("chunk at source 0 +"), "{o:?}");
        assert_eq!(hover(mid, z.overlay_piece_px / 2.0), ["piece 0", "21 chunks in the window"], "{o:?}");
        let top = ov.lane.pyramid.first().expect("the top lane");
        let pyramid = chunks + z.overlay_chunk_px + z.overlay_gap_px;
        let t = hover(top.boxes[0].along0 + 0.5, pyramid + 1.0);
        assert_eq!(t[0], top.caption(), "{o:?}");
        assert_eq!(t[1..], top.boxes[0].readout()[..], "{o:?}");
        assert!(hover(mid, -1.0).is_empty() && hover(-5.0, chunks + 1.0).is_empty(), "{o:?}");
    }
}
