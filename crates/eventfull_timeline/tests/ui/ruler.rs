//! The time ruler (E2): frame 12 and v12 as kittest snapshots, in both themes and both orientations.
//!
//! Put each PNG beside the frame's: `ruler_zooms_h_*` ↔ `12-ruler-wide-*.svg` (panels A, B, C, five zooms),
//! `ruler_extras_h_*` ↔ its idle and second-clock panels; `ruler_zooms_v_*` and `ruler_extras_v_*` ↔ `v12-ruler-*`.

use crate::cpu_harness;
use std::cell::RefCell;

use egui::{LayerId, Painter, Rect, Ui, pos2, vec2};
use egui_kittest::SnapshotOptions;
use egui_kittest::kittest::Queryable as _;
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockMap, ClockOrigin, FloatSecs, MapSegment, Rate, Ratio64, Tick, TickSpan};
use eventfull_timeline::ruler;
use eventfull_timeline::theme::{self, Theme};
use eventfull_view::ruler::{DateStyle, LabelFit, OffsetReference, RulerInput, RulerLayout, RulerSize, RulerStyle, Scale};
use eventfull_view::time_text::duration_of;
use eventfull_view::{IdleMode, NO_SPANS, Orientation, Spans, TimeAxis, Viewport, Window};
use exact_units::Magnitude;

/// 18 Nov 2026 12:03:14 UTC in ns since the Unix epoch.
const BASE: i64 = 1_795_003_394_000_000_000;
/// The cursor every zoom centres on: the CRC burst of frame 1, 452.8374 ms past BASE.
const CURSOR: i64 = BASE + 452_837_400;
/// Frame 12's five spans, off-round so some levels are caught half grown.
const SPANS: [f64; 5] = [540.0, 24.0, 0.18, 0.0026, 0.000_034];
const GAP: f32 = 8.0;
const HEAD_H_PX: f32 = 200.0;
const BODY_H_PX: f32 = 1350.0;
const HEAD_V_PX: f32 = 64.0;
const BODY_V_PX: f32 = 600.0;

fn utc() -> Clock {
    Clock::with_tick_resolution(ClockKey(1), ClockOrigin::UnixEpoch, Rate::new(Magnitude::pow10(9)), "host".to_owned()).expect("valid")
}

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

fn offset(k: f64) -> i64 {
    (k * 1e9).round() as i64
}

/// What frame 12 marks at `span_s`: the cursor, a selection and two markers that scale with the span, data around.
struct Marks {
    selection: TickSpan,
    markers: [(Tick, u32); 2],
    data: Spans,
}

fn marks(span_s: f64) -> Marks {
    let k = span_s / 0.2;
    Marks {
        selection: span(CURSOR - offset(0.0158 * k), CURSOR + offset(0.0077 * k)),
        markers: [(Tick(CURSOR - offset(0.33 * span_s)), 1), (Tick(CURSOR + offset(0.06 * span_s)), 2)],
        data: Spans::new([span(CURSOR - offset(span_s), CURSOR + offset(span_s))]),
    }
}

/// The window of `span_s` around the cursor, 55 % before it.
fn window(span_s: f64) -> Window {
    Window::new(AxisAnchor::new(ClockKey(1), Tick(CURSOR)), FloatSecs::of(-0.55 * span_s), FloatSecs::of(span_s)).expect("valid")
}

fn len(body: Rect, o: Orientation) -> f64 {
    f64::from(match o {
        Orientation::Horizontal => body.width(),
        Orientation::Vertical => body.height(),
    })
}

/// One ruler at `head` and `body`.
struct Slot {
    head: Rect,
    body: Rect,
    o: Orientation,
}

thread_local! {
    /// The layouts the last board drew, in order.
    static DRAWN: RefCell<Vec<RulerLayout>> = const { RefCell::new(Vec::new()) };
}

/// One ruler with its live head cell.
fn draw(ui: &Ui, p: &Painter, theme: &Theme, at: &Slot, axis: &TimeAxis, input: &RulerInput, clock: &str) {
    let width = ruler::tick_width(p, theme);
    let layout = eventfull_view::ruler::layout(axis, input, &LabelFit::new(at.o, &width));
    ruler::paint(p, at.body, theme, &layout);
    ruler::show_head(ui, p, at.head, theme, &layout, clock, &mut layout.style.clone());
    DRAWN.with(|d| d.borrow_mut().push(layout));
}

/// Where the ruler number `i` of thickness `thick` goes: a row (horizontal) or a column (vertical) after `at`.
fn place(o: Orientation, at: f32, thick: f32) -> (Rect, Rect) {
    match o {
        Orientation::Horizontal => (
            Rect::from_min_size(pos2(0.0, at), vec2(HEAD_H_PX, thick)),
            Rect::from_min_size(pos2(HEAD_H_PX, at), vec2(BODY_H_PX, thick)),
        ),
        Orientation::Vertical => (
            Rect::from_min_size(pos2(at, 0.0), vec2(thick, HEAD_V_PX)),
            Rect::from_min_size(pos2(at, HEAD_V_PX), vec2(thick, BODY_V_PX)),
        ),
    }
}

