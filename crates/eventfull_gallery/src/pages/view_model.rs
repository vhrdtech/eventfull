//! The view model page: two views of `eventfull_view` linked through one context, driven by the mouse, with their
//! window, cursor, selection and hover printed as exact ticks.

use egui::{Align2, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_datagen::Workload;
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockOrigin, FloatSecs, Rate, Rounding, Tick, TickSpan};
use eventfull_view::{Selection, ViewContext, ViewState, Viewport, Window, WindowError};
use exact_units::Magnitude;

use crate::{Globals, Orientation, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "View model",
        group: "Foundations",
        element: "View model",
        order: 20,
        story: Story {
            problem: "An engineer zooms into a CAN burst in one lane and expects the motor current below to show the same \
                      millisecond, with the cursor on the same instant. If each widget keeps its own floating-point window, \
                      the two drift apart by a few ticks after some zooming, and a cursor read at 1 ns no longer matches.",
            setup: "Two strips, A and B, over the same synthetic tracks (bursty spans and a jittery periodic signal), each a \
                    ViewState of eventfull_view, linked through one ViewContext. Each strip prints its window, cursor, \
                    selection and hover in exact ticks.",
            try_it: "Drag strip A to pan and use the wheel to zoom: B follows tick for tick. Untick linked on B and pan \
                     again, or tick pinned: a pinned view keeps its own window but still shares the cursor and selection.",
            solution: "The view model holds time as a clock, an anchor tick and an exact window, not as screen floats. \
                       Views linked through a context share window, cursor and selection exactly, and every egui widget \
                       is drawn from that state.",
        },
        make: || Box::new(ViewModelPage::new()),
    }
}

/// Thickness of a horizontal strip.
const STRIP_ACROSS_PT: f32 = 120.0;
/// Width of a vertical strip.
const COLUMN_ACROSS_PT: f32 = 170.0;
/// Zoom per point of wheel scroll: e raised to this times the scroll.
const ZOOM_PER_PT: f64 = 0.004;
/// How close the pointer must be to an item to hover it.
const HIT_PT: f64 = 3.0;
/// Grid lines a window shows at least.
const GRID_LINES_MIN: f64 = 5.0;

/// One synthetic track.
struct Lane {
    track: TrackId,
    name: &'static str,
    starts: Vec<i64>,
    /// End ticks for spans; none for instants.
    ends: Option<Vec<i64>>,
}

impl Lane {
    fn of(track: u64, w: Workload) -> Self {
        Self {
            track: TrackId(track),
            name: w.name,
            starts: w.starts,
            ends: w.ends,
        }
    }

    fn end(&self, i: usize) -> Option<i64> {
        match &self.ends {
            Some(e) => e.get(i).copied(),
            None => self.starts.get(i).copied(),
        }
    }

    /// The last item starting at or before `hi` when it reaches `lo`. Items of one lane do not overlap.
    fn hit(&self, lo: i64, hi: i64) -> Option<usize> {
        let i = self.starts.partition_point(|&s| s <= hi).checked_sub(1)?;
        (self.end(i)? >= lo).then_some(i)
    }

    fn total(&self) -> Option<TickSpan> {
        let last = self.ends.as_ref().unwrap_or(&self.starts).iter().max()?;
        TickSpan::new(Tick(*self.starts.first()?), Tick(*last))
    }
}

/// What a drag in a strip does.
#[derive(Debug, Clone, Copy)]
enum Drag {
    Pan,
    /// Shift held: a selection from this tick.
    Select {
        from: Tick,
    },
}

/// One view and its strip.
struct Strip {
    label: &'static str,
    view: ViewState,
    drag: Option<Drag>,
    /// The last call the view refused, shown until the next succeeds.
    error: Option<WindowError>,
}

/// Two linked views over the same synthetic tracks.
struct ViewModelPage {
    ctx: ViewContext,
    strips: [Strip; 2],
    lanes: [Lane; 2],
}

/// The 1 ns host clock both views count.
fn ns_clock() -> Clock {
    Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, Rate::new(Magnitude::pow10(9)), "host".to_owned())
        .expect("a 1 GHz free clock is valid")
}

