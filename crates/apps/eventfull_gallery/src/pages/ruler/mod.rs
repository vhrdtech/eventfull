//! The ruler pages (E2, frame 12): a ladder of rulers from the wall scale alone to drifting clocks, a page per rung
//! (rung 11 a page per extreme), each under the page's switches: style, dates, the ruler's size (S30), the fade, pan
//! and zoom linked or each alone where a rung has several rulers, the fold knobs (rungs 9 and 10) and the drift's
//! (rung 12). Only the rungs in view are laid out.

mod drift;
mod pages;
mod rungs;

use egui::{Label, Rect, RichText, Sense, Slider, Ui, UiBuilder, pos2, vec2};
use eventfull_time::push_fmt;
use eventfull_time::{FloatSecs, Rounding, Tick, TickSpan};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::{cut, ruler};
use eventfull_view::ruler::{ClockComb, DateStyle, LabelFit, OffsetReference, RulerInput, RulerLayout, RulerSize, RulerStyle, Scale};
use eventfull_view::{FOLD_ALONG_PX, FoldOptions, IdleMode, NO_SPANS, Selection, TimeAxis, ViewState, Viewport, WindowError};

use super::panel::{HEAD_H_MAX_PT, HEAD_V_MAX_PT, HeadFit, cells};
use crate::{Globals, Orientation, Page};
use drift::{Drift, DriftKnobs, Exaggeration};
use rungs::{Kind, Row, Rung, World};

/// 18 Nov 2026 12:03:14 UTC in ns since the Unix epoch: the data's start.
const BASE: i64 = 1_795_003_394_000_000_000;
/// The head cell's length along a horizontal ruler, and its height above a vertical one.
const HEAD_H_PT: f32 = 200.0;
const HEAD_V_PT: f32 = 64.0;
/// The head's design length and the most it grows to show its texts whole, along the axis.
const HEAD_H_LIMITS: (f32, f32) = (HEAD_H_PT, HEAD_H_MAX_PT);
const HEAD_V_LIMITS: (f32, f32) = (HEAD_V_PT, HEAD_V_MAX_PT);
/// A device comb's width across a vertical ruler, at the design's size.
const COMB_V_PT: f32 = 84.0;
/// The map strip's thickness, at the design's size.
const STRIP_PT: f32 = 22.0;
/// A rung's caption: its height over horizontal rulers, over vertical ones (it wraps), and a vertical rung's
/// narrowest width.
const CAPTION_H_PT: f32 = 20.0;
const CAPTION_V_PT: f32 = 64.0;
const CAPTION_V_W_PT: f32 = 170.0;
/// Room between rungs, and between rulers of one rung.
const RUNG_GAP_PT: f32 = 14.0;
const ROW_GAP_PT: f32 = 6.0;
/// Room left for the scroll bar.
const SCROLL_BAR_PT: f32 = 14.0;

/// What a drag on a ruler does.
#[derive(Debug, Clone, Copy)]
enum Drag {
    Pan,
    /// Shift held: a selection from this tick.
    Select {
        from: Tick,
    },
}

/// What the pointer did on a ruler.
#[derive(Debug, Clone, Copy)]
enum Op {
    Pan(f64),
    Zoom { along: f64, factor: f64 },
    Cursor(Tick),
    Select(TickSpan),
}

/// The switches every ruler of the page honours.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    style: RulerStyle,
    /// How dates read (S29, an app setting; the page holds it until the app has its settings).
    date: DateStyle,
    /// The ruler's size (S30, an app setting).
    size: RulerSize,
    reference: OffsetReference,
    fade_px: f64,
    /// Rungs 9 and 10: idle stretches fold at all.
    folding: bool,
    folds: FoldOptions,
    /// Rungs 9 and 10: lines at each fold's and skipped stretch's ends.
    bounds: bool,
}

impl Look {
    /// The fold options of rungs 9 and 10: none fold with folding off.
    fn fold_options(&self) -> FoldOptions {
        if self.folding {
            self.folds
        } else {
            FoldOptions { min_px: f64::INFINITY, ..self.folds }
        }
    }
}

