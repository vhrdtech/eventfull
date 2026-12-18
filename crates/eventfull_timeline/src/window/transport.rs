//! The transport's part of the readout bar (TL-237): play or pause, stop, loop play of the selection, the play speed
//! and the playhead's place in the run, at the bar's left.
//!
//! [TransportBar] is the part's state of one frame, taken from the view; [BarParts](super::bar::BarParts) carries it
//! to the window's bar or a host's. A control that cannot act now is drawn disabled, its tooltip saying why and what
//! would enable it. What a click asks comes back as a [TransportAsk] in the [BarAsk](super::bar::BarAsk).

use egui::{Align2, Color32, Painter, Pos2, Rect, RectAlign, Sense, Stroke, Ui, pos2, vec2};
use eventfull_time::TickSpan;
use eventfull_view::arrange::run_offset;
use eventfull_view::shape::SelectTool;
use eventfull_view::{PlaySource, Speed, ViewState};

use crate::theme::Theme;

/// What the play button is named for assistive technology while paused.
pub const PLAY_LABEL: &str = "Play";
/// What the play button is named for assistive technology while playing.
pub const PAUSE_LABEL: &str = "Pause";
/// What the stop button is named for assistive technology.
pub const STOP_LABEL: &str = "Stop";
/// What the loop button is named for assistive technology.
pub const LOOP_LABEL: &str = "Loop the selection";
/// What the speed button is named for assistive technology, before its speed.
pub const SPEED_LABEL: &str = "play speed";
/// What the playhead's place is named for assistive technology, before its text.
pub const POSITION_LABEL: &str = "playhead";

/// The forward speeds the speed menu offers up to the top speed, in times real time; the top speed joins them.
const SPEED_STEPS: [u8; 7] = [1, 2, 4, 8, 16, 32, 64];
/// Room before the first button.
const PAD_PX: f32 = 8.0;
/// A button's side.
const BUTTON_PX: f32 = 20.0;
/// Room between two buttons, and around the speed button.
const GAP_PX: f32 = 4.0;
/// Room inside the speed button before its text.
const TEXT_PAD_PX: f32 = 6.0;
/// The speed menu's width.
const MENU_PX: f32 = 96.0;
/// The speed menu's gap over the button.
const MENU_GAP_PX: f32 = 2.0;

/// The transport's part of the readout bar of one frame (TL-237).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportBar {
    /// The speed while playing.
    playing: Option<Speed>,
    /// Whether play loops the selection.
    looping: bool,
    /// The fastest the speed menu offers.
    top: u8,
    /// Why nothing can play now: the host's reason, or the timeline's own.
    blocked: Option<String>,
    /// Why Stop does nothing now.
    stop_why: Option<&'static str>,
    /// Whether the selection has a range to loop.
    has_range: bool,
    /// The playhead's offset into the run and the run's length.
    position: Option<(String, String)>,
}

/// What a click on the transport's part asks of the timeline (TL-237).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportAsk {
    /// Play from the playhead at real time, or pause.
    PlayPause,
    /// Pause and put the playhead back where play began.
    Stop,
    /// Loop the selection's range, or stop the loop.
    Loop,
    /// Play at this speed.
    Speed(Speed),
}

/// Where the part's pieces sit.
#[derive(Debug, Clone, Copy)]
struct Placed {
    play: Rect,
    stop: Rect,
    looping: Rect,
    speed: Rect,
    position: Rect,
}

impl TransportBar {
    /// The part of `view` with `run` the run shown; `blocked` is why nothing can play, as the host says
    /// ([Timeline::set_play_blocked](crate::widget::Timeline::set_play_blocked)). Without a host's reason, a view on its
    /// own clock has nothing to play without a run.
    pub fn of(view: &ViewState, run: Option<TickSpan>, blocked: Option<&str>) -> Self {
        let t = view.transport();
        let blocked = blocked_why(view, run, blocked);
        let stop_why = match view.stop_to() {
            _ if t.playing().is_some() => None,
            None => Some("Nothing has played from the playhead yet: Stop puts it back where play began"),
            Some(s) if view.cursor() == Some(s) => Some("The playhead is where play began"),
            Some(_) => None,
        };
        Self {
            playing: t.playing(),
            looping: t.is_looping(),
            top: t.top_speed(),
            blocked,
            stop_why,
            has_range: view.selection().range().is_some_and(|s| s.start() < s.end()),
            position: run.and_then(|r| run_offset(view, r)),
        }
    }