const RUN: RunId = RunId { record: [0x67; 16], nonce: 0 };

impl ViewModelPage {
    fn new() -> Self {
        let lanes = [
            Lane::of(1, eventfull_datagen::bursty_spans(3000, 7)),
            Lane::of(
                2,
                eventfull_datagen::periodic_jitter(400, 11, eventfull_time::Ticks(40_000_000), eventfull_time::Ticks(4_000_000)),
            ),
        ];
        let all = lanes.iter().filter_map(Lane::total).reduce(TickSpan::hull).expect("the lanes are not empty");
        let clock = ns_clock();
        let view = |label| {
            let w =
                Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(1.0)).expect("a 1 s window is valid");
            let mut view = ViewState::new(clock.clone(), w).expect("the window counts the view's clock");
            view.fit(all).expect("the data fits the clock");
            Strip { label, view, drag: None, error: None }
        };
        let ctx = ViewContext::new(clock.key());
        let mut strips = [view("A"), view("B")];
        for s in &mut strips {
            s.view.link(&ctx).expect("the context counts the views' clock");
        }
        Self { ctx, strips, lanes }
    }
}

impl Page for ViewModelPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let t = &g.theme;
        ui.label(
            RichText::new("Drag: pan · wheel: zoom about the pointer · click: cursor · Shift+drag: selection")
                .font(t.ui_font())
                .color(t.colors.ink2),
        );
        ui.add_space(crate::gallery::GAP_PX);
        for s in &mut self.strips {
            s.view.sync();
        }
        match g.orientation {
            Orientation::Horizontal => {
                for i in 0..self.strips.len() {
                    let size = vec2(ui.available_width(), STRIP_ACROSS_PT);
                    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                    self.strip(ui, i, rect, g);
                    self.readout(ui, i, g);
                    ui.add_space(crate::gallery::GAP_WIDE_PX);
                }
                self.context_readout(ui, g);
            }
            Orientation::Vertical => {
                ui.horizontal_top(|ui| {
                    let height = ui.available_height().max(STRIP_ACROSS_PT);
                    for i in 0..self.strips.len() {
                        let (rect, _) = ui.allocate_exact_size(vec2(COLUMN_ACROSS_PT, height), Sense::hover());
                        self.strip(ui, i, rect, g);
                    }
                    ui.vertical(|ui| {
                        for i in 0..self.strips.len() {
                            self.readout(ui, i, g);
                            ui.add_space(crate::gallery::GAP_WIDE_PX);
                        }
                        self.context_readout(ui, g);
                    });
                });
            }
        }
    }
}

/// Maps "along time" and "across" to screen positions in a strip.
#[derive(Clone, Copy)]
struct Frame {
    rect: Rect,
    orientation: Orientation,
}

impl Frame {
    fn len_along(self) -> f32 {
        match self.orientation {
            Orientation::Horizontal => self.rect.width(),
            Orientation::Vertical => self.rect.height(),
        }
    }

    fn len_across(self) -> f32 {
        match self.orientation {
            Orientation::Horizontal => self.rect.height(),
            Orientation::Vertical => self.rect.width(),
        }
    }

    fn along(self, p: Pos2) -> f64 {
        f64::from(match self.orientation {
            Orientation::Horizontal => p.x - self.rect.left(),
            Orientation::Vertical => p.y - self.rect.top(),
        })
    }

    fn across(self, p: Pos2) -> f32 {
        match self.orientation {
            Orientation::Horizontal => p.y - self.rect.top(),
            Orientation::Vertical => p.x - self.rect.left(),
        }
    }

    fn pos(self, along: f32, across: f32) -> Pos2 {
        match self.orientation {
            Orientation::Horizontal => pos2(self.rect.left() + along, self.rect.top() + across),
            Orientation::Vertical => pos2(self.rect.left() + across, self.rect.top() + along),
        }
    }

    /// The rect from `a0` to `a1` along and `c0` to `c1` across.
    fn rect(self, (a0, a1): (f32, f32), (c0, c1): (f32, f32)) -> Rect {
        Rect::from_two_pos(self.pos(a0, c0), self.pos(a1, c1))
    }