struct RulerPage {
    world: World,
    rungs: Vec<Rung>,
    look: Look,
    /// Pan and zoom move every ruler together.
    linked: bool,
    drift_knobs: DriftKnobs,
    /// Rung 12's map, built from its knobs.
    drift: Result<Drift, String>,
    /// The last call the view refused, shown until the next succeeds.
    error: Option<WindowError>,
    /// The rungs laid out last frame: those in view.
    shown: Vec<usize>,
    /// The heads' length along the axis, grown to their texts.
    head: HeadFit<HeadLook>,
}

/// What the heads' length depends on: the style, the ruler's size, how dates read and which way time runs.
type HeadLook = (RulerStyle, RulerSize, DateStyle, Orientation);

/// The head's design length and limit along the axis for orientation `o`.
fn head_limits(o: Orientation) -> (f32, f32) {
    match o {
        Orientation::Horizontal => HEAD_H_LIMITS,
        Orientation::Vertical => HEAD_V_LIMITS,
    }
}

impl RulerPage {
    /// The page of rung `number` of the ladder; of its ruler `row` alone when given.
    fn new(number: u8, row: Option<usize>) -> Self {
        let world = World::new();
        let rungs = rungs::ladder(&world)
            .into_iter()
            .filter(|r| r.number == number)
            .map(|mut r| {
                if let Some(k) = row {
                    r.rows = r.rows.into_iter().skip(k).take(1).collect();
                    let name = r.rows.first().map_or("", |x| x.name);
                    r.caption = format!("{} · Extreme: {name}", r.number);
                }
                r
            })
            .collect();
        let drift_knobs = DriftKnobs::default();
        Self {
            drift: Drift::new(world.host.key(), &drift_knobs).map_err(|e| e.to_string()),
            world,
            rungs,
            look: Look {
                style: RulerStyle::Instrument,
                date: DateStyle::default(),
                size: RulerSize::default(),
                reference: OffsetReference::CursorElseStart,
                fade_px: eventfull_view::ruler::LABEL_FADE_PX,
                folding: true,
                folds: FoldOptions::default(),
                bounds: false,
            },
            linked: true,
            drift_knobs,
            error: None,
            shown: Vec::new(),
            head: HeadFit::new(),
        }
    }

    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        let t = &g.theme;
        let note = |ui: &mut Ui, text: &str| ui.label(RichText::new(text).font(t.ui_font()).color(t.colors.ink2));
        note(ui, "Drag: pan · Ctrl+wheel: zoom about the pointer · click: cursor · Shift+drag: selection");
        let rows = self.rungs.iter().map(|r| r.rows.len()).sum::<usize>();
        let idle = self.has(|k| matches!(k, Kind::Idle(_)));
        let l = &mut self.look;
        ui.horizontal_wrapped(|ui| {
            ui.label("Style");
            for s in RulerStyle::ALL {
                ui.selectable_value(&mut l.style, s, s.letter());
            }
            ui.separator();
            ui.label("Dates");
            ui.selectable_value(&mut l.date, DateStyle::DayMonthYear, "18 Nov 2026");
            ui.selectable_value(&mut l.date, DateStyle::Iso, "2026-11-18");
            ui.separator();
            ui.label("Ruler size %").on_hover_text("The ruler's own size (S30), apart from the app's zoom");
            for s in RulerSize::ALL {
                ui.selectable_value(&mut l.size, s, s.percent().to_string());
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Offsets from");
            ui.selectable_value(&mut l.reference, OffsetReference::CursorElseStart, "cursor, else start");
            ui.selectable_value(&mut l.reference, OffsetReference::WindowStart, "window start");
            ui.separator();
            if rows > 1 {
                ui.label("Pan and zoom");
                ui.selectable_value(&mut self.linked, true, "linked");
                ui.selectable_value(&mut self.linked, false, "each alone");
                ui.separator();
            }
            ui.add(Slider::new(&mut l.fade_px, 0.0..=80.0).text("pt fade"))
                .on_hover_text("Labels fade over this distance near an end or taken room");
        });
        if !idle {
            self.drift_controls(ui, g);
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Folds");
            ui.checkbox(&mut l.folding, "folding");
            ui.checkbox(&mut l.bounds, "fold boundaries");
        });
        ui.add_enabled_ui(l.folding, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(Slider::new(&mut l.folds.min_px, FOLD_ALONG_PX..=300.0).text("pt to fold"));
                ui.add(Slider::new(&mut l.folds.ramp_px, 0.0..=300.0).text("pt ramp"));
                ui.add(Slider::new(&mut l.folds.stretch_max, 1.0..=20.0).text("x stretch"));
                ui.add(Slider::new(&mut l.folds.share_max, 0.05..=0.95).text("share"));
            });
        })
        .response
        .on_disabled_hover_text("Turn folding on to change how folds close");
        note(
            ui,
            "A fold squeezes an idle stretch, where no track has data, into a 22 pt band with its length, so the time around it \
             gets more room. As the stretch slides into view the fold closes with it and the scale widens; nothing moves while \
             the view is still.",
        );
        self.drift_controls(ui, g);
    }

    /// Whether a ruler of the page is of a kind that `of` takes.
    fn has(&self, of: impl Fn(Kind) -> bool) -> bool {
        self.rungs.iter().flat_map(|r| &r.rows).any(|row| of(row.kind))
    }

    /// The drift's knobs where the page shows rung 12, then the readout and the last refusal.
    fn drift_controls(&mut self, ui: &mut Ui, g: &Globals) {
        let t = &g.theme;
        let before = self.drift_knobs;
        let drift = self.has(|k| k == Kind::Drift);
        let k = &mut self.drift_knobs;
        if drift {
            ui.horizontal_wrapped(|ui| {
                ui.label("Drift");
                ui.add(Slider::new(&mut k.amplitude_ppm, 10.0..=500.0).text("ppm"));
                let mut period = k.period.get();
                ui.add(Slider::new(&mut period, 2.0..=60.0).text("s period"));
                k.period = FloatSecs::of(period);
                for x in Exaggeration::ALL {
                    ui.selectable_value(&mut k.exaggeration, x, x.label());
                }
                ui.checkbox(&mut k.jump, "jump");
            });
        }
        if self.drift_knobs != before {
            self.drift = Drift::new(self.world.host.key(), &self.drift_knobs).map_err(|e| e.to_string());
        }
        ui.label(RichText::new(self.readout()).font(t.ui_font()).color(t.colors.ink3));
        let err = self.error.map_or_else(String::new, |e| format!("refused: {e}"));
        ui.label(RichText::new(err).font(t.ui_font()).color(t.colors.ink3));
    }

    /// What the heads' length depends on, now.
    fn head_look(&self, o: Orientation) -> HeadLook {
        (self.look.style, self.look.size, self.look.date, o)
    }

    /// The page's state in one line: "ruler · style A · dates day month year · size 100 % · linked · laid out 1 of 1".
    fn readout(&self) -> String {
        let l = &self.look;
        let date = match l.date {
            DateStyle::DayMonthYear => "day month year",
            DateStyle::Iso => "ISO",
        };
        let reference = match l.reference {
            OffsetReference::CursorElseStart => "cursor",
            _ => "start",
        };
        let laid = self.shown.len();
        format!(
            "ruler · style {} · dates {date} · size {} % · offsets from {reference} · {} · fade {:.0} pt · folds {} · laid out {laid} of {}",
            l.style.letter(),
            l.size.percent(),
            if self.linked { "linked" } else { "each alone" },
            l.fade_px,
            if l.folding { "on" } else { "off" },
            self.rungs.len()
        )
    }
}

