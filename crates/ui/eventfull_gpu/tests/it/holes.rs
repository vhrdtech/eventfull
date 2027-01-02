//! A lane's holes, painted (TL-230): each kind in its own look across the lane, the time between them bare. A fill
//! kind shows no background, a hatched kind its hatch leaning its way, a pruned stretch no hatch, and a stretch with
//! nothing recorded only its edges.

use egui::{Color32, Rect, Ui, pos2, vec2};
use eventfull_core::{Eviction, FactRef, KeepWindow, NotOnDisk, RunId};
use eventfull_store::{Damage, Hole, HoleWhy, KeepHole, KeepHoleWhy, Missing};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::holes::{Lean, look};
use eventfull_timeline::theme::Theme;
use eventfull_view::events::{CountScale, EventLane, EventLaneInput, FlagTable, GroupGlyph};
use eventfull_view::holes::HoleKind;
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

use crate::{gpu_harness, with_lanes};

const LEN_PX: f32 = 1200.0;
const LANE_PX: f32 = 48.0;
/// Ticks of the samples' nanosecond clock per second; the axis shows 22 s, 50 points each, the last hole's end among them.
const S: i64 = 1_000_000_000;
/// Rows from the lane's middle left out of the counts: the kind's word sits there.
const WORD_ROWS: u32 = 14;

fn hole(k: i64, why: HoleWhy) -> Hole {
    let run = RunId { record: [1; 16], nonce: 1 };
    let span = TickSpan::new(Tick(k * S), Tick((k + 1) * S)).expect("ordered");
    Hole { layer: run, run, span, why }
}

/// One hole of each kind, in [HoleKind::ALL]'s order, a second long at seconds 1, 3, 5 and on.
fn every_kind() -> Vec<Hole> {
    let span = TickSpan::new(Tick(11 * S), Tick(12 * S)).expect("ordered");
    let eviction = Eviction {
        span,
        bytes_max: exact_units::Bytes::new(2_000_000),
        first: Tick(0),
        last: Tick(0),
    };
    let limit = exact_units::Bytes::new(2_000_000);
    let dropped = |why| {
        HoleWhy::Dropped(KeepHole {
            span,
            items: (0, 1),
            bytes: limit,
            rule: FactRef { run: RunId { record: [1; 16], nonce: 1 }, ordinal: 1 },
            why,
            from: Tick(0),
            to: Tick(0),
        })
    };
    vec![
        hole(1, HoleWhy::Missing(Missing::Gone)),
        hole(3, HoleWhy::Backfill(Missing::Unreadable)),
        hole(5, HoleWhy::Damaged(Damage::new(0, 64, 512))),
        hole(7, HoleWhy::Pruned),
        hole(9, HoleWhy::Gap),
        hole(11, HoleWhy::Evicted(eviction)),
        hole(13, dropped(KeepHoleWhy::PastWindow(KeepWindow { age: None, bytes: Some(limit) }))),
        hole(15, dropped(KeepHoleWhy::Unjudged(limit))),
        hole(17, dropped(KeepHoleWhy::KeptFull(limit))),
        hole(19, dropped(KeepHoleWhy::LetGo(limit))),
        hole(21, dropped(KeepHoleWhy::NotOnDisk(NotOnDisk::WriterStopped))),
    ]
}

/// Lays out an event lane with no items and every kind of hole, and paints it once the theme's fonts are bound.
fn lane(ui: &Ui, theme: &Theme) {
    if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
        return;
    }
    let clock = eventfull_samples::ns_clock().expect("the clock");
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(24.0)).expect("a window");
    let axis =
        TimeAxis::new(&clock, w, Viewport::new(f64::from(LEN_PX)).expect("a length"), NO_SPANS, IdleMode::TrueTime).expect("an axis");
    let (flags, width, look) = (
        FlagTable::default(),
        |s: &str| s.len() as f64 * 7.0,
        |_: u64, _: u32, _: &mut eventfull_view::Texts| {},
    );
    let input = EventLaneInput {
        axis: &axis,
        clock: &clock,
        map: None,
        orientation: Orientation::Horizontal,
        across_px: f64::from(LANE_PX),
        flags: &flags,
        glyph: GroupGlyph::default(),
        scale: CountScale::default(),
        labels: false,
        width: &width,
        line_px: 14.0,
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    let mut lane = EventLane::default();
    lane.mark_holes(&every_kind(), &input).expect("placed");
    assert_eq!(lane.holes.len(), HoleKind::ALL.len(), "a mark per kind");
    let p = ui.ctx().layer_painter(egui::LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    crate::paint_events(
        &p,
        Rect::from_min_size(pos2(0.0, 0.0), vec2(LEN_PX, LANE_PX)),
        Orientation::Horizontal,
        theme,
        &lane,
    );
}

fn render(theme: &Theme) -> egui::ColorImage {
    let theme = *theme;
    let (builder, render_state) = gpu_harness();
    let mut h = builder
        .with_size(vec2(LEN_PX, LANE_PX))
        .build_ui(with_lanes(render_state, move |ui| lane(ui, &theme)));
    h.run();
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let size = [img.width() as usize, img.height() as usize];
    egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw())
}

