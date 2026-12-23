//! One inspector window: its head with the track's name and state, the rail of its sections, and the page of the one
//! open.

use std::cell::RefCell;
use std::sync::Arc;

use egui::{
    Align, Context, CornerRadius, EventFilter, FontFamily, FontId, Frame, Id, Key, LayerId, Layout, Modifiers, Order, Rect, RichText,
    ScrollArea, Sense, Stroke, Ui, UiBuilder, Vec2, ViewportBuilder, ViewportClass, ViewportCommand, ViewportId, WidgetInfo, WidgetType,
    pos2, vec2,
};
use eventfull_core::RunId;
use eventfull_store::{Described, LaneTrack, TrackFacts};
use eventfull_view::inspect::section::Section;
use ve_theme::segments::{Segment, Segments};
use ve_theme::shows_focus;

use super::contents::Tally;
use super::read::{Reader, Reading};
use super::section::{InspectorAsk, InspectorSection, SectionCx};
use super::{Shown, sections};
use crate::cut;
use crate::head::{HeadState, ICON_PX, LIGHT_PX};
use crate::theme::{FAMILY_MONO_BOLD, Theme};
use crate::widget::head::shape_icon;
use crate::widget::info_read::{Again, InfoReader};

/// A window's size when it opens, in points.
const SIZE_PX: Vec2 = vec2(1180.0, 760.0);
/// The least it can be made.
const SIZE_MIN_PX: Vec2 = vec2(560.0, 360.0);
/// Between a window inside egui's and the next one opened, across and down.
const CASCADE_PX: f32 = 28.0;
/// After how many windows the next one opens at the first one's place again.
const CASCADE_STEPS: usize = 8;
/// The head's height.
const HEAD_PX: f32 = 56.0;
/// From the head's edges to what it holds.
const HEAD_PAD_PX: f32 = 16.0;
/// Between the parts of the head.
const HEAD_GAP_PX: f32 = 12.0;
/// The rail's width.
const RAIL_PX: f32 = 196.0;
/// Over the rail's first line.
const RAIL_TOP_PX: f32 = 8.0;
/// The height of a line of the rail.
const RAIL_ROW_PX: f32 = 46.0;
/// From the rail's edges to its texts.
const RAIL_PAD_PX: f32 = 14.0;
/// The bar at the open section's line.
const RAIL_BAR_PX: f32 = 2.0;
const _: () = assert!(
    HEAD_PX + RAIL_TOP_PX + 6.0 * RAIL_ROW_PX <= SIZE_MIN_PX.y,
    "every section stands in the rail of the least window"
);
/// Around a page.
const PAGE_PAD_PX: f32 = 18.0;
/// What the head and the rail show where nothing is known.
const DASH: &str = "–";

/// What closes a window.
const CLOSE: &str = "Close";
/// What shows its track's lane.
const SHOW_LANE: &str = "Show in lanes";

/// A click in a window's head.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeadPick {
    Lane,
    Close,
}

/// One track's window.
#[derive(Debug)]
pub(super) struct Window {
    pub(super) lane: LaneTrack,
    /// The section open.
    pub(super) on: Section,
    /// Where it was drawn last frame.
    pub(super) rect: Option<Rect>,
    sections: [Box<dyn InspectorSection>; 6],
    /// The definitions of the run shown, read again when the run changes or, while it is written, the catalogue.
    described: Reader<(RunId, Option<u64>), Arc<Described>>,
    /// The track in short, for the Overview page and the rail: read as the window opens, whatever section is open.
    info: InfoReader,
    /// The run [Self::described] is read for.
    described_of: Option<RunId>,
    /// What the track holds, counted once for all sections.
    tally: RefCell<Tally>,
    /// It was asked for: the next frame brings it to the front and puts the keyboard on its rail.
    asked: bool,
}

impl Window {
    /// The window of `lane`, open at `on`.
    pub(super) fn new(lane: LaneTrack, on: Section) -> Self {
        Self {
            lane,
            on,
            rect: None,
            sections: sections(),
            described: Reader::default(),
            info: InfoReader::default(),
            described_of: None,
            tally: RefCell::default(),
            asked: true,
        }
    }