pub(super) fn view_orientation(o: Orientation) -> eventfull_view::Orientation {
    match o {
        Orientation::Horizontal => eventfull_view::Orientation::Horizontal,
        Orientation::Vertical => eventfull_view::Orientation::Vertical,
    }
}

/// The ruler's style for a row of `kind` under the page's `style`.
fn row_style(kind: Kind, style: RulerStyle) -> RulerStyle {
    match kind {
        Kind::Other(n) => RulerStyle::ALL.into_iter().filter(|s| *s != style).nth(n).unwrap_or(style),
        _ => style,
    }
}

/// A row's thickness across: its ruler, then what comes under it (combs, the map strip).
fn across(kind: Kind, look: &Look, sized: &Theme, o: Orientation) -> (f32, Vec<f32>) {
    let thick = ruler::thickness(sized, row_style(kind, look.style), view_orientation(o));
    let k = look.size.factor() as f32;
    let comb = match o {
        Orientation::Horizontal => sized.sizes.clock_comb_px,
        Orientation::Vertical => (COMB_V_PT * k).round(),
    };
    let extras = match kind {
        Kind::Mapped | Kind::Own => vec![comb],
        Kind::Drift => vec![(STRIP_PT * k).round(), comb],
        _ => Vec::new(),
    };
    (thick, extras)
}

