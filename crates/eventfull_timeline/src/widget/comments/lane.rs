//! The commentary lane painted: its head cell, a mark per thread in its author's colour (hollow once resolved), count
//! marks for what the rows cannot hold, the focused thread's anchors lit on their lanes and arrows at the lane's ends
//! for its anchors out of the window.

use egui::{Align2, Color32, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, vec2};
use std::collections::BTreeMap;

use eventfull_core::ActorId;

use eventfull_store::LaneTrack;
use eventfull_time::TickSpan;
use eventfull_view::comments::{LaneMark, ShownThread};
use eventfull_view::{Orientation, TimeAxis, ViewState};

use super::super::edit::span_along;
use super::super::elide;
use super::{Commenting, LANE_PAD_PX, author, author_category};
use crate::card::Card;
use crate::frame::{Frame, PixelGrid};
use crate::lane_view::{LaneView, ViewCx, ViewPlace};
use crate::theme::Theme;

/// The length of an edge arrow's button along the lane, in points.
const EDGE_PX: f32 = 34.0;
/// Room kept from a mark's edges to its text, in points.
const TEXT_PAD_PX: f32 = 4.0;
/// The widest a thread's tooltip grows, in points.
const TOOLTIP_PX: f32 = 320.0;

/// What one frame of the lane reads from the timeline.
pub(in super::super) struct LaneScene<'a> {
    pub(in super::super) theme: &'a Theme,
    pub(in super::super) o: Orientation,
    /// The lane and its head cell on screen.
    pub(in super::super) lane: Rect,
    pub(in super::super) head: Rect,
    pub(in super::super) axis: &'a TimeAxis,
    /// The body of each lane on screen.
    pub(in super::super) bodies: &'a [(LaneTrack, Rect)],
    /// The lanes' area on screen, where the focused thread's anchors light.
    pub(in super::super) lanes_area: Rect,
    /// The names the host gave actors.
    pub(in super::super) names: Option<&'a BTreeMap<ActorId, String>>,
    /// Whether a writer takes posts: the editor, or the host's comment writer.
    pub(in super::super) can_post: bool,
}

/// The comment lane as a view lane (TL-202) for one frame: the threads of `c`, the names the host gave actors, and
/// whether a writer takes posts.
pub(in super::super) struct CommentLane<'a> {
    pub(in super::super) c: &'a mut Commenting,
    pub(in super::super) names: Option<&'a BTreeMap<ActorId, String>>,
    pub(in super::super) can_post: bool,
}

impl CommentLane<'_> {
    /// What the lane's painters read from `cx`, its head at `head` and its body at `lane`.
    fn scene<'s>(&self, cx: &'s ViewCx<'s>, (lane, head): (Rect, Rect)) -> LaneScene<'s>
    where
        Self: 's,
    {
        LaneScene {
            theme: cx.theme,
            o: cx.orientation,
            lane,
            head,
            axis: cx.axis,
            bodies: cx.lanes,
            lanes_area: cx.lanes_area,
            names: self.names,
            can_post: self.can_post,
        }
    }
}

impl LaneView for CommentLane<'_> {
    fn name(&self) -> &'static str {
        "Comments"
    }

    fn place(&self) -> ViewPlace {
        ViewPlace { pinned: true, ..ViewPlace::default() }
    }

    fn across_px(&self, theme: &Theme, _o: Orientation) -> f32 {
        super::lane_px(theme)
    }

    fn takes_pointer(&self) -> bool {
        true
    }

    fn paint(&mut self, ui: &mut Ui, cx: &ViewCx<'_>, view: &mut ViewState) {
        let head = self.c.area.map_or(Rect::NOTHING, |(_, h)| h);
        let s = self.scene(cx, (cx.rect, head));
        self.c.area = Some((cx.rect, head));
        self.c.paint(ui, view, &s);
    }

    fn head(&mut self, ui: &mut Ui, cx: &ViewCx<'_>) {
        let lane = self.c.area.map_or(Rect::NOTHING, |(l, _)| l);
        let s = self.scene(cx, (lane, cx.rect));
        self.c.area = Some((lane, cx.rect));
        let painter = ui.painter().clone();
        // its head on the lanes' ground, as its body: the lane reads as one strip
        painter.rect_filled(cx.rect, 0.0, cx.theme.colors.bg);
        self.c.head(ui, &painter, &s);
    }
}