    /// Why nothing can play now, if nothing can.
    pub fn blocked(&self) -> Option<&str> {
        self.blocked.as_deref()
    }

    /// The speed button's text: the speed while playing, else the speed play starts at.
    fn speed_text(&self) -> String {
        speed_text(self.playing.unwrap_or(Speed::FORWARD))
    }

    /// The playhead's place as shown: "0:01.250 / 0:10.000", a dash without a run.
    fn position_text(&self) -> String {
        self.position.as_ref().map_or_else(|| "\u{2013}".to_owned(), |(at, len)| format!("{at} / {len}"))
    }

    /// The width the place takes: room for the run's length on both sides, so the bar holds still while it plays.
    fn position_width(&self, painter: &Painter, theme: &Theme) -> f32 {
        let text = match &self.position {
            Some((at, len)) => format!("\u{2212}{} / {len}", if at.len() > len.len() { at } else { len }),
            None => self.position_text(),
        };
        text_width(painter, theme, &text)
    }

    /// Where the pieces sit from `left`, centred on `y`.
    fn place(&self, painter: &Painter, theme: &Theme, left: f32, y: f32) -> Placed {
        let button = |x: f32| Rect::from_min_size(pos2(x, y - BUTTON_PX / 2.0), vec2(BUTTON_PX, BUTTON_PX));
        let play = button(left + PAD_PX);
        let stop = button(play.right() + 1.0);
        let looping = button(stop.right() + 1.0);
        let speed_w = text_width(painter, theme, &format!("\u{2212}{}\u{d7} \u{2303}", self.top)).max(text_width(
            painter,
            theme,
            &format!("{} \u{2303}", self.speed_text()),
        )) + TEXT_PAD_PX * 2.0;
        let speed = Rect::from_min_size(pos2(looping.right() + GAP_PX, y - BUTTON_PX / 2.0), vec2(speed_w, BUTTON_PX));
        let position = Rect::from_min_size(
            pos2(speed.right() + GAP_PX * 2.0, y - BUTTON_PX / 2.0),
            vec2(self.position_width(painter, theme), BUTTON_PX),
        );
        Placed { play, stop, looping, speed, position }
    }

    /// The width the part takes, its room before the first button included.
    pub(super) fn width(&self, painter: &Painter, theme: &Theme) -> f32 {
        let p = self.place(painter, theme, 0.0, 0.0);
        p.position.right()
    }

    /// Paints the part from `left` on, centred on `y`, and takes its clicks; returns its right end and what they asked.
    pub(super) fn show(&self, ui: &Ui, painter: &Painter, theme: &Theme, (left, y): (f32, f32)) -> (f32, Option<TransportAsk>) {
        let p = self.place(painter, theme, left, y);
        let mut ask = None;
        let can_play = self.blocked.is_none();
        let key = |id: &str| key_of(ui, &[id]);

        let (label, hover) = match (self.playing, &self.blocked) {
            (Some(_), _) => (
                PAUSE_LABEL,
                format!(
                    "Pause at the playhead{}; play faster{}, slower and on into backward{}",
                    key_of(ui, &["transport.play_pause", "transport.pause"]),
                    key("transport.forward"),
                    key("transport.reverse")
                ),
            ),
            (None, Some(why)) => (PLAY_LABEL, format!("Nothing can play: {why}")),
            (None, None) => (
                PLAY_LABEL,
                format!(
                    "Play from the playhead at real time{}, backward{}",
                    key_of(ui, &["transport.play_pause", "transport.forward"]),
                    key("transport.reverse")
                ),
            ),
        };
        let on = can_play || self.playing.is_some();
        if button(ui, painter, theme, (p.play, "eventfull-transport-play"), (label, &hover), (on, None)) {
            ask = Some(TransportAsk::PlayPause);
        }
        let playing = self.playing.is_some();
        icon_play(painter, p.play, ink(theme, on), playing);

        let stop_hover = match self.stop_why {
            Some(why) => why.to_owned(),
            None => format!("Pause and put the playhead back where play began{}", key("transport.stop")),
        };
        let on = self.stop_why.is_none();
        if button(ui, painter, theme, (p.stop, "eventfull-transport-stop"), (STOP_LABEL, &stop_hover), (on, None)) {
            ask = Some(TransportAsk::Stop);
        }
        painter.rect_filled(Rect::from_center_size(p.stop.center(), vec2(8.0, 8.0)), 1.0, ink(theme, on));

        let range_key = crate::input::key_label(ui.ctx(), SelectTool::Range.key_id())
            .map(|k| format!(", {k}"))
            .unwrap_or_default();
        let (on, loop_hover) = match (self.looping, &self.blocked, self.has_range) {
            (true, _, _) => (true, format!("Stop the loop and pause{}", key("transport.loop"))),
            (false, Some(why), _) => (false, format!("Nothing can play: {why}")),
            (false, None, false) => (false, format!("Nothing to loop: select a time range first, a drag with the range tool{range_key}")),
            (false, None, true) => (true, format!("Play the selected range again and again{}", key("transport.loop"))),
        };
        if button(
            ui,
            painter,
            theme,
            (p.looping, "eventfull-transport-loop"),
            (LOOP_LABEL, &loop_hover),
            (on, Some(self.looping)),
        ) {
            ask = Some(TransportAsk::Loop);
        }
        icon_loop(painter, p.looping, if self.looping { theme.colors.accent } else { ink(theme, on) });

        if let Some(s) = self.speed_menu(ui, painter, theme, p.speed) {
            ask = Some(TransportAsk::Speed(s));
        }
        self.paint_position(ui, painter, theme, p.position);
        (p.position.right(), ask)
    }