/// Pan, zoom, cursor and selection from the pointer over `body`.
fn interact(ui: &Ui, body: Rect, o: Orientation, vp: Viewport, row: &mut Row) -> (Vec<Op>, Option<WindowError>) {
    let along = |p: egui::Pos2| {
        f64::from(match o {
            Orientation::Horizontal => p.x - body.left(),
            Orientation::Vertical => p.y - body.top(),
        })
    };
    let response = ui.interact(body, ui.scope_id().with("ruler-body"), Sense::click_and_drag());
    let (mut ops, mut error) = (Vec::new(), None);
    if response.drag_started() {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(body.center());
        row.drag = Some(if ui.input(|i| i.modifiers.shift) {
            match row.view.tick_at_px(along(origin), vp, Rounding::NearestEven) {
                Ok(from) => Drag::Select { from },
                Err(e) => {
                    error = Some(e);
                    Drag::Pan
                }
            }
        } else {
            Drag::Pan
        });
    }
    if response.dragged()
        && let Some(drag) = row.drag
    {
        match drag {
            Drag::Pan => {
                let d = response.drag_delta();
                ops.push(Op::Pan(-f64::from(match o {
                    Orientation::Horizontal => d.x,
                    Orientation::Vertical => d.y,
                })));
            }
            Drag::Select { from } => {
                if let Some(p) = response.interact_pointer_pos() {
                    match row.view.tick_at_px(along(p), vp, Rounding::NearestEven) {
                        Ok(to) => ops.extend(TickSpan::new(from.min(to), from.max(to)).map(Op::Select)),
                        Err(e) => error = Some(e),
                    }
                }
            }
        }
    }
    if response.drag_stopped() {
        row.drag = None;
    }
    if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
    {
        match row.view.tick_at_px(along(p), vp, Rounding::NearestEven) {
            Ok(t) => ops.push(Op::Cursor(t)),
            Err(e) => error = Some(e),
        }
    }
    if let Some(p) = response.hover_pos() {
        let zoom = ui.input(|i| i.zoom_delta());
        if zoom != 1.0 {
            ops.push(Op::Zoom { along: along(p), factor: f64::from(zoom) });
        }
    }
    (ops, error)
}

/// Applies a pan or zoom to `v`.
fn move_view(v: &mut ViewState, op: Op, vp: Viewport) -> Result<(), WindowError> {
    match op {
        Op::Pan(d) => v.pan_px(d, vp),
        Op::Zoom { along, factor } => v.zoom_about_px(along, factor, vp),
        Op::Cursor(_) | Op::Select(_) => Ok(()),
    }
}

/// What a row painted, for its rung's status line.
struct Painted {
    style: Option<RulerStyle>,
    /// What the status adds: the folds and skips of rungs 9 and 10, the head's full text on a clock with its UTC.
    note: String,
    ops: Vec<Op>,
    error: Option<WindowError>,
    /// What the ruler's head needs along the axis ([ruler::head_need]).
    head_need: f32,
}

/// Everything a row needs besides itself.
struct Ctx<'a> {
    world: &'a World,
    look: &'a Look,
    drift: Option<&'a Drift>,
    theme: &'a Theme,
    o: Orientation,
    body_len: f32,
    /// The heads' length along the axis.
    head: f32,
}