    /// The scroll that moves along time: vertical wheel in both orientations, and the other wheel axis too.
    fn wheel(scroll: Vec2) -> f32 {
        scroll.y + scroll.x
    }
}

impl ViewModelPage {
    /// Takes the pointer in strip `i`, then paints it.
    fn strip(&mut self, ui: &mut Ui, i: usize, rect: Rect, g: &Globals) {
        let lanes = &self.lanes;
        let Some(s) = self.strips.get_mut(i) else { return };
        let f = Frame { rect, orientation: g.orientation };
        let Some(vp) = Viewport::new(f64::from(f.len_along())) else {
            return;
        };
        let response = ui.interact(rect, ui.id().with(("view-strip", i)), Sense::click_and_drag());
        let pointer = response.hover_pos();
        let mut result: Result<(), WindowError> = Ok(());
        if response.drag_started() {
            let origin = ui.input(|inp| inp.pointer.press_origin()).unwrap_or(rect.center());
            s.drag = Some(if ui.input(|inp| inp.modifiers.shift) {
                match s.view.tick_at_px(f.along(origin), vp, Rounding::NearestEven) {
                    Ok(from) => Drag::Select { from },
                    Err(e) => {
                        result = Err(e);
                        Drag::Pan
                    }
                }
            } else {
                Drag::Pan
            });
        }
        if response.dragged()
            && let Some(drag) = s.drag
        {
            result = match drag {
                Drag::Pan => {
                    let d = response.drag_delta();
                    let d_along = match g.orientation {
                        Orientation::Horizontal => d.x,
                        Orientation::Vertical => d.y,
                    };
                    s.view.pan_px(-f64::from(d_along), vp)
                }
                Drag::Select { from } => match response.interact_pointer_pos() {
                    Some(p) => s.view.tick_at_px(f.along(p), vp, Rounding::NearestEven).map(|to| {
                        let (a, b) = if to < from { (to, from) } else { (from, to) };
                        if let Some(span) = TickSpan::new(a, b) {
                            s.view.select(Selection::range_only(span));
                        }
                    }),
                    None => Ok(()),
                },
            };
        }
        if response.drag_stopped() {
            s.drag = None;
        }
        if response.clicked()
            && let Some(p) = response.interact_pointer_pos()
        {
            result = s.view.tick_at_px(f.along(p), vp, Rounding::NearestEven).map(|t| s.view.set_cursor(Some(t)));
        }
        if let Some(p) = pointer {
            let wheel = Frame::wheel(ui.input(|inp| inp.smooth_scroll_delta));
            if wheel != 0.0 {
                result = s.view.zoom_about_px(f.along(p), (f64::from(wheel) * ZOOM_PER_PT).exp(), vp);
            }
            let hover = hovered(&s.view, lanes, f, vp, p);
            s.view.set_hover(hover);
        } else {
            s.view.set_hover(None);
        }
        if response.drag_started() || response.dragged() || response.clicked() || pointer.is_some_and(|_| result.is_err()) {
            s.error = result.err();
        }
        paint(ui, s, lanes, f, vp, g);
    }