/// The three styles at five zooms each.
fn zooms(ui: &Ui, theme: &Theme, o: Orientation) {
    if !theme::install_fonts(ui.ctx()) {
        return;
    }
    let p = ui.ctx().layer_painter(LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    let clock = utc();
    let mut at = 0.0;
    for style in RulerStyle::ALL {
        let thick = ruler::thickness(theme, style, o);
        for span_s in SPANS {
            let (head, body) = place(o, at, thick);
            let vp = Viewport::new(len(body, o)).expect("positive");
            let axis = TimeAxis::new(&clock, window(span_s), vp, NO_SPANS, IdleMode::Folded).expect("axis");
            let m = marks(span_s);
            let input = RulerInput {
                style,
                clock: &clock,
                cursor: Some(Tick(CURSOR)),
                selection: Some(m.selection),
                markers: &m.markers,
                data: &m.data,
                idle: NO_SPANS,
                reference: OffsetReference::CursorElseStart,
                played_from: None,
                looping: false,
                date: DateStyle::default(),
                wall_zero: None,
                extent: eventfull_view::HeldExtent::default(),
            };
            draw(
                ui,
                &p,
                theme,
                &Slot { head, body, o },
                &axis,
                &input,
                &format!("host · {}", duration_of(i128::from(offset(span_s)), 1_000_000_000)),
            );
            at += thick + GAP;
        }
    }
}

/// Idle folded and in true time; a device clock through its map with a jump; a clock without a map on its own.
fn extras(ui: &Ui, theme: &Theme, o: Orientation) {
    if !theme::install_fonts(ui.ctx()) {
        return;
    }
    let p = ui.ctx().layer_painter(LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    let host = utc();
    let style = RulerStyle::Instrument;
    let thick = ruler::thickness(theme, style, o);
    let mut at = 0.0;
    // 60 s with 34.7 s idle, folded then in true time
    let w60 = Window::new(AxisAnchor::new(ClockKey(1), Tick(BASE)), FloatSecs::of(0.0), FloatSecs::of(60.0)).expect("valid");
    let idle = Spans::new([span(BASE + 10_000_000_000, BASE + 44_700_000_000)]);
    let data = Spans::new([
        span(BASE, BASE + 10_000_000_000),
        span(BASE + 44_700_000_000, BASE + 60_000_000_000),
    ]);
    for (mode, name) in [(IdleMode::Folded, "host · idle folded"), (IdleMode::TrueTime, "host · true time")] {
        let (head, body) = place(o, at, thick);
        let axis = TimeAxis::new(&host, w60, Viewport::new(len(body, o)).expect("positive"), &idle, mode).expect("axis");
        let input = RulerInput {
            style,
            clock: &host,
            cursor: Some(Tick(BASE + 5_000_000_000)),
            selection: None,
            markers: &[],
            data: &data,
            idle: &idle,
            reference: OffsetReference::CursorElseStart,
            played_from: None,
            looping: false,
            date: DateStyle::default(),
            wall_zero: None,
            extent: eventfull_view::HeldExtent::default(),
        };
        draw(ui, &p, theme, &Slot { head, body, o }, &axis, &input, name);
        at += thick + GAP;
    }
    // the host ruler at 180 ms and dev0 through its map under it, with a +1.8 ms jump
    let comb_thick = match o {
        Orientation::Horizontal => theme.sizes.clock_comb_px,
        Orientation::Vertical => 84.0,
    };
    let (head, body) = place(o, at, thick);
    let axis =
        TimeAxis::new(&host, window(0.18), Viewport::new(len(body, o)).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
    let m = marks(0.18);
    let input = RulerInput {
        style,
        clock: &host,
        cursor: Some(Tick(CURSOR)),
        selection: Some(m.selection),
        markers: &m.markers,
        data: &m.data,
        idle: NO_SPANS,
        reference: OffsetReference::CursorElseStart,
        played_from: None,
        // TL-212: the selection loops: solid edges, the accent bar, the loop mark on the playhead's flag
        looping: true,
        date: DateStyle::default(),
        wall_zero: None,
        extent: eventfull_view::HeldExtent::default(),
    };
    draw(ui, &p, theme, &Slot { head, body, o }, &axis, &input, "host · wall UTC");
    at += thick;
    let dev =
        Clock::with_tick_resolution(ClockKey(2), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "dev0".to_owned()).expect("valid");
    let (d0, h0) = (1_234_003_700_000i64, BASE + 400_000_000);
    let cut = d0 + 62_500_000;
    let s1 = MapSegment::new(
        Tick(d0 - 1_000_000_000),
        Some(Tick(cut)),
        Tick(h0 - 1_000_000_000),
        Ratio64::new(1, 1).expect("ratio"),
        0,
    )
    .expect("segment");
    let s2 = MapSegment::offset(Tick(cut + 1_800_000), Tick(h0 + 62_500_000));
    let map = ClockMap::new(ClockKey(2), ClockKey(1), vec![s1, s2]).expect("map");
    let width = ruler::tick_width(&p, theme);
    let fit = LabelFit::new(o, &width);
    let (head, body) = place(o, at, comb_thick);
    ruler::paint_clock_comb(&p, body, o, theme, &eventfull_view::ruler::mapped_comb(&axis, &host, &dev, &map, &fit));
    ruler::paint_clock_head(&p, (head, o), theme, "dev0 · boot 7", "through map v3");
    at += comb_thick + GAP;
    // a clock without a map: its own comb on its own time
    let rf =
        Clock::with_tick_resolution(ClockKey(3), ClockOrigin::MediaStart, Rate::new(Magnitude::pow10(9)), "rf0".to_owned()).expect("valid");
    let own = Window::new(AxisAnchor::new(ClockKey(3), Tick(1_234_300_000_000)), FloatSecs::of(0.0), FloatSecs::of(0.18)).expect("valid");
    let (head, body) = place(o, at, comb_thick);
    let axis = TimeAxis::new(&rf, own, Viewport::new(len(body, o)).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
    ruler::paint_clock_comb(&p, body, o, theme, &eventfull_view::ruler::own_comb(&axis, &rf, &fit));
    ruler::paint_clock_head(&p, (head, o), theme, "rf0 · capture", "no map · own origin");
}

fn extent(o: Orientation, across: f32) -> egui::Vec2 {
    match o {
        Orientation::Horizontal => vec2(HEAD_H_PX + BODY_H_PX, across),
        Orientation::Vertical => vec2(across, HEAD_V_PX + BODY_V_PX),
    }
}

fn snapshot(name: &str, size: egui::Vec2, board: impl FnMut(&mut Ui) + 'static) {
    let mut h = cpu_harness().with_size(size).build_ui(board);
    h.run();
    h.snapshot_options(name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

fn zooms_across(theme: &Theme, o: Orientation) -> f32 {
    RulerStyle::ALL.iter().map(|s| 5.0 * (ruler::thickness(theme, *s, o) + GAP)).sum()
}

fn zooms_board(theme: &Theme, o: Orientation, name: &str) {
    let theme = *theme;
    snapshot(name, extent(o, zooms_across(&theme, o)), move |ui| zooms(ui, &theme, o));
}

fn extras_board(theme: &Theme, o: Orientation, name: &str) {
    let theme = *theme;
    let (ruler_px, comb_px) = match o {
        Orientation::Horizontal => (52.0, theme.sizes.clock_comb_px),
        Orientation::Vertical => (160.0, 84.0),
    };
    snapshot(name, extent(o, 3.0 * (ruler_px + GAP) + 2.0 * comb_px), move |ui| extras(ui, &theme, o));
}

#[test]
fn ruler_zooms_h_light() {
    zooms_board(&Theme::LIGHT, Orientation::Horizontal, "ruler_zooms_h_light");
}

#[test]
fn ruler_zooms_h_dark() {
    zooms_board(&Theme::DARK, Orientation::Horizontal, "ruler_zooms_h_dark");
}

#[test]
fn ruler_zooms_v_light() {
    zooms_board(&Theme::LIGHT, Orientation::Vertical, "ruler_zooms_v_light");
}

#[test]
fn ruler_zooms_v_dark() {
    zooms_board(&Theme::DARK, Orientation::Vertical, "ruler_zooms_v_dark");
}

#[test]
fn ruler_extras_h_light() {
    extras_board(&Theme::LIGHT, Orientation::Horizontal, "ruler_extras_h_light");
}

#[test]
fn ruler_extras_h_dark() {
    extras_board(&Theme::DARK, Orientation::Horizontal, "ruler_extras_h_dark");
}

#[test]
fn ruler_extras_v_light() {
    extras_board(&Theme::LIGHT, Orientation::Vertical, "ruler_extras_v_light");
}

#[test]
fn ruler_extras_v_dark() {
    extras_board(&Theme::DARK, Orientation::Vertical, "ruler_extras_v_dark");
}

/// A click on a cell of the head's switch picks that style.
#[test]
fn the_head_switch_picks_a_style() {
    let picked = std::rc::Rc::new(std::cell::Cell::new(None));
    let out = picked.clone();
    let mut h = cpu_harness().with_size(vec2(400.0, 60.0)).build_ui(move |ui| {
        if !theme::install_fonts(ui.ctx()) {
            return;
        }
        let theme = Theme::LIGHT;
        let clock = utc();
        let head = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 52.0));
        let axis = TimeAxis::new(&clock, window(0.18), Viewport::new(200.0).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
        let input = RulerInput {
            style: RulerStyle::Instrument,
            clock: &clock,
            cursor: None,
            selection: None,
            markers: &[],
            data: NO_SPANS,
            idle: NO_SPANS,
            reference: OffsetReference::CursorElseStart,
            played_from: None,
            looping: false,
            date: DateStyle::default(),
            wall_zero: None,
            extent: eventfull_view::HeldExtent::default(),
        };
        let width = ruler::tick_width(ui.painter(), &theme);
        let layout = eventfull_view::ruler::layout(&axis, &input, &LabelFit::new(Orientation::Horizontal, &width));
        let mut style = layout.style;
        if ruler::show_head(ui, ui.painter(), head, &theme, &layout, "host", &mut style) {
            out.set(Some(style));
        }
    });
    h.run();
    h.get_by_label("ruler style C").click();
    h.run();
    assert_eq!(picked.get(), Some(RulerStyle::Compact));
}

/// Frame 12's five zooms in style A as text: the prefix, the wall labels, the offset labels, the landmarks and the
/// cursor flag, laid out with the tick font's widths. The snapshots show the looks; this pins every digit.
fn zoom_texts(o: Orientation) -> Vec<String> {
    DRAWN.with(|d| d.borrow_mut().clear());
    let mut h = cpu_harness().with_size(extent(o, zooms_across(&Theme::LIGHT, o))).build_ui(move |ui| {
        DRAWN.with(|d| d.borrow_mut().clear());
        zooms(ui, &Theme::LIGHT, o);
    });
    h.run();
    let drawn = DRAWN.with(|d| d.borrow().clone());
    drawn
        .iter()
        .take(SPANS.len())
        .map(|l| {
            let of = |s: Scale| l.labels.iter().filter(|x| x.scale == s).map(|x| x.text.as_str()).collect::<Vec<_>>().join(" ");
            let marks = l.landmarks.iter().map(|m| m.text.replace('\n', "/")).collect::<Vec<_>>().join(" ");
            let flag = l.cursor.as_ref().map_or("", |c| c.text.as_str());
            format!("{} | {} | {} | {marks} | {flag}", l.prefix, of(Scale::Wall), of(Scale::Offset)).replace('\u{2009}', "_")
        })
        .collect()
}

#[test]
fn ruler_zooms_texts_h() {
    let got = zoom_texts(Orientation::Horizontal);
    assert_eq!(got, ZOOMS_H);
}

#[test]
fn ruler_zooms_texts_v() {
    let got = zoom_texts(Orientation::Vertical);
    assert_eq!(got, ZOOMS_V);
}

/// Frame 12's texts, horizontal, 1350 points: 540 s, 24 s, 180 ms, 2.6 ms, 34 µs.
const ZOOMS_H: [&str; 5] = [
    "18 Nov 2026  | 11:58:30 11:59:00 11:59:30 12:00:00 12:00:30 12:01:00 12:01:30 12:02:00 12:04:00 12:04:30 12:05:00 12:05:30 12:06:00 12:06:30 12:07:00 | −4 min −2 min +1 min +2 min +3 min | Δ 1 min 03.450 s −42.66 s +20.79 s M1 ~−2 min 58 s | 12:03:14.452_837_400",
    "18 Nov 2026 12: | 03:02 03:03 03:04 03:05 03:06 03:07 03:08 03:09 03:10 03:11 03:12 03:13 03:16 03:17 03:18 03:19 03:20 03:21 03:22 03:23 03:24 | −12 s −11 s −10 s −9 s −7 s −6 s −5 s −4 s +3 s +4 s +5 s +6 s +7 s +8 s +9 s +10 s | Δ 2.820 s ~−1.90 s +924 ms M1 −7.92 s | 12:03:14.452_837_400",
    "18 Nov 2026 12:03: | 14.360 14.370 14.380 14.390 14.400 14.410 14.420 14.430 14.470 14.480 14.490 14.500 14.510 14.520 14.530 | −90 ms −80 ms −70 ms −50 ms −40 ms −30 ms +20 ms +30 ms +40 ms +50 ms +60 ms +70 ms | Δ 21.150 ms · 47.28 Hz −14.22 ms +6.93 ms M1 −59.4 ms | 12:03:14.452_837_400",
    "18 Nov 2026 12:03:14. | 451_500 452_000 452_500 453_500 | −1 ms −500 µs +500 µs +1 ms | Δ 305.500 µs · 3.27 kHz −205.4 µs +100.1 µs M1 −858 µs | 12:03:14.452_837_400",
    "18 Nov 2026 12:03:14. | 452_820 452_825 452_830 452_840 452_845 452_850 | −15 µs −5 µs +5 µs +10 µs | Δ 3.995 µs · 250.31 kHz ~−2.69 µs ~+1.31 µs M1 −11.22 µs | 12:03:14.452_837_400",
];
/// Frame 12's texts, vertical, 600 points.
const ZOOMS_V: [&str; 5] = [
    "18 Nov 2026  | 11:58:30 11:59:00 11:59:30 12:00:00 12:00:30 12:01:00 12:01:30 12:02:00 12:04:00 12:04:30 12:05:00 12:05:30 12:06:00 12:06:30 12:07:00 | −4 min −2 min +1 min +2 min +3 min | −42.66 s M1 M2 +32.4 s | 12:03:14.452_837\n400",
    "18 Nov 2026 12: | 03:02 03:03 03:04 03:05 03:06 03:07 03:08 03:09 03:10 03:11 03:12 03:16 03:17 03:18 03:19 03:20 03:21 03:22 03:23 03:24 | −12 s −11 s −10 s −9 s −7 s −6 s −5 s −4 s −3 s +3 s +4 s +5 s +6 s +7 s +8 s +9 s +10 s | Δ 2.820 s ~−1.90 s +924 ms M1 −7.92 s M2 +1.44 s | 03:14.452_837\n400",
    "18 Nov 2026 12:03: | 14.360 14.370 14.380 14.390 14.400 14.410 14.420 14.430 14.470 14.480 14.490 14.500 14.510 14.520 14.530 | −90 ms −80 ms −70 ms −50 ms −40 ms −30 ms +30 ms +40 ms +50 ms +60 ms +70 ms | Δ/21.150 ms −14.22 ms +6.93 ms M1 M2 | 14.452_837_400",
    "18 Nov 2026 12:03:14. | 451_500 451_600 451_700 451_800 451_900 452_000 452_100 452_200 452_300 452_400 452_500 452_700 453_000 453_100 453_200 453_300 453_400 453_500 453_600 453_700 453_800 453_900 | −1.3 ms −1.2 ms −1.1 ms −1 ms −700 µs −600 µs −500 µs −400 µs +400 µs +500 µs +600 µs +700 µs +800 µs +900 µs +1 ms +1.1 ms | Δ/305.500 µs −205.4 µs +100.1 µs M1 −858 µs M2 +156 µs | 452_837_400",
    "18 Nov 2026 12:03:14. | 452_820 452_825 452_830 452_840 452_845 452_850 | −15 µs −10 µs −5 µs +5 µs +10 µs | Δ 3.995 µs/250.31 kHz ~−2.69 µs ~+1.31 µs M1 M2 | 452_837_400",
];

/// N1: an edge label, naming the tick a window inside one tick starts in, is drawn with a bracket on the start edge;
/// a ruler with labelled ticks has none there.
#[test]
fn an_edge_label_is_marked() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let mut cols = Vec::new();
        for span_s in [3e-9, 0.18] {
            let body = match o {
                Orientation::Horizontal => Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 52.0)),
                Orientation::Vertical => Rect::from_min_size(pos2(0.0, 0.0), vec2(150.0, 400.0)),
            };
            let edge = std::rc::Rc::new(std::cell::Cell::new(false));
            let seen = edge.clone();
            let mut h = cpu_harness().with_size(body.size()).build_ui(move |ui| {
                if !theme::install_fonts(ui.ctx()) {
                    return;
                }
                let theme = Theme::LIGHT;
                let p = ui.ctx().layer_painter(LayerId::background());
                let rf =
                    Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, Rate::new(Magnitude::ratio(32_768, 1)), "rf".to_owned())
                        .expect("valid");
                let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(1)), FloatSecs::of(1e-6), FloatSecs::of(span_s)).expect("valid");
                let len = match o {
                    Orientation::Horizontal => body.width(),
                    Orientation::Vertical => body.height(),
                };
                let axis =
                    TimeAxis::new(&rf, w, Viewport::new(f64::from(len)).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
                let input = RulerInput {
                    style: RulerStyle::Instrument,
                    clock: &rf,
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
                let width = ruler::tick_width(&p, &theme);
                let layout = eventfull_view::ruler::layout(&axis, &input, &LabelFit::new(o, &width));
                seen.set(layout.labels.iter().any(|l| l.edge));
                ruler::paint(&p, body, &theme, &layout);
            });
            h.run();
            h.run();
            let img = h.render().expect("render with wgpu (software renderer is fine)");
            // the start edge's first pixel line, across the ruler
            let ink = Theme::LIGHT.colors.ink2;
            let dark = |px: &[u8; 4]| px.iter().take(3).zip(ink.to_array()).all(|(a, b)| a.abs_diff(b) < 40);
            let n = match o {
                Orientation::Horizontal => (0..img.height()).filter(|y| dark(&img.get_pixel(0, *y).0)).count(),
                Orientation::Vertical => (0..img.width()).filter(|x| dark(&img.get_pixel(*x, 0).0)).count(),
            };
            cols.push((edge.get(), n));
        }
        let [(true, marked), (false, plain)] = cols.as_slice() else {
            panic!("{o:?}: an edge label only in the first: {cols:?}")
        };
        assert!(*marked >= 6 && *plain < *marked, "{o:?}: {cols:?}");
    }
}

