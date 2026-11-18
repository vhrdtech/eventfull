//! The ruler page (E2, frame 12): the time ruler live over a minute of synthetic data, with its style switch, idle
//! folded or in true time, a device clock's comb through its map and the offsets' reference (S26).

use egui::{Rect, RichText, Sense, Ui, Vec2, pos2, vec2};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Ratio64, Rounding, Tick, TickSpan};
use eventfull_timeline::ruler;
use eventfull_view::ruler::{DateStyle, LabelFit, OffsetReference, RulerInput, RulerStyle};
use eventfull_view::{IdleMode, Selection, Spans, TimeAxis, ViewState, Viewport, Window, WindowError};
use exact_units::Magnitude;

use crate::{Globals, Orientation, Page, PageEntry};

inventory::submit! { PageEntry { name: "Ruler", group: "Elements", make: || Box::new(RulerPage::new()) } }

/// 18 Nov 2026 12:03:14 UTC in ns since the Unix epoch: the data's start.
const BASE: i64 = 1_795_003_394_000_000_000;
/// Seconds of synthetic data.
const DATA_S: i64 = 60;
/// Bursts of data repeat every this many ns, each half as long, except in the idle stretch.
const BURST_NS: i64 = 2_000_000_000;
/// The long idle stretch: from 10 s to 44.7 s.
const IDLE_NS: (i64, i64) = (10_000_000_000, 44_700_000_000);
/// The head cell's length along a horizontal ruler, and its height above a vertical one.
const HEAD_H_PT: f32 = 200.0;
const HEAD_V_PT: f32 = 64.0;
/// The data band's thickness.
const DATA_PT: f32 = 14.0;
/// The device comb's width across a vertical ruler.
const COMB_V_PT: f32 = 84.0;
/// Zoom per point of wheel scroll: e raised to this times the scroll.
const ZOOM_PER_PT: f64 = 0.004;

/// What a drag on the ruler does.
#[derive(Debug, Clone, Copy)]
enum Drag {
    Pan,
    /// Shift held: a selection from this tick.
    Select {
        from: Tick,
    },
}

/// One ruler over a view of a UTC host clock, a device clock mapped to it, and synthetic data with a long idle
/// stretch.
struct RulerPage {
    view: ViewState,
    style: RulerStyle,
    /// How dates read (S29, an app setting; the page holds it until the app has its settings).
    date: DateStyle,
    comb: bool,
    host: Clock,
    device: Clock,
    map: ClockMap,
    data: Spans,
    idle: Spans,
    markers: [(Tick, u32); 2],
    drag: Option<Drag>,
    /// The last call the view refused, shown until the next succeeds.
    error: Option<WindowError>,
}

/// Bursts of data every [BURST_NS] over [DATA_S] seconds, none in [IDLE_NS]; the idle stretches are the gaps.
fn synthetic() -> (Spans, Spans) {
    let mut data = Vec::new();
    let mut t = 0;
    while t < DATA_S * 1_000_000_000 {
        if t + BURST_NS / 2 <= IDLE_NS.0 || t >= IDLE_NS.1 {
            data.extend(TickSpan::new(Tick(BASE + t), Tick(BASE + t + BURST_NS / 2)));
        }
        t += if t < IDLE_NS.0 && t + BURST_NS >= IDLE_NS.0 {
            IDLE_NS.1 - t
        } else {
            BURST_NS
        };
    }
    let idle = data
        .windows(2)
        .filter_map(|w| match w {
            [a, b] => TickSpan::new(a.end(), b.start()),
            _ => None,
        })
        .collect();
    (Spans::new(data), idle)
}

