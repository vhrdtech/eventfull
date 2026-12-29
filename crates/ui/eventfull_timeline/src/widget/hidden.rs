//! The hidden lanes' own place (TL-339): a line under the last lane's head while any lane is hidden, "2 hidden tracks".
//! A click opens it to a list, each lane with its icon, its colour and its name, one a producer hid marked so; a click on
//! one shows it again where it stood, "Show all" every one. With time down, and beside a strip of heads, the list opens
//! as a menu: the line has no room for names there.
//!
//! A lane that is hidden slides out where it stood ([LaneMotion](eventfull_view::LaneMotion)) while its name flies to
//! the line, and a notice says so with Undo, whatever hid it: the lane's menu, a key, the host's command. Which lanes
//! went is read off the layout from frame to frame; another layout, or a producer's track that was never shown, brings
//! no notice.

use std::collections::BTreeMap;
use std::time::Duration;

use egui::{Align2, Color32, CursorIcon, Order, Pos2, Rect, Response, Role, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use eventfull_store::{LaneTrack, Tracks};
use eventfull_view::arrange::{Arrangement, HeadStep, HiddenRoom};
use eventfull_view::colour::LaneHue;
use eventfull_view::{LayoutOwned, Orientation, smoothstep};
use ve_theme::menu::LinkButton;

use super::applies::LaneKind;
use super::lane_id::LaneId;
use crate::cut;
use crate::head::HeadIcon;
use crate::lane_view::COMMENTS_VIEW;
use crate::theme::Theme;
use crate::window;

/// How long the notice of a hidden lane stays; the pointer or the keyboard's focus on it keeps it.
const NOTICE: Duration = Duration::from_secs(6);
/// The line's length with time down, in points: "2 hidden tracks" with its arrow.
pub(super) const DOWN_PX: f32 = 128.0;
/// The menu's width, in points.
pub(super) const MENU_PX: f32 = 240.0;
/// Points from a row's edge to what it shows, and between its parts.
pub(super) const PAD_PX: f32 = 6.0;
/// The box of a row's icon, in points.
const ICON_BOX_PX: f32 = 12.0;
/// Points the notice stays off the lanes' corner.
const NOTICE_OFF_PX: f32 = 8.0;
/// What marks a lane its producer hid.
const BY_PRODUCER: &str = "by its producer";

/// The theme and the lanes' colours, the hidden ones' too.
type Look<'a> = (&'a Theme, &'a BTreeMap<LaneTrack, LaneHue>);

/// A lane left out.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Hidden {
    pub(super) lane: LaneId,
    pub(super) name: String,
    /// What it shows.
    icon: HeadIcon,
    /// Hidden by its producer's hint, not by a person.
    by_producer: bool,
}