/// S30 (owner, 18 Nov): the ruler at 85 % and 150 % of the design's size, styles A and C, at 180 ms. Text, combs and
/// thickness grow together; the scale along the axis stays.
fn sizes(ui: &Ui, theme: &Theme, o: Orientation) {
    if !theme::install_fonts(ui.ctx()) {
        return;
    }
    let p = ui.ctx().layer_painter(LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    let clock = utc();
    let mut at = 0.0;
    for size in SIZES {
        let sized = theme.ruler_sized(size.factor());
        for style in [RulerStyle::Instrument, RulerStyle::Compact] {
            let thick = ruler::thickness(&sized, style, o);
            let (head, body) = place(o, at, thick);
            let axis = TimeAxis::new(&clock, window(0.18), Viewport::new(len(body, o)).expect("positive"), NO_SPANS, IdleMode::Folded)
                .expect("axis");
            let m = marks(0.18);
            let input = RulerInput {
                style,
                clock: &clock,
                cursor: Some(Tick(CURSOR)),
                selection: Some(m.selection),
                markers: &m.markers,
                data: &m.data,
                idle: NO_SPANS,
                reference: OffsetReference::CursorElseStart,
                played_from: None,
                looping: false,
                date: DateStyle::default(),
                wall_zero: None,
                extent: eventfull_view::HeldExtent::default(),
            };
            let width = ruler::tick_width(&p, &sized);
            let fit = LabelFit { scale: size.factor(), ..LabelFit::new(o, &width) };
            let layout = eventfull_view::ruler::layout(&axis, &input, &fit);
            ruler::paint(&p, body, theme, &layout);
            ruler::show_head(ui, &p, head, theme, &layout, &format!("host · {} %", size.percent()), &mut layout.style.clone());
            DRAWN.with(|d| d.borrow_mut().push(layout));
            at += thick + GAP;
        }
    }
}

/// The two sizes the size board shows.
const SIZES: [RulerSize; 2] = [RulerSize::P85, RulerSize::P150];

fn sizes_board(o: Orientation, name: &str) {
    let theme = Theme::LIGHT;
    let across: f32 = SIZES
        .iter()
        .flat_map(|s| [RulerStyle::Instrument, RulerStyle::Compact].map(|st| ruler::thickness(&theme.ruler_sized(s.factor()), st, o) + GAP))
        .sum();
    DRAWN.with(|d| d.borrow_mut().clear());
    snapshot(name, extent(o, across), move |ui| sizes(ui, &theme, o));
    // thickness rounds to whole points; each layout keeps its size, and the larger font fits fewer labels
    let t = |s: RulerSize| ruler::thickness(&theme.ruler_sized(s.factor()), RulerStyle::Instrument, o);
    let expect = match o {
        Orientation::Horizontal => (44.0, 78.0),
        Orientation::Vertical => (136.0, 240.0),
    };
    assert_eq!((t(RulerSize::P85), t(RulerSize::P150)), expect);
    let drawn = DRAWN.with(|d| d.borrow().clone());
    let [small, _, large, _] = &drawn[drawn.len() - 4..] else {
        panic!("four rulers")
    };
    assert_eq!((small.scale, large.scale), (0.85, 1.5));
    assert!(
        large.labels.len() <= small.labels.len(),
        "{} labels at 150 %, {} at 85 %",
        large.labels.len(),
        small.labels.len()
    );
}

#[test]
fn ruler_sizes_h_light() {
    sizes_board(Orientation::Horizontal, "ruler_sizes_h_light");
}

#[test]
fn ruler_sizes_v_light() {
    sizes_board(Orientation::Vertical, "ruler_sizes_v_light");
}

/// The texts `run` paints, each with its rect and clip rect.
fn painted_texts(run: impl FnMut(&Ui)) -> Vec<(String, Rect, Rect)> {
    let ctx = egui::Context::default();
    let mut run = run;
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 800.0))),
        ..Default::default()
    };
    let mut fonts_ok = false;
    for _ in 0..2 {
        let mut out = ctx.run_ui(input.clone(), |ui| {
            fonts_ok = theme::install_fonts(ui.ctx());
            if fonts_ok {
                run(ui);
            }
        });
        out.textures_delta.clear();
        if fonts_ok {
            return out
                .shapes
                .into_iter()
                .filter_map(|c| match c.shape {
                    egui::Shape::Text(t) => Some((t.galley.job.text.clone(), Rect::from_min_size(t.pos, t.galley.size()), c.clip_rect)),
                    _ => None,
                })
                .collect();
        }
    }
    panic!("the theme's fonts did not install");
}