impl Commenting {
    /// Paints the lane and the focused thread's anchors, and takes this frame's hovers and clicks on them.
    fn paint(&mut self, ui: &mut Ui, view: &mut ViewState, s: &LaneScene<'_>) {
        let painter = ui.painter().clone();
        let edge = match s.o {
            Orientation::Horizontal => [s.lane.left_bottom(), s.lane.right_bottom()],
            Orientation::Vertical => [s.lane.right_top(), s.lane.right_bottom()],
        };
        painter.line_segment(edge, Stroke::new(s.theme.sizes.hairline_px, s.theme.colors.line));
        self.marks(ui, &painter, view, s);
        // the anchors light on the other lanes, past this lane's own clip
        self.lit(&Painter::new(ui.ctx().clone(), ui.layer_id(), s.lanes_area), view, s);
        self.edges(ui, &painter, view, s);
        self.error_note(ui, s);
    }

    /// The head cell: the lane's name and how many threads it shows, and the threads it cannot place behind a toggle.
    fn head(&mut self, ui: &Ui, painter: &Painter, s: &LaneScene<'_>) {
        let c = &s.theme.colors;
        let r = s.head.shrink(6.0);
        let shown = self.view.threads().len();
        let fits = |text: &str, font: &egui::FontId| painter.layout_no_wrap(text.to_owned(), font.clone(), c.ink).size().x <= r.width();
        // a narrow head (time running down) keeps the counts and names them on hover
        let title = format!("Comments  {shown}");
        let title = if fits(&title, &s.theme.caption_font()) {
            title
        } else {
            shown.to_string()
        };
        let galley = painter.layout_no_wrap(title, s.theme.caption_font(), c.ink);
        let title_rect = Rect::from_min_size(r.left_top(), galley.size());
        painter.galley(r.left_top(), galley, c.ink);
        let title_resp = ui.interact(title_rect, ui.id().with("eventfull-comments-head"), Sense::hover());
        title_resp.on_hover_text(format!("{shown} comment threads"));
        let unplaced: Vec<usize> = (0..shown).filter(|&i| self.view.threads().get(i).is_some_and(|t| t.hull.is_none())).collect();
        if unplaced.is_empty() {
            return;
        }
        let arrow = if self.unplaced_open { "\u{25be}" } else { "\u{25b8}" };
        let text = format!("{} not placed {arrow}", unplaced.len());
        let short = format!("+{} {arrow}", unplaced.len());
        let at = r.left_top() + vec2(0.0, s.theme.sizes.text_caption_px + 2.0);
        let drawn = if fits(&text, &s.theme.ui_font()) { text.clone() } else { short };
        let galley = painter.layout_no_wrap(drawn, s.theme.ui_font(), c.ink2);
        let hit = Rect::from_min_size(at, galley.size());
        painter.galley(at, galley, c.ink2);
        let resp = ui.interact(hit, ui.id().with("eventfull-comments-unplaced"), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, self.unplaced_open, &text));
        let resp = resp.on_hover_text("Threads with no anchor on the view's clock: about the whole project, or on another clock");
        if resp.clicked() {
            self.unplaced_open = !self.unplaced_open;
        }
        if !self.unplaced_open {
            return;
        }
        let mut focus = None;
        egui::Area::new(ui.id().with("eventfull-comments-unplaced-list"))
            .fixed_pos(hit.left_bottom() + vec2(0.0, 4.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    for &i in &unplaced {
                        let Some(t) = self.view.threads().get(i) else { continue };
                        let line = format!("{}: {}", author(&t.thread().root, s.names), first_line(t));
                        if ui.selectable_label(self.view.focused() == Some(t.root()), line).clicked() {
                            focus = Some(t.root());
                        }
                    }
                });
            });
        if let Some(root) = focus {
            self.error = self.view.focus(root).err().map(|e| super::refusal(&e));
        }
    }

    /// The marks: a click on a thread's focuses it, or drops the focus when it was focused; a click on a count mark
    /// fits the window to its threads so they part.
    fn marks(&mut self, ui: &Ui, painter: &Painter, view: &mut ViewState, s: &LaneScene<'_>) {
        let frame = Frame { rect: s.lane, o: s.o, k: 1.0, pixels: PixelGrid::POINTS };
        let row_px = s.theme.sizes.comment_row_px;
        self.rects.clear();
        let mut clicked = None;
        for (n, m) in self.lane.marks.iter().enumerate() {
            let across0 = LANE_PAD_PX + m.row as f32 * row_px;
            let r = frame.rect(m.along0, m.along1, across0 + 1.0, across0 + row_px - 1.0);
            self.rects.push(r);
            let label = self.paint_mark(painter, s, m, r);
            let resp = ui.interact(r, ui.id().with(("eventfull-comment-mark", n)), Sense::click());
            let focused = m.threads.iter().any(|&i| self.view.threads().get(i).map(ShownThread::root) == self.view.focused());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, focused, &label));
            let resp = resp.on_hover_ui(|ui| self.tooltip(ui, s, m));
            if resp.clicked() {
                clicked = Some(n);
            }
        }
        if self.lane.marks.is_empty() && self.view.unplaced().next().is_none() {
            let hint = if s.can_post {
                "No comments here: select and press C"
            } else {
                "No comments here"
            };
            if s.o == Orientation::Horizontal {
                let at = s.lane.left_center() + vec2(8.0, 0.0);
                painter.text(at, Align2::LEFT_CENTER, hint, s.theme.ui_font(), s.theme.colors.ink3);
            }
        }
        let Some(m) = clicked.and_then(|n| self.lane.marks.get(n)) else {
            return;
        };
        let threads = self.view.threads();
        if let [only] = m.threads[..] {
            let Some(root) = threads.get(only).map(ShownThread::root) else {
                return;
            };
            if self.view.focused() == Some(root) {
                self.view.unfocus();
            } else {
                self.error = self.view.focus(root).err().map(|e| super::refusal(&e));
            }
            return;
        }
        let hull = m.threads.iter().filter_map(|&i| threads.get(i).and_then(|t| t.hull)).reduce(TickSpan::hull);
        if let Some(hull) = hull {
            self.error = view.fit(hull).err().map(|e| e.to_string());
        }
    }

    /// Paints mark `m` in `r`; what a screen reader and a test call it.
    fn paint_mark(&self, painter: &Painter, s: &LaneScene<'_>, m: &LaneMark, r: Rect) -> String {
        let (c, z) = (&s.theme.colors, &s.theme.sizes);
        let corner = z.corner_px;
        let threads = self.view.threads();
        let (text, label) = if m.is_count() {
            painter.rect_filled(r, corner, c.raised);
            painter.rect_stroke(r, corner, Stroke::new(z.hairline_px, c.ink3), StrokeKind::Inside);
            let n = m.threads.len();
            (format!("\u{d7}{n}"), format!("{n} comment threads"))
        } else {
            let Some(t) = m.threads.first().and_then(|&i| threads.get(i)) else {
                return String::new();
            };
            let (stroke, fill) = author_colours(c, &t.thread().root);
            let resolved = t.thread().is_resolved();
            if resolved {
                painter.rect_stroke(r, corner, Stroke::new(z.hairline_px, stroke), StrokeKind::Inside);
            } else {
                painter.rect_filled(r, corner, fill);
                painter.rect_stroke(r, corner, Stroke::new(z.hairline_px, stroke), StrokeKind::Inside);
            }
            if self.view.focused() == Some(t.root()) {
                painter.rect_stroke(r.expand(1.0), corner, Stroke::new(z.selection_px, c.accent), StrokeKind::Outside);
            }
            let replies = t.thread().replies.iter().filter(|p| !p.comment.text.is_empty()).count();
            let text = match replies {
                0 => first_line(t).to_owned(),
                n => format!("{} \u{b7} {n}", first_line(t)),
            };
            let state = if resolved { "resolved comment" } else { "comment" };
            (text, format!("{state} {}", first_line(t)))
        };
        if s.o == Orientation::Horizontal {
            let font = s.theme.label_font();
            let shown = elide(painter, &text, &font, r.width() - 2.0 * TEXT_PAD_PX);
            if !shown.is_empty() {
                painter.text(r.left_center() + vec2(TEXT_PAD_PX, 0.0), Align2::LEFT_CENTER, shown, font, c.ink);
            }
        }
        label
    }

    /// The tooltip over mark `m`: a thread's posts, or every thread of a count mark.
    fn tooltip(&self, ui: &mut Ui, s: &LaneScene<'_>, m: &LaneMark) {
        ui.set_max_width(TOOLTIP_PX);
        let threads = self.view.threads();
        let mut card = Card::new(ui, s.theme);
        if m.is_count() {
            card.title(&format!("{} threads", m.threads.len()), eventfull_view::card::Mark::None, "click to part them");
            for t in m.threads.iter().filter_map(|&i| threads.get(i)) {
                let root = &t.thread().root;
                card.heading(&author(root, s.names));
                card.text(first_line(t));
            }
            return;
        }
        let Some(t) = m.threads.first().and_then(|&i| threads.get(i)) else {
            return;
        };
        let thread = t.thread();
        let mark = eventfull_view::card::Mark::Category(author_category(&thread.root));
        let state = if thread.is_resolved() { "resolved" } else { "open" };
        card.title(&author(&thread.root, s.names), mark, state);
        if !thread.root.comment.tags.is_empty() {
            let tags: Vec<String> = thread.root.comment.tags.iter().map(|t| format!("#{t}")).collect();
            card.line(&tags.join(" "));
        }
        for p in thread.posts() {
            if p.id != thread.root.id {
                card.heading(&author(p, s.names));
            }
            if p.comment.text.is_empty() {
                card.note(state_note(p));
            } else {
                card.text(&p.comment.text);
            }
        }
        card.note("click to focus");
    }

    /// The focused thread's anchors lit on the lanes they point at: a band over their span, items outlined, the hot
    /// anchor alone at full strength while one is.
    fn lit(&self, painter: &Painter, view: &ViewState, s: &LaneScene<'_>) {
        let (c, z) = (&s.theme.colors, &s.theme.sizes);
        let lit = self.view.lit();
        let any_hot = lit.iter().any(|l| l.hot);
        for &(track, body) in s.bodies {
            let frame = Frame { rect: body, o: s.o, k: 1.0, pixels: PixelGrid::POINTS };
            for l in lit.iter().filter(|l| l.is_on(track.track)) {
                let Some((a, b)) = l.span.and_then(|sp| span_along(s.axis, view.clock(), sp.start(), sp.end())) else {
                    continue;
                };
                let strength = if any_hot && !l.hot { 0.35 } else { 1.0 };
                let r = frame.rect(a, b.max(a + 1.0), 0.0, frame.thick());
                painter.rect_filled(r, 0.0, c.accent_wash.gamma_multiply(strength));
                let width = if l.items.is_some() { z.emphasis_px } else { z.hairline_px };
                painter.rect_stroke(r, 0.0, Stroke::new(width, c.accent.gamma_multiply(strength)), StrokeKind::Inside);
            }
        }
    }

    /// Arrows at the lane's ends counting the focused thread's anchors before and after the window; a click goes to the
    /// nearest of them.
    fn edges(&mut self, ui: &Ui, painter: &Painter, view: &mut ViewState, s: &LaneScene<'_>) {
        let Ok(visible) = view.visible() else { return };
        let off = self.view.off_screen(visible);
        let frame = Frame { rect: s.lane, o: s.o, k: 1.0, pixels: PixelGrid::POINTS };
        let len = frame.len();
        let ends = [(off.before, 0.0, true), (off.after, len - f64::from(EDGE_PX), false)];
        let mut go = None;
        for (count, at, back) in ends {
            if count == 0 {
                continue;
            }
            let r = frame.rect(at, at + f64::from(EDGE_PX), 0.0, frame.thick()).shrink(2.0);
            paint_edge(painter, s.theme, r, (s.o, back), count);
            let side = if back { "before" } else { "after" };
            let label = format!("{count} anchors {side} the window");
            let resp = ui.interact(r, ui.id().with(("eventfull-comment-edge", side)), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
            if resp.on_hover_text(format!("{label}: click to go to the nearest")).clicked() {
                go = self.nearest_off(visible, back);
            }
        }
        if let Some(i) = go {
            self.error = self.view.go_to_anchor(i, view).err().map(|e| super::refusal(&e));
        }
    }

    /// The focused thread's anchor nearest to `visible` wholly before it when `back`, else wholly after it.
    fn nearest_off(&self, visible: TickSpan, back: bool) -> Option<usize> {
        let t = self.view.focused().and_then(|r| self.view.thread(r))?;
        let placed = t.on_view.iter().enumerate().filter_map(|(i, s)| s.map(|s| (i, s)));
        if back {
            placed.filter(|(_, s)| s.end() < visible.start()).max_by_key(|(_, s)| s.end()).map(|(i, _)| i)
        } else {
            placed.filter(|(_, s)| s.start() > visible.end()).min_by_key(|(_, s)| s.start()).map(|(i, _)| i)
        }
    }

    /// The newest refusal under the lane's start while no card or composer shows it.
    fn error_note(&self, ui: &Ui, s: &LaneScene<'_>) {
        let Some(e) = &self.error else { return };
        if self.view.focused().is_some() || self.view.draft().is_some() {
            return;
        }
        let at = match s.o {
            Orientation::Horizontal => s.lane.left_bottom() + vec2(8.0, 4.0),
            Orientation::Vertical => s.lane.right_top() + vec2(4.0, 8.0),
        };
        let theme = s.theme;
        egui::Area::new(ui.id().with("eventfull-comment-error"))
            .fixed_pos(at)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).fill(theme.colors.error_bg).show(ui, |ui| {
                    ui.label(egui::RichText::new(e).font(theme.ui_font()).color(theme.colors.error));
                });
            });
    }
}

