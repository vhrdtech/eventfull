//! The time ruler (E2): frame 12 and v12 as kittest snapshots, in both themes and both orientations.
//!
//! Put each PNG beside the frame's: `ruler_zooms_h_*` ↔ `12-ruler-wide-*.svg` (panels A, B, C, five zooms),
//! `ruler_extras_h_*` ↔ its idle and second-clock panels; `ruler_zooms_v_*` and `ruler_extras_v_*` ↔ `v12-ruler-*`.

use egui::{LayerId, Painter, Rect, Ui, pos2, vec2};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Ratio64, Tick, TickSpan};
use eventfull_timeline::ruler;
use eventfull_timeline::theme::{self, Theme};
use eventfull_view::ruler::{LabelFit, OffsetReference, RulerInput, RulerStyle, fmt_dur};
use eventfull_view::{IdleMode, Orientation, TimeAxis, Viewport, Window};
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
    (k * 1e9) as i64
}

/// What frame 12 marks at `span_s`: the cursor, a selection and two markers that scale with the span, data around.
struct Marks {
    selection: TickSpan,
    markers: [(Tick, u32); 2],
    data: [TickSpan; 1],
}

fn marks(span_s: f64) -> Marks {
    let k = span_s / 0.2;
    Marks {
        selection: span(CURSOR - offset(0.0158 * k), CURSOR + offset(0.0077 * k)),
        markers: [(Tick(CURSOR - offset(0.33 * span_s)), 1), (Tick(CURSOR + offset(0.06 * span_s)), 2)],
        data: [span(CURSOR - offset(span_s), CURSOR + offset(span_s))],
    }
}

/// The window of `span_s` around the cursor, 55 % before it.
fn window(span_s: f64) -> Window {
    Window::new(AxisAnchor::new(ClockKey(1), Tick(CURSOR)), -0.55 * span_s, span_s).expect("valid")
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

/// One ruler with its head cell.
fn draw(p: &Painter, theme: &Theme, at: &Slot, axis: &TimeAxis, input: &RulerInput, clock: &str) {
    let width = ruler::tick_width(p, theme);
    let layout = eventfull_view::ruler::layout(axis, input, &LabelFit { orientation: at.o, width: &width });
    ruler::paint(p, at.body, theme, &layout);
    ruler::paint_head(p, at.head, theme, &layout, clock);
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
            let axis = TimeAxis::new(&clock, window(span_s), vp, &[], IdleMode::Folded).expect("axis");
            let m = marks(span_s);
            let input = RulerInput {
                style,
                clock: &clock,
                cursor: Some(Tick(CURSOR)),
                selection: Some(m.selection),
                markers: &m.markers,
                data: &m.data,
                idle: &[],
                reference: OffsetReference::CursorElseStart,
            };
            draw(&p, theme, &Slot { head, body, o }, &axis, &input, &format!("host · {}", fmt_dur(span_s)));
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
    let w60 = Window::new(AxisAnchor::new(ClockKey(1), Tick(BASE)), 0.0, 60.0).expect("valid");
    let idle = [span(BASE + 10_000_000_000, BASE + 44_700_000_000)];
    let data = [
        span(BASE, BASE + 10_000_000_000),
        span(BASE + 44_700_000_000, BASE + 60_000_000_000),
    ];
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
        };
        draw(&p, theme, &Slot { head, body, o }, &axis, &input, name);
        at += thick + GAP;
    }
    // the host ruler at 180 ms and dev0 through its map under it, with a +1.8 ms jump
    let comb_thick = match o {
        Orientation::Horizontal => theme.sizes.clock_comb_px,
        Orientation::Vertical => 84.0,
    };
    let (head, body) = place(o, at, thick);
    let axis = TimeAxis::new(&host, window(0.18), Viewport::new(len(body, o)).expect("positive"), &[], IdleMode::Folded).expect("axis");
    let m = marks(0.18);
    let input = RulerInput {
        style,
        clock: &host,
        cursor: Some(Tick(CURSOR)),
        selection: Some(m.selection),
        markers: &m.markers,
        data: &m.data,
        idle: &[],
        reference: OffsetReference::CursorElseStart,
    };
    draw(&p, theme, &Slot { head, body, o }, &axis, &input, "host · wall UTC");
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
    let fit = LabelFit { orientation: o, width: &width };
    let (head, body) = place(o, at, comb_thick);
    ruler::paint_clock_comb(&p, body, o, theme, &eventfull_view::ruler::mapped_comb(&axis, &host, &dev, &map, &fit));
    ruler::paint_clock_head(&p, head, theme, "dev0 · boot 7", "through map v3");
    at += comb_thick + GAP;
    // a clock without a map: its own comb on its own time
    let rf =
        Clock::with_tick_resolution(ClockKey(3), ClockOrigin::MediaStart, Rate::new(Magnitude::pow10(9)), "rf0".to_owned()).expect("valid");
    let own = Window::new(AxisAnchor::new(ClockKey(3), Tick(1_234_300_000_000)), 0.0, 0.18).expect("valid");
    let (head, body) = place(o, at, comb_thick);
    let axis = TimeAxis::new(&rf, own, Viewport::new(len(body, o)).expect("positive"), &[], IdleMode::Folded).expect("axis");
    ruler::paint_clock_comb(&p, body, o, theme, &eventfull_view::ruler::own_comb(&axis, &rf, &fit));
    ruler::paint_clock_head(&p, head, theme, "rf0 · capture", "no map · own origin");
}