/// TL-77: the head names the first wall label's time in full, never cut to "00:" or "00:01:40.": at the
/// gallery's head (140 points at least, grown to [ruler::head_need], live with its switch), at the book shots' (120
/// points, painted alone, on device clocks without a date), and time down at the ruler's own thickness, as long as
/// it needs or, wide, 40 points short, for every style, zoom and clock.
#[test]
fn the_head_shows_the_full_time() {
    let theme = Theme::LIGHT;
    let rtc = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, Rate::new(Magnitude::ratio(32_768, 1)), "rtc".to_owned())
        .expect("valid");
    let rtc_window = |span_s: f64| {
        Window::new(AxisAnchor::new(ClockKey(1), Tick(100 * 32_768 + 8_192)), FloatSecs::of(0.0), FloatSecs::of(span_s)).expect("valid")
    };
    type WindowAt<'a> = &'a dyn Fn(f64) -> Window;
    let clocks: [(&Clock, WindowAt<'_>, bool); 2] = [(&utc(), &window, false), (&rtc, &rtc_window, true)];
    for (clock, win, device) in clocks {
        for o in [Orientation::Horizontal, Orientation::Vertical] {
            for style in RulerStyle::ALL {
                for span_s in SPANS {
                    let thick = ruler::thickness(&theme, style, o);
                    // a zero length is the head's own need, the gallery's design length at least
                    let mut heads: Vec<(f32, f32, bool)> = match o {
                        Orientation::Horizontal => vec![(0.0, thick, true)],
                        Orientation::Vertical => vec![(thick, 0.0, true)],
                    };
                    match o {
                        Orientation::Horizontal if device => heads.push((120.0, thick, false)),
                        // a short head of time down, 40 points: the time beside the switch, where the head is wide
                        Orientation::Vertical if device && thick >= 120.0 => heads.push((thick, 40.0, true)),
                        _ => {}
                    }
                    for (w0, h0, live) in heads {
                        let (mut w, mut h) = (w0, h0);
                        let mut want = String::new();
                        let texts = painted_texts(|ui| {
                            let axis =
                                TimeAxis::new(clock, win(span_s), Viewport::new(600.0).expect("positive"), NO_SPANS, IdleMode::Folded)
                                    .expect("axis");
                            let input = RulerInput {
                                style,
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
                            let width = ruler::tick_width(ui.painter(), &theme);
                            let layout = eventfull_view::ruler::layout(&axis, &input, &LabelFit::new(o, &width));
                            let name = format!("{} \u{b7} 32 768 Hz", clock.label());
                            if w0 == 0.0 {
                                w = ruler::head_need(ui.painter(), &theme, &layout, &name, h).max(140.0);
                            }
                            if h0 == 0.0 {
                                h = ruler::head_need(ui.painter(), &theme, &layout, &name, w).max(40.0);
                            }
                            let head = Rect::from_min_size(pos2(10.0, 10.0), vec2(w, h));
                            want = ruler::head_time(&layout);
                            // the book's head has one line for the time: the unit goes before the time does
                            if !live && layout.wall_unit.is_some() && thick < 40.0 {
                                want.clone_from(&layout.prefix_full);
                            }
                            if live {
                                ruler::show_head(ui, ui.painter(), head, &theme, &layout, &name, &mut layout.style.clone());
                            } else {
                                ruler::paint_head(ui.painter(), head, &theme, &layout, &name);
                            }
                        });
                        let at = format!("{} {o:?} {style:?} {span_s} s, head {w}", clock.label());
                        assert!(!want.is_empty(), "{at}: a time to name");
                        // over lines, broken where [ruler::time_lines] breaks: the same text without its breaks
                        let shown = texts.iter().find(|(t, ..)| t.replace('\n', "") == want);
                        let Some((_, rect, clip)) = shown else {
                            panic!("{at}: {want:?} not drawn whole; drawn: {:?}", texts.iter().map(|t| &t.0).collect::<Vec<_>>())
                        };
                        let head = Rect::from_min_size(pos2(10.0, 10.0), vec2(w, 1e4));
                        assert!(head.expand(0.5).contains_rect(*rect) && clip.contains_rect(*rect), "{at}: {want:?} at {rect:?}");
                        let pieces = texts
                            .iter()
                            .filter(|(t, ..)| t.ends_with('\u{2026}') && want.starts_with(t.trim_end_matches('\u{2026}')));
                        assert_eq!(pieces.count(), 0, "{at}: the time cut with an ellipsis");
                    }
                }
            }
        }
    }
}

/// A head's time over lines breaks after a space or before the decimal point, never inside a number.
#[test]
fn a_head_time_breaks_between_its_parts() {
    let fits = |n: usize| move |t: &str| t.chars().count() <= n;
    assert_eq!(ruler::time_lines("00:00:07.975", &fits(9)), "00:00:07\n.975");
    assert_eq!(ruler::time_lines("18 Nov 2026 12:03:14.4", &fits(12)), "18 Nov 2026 \n12:03:14.4");
    assert_eq!(ruler::time_lines("18 Nov 2026 12:03:14.4", &fits(9)), "18 Nov \n2026 \n12:03:14\n.4");
    assert_eq!(ruler::time_lines("00:01:40", &fits(3)), "00:01:40", "a part longer than a line keeps whole");
}

/// The device-pixel x of every vertical line `layout` paints over a body at `left`, at `ppp` pixels per point.
fn tick_xs(ppp: f32, left: f32, layout: &RulerLayout) -> Vec<f32> {
    let mut xs: Vec<f32> = tick_lines(ppp, left, layout).into_iter().map(|(x, _)| x).collect();
    xs.sort_by(f32::total_cmp);
    xs
}

/// The device-pixel x and width of every vertical line `layout` paints over a body at `left`, at `ppp`.
fn tick_lines(ppp: f32, left: f32, layout: &RulerLayout) -> Vec<(f32, f32)> {
    let ctx = egui::Context::default();
    ctx.set_pixels_per_point(ppp);
    let body = Rect::from_min_size(pos2(left, 10.0), vec2(800.0, 48.0));
    let paint = |ui: &mut Ui| {
        if theme::install_fonts(ui.ctx()) {
            let p = ui.ctx().layer_painter(LayerId::background());
            ruler::paint(&p, body, &Theme::of(theme::Mode::Light), layout);
        }
    };
    ctx.run_ui(egui::RawInput::default(), paint).textures_delta.clear();
    let mut out = ctx.run_ui(egui::RawInput::default(), paint);
    out.textures_delta.clear();
    out.shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::LineSegment { points: [a, b], stroke } if a.x == b.x => Some((a.x * ppp, stroke.width * ppp)),
            _ => None,
        })
        .collect()
}