/// An edge arrow in `r` pointing back when `back`, with `count`.
fn paint_edge(painter: &Painter, theme: &Theme, r: Rect, (o, back): (Orientation, bool), count: usize) {
    let c = &theme.colors;
    painter.rect_filled(r, theme.sizes.corner_px, c.raised);
    painter.rect_stroke(r, theme.sizes.corner_px, Stroke::new(theme.sizes.hairline_px, c.accent), StrokeKind::Inside);
    let h = 4.0;
    let (tip, base): (Pos2, Pos2) = match (o, back) {
        (Orientation::Horizontal, true) => (r.left_center() + vec2(4.0, 0.0), r.left_center() + vec2(4.0 + h, 0.0)),
        (Orientation::Horizontal, false) => (r.right_center() - vec2(4.0, 0.0), r.right_center() - vec2(4.0 + h, 0.0)),
        (Orientation::Vertical, true) => (r.center_top() + vec2(0.0, 4.0), r.center_top() + vec2(0.0, 4.0 + h)),
        (Orientation::Vertical, false) => (r.center_bottom() - vec2(0.0, 4.0), r.center_bottom() - vec2(0.0, 4.0 + h)),
    };
    let side = (base - tip).rot90().normalized() * h;
    painter.add(Shape::convex_polygon(vec![tip, base + side, base - side], c.accent, Stroke::NONE));
    painter.text(r.center(), Align2::CENTER_CENTER, count.to_string(), theme.label_font(), c.accent);
}

/// A thread's first line of text, else its tags, else what it is.
pub(super) fn first_line(t: &ShownThread) -> &str {
    let root = &t.thread().root.comment;
    root.text
        .lines()
        .find(|l| !l.trim().is_empty())
        .or_else(|| root.tags.first().map(String::as_str))
        .unwrap_or("(no text)")
}

/// What a post without text did.
pub(super) fn state_note(p: &eventfull_store::Post) -> &'static str {
    match p.comment.state {
        Some(eventfull_core::ThreadState::Resolved) => "resolved",
        Some(_) => "reopened",
        None => "(no text)",
    }
}

/// The ink of an author's category, for a card's text.
pub(super) fn author_ink(theme: &Theme, p: &eventfull_store::Post) -> Color32 {
    author_colours(&theme.colors, p).0
}

/// An author's category colours, ink and fill; the plain ink and the surface when the theme has fewer categories.
fn author_colours(c: &crate::theme::Colors, p: &eventfull_store::Post) -> (Color32, Color32) {
    let cat = usize::from(author_category(p));
    (c.cat.get(cat).copied().unwrap_or(c.ink), c.cat_bg.get(cat).copied().unwrap_or(c.surface))
}