/// The hidden lanes: the tracks' lanes `layout` hides or a producer's hint does, by name, then the `views` it hides, of
/// those the host registered by id and name. `kinds` are the lanes' kinds as they were last laid out.
pub(super) fn list<'a>(
    tracks: &Tracks,
    kinds: &BTreeMap<LaneTrack, LaneKind>,
    views: impl Iterator<Item = (&'a str, &'a str)>,
    layout: &LayoutOwned,
) -> Vec<Hidden> {
    let of_tracks = tracks.facts().filter(|facts| facts.counts_time && layout.hides(facts.lane(), &facts.hints));
    let mut out: Vec<_> = of_tracks
        .map(|facts| Hidden {
            lane: LaneId::Track(facts.lane()),
            name: facts.display.clone(),
            icon: match kinds.get(&facts.lane()) {
                Some(LaneKind::States) => HeadIcon::States,
                Some(LaneKind::Clips) => HeadIcon::Clips,
                Some(LaneKind::Pictures) => HeadIcon::Pictures,
                _ => super::head::shape_icon(facts.kind),
            },
            by_producer: layout.lane(facts.lane()).is_none(),
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    let of_views = views.filter(|(id, _)| layout.view(id).is_some_and(|view| view.hidden));
    out.extend(of_views.map(|(id, name)| Hidden {
        lane: LaneId::from(id),
        name: name.to_owned(),
        icon: if id == COMMENTS_VIEW { HeadIcon::Comments } else { HeadIcon::View },
        by_producer: false,
    }));
    out
}

/// What the line says of the `hidden` lanes.
fn line_text(hidden: &[Hidden]) -> String {
    let what = if hidden.iter().all(|h| h.lane.track().is_some()) {
        "track"
    } else {
        "lane"
    };
    let many = if hidden.len() == 1 { "" } else { "s" };
    format!("{} hidden {what}{many}", hidden.len())
}

/// A hidden lane's name on its way to the line.
#[derive(Debug, Clone)]
struct Flight {
    name: String,
    /// Where its head was.
    from: Rect,
    gone: Duration,
}

/// What was hidden last, until its time is over.
#[derive(Debug, Clone)]
struct Notice {
    lanes: Vec<(LaneId, String)>,
    /// When it goes, in the window's time; none until it is first drawn.
    until: Option<f64>,
}

/// The hidden lanes' list and what moves there.
#[derive(Debug, Default)]
pub(super) struct HiddenLanes {
    hidden: Vec<Hidden>,
    /// The layout the list was read from; none before the first.
    layout: Option<String>,
    open: bool,
    /// How far the line grew in; its whole length once it stands.
    grown: Duration,
    /// Where the lanes' heads stood last frame, none for one scrolled out.
    heads: BTreeMap<LaneId, Option<Rect>>,
    flights: Vec<Flight>,
    notice: Option<Notice>,
}

impl HiddenLanes {
    /// Drops what flies in the window drawn before and lets the notice have its whole time in the new one.
    pub(super) fn moved(&mut self) {
        self.flights.clear();
        if let Some(n) = &mut self.notice {
            n.until = None;
        }
    }

    /// The hidden lanes, as last followed.
    pub(super) fn list(&self) -> &[Hidden] {
        &self.hidden
    }

    /// Takes the lanes `hidden` in `layout` from now on. Those that stood among the lanes last frame fly to the line,
    /// and the notice names them.
    pub(super) fn follow(&mut self, hidden: Vec<Hidden>, layout: &LayoutOwned) {
        let same = self.layout.as_ref() == Some(&layout.name);
        if !same {
            self.notice = None;
            self.layout = Some(layout.name.clone());
        }
        let was = std::mem::replace(&mut self.hidden, hidden);
        if let Some(n) = &mut self.notice {
            n.lanes.retain(|(lane, _)| self.hidden.iter().any(|h| h.lane == *lane));
        }
        self.notice = self.notice.take().filter(|n| !n.lanes.is_empty());
        if !same {
            // the first lanes, and those of another layout, stand at once
            self.grown = if self.hidden.is_empty() { Duration::ZERO } else { Duration::MAX };
            self.flights.clear();
            return;
        }
        let new = self.hidden.iter().filter(|h| was.iter().all(|w| w.lane != h.lane));
        let gone: Vec<&Hidden> = new.filter(|h| self.heads.contains_key(&h.lane)).collect();
        if gone.is_empty() {
            return;
        }
        self.flights.extend(gone.iter().filter_map(|h| {
            let from = (*self.heads.get(&h.lane)?)?;
            Some(Flight { name: h.name.clone(), from, gone: Duration::ZERO })
        }));
        let lanes = gone.iter().map(|h| (h.lane.clone(), h.name.clone())).collect();
        self.notice = Some(Notice { lanes, until: None });
    }

    /// Moves the line and what flies to it `dt` on, each taking `length`; whether anything still moves.
    pub(super) fn step(&mut self, dt: Duration, length: Duration) -> bool {
        self.grown = if self.hidden.is_empty() {
            self.grown.min(length).saturating_sub(dt)
        } else {
            self.grown.saturating_add(dt).min(length)
        };
        self.flights.retain_mut(|f| {
            f.gone = f.gone.saturating_add(dt);
            f.gone < length
        });
        self.moving(length)
    }

    /// Whether the line or a name flying to it still moves.
    pub(super) fn moving(&self, length: Duration) -> bool {
        let stands = if self.hidden.is_empty() { Duration::ZERO } else { length };
        !self.flights.is_empty() || self.grown != stands
    }

    /// The room the line, as high as a group's row, and its open list take.
    pub(super) fn room(&self, theme: &Theme, layout: &LayoutOwned) -> HiddenRoom {
        let length = theme.motion.lanes;
        let share = if length.is_zero() {
            if self.hidden.is_empty() { 0.0 } else { 1.0 }
        } else {
            share(self.grown, length)
        };
        let row = theme.sizes.lane_small_px;
        match layout.arrangement.orientation {
            Orientation::Vertical => HiddenRoom { line: DOWN_PX * share, list: 0.0 },
            Orientation::Horizontal => HiddenRoom {
                line: row * share,
                list: if self.open && layout.arrangement.heads.known() == HeadStep::Full && !self.hidden.is_empty() {
                    #[expect(clippy::cast_precision_loss, reason = "a count of lanes on screen")]
                    let rows = (self.hidden.len() + 1) as f32;
                    rows * row
                } else {
                    0.0
                },
            },
        }
    }

    /// Draws the line of `a` at `origin` in `place` with its list, takes its clicks into `layout`, and shows the notice. Gives how
    /// far the lanes are to scroll so that a list just opened is in view.
    pub(super) fn frame(
        &mut self,
        ui: &mut Ui,
        (theme, colours): Look<'_>,
        (origin, a, place): (Pos2, &Arrangement, Rect),
        layout: &mut LayoutOwned,
    ) -> f32 {
        self.heads.clear();
        let heads = window::rect(origin, a.heads);
        for slot in &a.slots {
            if let Some(lane) = LaneId::of(slot) {
                let at = window::rect(origin, a.head_now(slot)).intersect(window::rect(origin, a.head_clip_of(slot)));
                self.heads.insert(lane, at.is_positive().then_some(at));
            }
        }
        let mut by = 0.0;
        if !self.hidden.is_empty() && place.intersect(heads).is_positive() {
            by = self.line(ui, (theme, colours), (place, heads, a), layout);
        }
        // a line scrolled out is reached over the heads' nearer edge
        let to = place.min.clamp(heads.min, heads.max);
        self.fly(ui, theme, to);
        self.tell(ui, theme, window::rect(origin, a.body), layout);
        by
    }

    /// The line in `place`, cut to `heads`, and under it the list while it is open.
    fn line(
        &mut self,
        ui: &mut Ui,
        (theme, colours): Look<'_>,
        (place, heads, a): (Rect, Rect, &Arrangement),
        layout: &mut LayoutOwned,
    ) -> f32 {
        let row = theme.sizes.lane_small_px;
        let under = a.orientation == Orientation::Horizontal && !a.is_strip();
        let text = line_text(&self.hidden);
        let mut by = 0.0;
        let builder = UiBuilder::new().id_salt("eventfull-hidden-lanes").max_rect(place);
        ui.scope_builder(builder, |ui| {
            ui.set_clip_rect(heads.intersect(ui.clip_rect()));
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.painter().rect_filled(place, 0.0, theme.colors.wash);
            let resp = head_line(ui, theme, (&text, self.hidden.len()), (place.width(), row.min(place.height())), under && self.open);
            if !under {
                egui::Popup::menu(&resp).show(|ui| {
                    crate::theme::compact(ui);
                    ui.set_width(MENU_PX);
                    egui::ScrollArea::vertical().show(ui, |ui| self.rows(ui, (theme, colours), layout));
                });
                return;
            }
            if resp.clicked() {
                self.open = !self.open;
                if self.open {
                    #[expect(clippy::cast_precision_loss, reason = "a count of lanes on screen")]
                    let list = (self.hidden.len() + 1) as f32 * row;
                    let past = place.top() + row + list - heads.bottom();
                    by = past.clamp(0.0, (place.top() - heads.top()).max(0.0));
                }
                ui.ctx().request_repaint();
            } else if self.open && place.height() > row {
                self.rows(ui, (theme, colours), layout);
            }
        });
        by
    }

    /// A row for each hidden lane, and the one that shows them all.
    fn rows(&self, ui: &mut Ui, (theme, colours): Look<'_>, layout: &mut LayoutOwned) {
        for h in &self.hidden {
            let colour = h
                .lane
                .track()
                .and_then(|t| colours.get(&t))
                .map_or(theme.colors.ink3, |hue| theme.colors.lane(hue.colour));
            if lane_row(ui, theme, h, colour).clicked() {
                h.lane.show(layout);
                ui.ctx().request_repaint();
                ui.close();
            }
        }
        if text_row(ui, theme, "Show all")
            .on_hover_text("Shows every hidden lane again, each where it stood.")
            .clicked()
        {
            for h in &self.hidden {
                h.lane.show(layout);
            }
            ui.ctx().request_repaint();
            ui.close();
        }
    }

    /// The names on their way to `to`, the line's start, fading as they come.
    fn fly(&self, ui: &Ui, theme: &Theme, to: Pos2) {
        for f in &self.flights {
            let part = share(f.gone, theme.motion.lanes);
            let at = f.from.min + (to - f.from.min) * part;
            let left = 1.0 - part;
            let galley = ui
                .painter()
                .layout_no_wrap(f.name.clone(), theme.label_font(), theme.colors.ink2.gamma_multiply(left));
            let r = Rect::from_min_size(at, galley.size() + vec2(2.0 * PAD_PX, PAD_PX));
            ui.painter().rect_filled(r, theme.sizes.lane_small_px / 4.0, theme.colors.bg.gamma_multiply(left));
            ui.painter().galley(r.min + vec2(PAD_PX, PAD_PX / 2.0), galley, theme.colors.ink2);
        }
    }

    /// The notice at the foot of the lanes `body`: what was hidden, and Undo.
    fn tell(&mut self, ui: &Ui, theme: &Theme, body: Rect, layout: &mut LayoutOwned) {
        let Some(notice) = &mut self.notice else { return };
        let now = ui.input(|i| i.time);
        let until = *notice.until.get_or_insert(now + NOTICE.as_secs_f64());
        if now >= until {
            self.notice = None;
            return;
        }
        let text = match notice.lanes.as_slice() {
            [(_, name)] => format!("{name} is hidden."),
            many => format!("{} lanes are hidden.", many.len()),
        };
        let shown = egui::Area::new(ui.scope_id().with("eventfull-hidden-notice"))
            .order(Order::Foreground)
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(pos2(body.left() + NOTICE_OFF_PX, body.bottom() - NOTICE_OFF_PX))
            .constrain_to(body)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .show(ui, |ui| {
                        crate::theme::compact(ui);
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(text).color(theme.colors.ink2));
                            ui.add(LinkButton::new("Undo").tooltip("Shows it again, where it stood."))
                        })
                        .inner
                    })
                    .inner
            });
        let undo = shown.inner;
        if undo.clicked() {
            for (lane, _) in &notice.lanes {
                lane.show(layout);
            }
            self.notice = None;
            ui.ctx().request_repaint();
        } else if undo.has_focus() || shown.response.contains_pointer() {
            notice.until = Some(now + NOTICE.as_secs_f64());
        } else {
            ui.ctx().request_repaint_after(Duration::try_from_secs_f64(until - now).unwrap_or_default());
        }
    }
}