    /// Whether it waits for a read: of the definitions, of the track in short, of the section open, or of the count it shows.
    pub(super) fn is_reading(&self) -> bool {
        let reads = self.asked || self.described.is_reading() || self.info.is_reading() || self.tally.borrow().is_reading();
        reads || self.sections.iter().any(|s| s.section() == self.on && s.is_reading())
    }

    /// Whether the page open tells what the rail says too, so the rail has to keep up with the store as the page does.
    fn tells_info(&self) -> bool {
        matches!(self.on, Section::Overview | Section::Storage | Section::Time)
    }

    /// Opens `section` and brings the window to the front.
    pub(super) fn go_to(&mut self, section: Section) {
        self.on = section;
        self.asked = true;
    }

    /// Draws the window, the one `at` in the order opened: a window of the system where the host has them, else one
    /// inside egui's. False once it is closed.
    pub(super) fn show(&mut self, ctx: &Context, (shown, facts): (&Shown<'_>, &TrackFacts), at: usize) -> (bool, Option<InspectorAsk>) {
        let id = Id::new(("eventfull-inspector", self.lane));
        let title = format!("{} – inspector", facts.display);
        if ctx.embed_viewports() {
            return self.show_inside(ctx, (shown, facts), (id, title, at));
        }
        let viewport = ViewportId(id);
        if self.asked {
            ctx.send_viewport_cmd_to(viewport, ViewportCommand::Focus);
        }
        let builder = ViewportBuilder::default()
            .with_title(title)
            .with_inner_size(SIZE_PX)
            .with_min_inner_size(SIZE_MIN_PX);
        ctx.show_viewport_immediate(viewport, builder, |ui, class| {
            let own = class != ViewportClass::EmbeddedWindow;
            let closed = own && ui.input(|i| i.viewport().close_requested());
            let (keep, ask) = self.body(ui, (shown, facts), own);
            (keep && !closed, ask)
        })
    }

    /// Draws it as a window inside egui's, `at` among them.
    fn show_inside(
        &mut self,
        ctx: &Context,
        (shown, facts): (&Shown<'_>, &TrackFacts),
        (id, title, at): (Id, String, usize),
    ) -> (bool, Option<InspectorAsk>) {
        let c = &shown.theme.colors;
        let sizes = &shown.theme.sizes;
        if self.asked {
            ctx.move_to_top(LayerId::new(Order::Middle, id));
        }
        let frame = Frame::new()
            .fill(c.bg)
            .stroke(Stroke::new(sizes.hairline_px, c.ink4))
            .corner_radius(sizes.corner_px);
        let place = place_inside(ctx.content_rect(), at);
        egui::Window::new(title)
            .id(id)
            .title_bar(false)
            .frame(frame)
            .default_pos(place.min)
            .default_size(place.size())
            .min_size(SIZE_MIN_PX)
            .show(ctx, |ui| self.body(ui, (shown, facts), false))
            .and_then(|r| r.inner)
            .unwrap_or((true, None))
    }

    /// Draws head, rail and page over all of `ui`; `own_keys`: the window has the keyboard to itself. False once
    /// closed.
    fn body(&mut self, ui: &mut Ui, (shown, facts): (&Shown<'_>, &TrackFacts), own_keys: bool) -> (bool, Option<InspectorAsk>) {
        let theme = shown.theme;
        let all = ui.available_rect_before_wrap();
        self.rect = Some(all);
        ui.advance_cursor_after_rect(all);
        ui.painter().rect_filled(all, theme.sizes.corner_px, theme.colors.bg);
        let run = self.lane.run.unwrap_or(facts.run);
        // a run being written may define more; a closed one never changes
        let written = (facts.live && run == facts.run).then(|| shown.tracks.version());
        if self.described_of != Some(run) {
            // another run may define the track otherwise: its page waits, and does not show the run before as this one
            self.described = Reader::default();
            self.described_of = Some(run);
        }
        let store = Arc::clone(shown.store);
        self.described
            .get(ui.ctx(), (run, written), move || store.described(run).map_err(|e| e.to_string()));
        // of one size for all sections, or the way from one to the other would read it again
        let room = all.width() - RAIL_PX - 2.0 * PAGE_PAD_PX;
        let again = if self.tells_info() || facts.live {
            Again::Changes
        } else {
            Again::Catalogue
        };
        self.info.get(ui.ctx(), (self.lane, again), &shown.from, super::overview::picture_px(room));
        let cx = SectionCx {
            theme,
            store: shown.store,
            tracks: shown.tracks,
            lane: self.lane,
            facts,
            run,
            colour: (shown.colour)(self.lane),
            colour_of: shown.colour,
            info: self.info.reading(),
            hue: (shown.hue)(self.lane),
            notes: shown.notes,
            described: self.described.reading(),
            tally: &self.tally,
        };

        let (head, rest) = all.split_top_bottom_at_y(all.min.y + HEAD_PX);
        let (rail, page) = rest.split_left_right_at_x(rest.min.x + RAIL_PX);
        let pick = head_ui(ui, head, &cx, ((shown.state)(self.lane), (shown.in_lanes)(self.lane)));
        let line = Stroke::new(theme.sizes.hairline_px, theme.colors.line);
        let (to, in_rail) = rail_ui(ui, rail, &cx, (&self.sections, self.on), self.asked);
        self.asked = false;
        ui.painter().hline(all.x_range(), head.max.y, line);
        ui.painter().vline(rail.max.x, rail.y_range(), line);
        self.on = to.unwrap_or(self.on);
        for closed in self.sections.iter_mut().filter(|s| s.section() != self.on) {
            closed.rest();
        }

        let mut ask = None;
        if let Some(open) = self.sections.iter_mut().find(|s| s.section() == self.on) {
            let mut page_ui = ui.new_child(UiBuilder::new().id_salt(self.on).max_rect(page).layout(Layout::top_down(Align::Min)));
            page_ui.set_clip_rect(page.intersect(ui.clip_rect()));
            ScrollArea::both().auto_shrink(false).show(&mut page_ui, |ui| {
                Frame::new().inner_margin(PAGE_PAD_PX).show(ui, |ui| ask = open.ui(ui, &cx));
            });
        }
        self.tally.get_mut().frame_end();
        // a click that no field takes puts the keyboard back on the rail: Escape closes the window clicked last
        if !own_keys && is_clicked(ui) && ui.memory(|m| m.focused().is_none()) {
            let open = rail_id(ui, self.on);
            ui.memory_mut(|m| m.request_focus(open));
        }
        let escaped = (own_keys || in_rail) && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let ask = match pick {
            Some(HeadPick::Lane) => Some(InspectorAsk::Lane(self.lane)),
            Some(HeadPick::Close) | None => ask,
        };
        (pick != Some(HeadPick::Close) && !escaped, ask)
    }
}

/// Whether this frame has a click on the layer of `ui`, where no other lies over it.
fn is_clicked(ui: &Ui) -> bool {
    let at = ui.input(|i| i.pointer.any_click().then(|| i.pointer.interact_pos()).flatten());
    at.is_some_and(|at| ui.ctx().layer_id_at(at) == Some(ui.layer_id()))
}

/// The line of `s` in the rail of the window drawn in `ui`.
fn rail_id(ui: &Ui, s: Section) -> Id {
    ui.id().with(("inspector-rail", s))
}

/// Where the `at`th window opens on `screen`: each a step further than the one before, inside the screen where the least
/// window fits there.
fn place_inside(screen: Rect, at: usize) -> Rect {
    let step = u16::try_from(at % CASCADE_STEPS).unwrap_or(0);
    let from = screen.min + Vec2::splat(CASCADE_PX * (f32::from(step) + 1.0));
    let size = SIZE_PX.min(screen.size() - Vec2::splat(2.0 * CASCADE_PX)).min(screen.max - from);
    Rect::from_min_size(from, size.max(SIZE_MIN_PX))
}

/// Draws the head in `r`: what the track is, its state and the buttons.
fn head_ui(ui: &mut Ui, r: Rect, cx: &SectionCx<'_>, (state, in_lanes): (Option<(HeadState, String)>, bool)) -> Option<HeadPick> {
    let theme = cx.theme;
    let c = &theme.colors;
    let round = CornerRadius { sw: 0, se: 0, ..CornerRadius::from(theme.sizes.corner_px) };
    ui.painter().rect_filled(r, round, c.surface);
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(r.shrink2(vec2(HEAD_PAD_PX, 0.0)))
            .layout(Layout::right_to_left(Align::Center)),
    );
    row.spacing_mut().item_spacing.x = HEAD_GAP_PX;
    let no_lane = (!in_lanes).then_some("The timeline shows no lane of this track: unhide it in the list of hidden tracks");
    let actions = [
        (HeadPick::Lane, Segment::text(SHOW_LANE, "Scrolls the lanes to this track's").off_because(no_lane)),
        (HeadPick::Close, Segment::text(CLOSE, "Closes the window").key("Esc")),
    ];
    let pick = Segments::new("inspector-head").actions(actions).look(theme.segment_look()).show(&mut row).picked;
    state_ui(&mut row, theme, state);

    let left = Rect::from_min_max(pos2(r.min.x + HEAD_PAD_PX, r.min.y), pos2(row.min_rect().min.x - HEAD_GAP_PX, r.max.y));
    let icon = Rect::from_center_size(pos2(left.min.x + ICON_PX / 2.0, r.center().y), Vec2::splat(ICON_PX));
    shape_icon(cx.facts.kind).paint(ui.painter(), icon, cx.colour);
    let texts = left.with_min_x(icon.max.x + HEAD_GAP_PX);
    let font = FontId::new(theme.sizes.text_caption_px, FontFamily::Name(FAMILY_MONO_BOLD.into()));
    // both lines as one block in the middle of the head
    let lines = ui.fonts_mut(|f| f.row_height(&font) + f.row_height(&theme.ui_font())) + theme.sizes.hairline_px;
    let texts = Rect::from_center_size(texts.center(), vec2(texts.width(), lines.ceil()));
    ui.scope_builder(UiBuilder::new().max_rect(texts).layout(Layout::top_down(Align::Min)), |ui| {
        ui.spacing_mut().item_spacing.y = theme.sizes.hairline_px;
        ui.add(egui::Label::new(RichText::new(&cx.facts.display).font(font).color(c.ink)).truncate());
        let (kind, ink) = match (cx.described, cx.def()) {
            (Reading::Failed(why), _) => (format!("its definition could not be read: {why}"), c.error),
            (Reading::Ready(d), Some(def)) => {
                let facts = eventfull_view::inspect::words::facts_line(def, d.clocks.get(&def.clock.0.0));
                let kind = eventfull_view::inspect::words::kind_name(def);
                // items that name no type leave nothing to say after the kind
                let line = if facts.is_empty() {
                    kind.to_owned()
                } else {
                    format!("{kind} · {facts}")
                };
                (line, c.ink3)
            }
            _ => (DASH.to_owned(), c.ink3),
        };
        ui.add(egui::Label::new(RichText::new(kind).font(theme.ui_font()).color(ink)).truncate());
    });
    pick
}

/// The track's state in a row laid from the right: its words, then its light.
fn state_ui(ui: &mut Ui, theme: &Theme, state: Option<(HeadState, String)>) {
    let text = |t: &str, ink| egui::Label::new(RichText::new(t).font(theme.ui_font()).color(ink));
    let Some((state, line)) = state else {
        ui.add(text("closed", theme.colors.ink2)).on_hover_text("Written to its end and current");
        return;
    };
    ui.add(text(&state.words().unwrap_or_else(|| word_of(state).to_owned()), state.ink(theme)))
        .on_hover_text(line);
    let (light, _) = ui.allocate_exact_size(Vec2::splat(LIGHT_PX), Sense::hover());
    state.paint(ui.painter(), theme, light.center(), LIGHT_PX);
}

/// The word for a state whose light says it alone in a lane's head.
fn word_of(state: HeadState) -> &'static str {
    match state {
        HeadState::Live => "being written",
        HeadState::Missing => "data missing",
        HeadState::Failed | HeadState::Computing(_) | HeadState::Stale | HeadState::Unsaved | HeadState::NoData => DASH,
    }
}

/// Draws the rail in `r`: a line per section with its name and its fact. Gives the section a click or an arrow key goes
/// to, and whether the keyboard is on the rail; `take_keys` puts it there.
fn rail_ui(
    ui: &mut Ui,
    r: Rect,
    cx: &SectionCx<'_>,
    (sections, on): (&[Box<dyn InspectorSection>; 6], Section),
    take_keys: bool,
) -> (Option<Section>, bool) {
    let theme = cx.theme;
    let c = &theme.colors;
    let round = CornerRadius { nw: 0, ne: 0, se: 0, ..CornerRadius::from(theme.sizes.corner_px) };
    ui.painter().rect_filled(r, round, c.surface);
    let id = |s: Section| rail_id(ui, s);
    let mut to = None;
    let mut focused = None;
    let mut y = r.min.y + RAIL_TOP_PX;
    for section in sections {
        let s = section.section();
        let row = Rect::from_min_size(pos2(r.min.x, y), vec2(RAIL_PX, RAIL_ROW_PX));
        y = row.max.y;
        let resp = ui.interact(row, id(s), Sense::click());
        let fact = section.fact(cx).unwrap_or_else(|| DASH.to_owned());
        resp.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, s == on, format!("{}: {fact}", s.name())));
        if s == on {
            ui.painter().rect_filled(row, 0.0, c.raised);
            ui.painter().rect_filled(row.with_max_x(row.min.x + RAIL_BAR_PX), 0.0, c.accent);
        } else if resp.hovered() {
            ui.painter().rect_filled(row, 0.0, c.stripe);
        }
        if shows_focus(&resp) {
            let ring = Stroke::new(theme.sizes.hairline_px, c.ink2);
            ui.painter().rect_stroke(row, 0.0, ring, egui::StrokeKind::Inside);
        }
        let room = RAIL_PX - 2.0 * RAIL_PAD_PX;
        let (text, was_cut) = cut::fit(ui.painter(), &fact, &theme.label_font(), room);
        let (left, middle) = (row.min.x + RAIL_PAD_PX, row.center().y);
        ui.painter()
            .text(pos2(left, middle), egui::Align2::LEFT_BOTTOM, s.name(), theme.caption_font(), c.ink);
        ui.painter().text(pos2(left, middle), egui::Align2::LEFT_TOP, text, theme.label_font(), c.ink3);
        if resp.clicked() {
            resp.request_focus();
            to = Some(s);
        }
        if resp.has_focus() {
            focused = Some(s);
        }
        if was_cut {
            resp.on_hover_text(fact);
        }
    }
    if take_keys {
        ui.memory_mut(|m| m.request_focus(id(on)));
    }
    let Some(at) = focused else { return (to, false) };
    // the arrows walk the rail, and Escape closes the window
    let keep = EventFilter { vertical_arrows: true, escape: true, ..EventFilter::default() };
    ui.memory_mut(|m| m.set_focus_lock_filter(id(at), keep));
    let place = sections.iter().position(|s| s.section() == at).unwrap_or(0);
    let step = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    let next = if step(Key::ArrowDown) {
        sections.get(place + 1)
    } else if step(Key::ArrowUp) {
        place.checked_sub(1).and_then(|p| sections.get(p))
    } else {
        None
    };
    if let Some(s) = next.map(|s| s.section()) {
        ui.memory_mut(|m| m.request_focus(id(s)));
        to = Some(s);
    }
    (to, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Any number of windows opens, and neighbours never on each other: egui moves one that reaches past the screen
    /// back into it, onto the one before.
    #[test]
    fn windows_open_a_step_apart_inside_the_screen() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1180.0, 700.0));
        let places: Vec<Rect> = (0..300).map(|at| place_inside(screen, at)).collect();
        assert!(places.iter().all(|r| screen.contains_rect(*r)), "{places:?}");
        for some in places.windows(CASCADE_STEPS) {
            for (i, a) in some.iter().enumerate() {
                assert!(some.iter().skip(i + 1).all(|b| a.min != b.min), "two windows at {:?}", a.min);
            }
        }
    }
}