/// How far a line may step on a pan under a point, device pixels: a 0.9 pt pan at 1.25x steps 1 or 2.
const MATCH_PX: f32 = 2.5;

/// The whole-pixel steps the lines of `before` took to reach `after`, lines near either end left out.
fn steps(before: &[f32], after: &[f32], ppp: f32) -> Vec<i64> {
    let (lo, hi) = (
        before.first().copied().unwrap_or(0.0) + 4.0 * ppp,
        before.last().copied().unwrap_or(0.0) - 4.0 * ppp,
    );
    let mut out: Vec<i64> = before
        .iter()
        .filter(|x| **x > lo && **x < hi)
        .filter_map(|x| {
            after
                .iter()
                .map(|a| a - x)
                .filter(|d| d.abs() <= MATCH_PX)
                .min_by(|a, b| a.abs().total_cmp(&b.abs()))
        })
        .map(|d| (d * 1000.0).round() as i64)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// A pan by a fraction of a point moves every tick of a comb by the same whole number of device pixels: the comb
/// moves as one, none of its lines left behind, at 1x and 1.25x and from a body starting off the pixel grid.
#[test]
fn a_sub_pixel_pan_moves_the_comb_as_one() {
    let clock = utc();
    let vp = Viewport::new(800.0).expect("positive");
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(BASE)), FloatSecs::of(0.0), FloatSecs::of(7.3)).expect("valid");
    let lay = |w: Window| {
        let axis = TimeAxis::new(&clock, w, vp, NO_SPANS, IdleMode::TrueTime).expect("axis");
        let input = RulerInput {
            style: RulerStyle::Instrument,
            clock: &clock,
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
        let width = |t: &str, _: bool| 7.0 * t.len() as f64;
        let mut l = eventfull_view::ruler::layout(&axis, &input, &LabelFit::new(Orientation::Horizontal, &width));
        // the offsets count from the window's start and stay put on a pan: the wall comb is the one that moves
        l.ticks.retain(|t| t.scale == Scale::Wall);
        l.reference_along = None;
        l
    };
    let before = lay(w);
    assert!(before.ticks.len() > 50, "a dense comb: {}", before.ticks.len());
    for ppp in [1.0, 1.25] {
        for left in [100.0, 100.3] {
            let xs = tick_xs(ppp, left, &before);
            for k in 1..10 {
                let pan_pt = 0.1 * f64::from(k);
                let after = lay(w.panned(FloatSecs::of(-pan_pt * w.span().get() / 800.0)).expect("panned"));
                let s = steps(&xs, &tick_xs(ppp, left, &after), ppp);
                assert_eq!(s.len(), 1, "{ppp}x, body at {left}, pan {pan_pt:.1} pt: steps in 1/1000 px {s:?}");
                assert_eq!(s[0] % 1000, 0, "{ppp}x, pan {pan_pt:.1} pt: a whole pixel step {s:?}");
            }
        }
    }
}