impl RulerPage {
    fn new() -> RulerPage {
        let host = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::UnixEpoch, Rate::new(Magnitude::pow10(9)), "host".to_owned())
            .expect("a 1 GHz UTC clock is valid");
        let device = Clock::with_tick_resolution(ClockKey(2), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "dev0".to_owned())
            .expect("a 1 GHz boot clock is valid");
        // device 1234 s at host BASE; 50 s on, the device reads 1.8 ms more
        let (d0, cut) = (1_234_000_000_000i64, 1_284_000_000_000i64);
        let s1 = MapSegment::new(Tick(d0), Some(Tick(cut)), Tick(BASE), Ratio64::new(1, 1).expect("1/1 is a ratio"), 0)
            .expect("a segment of 50 s");
        let s2 = MapSegment::offset(Tick(cut + 1_800_000), Tick(BASE + 50_000_000_000));
        let map = ClockMap::new(device.key(), host.key(), vec![s1, s2]).expect("two segments in order");
        let (data, idle) = synthetic();
        let w = Window::new(AxisAnchor::new(host.key(), Tick(BASE)), -1.0, 62.0).expect("a 62 s window is valid");
        let mut view = ViewState::new(host.clone(), w).expect("the window counts the host clock");
        view.set_cursor(Some(Tick(BASE + 5_452_837_400)));
        RulerPage {
            view,
            style: RulerStyle::Instrument,
            date: DateStyle::default(),
            comb: true,
            host,
            device,
            map,
            data,
            idle,
            markers: [(Tick(BASE + 3_000_000_000), 1), (Tick(BASE + 52_250_000_000), 2)],
            drag: None,
            error: None,
        }
    }

    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        let t = &g.theme;
        ui.label(
            RichText::new("Drag: pan · wheel: zoom about the pointer · click: cursor · Shift+drag: selection")
                .font(t.ui_font())
                .color(t.colors.ink2),
        );
        ui.horizontal(|ui| {
            ui.label("Style");
            for s in RulerStyle::ALL {
                ui.selectable_value(&mut self.style, s, s.letter());
            }
            ui.separator();
            ui.label("Idle");
            let mut idle = self.view.idle();
            ui.selectable_value(&mut idle, IdleMode::Folded, "folded");
            ui.selectable_value(&mut idle, IdleMode::TrueTime, "true time");
            self.view.set_idle(idle);
            ui.separator();
            ui.label("Offsets from");
            let mut r = self.view.offset_reference();
            ui.selectable_value(&mut r, OffsetReference::CursorElseStart, "cursor, else start");
            ui.selectable_value(&mut r, OffsetReference::WindowStart, "window start");
            let cursor = self.view.cursor();
            let pinned = matches!(r, OffsetReference::Pinned(_));
            let pin = ui
                .add_enabled(cursor.is_some(), egui::Button::selectable(pinned, "pin at cursor"))
                .on_disabled_hover_text("Needs a cursor: click on the ruler to set one.");
            if pin.clicked()
                && let Some(c) = cursor
            {
                r = OffsetReference::Pinned(c);
            }
            self.view.set_offset_reference(r);
            ui.separator();
            ui.label("Dates");
            ui.selectable_value(&mut self.date, DateStyle::DayMonthYear, "18 Nov 2026");
            ui.selectable_value(&mut self.date, DateStyle::Iso, "2026-11-18");
            ui.separator();
            ui.checkbox(&mut self.comb, "device comb");
        });
        ui.label(RichText::new(self.readout()).font(t.ui_font()).color(t.colors.ink3));
        let err = self.error.map_or_else(String::new, |e| format!("refused: {e}"));
        ui.label(RichText::new(err).font(t.ui_font()).color(t.colors.ink3));
        ui.add_space(6.0);
    }

    /// The page's state in one line: "ruler · style A · idle folded · window -1 s + 62 s · cursor 5452837400".
    fn readout(&self) -> String {
        let w = self.view.window();
        let idle = match self.view.idle() {
            IdleMode::Folded => "folded",
            IdleMode::TrueTime => "true time",
        };
        let reference = match self.view.offset_reference() {
            OffsetReference::CursorElseStart => "cursor".to_owned(),
            OffsetReference::WindowStart => "start".to_owned(),
            OffsetReference::Pinned(t) => format!("pinned {}", t.0 - BASE),
        };
        let date = match self.date {
            DateStyle::DayMonthYear => "day month year",
            DateStyle::Iso => "ISO",
        };
        let cursor = self.view.cursor().map_or_else(|| "none".to_owned(), |t| (t.0 - BASE).to_string());
        let sel = self
            .view
            .selection()
            .range()
            .map_or_else(|| "none".to_owned(), |r| format!("{} ns", r.end().0 - r.start().0));
        format!(
            "ruler · style {} · idle {idle} · offsets from {reference} · dates {date} · window {:.6} s + {:.6} s · cursor {cursor} · selection {sel}",
            self.style.letter(),
            w.start_s() + (w.anchor().tick.0 - BASE) as f64 * 1e-9,
            w.span_s()
        )
    }

    /// Pan, zoom, cursor and selection from the pointer over `body`.
    fn interact(&mut self, ui: &Ui, body: Rect, o: Orientation, vp: Viewport) {
        let along = |p: egui::Pos2| {
            f64::from(match o {
                Orientation::Horizontal => p.x - body.left(),
                Orientation::Vertical => p.y - body.top(),
            })
        };
        let response = ui.interact(body, ui.id().with("ruler-body"), Sense::click_and_drag());
        let mut result: Result<(), WindowError> = Ok(());
        if response.drag_started() {
            let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(body.center());
            self.drag = Some(if ui.input(|i| i.modifiers.shift) {
                match self.view.tick_at_px(along(origin), vp, Rounding::NearestEven) {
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
            && let Some(drag) = self.drag
        {
            result = match drag {
                Drag::Pan => {
                    let d = response.drag_delta();
                    let d_along = match o {
                        Orientation::Horizontal => d.x,
                        Orientation::Vertical => d.y,
                    };
                    self.view.pan_px(-f64::from(d_along), vp)
                }
                Drag::Select { from } => match response.interact_pointer_pos() {
                    Some(p) => self.view.tick_at_px(along(p), vp, Rounding::NearestEven).map(|to| {
                        let (a, b) = if to < from { (to, from) } else { (from, to) };
                        if let Some(span) = TickSpan::new(a, b) {
                            self.view.select(Selection::range_only(span));
                        }
                    }),
                    None => Ok(()),
                },
            };
        }
        if response.drag_stopped() {
            self.drag = None;
        }
        if response.clicked()
            && let Some(p) = response.interact_pointer_pos()
        {
            result = self.view.tick_at_px(along(p), vp, Rounding::NearestEven).map(|t| self.view.set_cursor(Some(t)));
        }
        if let Some(p) = response.hover_pos() {
            let wheel = ui.input(|i| i.smooth_scroll_delta.x + i.smooth_scroll_delta.y);
            if wheel != 0.0 {
                result = self.view.zoom_about_px(along(p), (f64::from(wheel) * ZOOM_PER_PT).exp(), vp);
            }
        }
        if response.drag_started() || response.dragged() || response.clicked() || result.is_err() {
            self.error = result.err();
        }
    }
}

fn view_orientation(o: Orientation) -> eventfull_view::Orientation {
    match o {
        Orientation::Horizontal => eventfull_view::Orientation::Horizontal,
        Orientation::Vertical => eventfull_view::Orientation::Vertical,
    }
}

/// The rectangles of the head, the ruler, the device comb's head and body, and the data band, from `at`.
struct Places {
    head: Rect,
    body: Rect,
    comb_head: Rect,
    comb: Rect,
    data: Rect,
}

fn places(at: egui::Pos2, room: Vec2, thick: f32, comb_px: f32, o: Orientation) -> Places {
    match o {
        Orientation::Horizontal => {
            let len = (room.x - HEAD_H_PT).max(1.0);
            let row = |y: f32, h: f32| {
                (
                    Rect::from_min_size(pos2(at.x, y), vec2(HEAD_H_PT, h)),
                    Rect::from_min_size(pos2(at.x + HEAD_H_PT, y), vec2(len, h)),
                )
            };
            let (head, body) = row(at.y, thick);
            let (comb_head, comb) = row(at.y + thick, comb_px);
            let (_, data) = row(at.y + thick + comb_px + 4.0, DATA_PT);
            Places { head, body, comb_head, comb, data }
        }
        Orientation::Vertical => {
            let len = (room.y - HEAD_V_PT).max(1.0);
            let col = |x: f32, w: f32| {
                (
                    Rect::from_min_size(pos2(x, at.y), vec2(w, HEAD_V_PT)),
                    Rect::from_min_size(pos2(x, at.y + HEAD_V_PT), vec2(w, len)),
                )
            };
            let (head, body) = col(at.x, thick);
            let (comb_head, comb) = col(at.x + thick, comb_px);
            let (_, data) = col(at.x + thick + comb_px + 4.0, DATA_PT);
            Places { head, body, comb_head, comb, data }
        }
    }
}

impl Page for RulerPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        self.controls(ui, g);
        let theme = &g.theme;
        let o = view_orientation(g.orientation);
        let thick = ruler::thickness(theme, self.style, o);
        let comb_px = if self.comb {
            match g.orientation {
                Orientation::Horizontal => theme.sizes.clock_comb_px,
                Orientation::Vertical => COMB_V_PT,
            }
        } else {
            0.0
        };
        let room = ui.available_size();
        let p = places(ui.cursor().min, room, thick, comb_px, g.orientation);
        let len = match g.orientation {
            Orientation::Horizontal => p.body.width(),
            Orientation::Vertical => p.body.height(),
        };
        let Some(vp) = Viewport::new(f64::from(len)) else { return };
        ui.allocate_rect(p.head.union(p.body).union(p.data), Sense::hover());
        self.interact(ui, p.body.union(p.comb), g.orientation, vp);

        let Ok(axis) = TimeAxis::new(&self.host, self.view.window(), vp, &self.idle, self.view.idle()) else {
            return;
        };
        let input = RulerInput {
            style: self.style,
            clock: &self.host,
            cursor: self.view.cursor(),
            selection: self.view.selection().range(),
            markers: &self.markers,
            data: &self.data,
            idle: &self.idle,
            reference: self.view.offset_reference(),
            date: self.date,
        };
        let painter = ui.painter();
        let width = ruler::tick_width(painter, theme);
        let fit = LabelFit { orientation: o, width: &width };
        let layout = eventfull_view::ruler::layout(&axis, &input, &fit);
        ruler::paint(painter, p.body, theme, &layout);
        if let Some(s) = ruler::show_head(ui, p.head, theme, &layout, "host · wall UTC") {
            self.style = s;
        }
        if self.comb {
            let comb = eventfull_view::ruler::mapped_comb(&axis, &self.host, &self.device, &self.map, &fit);
            ruler::paint_clock_comb(painter, p.comb, o, theme, &comb);
            ruler::paint_clock_head(painter, p.comb_head, theme, "dev0 · boot", "through its map");
        }
        // the data band: where some track has data, on the axis
        painter.rect_filled(p.data, 0.0, theme.colors.surface);
        for d in self.data.as_slice() {
            let (Some(a), Some(b)) = (axis.seconds_of(&self.host, d.start()), axis.seconds_of(&self.host, d.end())) else {
                continue;
            };
            let (xa, xb) = (axis.along_clamped(a) as f32, axis.along_clamped(b) as f32);
            if xb <= xa {
                continue;
            }
            let r = match g.orientation {
                Orientation::Horizontal => Rect::from_x_y_ranges(p.data.left() + xa..=p.data.left() + xb, p.data.y_range()),
                Orientation::Vertical => Rect::from_x_y_ranges(p.data.x_range(), p.data.top() + xa..=p.data.top() + xb),
            };
            painter.rect_filled(r, 0.0, theme.colors.ink3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_data_leaves_one_long_idle_stretch() {
        let (data, idle) = synthetic();
        assert!(data.as_slice().windows(2).all(|w| matches!(w, [a, b] if a.end() < b.start())), "sorted and apart");
        assert_eq!(idle.len(), data.len() - 1);
        let longest = idle.as_slice().iter().map(|s| s.end().0 - s.start().0).max();
        assert_eq!(longest, Some(IDLE_NS.1 - IDLE_NS.0 + BURST_NS / 2));
    }
}