fn extent(o: Orientation, across: f32) -> egui::Vec2 {
    match o {
        Orientation::Horizontal => vec2(HEAD_H_PX + BODY_H_PX, across),
        Orientation::Vertical => vec2(across, HEAD_V_PX + BODY_V_PX),
    }
}

fn snapshot(name: &str, size: egui::Vec2, board: impl FnMut(&mut Ui) + 'static) {
    let mut h = Harness::builder().with_size(size).build_ui(board);
    h.run();
    h.snapshot_options(name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

fn zooms_across(theme: &Theme, o: Orientation) -> f32 {
    RulerStyle::ALL.iter().map(|s| 5.0 * (ruler::thickness(theme, *s, o) + GAP)).sum()
}

fn zooms_board(theme: Theme, o: Orientation, name: &str) {
    snapshot(name, extent(o, zooms_across(&theme, o)), move |ui| zooms(ui, &theme, o));
}

fn extras_board(theme: Theme, o: Orientation, name: &str) {
    let (ruler_px, comb_px) = match o {
        Orientation::Horizontal => (52.0, theme.sizes.clock_comb_px),
        Orientation::Vertical => (160.0, 84.0),
    };
    snapshot(name, extent(o, 3.0 * (ruler_px + GAP) + 2.0 * comb_px), move |ui| extras(ui, &theme, o));
}

#[test]
fn ruler_zooms_h_light() {
    zooms_board(Theme::LIGHT, Orientation::Horizontal, "ruler_zooms_h_light");
}

#[test]
fn ruler_zooms_h_dark() {
    zooms_board(Theme::DARK, Orientation::Horizontal, "ruler_zooms_h_dark");
}

#[test]
fn ruler_zooms_v_light() {
    zooms_board(Theme::LIGHT, Orientation::Vertical, "ruler_zooms_v_light");
}

#[test]
fn ruler_zooms_v_dark() {
    zooms_board(Theme::DARK, Orientation::Vertical, "ruler_zooms_v_dark");
}

#[test]
fn ruler_extras_h_light() {
    extras_board(Theme::LIGHT, Orientation::Horizontal, "ruler_extras_h_light");
}

#[test]
fn ruler_extras_h_dark() {
    extras_board(Theme::DARK, Orientation::Horizontal, "ruler_extras_h_dark");
}

#[test]
fn ruler_extras_v_light() {
    extras_board(Theme::LIGHT, Orientation::Vertical, "ruler_extras_v_light");
}

#[test]
fn ruler_extras_v_dark() {
    extras_board(Theme::DARK, Orientation::Vertical, "ruler_extras_v_dark");
}

/// A click on a cell of the head's switch picks that style.
#[test]
fn the_head_switch_picks_a_style() {
    let picked = std::rc::Rc::new(std::cell::Cell::new(None));
    let out = picked.clone();
    let mut h = Harness::builder().with_size(vec2(400.0, 60.0)).build_ui(move |ui| {
        if !theme::install_fonts(ui.ctx()) {
            return;
        }
        let theme = Theme::LIGHT;
        let clock = utc();
        let head = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 52.0));
        let axis = TimeAxis::new(&clock, window(0.18), Viewport::new(200.0).expect("positive"), &[], IdleMode::Folded).expect("axis");
        let input = RulerInput {
            style: RulerStyle::Instrument,
            clock: &clock,
            cursor: None,
            selection: None,
            markers: &[],
            data: &[],
            idle: &[],
            reference: OffsetReference::CursorElseStart,
        };
        let width = ruler::tick_width(ui.painter(), &theme);
        let layout = eventfull_view::ruler::layout(&axis, &input, &LabelFit { orientation: Orientation::Horizontal, width: &width });
        if let Some(s) = ruler::show_head(ui, head, &theme, &layout, "host") {
            out.set(Some(s));
        }
    });
    h.run();
    // the C cell: the third of three 12 point cells 8 points from the head's right edge
    let at = pos2(200.0 - 8.0 - 6.0, 11.0);
    h.hover_at(at);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.run();
    }
    assert_eq!(picked.get(), Some(RulerStyle::Compact));
}