/// Every tick is a whole number of device pixels wide, the same at 1x, 1.25x and 1.5x, and covers whole pixels: no
/// zoom smears a hairline over a pixel and a part.
#[test]
fn ticks_are_whole_pixels_at_every_zoom() {
    let clock = utc();
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(BASE)), FloatSecs::of(0.0), FloatSecs::of(7.3)).expect("valid");
    let axis = TimeAxis::new(&clock, w, Viewport::new(800.0).expect("positive"), NO_SPANS, IdleMode::TrueTime).expect("axis");
    let input = RulerInput {
        style: RulerStyle::Instrument,
        clock: &clock,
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
    let width = |t: &str, _: bool| 7.0 * t.len() as f64;
    let mut layout = eventfull_view::ruler::layout(&axis, &input, &LabelFit::new(Orientation::Horizontal, &width));
    layout.reference_along = None;
    for (ppp, px) in [(1.0, 1.0), (1.25, 1.0), (1.5, 1.0), (2.0, 2.0)] {
        let lines = tick_lines(ppp, 100.3, &layout);
        assert!(lines.len() > 50, "{ppp}x: {} ticks", lines.len());
        for (x, w) in lines {
            assert!((w - px).abs() < 1e-3, "{ppp}x: a tick {w} px wide, not {px}");
            let edge = x - w / 2.0;
            assert!((edge - edge.round()).abs() < 1e-3, "{ppp}x: a tick from {edge} px, off the pixel grid");
        }
    }
}