    fn readout(&mut self, ui: &mut Ui, i: usize, g: &Globals) {
        let Some(s) = self.strips.get_mut(i) else { return };
        let t = &g.theme;
        let mono = |text: String| RichText::new(text).font(t.label_font()).color(t.colors.ink);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("View {}", s.label)).font(t.caption_font()).color(t.colors.ink));
            let mut linked = s.view.context().is_some();
            if ui.checkbox(&mut linked, "linked").changed() {
                if linked {
                    if let Err(e) = s.view.link(&self.ctx) {
                        ui.label(mono(format!("link refused: {e}")));
                    }
                } else {
                    s.view.unlink();
                }
            }
            let mut pinned = s.view.is_pinned();
            if ui
                .checkbox(&mut pinned, "pinned")
                .on_hover_text("A pinned view keeps its own window but shares the cursor and selection")
                .changed()
            {
                s.view.set_pinned(pinned);
            }
        });
        let v = &s.view;
        let w = v.window();
        let window = match v.visible() {
            Ok(span) => format!("ticks {} .. {}  ({} ticks)", ticks(span.start()), ticks(span.end()), len(span)),
            Err(e) => format!("not shown: {e}"),
        };
        let lines = [
            format!("window     {window}"),
            format!(
                "           start {:.9} s after tick {}, span {:.9} s",
                w.start().get(),
                ticks(w.anchor().tick),
                w.span().get()
            ),
            format!("cursor     {}", v.cursor().map_or("none".to_owned(), |c| format!("tick {}", ticks(c)))),
            format!("selection  {}", selection(v.selection())),
            format!("hover      {}", hover(v.hover())),
            format!("refused    {}", s.error.map_or("nothing".to_owned(), |e| e.to_string())),
        ];
        for line in lines {
            ui.label(mono(line));
        }
    }

    fn context_readout(&self, ui: &mut Ui, g: &Globals) {
        let t = &g.theme;
        let (version, shared) = self.ctx.get();
        let window = shared
            .window
            .map_or("none".to_owned(), |w| format!("start {:.9} s, span {:.9} s", w.start().get(), w.span().get()));
        let lines = [
            format!("Context    version {version}"),
            format!("window     {window}"),
            format!("cursor     {}", shared.cursor.map_or("none".to_owned(), |c| format!("tick {}", ticks(c)))),
            format!("selection  {}", selection(&shared.selection)),
            format!("hover      {}", hover(shared.hover.map(|h| h.item))),
        ];
        for line in lines {
            ui.label(RichText::new(line).font(t.label_font()).color(t.colors.ink2));
        }
    }
}

/// The item under `p`, in the lane the pointer is across.
fn hovered(view: &ViewState, lanes: &[Lane; 2], f: Frame, vp: Viewport, p: Pos2) -> Option<ItemRef> {
    let lane_across = f.len_across() / lanes.len() as f32;
    let lane = lanes.get((f.across(p) / lane_across).floor() as usize)?;
    let at = f.along(p);
    let lo = view.tick_at_px(at - HIT_PT, vp, Rounding::Floor).ok()?;
    let hi = view.tick_at_px(at + HIT_PT, vp, Rounding::Ceil).ok()?;
    let i = lane.hit(lo.0, hi.0)?;
    Some(ItemRef { run: RUN, track: lane.track, ordinal: i as u64 })
}