    /// The speed button at `r` and its menu; the speed picked.
    fn speed_menu(&self, ui: &Ui, painter: &Painter, theme: &Theme, r: Rect) -> Option<Speed> {
        let c = &theme.colors;
        let on = self.blocked.is_none();
        let hover = match &self.blocked {
            Some(why) => format!("Nothing can play: {why}"),
            None => format!(
                "Play speed in times real time, minus backward: pick one to play at it. Play faster{}, slower and on into backward{}",
                key_of(ui, &["transport.forward"]),
                key_of(ui, &["transport.reverse"])
            ),
        };
        let text = format!("{} \u{2303}", self.speed_text());
        let resp = ui
            .interact(r, ui.id().with("eventfull-transport-speed"), if on { Sense::click() } else { Sense::hover() })
            .on_hover_text(hover);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, on, format!("{SPEED_LABEL} {text}")));
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
        let line = if on && (resp.hovered() || open) { c.accent } else { c.line };
        if on && resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        painter.rect(r, 3.0, c.raised, Stroke::new(theme.sizes.hairline_px, line), egui::StrokeKind::Inside);
        let ink = if self.playing.is_some() { c.ink } else { ink(theme, on) };
        painter.text(r.center(), Align2::CENTER_CENTER, &text, theme.label_font(), ink);
        if !on {
            return None;
        }
        egui::Popup::menu(&resp)
            .align(RectAlign::TOP_START)
            .gap(MENU_GAP_PX)
            .width(MENU_PX)
            .show(|ui| {
                let mut picked = None;
                for (i, s) in self.speeds().into_iter().enumerate() {
                    if i > 0 && s == Speed::REVERSE {
                        ui.separator();
                    }
                    let current = self.playing == Some(s);
                    let item = egui::Button::selectable(current, egui::RichText::new(speed_text(s)).font(theme.label_font()));
                    if ui.add(item).clicked() {
                        picked = Some(s);
                    }
                }
                picked
            })
            .and_then(|r| r.inner)
    }

    /// The speeds the menu offers: forward up to the top speed, then backward.
    fn speeds(&self) -> Vec<Speed> {
        let mut steps: Vec<u8> = SPEED_STEPS.iter().copied().filter(|&s| s < self.top).collect();
        steps.push(self.top);
        let forward = steps.iter().filter_map(|&s| i8::try_from(s).ok().and_then(Speed::new));
        let backward = steps.iter().filter_map(|&s| i8::try_from(s).ok().and_then(|s| Speed::new(-s)));
        forward.chain(backward).collect()
    }

    /// Paints the playhead's place in `r`, its meaning on hover.
    fn paint_position(&self, ui: &Ui, painter: &Painter, theme: &Theme, r: Rect) {
        let text = self.position_text();
        let hover = match &self.position {
            Some((at, len)) => {
                format!("The playhead is {at} into the run, which is {len} long; the cursor field gives its time on the clock")
            }
            None => "No run is shown: the cursor field gives the playhead's time on the clock".to_owned(),
        };
        let resp = ui.interact(r, ui.id().with("eventfull-transport-position"), Sense::hover()).on_hover_text(hover);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{POSITION_LABEL} {text}")));
        painter.text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, text, theme.label_font(), theme.colors.ink2);
    }
}