/// A window 8.75 s from the cursor: the head of every style and orientation says the part the offset labels leave out,
/// and the time with the unit of the wall labels' last digits (TL-332).
#[test]
fn the_head_says_what_far_labels_leave_out() {
    let theme = Theme::LIGHT;
    let clock = utc();
    let at = AxisAnchor::new(ClockKey(1), Tick(CURSOR + offset(8.750_094_5)));
    let window = Window::new(at, FloatSecs::of(-2e-6), FloatSecs::of(4e-6)).expect("valid");
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        for style in RulerStyle::ALL {
            let mut drawn = None;
            let texts = painted_texts(|ui| {
                let axis =
                    TimeAxis::new(&clock, window, Viewport::new(900.0).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
                let input = RulerInput {
                    style,
                    clock: &clock,
                    cursor: Some(Tick(CURSOR)),
                    selection: None,
                    markers: &[],
                    data: NO_SPANS,
                    idle: NO_SPANS,
                    reference: OffsetReference::CursorElseStart,
                    played_from: None,
                    looping: false,
                    date: DateStyle::default(),
                    wall_zero: None,
                    extent: eventfull_view::HeldExtent::default(),
                };
                let width = ruler::tick_width(ui.painter(), &theme);
                let layout = eventfull_view::ruler::layout(&axis, &input, &LabelFit::new(o, &width));
                let thick = ruler::thickness(&theme, style, o);
                let size = match o {
                    Orientation::Horizontal => vec2(200.0, thick.max(44.0)),
                    Orientation::Vertical => vec2(thick, 120.0),
                };
                ruler::paint_head(ui.painter(), Rect::from_min_size(pos2(10.0, 10.0), size), &theme, &layout, "host");
                drawn = Some(layout);
            });
            let layout = drawn.expect("laid out");
            let (texts, at) = (texts.iter().map(|t| t.0.replace('\n', "")).collect::<Vec<_>>(), format!("{o:?} {style:?}"));
            let offsets: Vec<_> = layout.labels.iter().filter(|l| l.scale == Scale::Offset).map(|l| l.text.as_str()).collect();
            assert!(
                !offsets.is_empty() && !layout.offset_shared.is_empty(),
                "{at}: {offsets:?} past {:?}",
                layout.offset_shared
            );
            assert!(
                texts.iter().any(|t| t.ends_with(&layout.offset_shared)),
                "{at}: {:?} in {texts:?}",
                layout.offset_shared
            );
            assert!(
                texts.iter().any(|t| t.starts_with("18 Nov 2026") && t.ends_with("ns")),
                "{at}: the unit in {texts:?}"
            );
        }
    }
}