fn paint(ui: &Ui, s: &Strip, lanes: &[Lane; 2], f: Frame, vp: Viewport, g: &Globals) {
    let c = &g.theme.colors;
    let sz = &g.theme.sizes;
    let p = ui.painter_at(f.rect);
    p.rect_filled(f.rect, 0.0, c.bg);
    let v = &s.view;
    let w = v.window();
    // grid at a power of ten seconds
    let step_s = 10f64.powf((w.span().get() / GRID_LINES_MIN).log10().floor());
    let mut gs = (w.start().get() / step_s).ceil() * step_s;
    while gs <= w.end().get() {
        let a = w.px_at(FloatSecs::of(gs), vp) as f32;
        p.line_segment([f.pos(a, 0.0), f.pos(a, f.len_across())], Stroke::new(sz.hairline_px, c.grid));
        gs += step_s;
    }
    let lane_across = f.len_across() / lanes.len() as f32;
    let at = |t: i64| v.px_at_tick(Tick(t), vp).ok().map(|a| a as f32);
    let Ok(visible) = v.visible() else { return };
    let hover = v.hover();
    for (li, lane) in lanes.iter().enumerate() {
        let c0 = li as f32 * lane_across;
        if li % 2 == 1 {
            p.rect_filled(f.rect((0.0, f.len_along()), (c0, c0 + lane_across)), 0.0, c.stripe.gamma_multiply(0.6));
        }
        let cat = li % c.cat.len();
        let (stroke, fill) = (c.cat.get(cat).copied().unwrap_or(c.ink), c.cat_bg.get(cat).copied().unwrap_or(c.surface));
        p.text(f.pos(4.0, c0 + 2.0), Align2::LEFT_TOP, lane.name, g.theme.tick_font(), c.ink3);
        let across = (c0 + lane_across * 0.35, c0 + lane_across * 0.85);
        let first = lane.starts.partition_point(|&t| t < visible.start().0).saturating_sub(1);
        for (i, &start) in lane.starts.iter().enumerate().skip(first) {
            if start > visible.end().0 {
                break;
            }
            let (Some(a0), Some(a1)) = (at(start), lane.end(i).and_then(at)) else {
                continue;
            };
            let item = ItemRef { run: RUN, track: lane.track, ordinal: i as u64 };
            let r = if lane.ends.is_some() {
                f.rect((a0, a1.max(a0 + 1.0)), across)
            } else {
                let half = sz.instant_half_px;
                f.rect((a0 - half, a0 + half), across)
            };
            if r.width() > 3.0 && r.height() > 3.0 {
                p.rect_filled(r, sz.corner_px, fill);
                p.rect_stroke(r, sz.corner_px, Stroke::new(sz.hairline_px, stroke), StrokeKind::Inside);
            } else {
                p.rect_filled(r, 0.0, stroke);
            }
            if hover == Some(item) {
                p.rect_stroke(r.expand(1.0), sz.corner_px, Stroke::new(sz.selection_px, c.ink), StrokeKind::Outside);
            }
        }
    }
    if let Some(span) = v.selection().range()
        && let (Some(a0), Some(a1)) = (at(span.start().0), at(span.end().0))
    {
        let r = f.rect((a0, a1), (0.0, f.len_across()));
        p.rect_filled(r, 0.0, c.accent_wash);
        for a in [a0, a1] {
            p.line_segment([f.pos(a, 0.0), f.pos(a, f.len_across())], Stroke::new(sz.hairline_px, c.accent));
        }
    }
    if let Some(a) = v.cursor().and_then(|t| at(t.0)) {
        p.line_segment([f.pos(a, 0.0), f.pos(a, f.len_across())], Stroke::new(sz.emphasis_px, c.accent));
    }
    p.text(f.rect.right_top() + vec2(-6.0, 4.0), Align2::RIGHT_TOP, s.label, g.theme.caption_font(), c.ink2);
    p.rect_stroke(f.rect, 0.0, Stroke::new(sz.hairline_px, c.line), StrokeKind::Inside);
}

/// A tick with its digits in groups of three.
fn ticks(t: Tick) -> String {
    grouped(i128::from(t.0))
}

fn len(span: TickSpan) -> String {
    grouped(i128::from(span.end().0) - i128::from(span.start().0))
}

fn grouped(v: i128) -> String {
    let digits = v.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if v < 0 {
        out.push('-');
    }
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

fn selection(s: &Selection) -> String {
    match s.range() {
        Some(r) => format!("ticks {} .. {}  ({} ticks)", ticks(r.start()), ticks(r.end()), len(r)),
        None if s.is_empty() => "none".to_owned(),
        None => format!("{} items", s.items().len()),
    }
}

fn hover(h: Option<ItemRef>) -> String {
    h.map_or("none".to_owned(), |i| format!("track {} item {}", i.track.0, i.ordinal))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_group_by_three() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(1234567), "1 234 567");
        assert_eq!(grouped(-123456), "-123 456");
        assert_eq!(grouped(i128::from(i64::MIN)), "-9 223 372 036 854 775 808");
    }

    #[test]
    fn lanes_hit_the_item_under_the_pointer() {
        let lane = Lane {
            track: TrackId(1),
            name: "t",
            starts: vec![10, 20, 40],
            ends: Some(vec![15, 30, 41]),
        };
        assert_eq!(lane.hit(12, 13), Some(0));
        assert_eq!(lane.hit(16, 18), None, "between items");
        assert_eq!(lane.hit(29, 35), Some(1));
        assert_eq!(lane.hit(0, 5), None, "before the first");
        let instants = Lane { track: TrackId(2), name: "i", starts: vec![10, 20], ends: None };
        assert_eq!(instants.hit(9, 11), Some(0));
        assert_eq!(instants.hit(11, 19), None);
    }
}