/// What the ruler of `row` shows of the world `w`, as `look` sets it, over `clock`.
fn ruler_input<'a>(row: &Row, clock: &'a eventfull_time::Clock, look: &Look, w: &'a World) -> RulerInput<'a> {
    let kind = row.kind;
    RulerInput {
        style: row_style(kind, look.style),
        clock,
        cursor: row.view.cursor().filter(|_| kind.cursor()),
        selection: row.view.selection().range().filter(|_| kind.selection()),
        markers: if kind.markers() { &w.markers } else { &[] },
        data: if kind.markers() { &w.data } else { NO_SPANS },
        idle: if matches!(kind, Kind::Idle(_)) { &w.idle } else { NO_SPANS },
        reference: look.reference,
        played_from: row.view.played_from(),
        looping: row.view.loop_span().is_some(),
        date: look.date,
        wall_zero: row.view.wall_zero(),
        extent: row.view.held_extent(),
    }
}

/// Lays out and paints `row` from `origin`, and reads the pointer on it.
fn show_row(ui: &Ui, origin: egui::Pos2, row: &mut Row, cx: &Ctx) -> Painted {
    let (o, vo, look, w) = (cx.o, view_orientation(cx.o), cx.look, cx.world);
    let k = look.size.factor();
    let sized = cx.theme.ruler_sized(k);
    let (thick, extras) = across(row.kind, look, &sized, o);
    let (head, body) = cells(o, origin, (0.0, thick), cx.head, cx.body_len);
    let mut out = Painted {
        style: None,
        note: String::new(),
        ops: Vec::new(),
        error: None,
        head_need: 0.0,
    };
    let Some(vp) = Viewport::new(f64::from(cx.body_len)) else {
        return out;
    };
    let band = |i: usize| {
        let at = thick + extras.iter().take(i).sum::<f32>();
        cells(o, origin, (at, extras.get(i).copied().unwrap_or_default()), cx.head, cx.body_len)
    };
    // the pointer works on the ruler's body and the bands under it
    let hit = (0..extras.len()).fold(body, |r, i| r.union(band(i).1));
    (out.ops, out.error) = interact(ui, hit, o, vp, row);
    let clock = row.view.clock().clone();
    let axis = match row.kind {
        Kind::Idle(mode) => TimeAxis::with_folds(&clock, row.view.window(), vp, &w.idle, mode, &look.fold_options()),
        _ => TimeAxis::new(&clock, row.view.window(), vp, NO_SPANS, IdleMode::TrueTime),
    };
    let axis = match axis {
        Ok(a) => a,
        Err(e) => {
            out.error = Some(e);
            return out;
        }
    };
    let kind = row.kind;
    let input = ruler_input(row, &clock, look, w);
    let painter = ui.painter();
    let width = ruler::tick_width(painter, &sized);
    let fit = LabelFit { scale: k, fade_px: look.fade_px, ..LabelFit::new(vo, &width) };
    let mut layout = eventfull_view::ruler::layout(&axis, &input, &fit);
    if kind == Kind::Host(1) {
        wall_alone(&mut layout);
    }
    ruler::paint(painter, body, cx.theme, &layout);
    let mut picked = layout.style;
    let across = match o {
        Orientation::Horizontal => head.height(),
        Orientation::Vertical => head.width(),
    };
    out.head_need = ruler::head_need(painter, cx.theme, &layout, row.name, across);
    if ruler::show_head(ui, painter, head, cx.theme, &layout, row.name, &mut picked) {
        out.style = Some(picked);
    }
    if look.bounds && matches!(kind, Kind::Idle(_)) {
        paint_bounds(painter, body, o, cx.theme, &axis, &layout);
    }
    if matches!(kind, Kind::Idle(_)) {
        let folds = axis.folds().iter().filter(|f| f.closed > 0.0).count();
        out.note = format!(" · folds {folds} · skips {}", layout.skips.len());
    }
    if row.view.wall_zero().is_some() {
        out.note = format!(" · head {}", layout.prefix_full);
    }
    match kind {
        Kind::Mapped => {
            let comb = eventfull_view::ruler::mapped_comb(&axis, &clock, &w.device, &w.map, &fit);
            comb_band(ui, band(0), o, cx.theme, &comb, ("dev0 · boot", "through its map"));
        }
        Kind::Own => {
            let own = row.own.as_ref().map(|v| TimeAxis::new(&w.rf, v.window(), vp, NO_SPANS, IdleMode::TrueTime));
            if let Some(Ok(a)) = own {
                let comb = eventfull_view::ruler::own_comb(&a, &w.rf, &fit);
                comb_band(ui, band(0), o, cx.theme, &comb, ("rf0 · capture", "no map · own origin"));
            }
        }
        Kind::Drift => {
            if let Some(d) = cx.drift {
                let comb = eventfull_view::ruler::mapped_comb(&axis, &clock, &d.device, &d.map, &fit);
                let (strip_head, strip) = band(0);
                drift::paint_strip(painter, strip, vo, cx.theme, &comb, d.ppm_max);
                let name = format!("map · rate {}", drift::scale_text(d.ppm_max));
                let way = match o {
                    Orientation::Horizontal => "device fast: up",
                    Orientation::Vertical => "device fast: right",
                };
                cut::show(ui, &ruler::paint_clock_head(painter, (strip_head, vo), cx.theme, &name, way));
                comb_band(ui, band(1), o, cx.theme, &comb, ("dev1 · boot", "through its drifting map"));
            }
        }
        _ => {}
    }
    out
}