/// A head of time down too short for the time with its unit names the time without the zeros ending it (TL-332).
#[test]
fn a_short_head_keeps_its_time_without_the_unit() {
    let theme = Theme::DARK;
    let clock = utc();
    let window = Window::new(
        AxisAnchor::new(ClockKey(1), Tick(CURSOR + offset(8.750_5))),
        FloatSecs::of(0.0),
        FloatSecs::of(4e-6),
    )
    .expect("valid");
    let o = Orientation::Vertical;
    let texts = painted_texts(|ui| {
        let axis = TimeAxis::new(&clock, window, Viewport::new(600.0).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
        let input = RulerInput {
            style: RulerStyle::Compact,
            clock: &clock,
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
        let width = ruler::tick_width(ui.painter(), &theme);
        let mut layout = eventfull_view::ruler::layout(&axis, &input, &LabelFit::new(o, &width));
        (layout.prefix_full, layout.wall_unit) = ("00:00:19.998\u{2009}500\u{2009}000".to_owned(), Some("ns"));
        let head = Rect::from_min_size(pos2(10.0, 10.0), vec2(ruler::thickness(&theme, RulerStyle::Compact, o), 64.0));
        ruler::show_head(ui, ui.painter(), head, &theme, &layout, "host", &mut RulerStyle::Compact);
    });
    let texts: Vec<_> = texts.iter().map(|t| t.0.replace('\n', "")).collect();
    assert!(texts.iter().any(|t| t == "00:00:19.998\u{2009}5"), "{texts:?}");
}