fn near(a: Color32, b: Color32) -> bool {
    a.to_array().iter().zip(b.to_array()).take(3).all(|(x, y)| x.abs_diff(y) <= 2)
}

/// The rows counted: the lane's, its edges and its middle's word left out.
fn rows() -> impl Iterator<Item = u32> + Clone {
    let mid = LANE_PX as u32 / 2;
    (2..mid - WORD_ROWS / 2).chain(mid + WORD_ROWS / 2..LANE_PX as u32 - 2)
}

/// What the pixels of columns `xs` show.
#[derive(Debug, Default)]
struct Count {
    all: usize,
    bg: usize,
    fill: usize,
    hatch: usize,
    /// Pairs of hatch pixels one down to the right of the other, and one up to the right.
    falling: usize,
    rising: usize,
}

fn count(img: &egui::ColorImage, xs: std::ops::Range<u32>, bg: Color32, fill: Color32, hatch: Color32) -> Count {
    let at = |x: u32, y: u32| img[(x as usize, y as usize)];
    let is_hatch = |x: u32, y: u32| near(at(x, y), hatch);
    let mut c = Count::default();
    for x in xs {
        for y in rows() {
            c.all += 1;
            c.bg += usize::from(near(at(x, y), bg));
            c.fill += usize::from(near(at(x, y), fill));
            if is_hatch(x, y) {
                c.hatch += 1;
                c.falling += usize::from(is_hatch(x + 1, y + 1));
                c.rising += usize::from(is_hatch(x + 1, y - 1));
            }
        }
    }
    c
}

/// Asserts the fill and hatch of the hole of `kind` over columns `a..b`: no background under a fill, a hatch leaning
/// its way.
fn assert_inside(img: &egui::ColorImage, theme: &Theme, kind: HoleKind, (a, b): (u32, u32)) {
    let l = look(&theme.colors, kind);
    let ink = l.hatch.map_or(theme.colors.ink4, |(_, c)| c);
    let c = count(img, a + 3..b - 3, theme.colors.bg, l.fill, ink);
    if l.fill == Color32::TRANSPARENT {
        assert_eq!(c.bg, c.all, "{kind:?}: bare inside: {c:?}");
    } else {
        assert_eq!(c.bg, 0, "{kind:?}: no background pixel: {c:?}");
        assert!(c.fill * 2 > c.all, "{kind:?}: mostly its fill: {c:?}");
    }
    match l.hatch {
        Some((lean, _)) => {
            assert!(c.hatch * 20 > c.all, "{kind:?}: hatched: {c:?}");
            let (along, against) = match lean {
                Lean::Falling => (c.falling, c.rising),
                Lean::Rising => (c.rising, c.falling),
                Lean::Crossed => {
                    let (less, more) = (c.falling.min(c.rising), c.falling.max(c.rising));
                    assert!(less * 2 > more, "{kind:?}: the hatch leans both ways: {c:?}");
                    return;
                }
            };
            assert!(along > 2 * against, "{kind:?}: the hatch leans {lean:?}: {c:?}");
        }
        None => assert_eq!(c.hatch, 0, "{kind:?}: no hatch: {c:?}"),
    }
}

/// Asserts a hairline at each end of the hole of `kind` over columns `a..b`, if its look has edges.
fn assert_edges(img: &egui::ColorImage, theme: &Theme, kind: HoleKind, (a, b): (u32, u32)) {
    let l = look(&theme.colors, kind);
    let Some(edge) = l.edges else { return };
    let off = |px: Color32| !near(px, theme.colors.bg) && !near(px, l.fill);
    let marked = |x: u32| rows().filter(|&y| off(img[(x as usize, y as usize)])).count();
    // a hairline at an end straddles the columns either side of it
    for end in [a, b] {
        let most = (end - 1..=end).map(marked).max().unwrap_or_default();
        assert!(most * 2 > rows().count(), "{kind:?}: an edge of {edge:?} at {end}: {most} pixels marked");
    }
}

/// Each kind draws its look over its own second and nothing between: fill, hatch and its lean, edges.
#[test]
fn each_kind_of_hole_has_its_look() {
    let theme = Theme::LIGHT;
    let img = render(&theme);
    let bg = theme.colors.bg;
    for (k, kind) in HoleKind::ALL.into_iter().enumerate() {
        let k = u32::try_from(k).expect("eleven kinds");
        let (a, b) = (50 + 100 * k, 100 + 100 * k);
        assert_inside(&img, &theme, kind, (a, b));
        assert_edges(&img, &theme, kind, (a, b));
        let between = count(&img, b + 3..b + 47, bg, bg, bg);
        assert_eq!(between.bg, between.all, "{kind:?}: the time after it bare: {between:?}");
    }
}