/// Rung 1: the wall scale alone, the offsets' labels and reference left out, and their comb where the style has a
/// wall comb of its own. Style C's one comb counts offsets, so it stays.
fn wall_alone(layout: &mut RulerLayout) {
    if layout.style != RulerStyle::Compact {
        layout.ticks.retain(|t| t.scale == Scale::Wall);
    }
    layout.labels.retain(|l| l.scale == Scale::Wall);
    layout.reference_along = None;
}

/// A second clock's comb over `cells` with its head cell `names`, its cut names shown in full on hover.
fn comb_band(ui: &Ui, (head, body): (Rect, Rect), o: Orientation, theme: &Theme, comb: &ClockComb, names: (&str, &str)) {
    let painter = ui.painter();
    ruler::paint_clock_comb(painter, body, view_orientation(o), theme, comb);
    cut::show(ui, &ruler::paint_clock_head(painter, (head, view_orientation(o)), theme, names.0, names.1));
}

/// Dashed lines across `body` at each fold's ends and each skipped stretch's.
fn paint_bounds(painter: &egui::Painter, body: Rect, o: Orientation, theme: &Theme, axis: &TimeAxis, layout: &RulerLayout) {
    let stroke = egui::Stroke::new(theme.sizes.hairline_px, theme.colors.accent);
    let ends = axis
        .folds()
        .iter()
        .flat_map(|f| [f.along0, f.along1])
        .chain(layout.skips.iter().flat_map(|s| [s.along0, s.along1]));
    for a in ends {
        let a = a.round() as f32 + 0.5;
        let line = match o {
            Orientation::Horizontal => [pos2(body.left() + a, body.top()), pos2(body.left() + a, body.bottom())],
            Orientation::Vertical => [pos2(body.left(), body.top() + a), pos2(body.right(), body.top() + a)],
        };
        painter.extend(egui::Shape::dashed_line(&line, stroke, 3.0, 3.0));
    }
}

/// A rung's status: its first ruler's window, cursor and selection in seconds from where it starts; rung 12 adds the
/// drift at the cursor and the selection on both clocks.
fn status(number: u8, row: &Row, drift: Option<&Drift>) -> String {
    let v = &row.view;
    let w = v.window();
    let base = w.offset_of(v.clock(), row.base).unwrap_or_default();
    let secs = |t: Tick| w.offset_of(v.clock(), t).map_or_else(|_| "?".to_owned(), |s| format!("{:.9}", (s - base).get()));
    let cursor = v.cursor().filter(|_| row.kind.cursor()).map_or_else(|| "none".to_owned(), secs);
    let sel = v.selection().range().filter(|_| row.kind.selection());
    let len = match sel.map(|r| (w.offset_of(v.clock(), r.start()), w.offset_of(v.clock(), r.end()))) {
        None => "none".to_owned(),
        Some((Ok(a), Ok(b))) => format!("{:.9} s", (b - a).get()),
        Some(_) => "?".to_owned(),
    };
    let mut out = format!(
        "r{number} · window {} s + {} s · cursor {cursor} · selection {len}",
        (w.start() - base).get(),
        w.span().get()
    );
    if let Some(d) = drift.filter(|_| row.kind == Kind::Drift) {
        if let Some(off) = v.cursor().and_then(|c| d.offset_at(c)) {
            push_fmt!(out, " · dev1 − host at cursor {off}");
        }
        if let Some(both) = sel.and_then(|s| d.both(s)) {
            push_fmt!(out, " · selection {both}");
        }
        if d.capped {
            out.push_str(" · rates held to ±50 %");
        }
    }
    out
}