/// The eased share of `length` that `gone` is.
fn share(gone: Duration, length: Duration) -> f32 {
    let part = if length.is_zero() {
        1.0
    } else {
        gone.as_secs_f64() / length.as_secs_f64()
    };
    #[expect(clippy::cast_possible_truncation, reason = "a share between 0 and 1")]
    let share = smoothstep(part.clamp(0.0, 1.0)) as f32;
    share
}

/// A row of `size` that takes clicks and the keyboard: its wash under the pointer or the focus.
pub(super) fn row(ui: &mut Ui, theme: &Theme, size: egui::Vec2, label: &str) -> (Rect, Response) {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(r, 0.0, theme.colors.wash);
    }
    (r, resp.on_hover_cursor(CursorIcon::PointingHand))
}

/// The line `text` with its arrow, turned down while the list is `open` under it; where the text has no room, the count
/// alone.
fn head_line(ui: &mut Ui, theme: &Theme, (text, count): (&str, usize), (width, high): (f32, f32), open: bool) -> Response {
    let (r, resp) = row(ui, theme, vec2(width, high), text);
    let arrow = if open { HeadIcon::Fold } else { HeadIcon::Unfold };
    let icon = icon_box(r);
    let ink = theme.colors.ink3;
    arrow.paint(ui.painter(), icon, ink);
    let room = r.right() - PAD_PX - icon.right() - PAD_PX;
    let (shown, was_cut) = cut::fit(ui.painter(), text, &theme.label_font(), room);
    let shown = if was_cut { count.to_string() } else { shown };
    let at = pos2(icon.right() + PAD_PX, r.center().y);
    ui.painter().text(at, Align2::LEFT_CENTER, shown, theme.label_font(), ink);
    resp.on_hover_text(format!("{text}: left out by you, or by the program that recorded them. A click lists them."))
}