/// Why nothing can play in `view` with `run` the run shown: `host`'s reason, or without one, on the view's own clock,
/// that no run is shown.
pub(crate) fn blocked_why(view: &ViewState, run: Option<TickSpan>, host: Option<&str>) -> Option<String> {
    let own = view.transport().source() == PlaySource::Own && run.is_none();
    host.map(str::to_owned).or_else(|| own.then(|| "no run is shown".to_owned()))
}

/// A speed as the part writes it: "2×", "−1×".
fn speed_text(s: Speed) -> String {
    let sign = if s.is_reverse() { "\u{2212}" } else { "" };
    format!("{sign}{}\u{d7}", s.magnitude())
}

/// Every key bound to the commands `ids`, all doing one action, in parentheses after a space, or nothing.
fn key_of(ui: &Ui, ids: &[&str]) -> String {
    crate::input::keys_label(ui.ctx(), ids).map(|k| format!(" ({k})")).unwrap_or_default()
}

/// The width of `text` in the label font.
fn text_width(painter: &Painter, theme: &Theme, text: &str) -> f32 {
    painter.layout_no_wrap(text.to_owned(), theme.label_font(), Color32::PLACEHOLDER).size().x
}

/// An icon's ink: plain, or faint while its button is off.
fn ink(theme: &Theme, on: bool) -> Color32 {
    if on { theme.colors.ink2 } else { theme.colors.ink3 }
}

/// A square button at `r`, named `label` with tooltip `hover`; `on` whether it acts now, `selected` whether it is a
/// toggle that is on. True when clicked.
fn button(
    ui: &Ui,
    painter: &Painter,
    theme: &Theme,
    (r, id): (Rect, &str),
    (label, hover): (&str, &str),
    (on, selected): (bool, Option<bool>),
) -> bool {
    let c = &theme.colors;
    let resp = ui
        .interact(r, ui.id().with(id), if on { Sense::click() } else { Sense::hover() })
        .on_hover_text(hover);
    resp.widget_info(|| match selected {
        Some(s) => egui::WidgetInfo::selected(egui::WidgetType::Button, on, s, label),
        None => egui::WidgetInfo::labeled(egui::WidgetType::Button, on, label),
    });
    let (fill, line) = match (selected == Some(true), on && resp.hovered()) {
        (true, _) => (c.accent_wash, c.accent),
        (false, true) => (c.raised, c.accent),
        (false, false) => (c.raised, c.line),
    };
    painter.rect(r, 3.0, fill, Stroke::new(theme.sizes.hairline_px, line), egui::StrokeKind::Inside);
    on && resp.clicked()
}

/// The play triangle in `r`, or the pause bars while `playing`.
fn icon_play(painter: &Painter, r: Rect, ink: Color32, playing: bool) {
    let m = r.center();
    if playing {
        for dx in [-2.5, 2.5] {
            painter.rect_filled(Rect::from_center_size(m + vec2(dx, 0.0), vec2(3.0, 9.0)), 0.5, ink);
        }
    } else {
        let pts = vec![m + vec2(-3.0, -5.0), m + vec2(5.0, 0.0), m + vec2(-3.0, 5.0)];
        painter.add(egui::Shape::convex_polygon(pts, ink, Stroke::NONE));
    }
}

/// The loop's arrow in `r`: round, most of a turn, its head where it ends.
fn icon_loop(painter: &Painter, r: Rect, ink: Color32) {
    const STEPS: usize = 12;
    const RADIUS: f32 = 5.0;
    let m = r.center();
    let at = |a: f32| -> Pos2 { m + vec2(a.cos(), a.sin()) * RADIUS };
    let start = -core::f32::consts::FRAC_PI_2 + 0.6;
    let sweep = core::f32::consts::TAU - 1.2;
    #[expect(clippy::cast_precision_loss, reason = "a dozen steps")]
    let arc: Vec<Pos2> = (0..=STEPS).map(|i| at(start + sweep * i as f32 / STEPS as f32)).collect();
    painter.add(egui::Shape::line(arc, Stroke::new(1.3, ink)));
    // the angle grows clockwise on screen: the arc runs along (-sin, cos) at its end
    let end = start + sweep;
    let (along, out) = (vec2(-end.sin(), end.cos()), vec2(end.cos(), end.sin()));
    let p = at(end);
    let head = vec![p + along * 3.0, p - along * 1.5 + out * 2.8, p - along * 1.5 - out * 2.8];
    painter.add(egui::Shape::convex_polygon(head, ink, Stroke::NONE));
}