impl RulerPage {
    /// The ladder in a scroll area: down for time across, across for time down; only rungs in view are laid out.
    fn ladder(&mut self, ui: &mut Ui, g: &Globals) {
        let o = g.orientation;
        let sized = g.theme.ruler_sized(self.look.size.factor());
        let room = ui.available_size();
        let head = self.head.len(self.head_look(o), head_limits(o));
        let body_len = match o {
            Orientation::Horizontal => room.x - head - SCROLL_BAR_PT,
            Orientation::Vertical => room.y - CAPTION_V_PT - head - SCROLL_BAR_PT,
        }
        .max(40.0);
        // each rung's extent along the scroll and its rows' thickness
        let extents: Vec<f32> = self
            .rungs
            .iter()
            .map(|r| {
                let rows: f32 = r
                    .rows
                    .iter()
                    .map(|row| {
                        let (t, e) = across(row.kind, &self.look, &sized, o);
                        t + e.iter().sum::<f32>()
                    })
                    .sum::<f32>()
                    + ROW_GAP_PT * r.rows.len().saturating_sub(1) as f32;
                match o {
                    Orientation::Horizontal => CAPTION_H_PT + rows + RUNG_GAP_PT,
                    Orientation::Vertical => rows.max(CAPTION_V_W_PT) + RUNG_GAP_PT,
                }
            })
            .collect();
        let total: f32 = extents.iter().sum();
        let area = match o {
            Orientation::Horizontal => egui::ScrollArea::vertical(),
            Orientation::Vertical => egui::ScrollArea::horizontal(),
        };
        let source = egui::scroll_area::ScrollSource { drag: egui::scroll_area::DragScroll::Never, ..Default::default() };
        area.scroll_source(source).auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
            let top_left = ui.max_rect().min;
            let size = match o {
                Orientation::Horizontal => vec2(room.x - SCROLL_BAR_PT, total),
                Orientation::Vertical => vec2(total, room.y - SCROLL_BAR_PT),
            };
            ui.allocate_rect(Rect::from_min_size(top_left, size), Sense::hover());
            self.rungs_in(ui, g, viewport, top_left, &extents, (head, body_len));
        });
    }

    /// Lays out and paints the rungs of `extents` that reach into `viewport`, and applies what the pointer did.
    fn rungs_in(&mut self, ui: &mut Ui, g: &Globals, viewport: Rect, top_left: egui::Pos2, extents: &[f32], (head, body_len): (f32, f32)) {
        let o = g.orientation;
        let sized = g.theme.ruler_sized(self.look.size.factor());
        let mut at = 0.0;
        let mut shown = Vec::new();
        let mut ops = Vec::new();
        let mut style = None;
        let cx = Ctx {
            world: &self.world,
            look: &self.look,
            drift: self.drift.as_ref().ok(),
            theme: &g.theme,
            o,
            body_len,
            head,
        };
        let mut head_need = 0.0_f32;
        for (n, (rung, extent)) in self.rungs.iter_mut().zip(extents).enumerate() {
            let span = match o {
                Orientation::Horizontal => Rect::from_min_size(pos2(0.0, at), vec2(viewport.width(), *extent)),
                Orientation::Vertical => Rect::from_min_size(pos2(at, 0.0), vec2(*extent, viewport.height())),
            };
            let origin = top_left + span.min.to_vec2();
            at += extent;
            if !span.intersects(viewport) {
                continue;
            }
            shown.push(n);
            let caption = match o {
                Orientation::Horizontal => Rect::from_min_size(origin, vec2(span.width(), CAPTION_H_PT)),
                Orientation::Vertical => Rect::from_min_size(origin, vec2(extent - RUNG_GAP_PT, CAPTION_V_PT)),
            };
            let mut row_at = match o {
                Orientation::Horizontal => origin + vec2(0.0, CAPTION_H_PT),
                Orientation::Vertical => origin + vec2(0.0, CAPTION_V_PT),
            };
            let mut note = String::new();
            for (j, row) in rung.rows.iter_mut().enumerate() {
                let child = ui.new_child(UiBuilder::new().id_salt(("ruler-row", n, j)).max_rect(ui.max_rect()));
                let painted = show_row(&child, row_at, row, &cx);
                if j == 0 {
                    note = painted.note;
                }
                style = style.or(painted.style);
                head_need = head_need.max(painted.head_need);
                ops.extend(painted.ops.into_iter().map(|op| (n, j, op)));
                if painted.error.is_some() {
                    self.error = painted.error;
                }
                let (t, e) = across(row.kind, &self.look, &sized, o);
                let step = t + e.iter().sum::<f32>() + ROW_GAP_PT;
                row_at += match o {
                    Orientation::Horizontal => vec2(0.0, step),
                    Orientation::Vertical => vec2(step, 0.0),
                };
            }
            let status = rung.rows.first().map(|r| status(rung.number, r, cx.drift)).unwrap_or_default() + &note;
            caption_ui(ui, caption, &g.theme, &rung.caption, &status, o);
        }
        self.head.settle(ui, self.head_look(o), head_need, head_limits(o));
        if let Some(s) = style {
            self.look.style = s;
        }
        self.shown = shown;
        let vp = Viewport::new(f64::from(body_len));
        for (n, j, op) in ops {
            if let Some(vp) = vp {
                self.apply(n, j, op, vp);
            }
        }
    }

    /// Applies `op` from row `j` of rung `n`: a pan or zoom to every row when linked, else to that row; a cursor or
    /// selection to that row.
    fn apply(&mut self, n: usize, j: usize, op: Op, vp: Viewport) {
        let linked = self.linked;
        let mut result = Ok(());
        for (rn, rung) in self.rungs.iter_mut().enumerate() {
            for (rj, row) in rung.rows.iter_mut().enumerate() {
                let this = rn == n && rj == j;
                match op {
                    Op::Pan(_) | Op::Zoom { .. } if linked || this => {
                        result = result.and(move_view(&mut row.view, op, vp));
                        if let Some(own) = row.own.as_mut() {
                            result = result.and(move_view(own, op, vp));
                        }
                    }
                    Op::Cursor(t) if this => row.view.set_cursor(Some(t)),
                    Op::Select(s) if this => row.view.select(Selection::range_only(s)),
                    _ => {}
                }
            }
        }
        self.error = result.err();
    }
}

/// A rung's caption and, beside or under it, its status in the faint ink.
fn caption_ui(ui: &mut Ui, rect: Rect, theme: &Theme, caption: &str, status: &str, o: Orientation) {
    let text = RichText::new(caption).font(theme.ui_font()).color(theme.colors.ink);
    let faint = RichText::new(status).font(theme.ui_font()).color(theme.colors.ink4);
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).id_salt(("caption", caption)));
    // a caption wrapped past its cell is cut there, so it never covers the head under it and takes its pointer
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    match o {
        Orientation::Horizontal => {
            child.horizontal(|ui| {
                ui.add(Label::new(text).truncate());
                ui.add(Label::new(faint).truncate());
            });
        }
        Orientation::Vertical => {
            child.add(Label::new(text).wrap());
            child.add(Label::new(faint).truncate());
        }
    }
}

impl Page for RulerPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        self.controls(ui, g);
        for row in self.rungs.iter_mut().flat_map(|r| r.rows.iter_mut()) {
            row.view.set_offset_reference(self.look.reference);
        }
        self.ladder(ui, g);
    }
}