/// The row of the hidden lane `h` in its `colour`; one its producer hid says so.
fn lane_row(ui: &mut Ui, theme: &Theme, h: &Hidden, colour: Color32) -> Response {
    let mut label = format!("Show {}", h.name);
    if h.by_producer {
        label = format!("{label}, hidden {BY_PRODUCER}");
    }
    let (r, resp) = row(ui, theme, vec2(ui.available_width(), theme.sizes.lane_small_px), &label);
    let icon = icon_box(r).translate(vec2(PAD_PX, 0.0));
    h.icon.paint(ui.painter(), icon, colour);
    let mut end = r.right() - PAD_PX;
    if h.by_producer {
        let said = ui
            .painter()
            .text(pos2(end, r.center().y), Align2::RIGHT_CENTER, BY_PRODUCER, theme.caption_font(), theme.colors.ink4);
        end = said.left() - PAD_PX;
    }
    let from = icon.right() + PAD_PX;
    let (shown, _) = cut::fit(ui.painter(), &h.name, &theme.label_font(), end - from);
    let at = pos2(from, r.center().y);
    ui.painter().text(at, Align2::LEFT_CENTER, shown, theme.label_font(), theme.colors.ink2);
    let who = if h.by_producer {
        "Hidden by the program that recorded it."
    } else {
        "Hidden by you."
    };
    resp.on_hover_text(format!("{}\n{who} A click shows it again, where it stood.", h.name))
}

/// A row that says `text` alone.
fn text_row(ui: &mut Ui, theme: &Theme, text: &str) -> Response {
    let (r, resp) = row(ui, theme, vec2(ui.available_width(), theme.sizes.lane_small_px), text);
    let at = pos2(icon_box(r).right() + 2.0 * PAD_PX, r.center().y);
    ui.painter().text(at, Align2::LEFT_CENTER, text, theme.label_font(), theme.colors.ink3);
    resp
}

/// The box of the icon at the start of the row `r`.
fn icon_box(r: Rect) -> Rect {
    Rect::from_center_size(pos2(r.left() + PAD_PX + ICON_BOX_PX / 2.0, r.center().y), vec2(ICON_BOX_PX, ICON_BOX_PX))
}
