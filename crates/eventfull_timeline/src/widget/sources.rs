//! A lane head's source badge and its layers opener (TL-204): where a track's layers come from, drawn on its head when
//! a layer lies in another project, is hidden or is missing, and listed on a click with each project opened alone.
//!
//! The badge sits at the end of the name's line, before the gear, the name keeping [NAME_KEEP_PX]: its longest text
//! that fits, else on a second line where the lane has room for one, else its icon alone, its full text the tooltip.
//! The opener lists every layer top first, hidden ones included, and every project referenced; a project that does not
//! open alone shows its button disabled with the reason beside it.
//!
//! A host that colours its projects (TRK-22) is drawn a band in that colour at a lane's head (the lane's own project,
//! kept apart: [LaneTrack::project]) and inside its badge; a lane without a colour, or none kept apart, draws as
//! before. [Timeline::set_project_colours] takes the host's [ColourHook]; the colour itself is always the host's.
//!
//! A host that names runs ([Timeline::set_run_names], TL-241) gets a neutral badge on a lane holding several of the
//! runs it names, such as recordings placed one after another on one track, and each row of the opener named by its run.

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{
    Button, CollapsingHeader, Color32, CursorIcon, Label, Painter, Popup, PopupCloseBehavior, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, WidgetInfo, WidgetType, vec2,
};
use eventfull_core::{ProjectId, RunId};
use eventfull_store::{Apart, LaneTrack, Store, Tracks};
use eventfull_view::sources::{Badge, LaneSources, NameHook, Named, Open, ProjectNames, RunNameHook, SourceRow, Tone, short_id};

use super::{PeekMode, Timeline};
use crate::theme::Theme;

/// The label of a hidden layer's button that shows it instead of the lane's top layer (TRK-23).
pub const PEEK_INSTEAD_LABEL: &str = "Show instead";
/// The label of a hidden layer's button that shows it as a lane of its own under its track (TRK-23).
pub const PEEK_EXTRA_LABEL: &str = "Show as its own lane";
/// The label of the button that drops a layer peeked from the opener, back to the lane's own top layer (TRK-23).
pub const PEEK_TOP_LABEL: &str = "Back to the top layer";

/// The points a lane's name keeps before its badge: about 6 characters.
pub const NAME_KEEP_PX: f32 = 48.0;
/// The label a badge gives assistive tools, before its full text.
pub const BADGE_LABEL: &str = "Layer sources";
/// The label of a project's button that opens it alone.
pub const OPEN_ALONE_LABEL: &str = "Open alone";

const PAD_PX: f32 = 4.0;
const ICON_PX: f32 = 10.0;
const GAP_PX: f32 = 6.0;

/// The host's colour for a project (TRK-22), or none.
///
/// Painted as a band at its lanes' heads and in their source badges; none draws a lane as today. The colour is
/// always the host's; eventfull picks none of its own.
pub type ColourHook = Box<dyn Fn(ProjectId) -> Option<Color32> + Send + Sync>;

/// A referenced project opened alone from a lane's layers (TL-204), read only, with its own references: the host shows
/// it, as a timeline of its own ([Timeline::new]); an edit in it is refused.
#[derive(Debug, Clone)]
pub struct OpenedProject {
    /// The project.
    pub project: ProjectId,
    /// Its name, as the badge gave it.
    pub name: String,
    /// The project, open.
    pub store: Arc<Store>,
}

/// A badge painted this frame.
#[derive(Debug, Clone)]
struct Painted {
    track: LaneTrack,
    rect: Rect,
    /// The form drawn; empty for the icon alone
    text: String,
}

/// A project's band painted this frame (TRK-22): its colour, and its project's name for its tooltip.
#[derive(Debug, Clone)]
struct Band {
    track: LaneTrack,
    rect: Rect,
    colour: Color32,
    name: String,
}

/// The lanes' sources, read again when the project's version moves, and the badges painted.
#[derive(Default)]
pub(super) struct Sources {
    hook: Option<NameHook>,
    /// The host's names for runs (TL-241).
    run_hook: Option<RunNameHook>,
    names: Option<ProjectNames>,
    lanes: BTreeMap<LaneTrack, LaneSources>,
    /// The projects kept apart the lanes were read with.
    apart: Apart,
    painted: Vec<Painted>,
    /// The host's colour for each project (TRK-22), none leaving every lane as before.
    colours: Option<ColourHook>,
    bands: Vec<Band>,
    /// The unsaved marks (CORE-188).
    pub(super) unsaved: super::unsaved::Marks,
}

/// One frame's reads of the sources, for the heads painted.
pub(super) struct Pass<'a> {
    sources: &'a mut Sources,
    store: &'a Store,
}

/// Where a head has room for a badge.
pub(super) struct Room<'a> {
    /// Where the name starts.
    pub at: Pos2,
    /// Where the name's line ends, before the gear.
    pub right: f32,
    /// Where a second line ends, before the value axis' texts.
    pub right2: f32,
    /// The head.
    pub head: Rect,
    /// The name as drawn whole.
    pub label: &'a str,
    /// A second line is free: no chips of overlay lanes take it.
    pub below: bool,
}

impl Sources {
    /// This frame's pass over `store`, the projects in `apart` kept apart: the badges of the last frame let go, the
    /// names read again when the project changed.
    pub(super) fn pass<'a>(&'a mut self, store: &'a Store, apart: &Apart) -> Pass<'a> {
        self.painted.clear();
        self.bands.clear();
        self.unsaved.pass(store);
        if self.names.as_ref().is_none_or(|n| n.version() != store.project().version()) {
            self.names = Some(ProjectNames::of(store, self.hook.as_ref()).with_runs(store, self.run_hook.as_ref()));
            self.lanes.clear();
        }
        if self.apart != *apart {
            apart.clone_into(&mut self.apart);
            self.lanes.clear();
        }
        Pass { sources: self, store }
    }

    /// The clicks on the badges painted this frame: a tooltip, the opener; a project chosen in it opened from `store`,
    /// or a hidden layer peeked in its lane, as `peeking` has it pinned already (TRK-23). Every project band painted
    /// gets its tooltip here too (TRK-22).
    pub(super) fn frame(
        &self,
        ui: &Ui,
        theme: &Theme,
        tracks: &Tracks,
        store: &Store,
        peeking: impl Fn(LaneTrack) -> Option<(RunId, PeekMode)>,
    ) -> Option<SourcesPick> {
        for b in &self.bands {
            ui.interact(b.rect, ui.id().with(("eventfull-project-band", b.track)), Sense::hover())
                .on_hover_text(&b.name);
        }
        let names = self.names.as_ref()?;
        let mut chosen = None;
        for p in &self.painted {
            let Some(lane) = self.lanes.get(&p.track) else { continue };
            let Some(badge) = &lane.badge else { continue };
            let full = badge.forms.first().map_or("", String::as_str);
            let resp = ui.interact(p.rect, ui.id().with(("eventfull-layer-badge", p.track)), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{BADGE_LABEL}: {full}")));
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            let resp = resp.on_hover_text(format!("{full}\nA click lists the lane's layers."));
            let name = tracks.get(p.track).map_or("", |f| f.display.as_str());
            let picked = Popup::from_toggle_button_response(&resp)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| opener(ui, theme, (p.track, name, lane), names, peeking(p.track)));
            if let Some(pick) = picked.and_then(|r| r.inner) {
                chosen = Some(pick);
            }
        }
        match chosen? {
            Pick::Project(project) => {
                let store = store.referenced(project)?;
                Some(SourcesPick::Project(OpenedProject { project, name: names.named(project).name, store }))
            }
            Pick::Peek(host, run, mode) => Some(SourcesPick::Peek(host, run, mode)),
            Pick::PeekTop(host) => Some(SourcesPick::PeekTop(host)),
        }
    }
}

/// What a click in the opener picks (TRK-23).
enum Pick {
    /// A project to open alone.
    Project(ProjectId),
    /// A hidden layer to peek, and how.
    Peek(LaneTrack, RunId, PeekMode),
    /// A lane's peeked layer dropped, back to its own top layer.
    PeekTop(LaneTrack),
}

/// What [Sources::frame] answers its host with: a project opened alone, or a hidden layer peeked in its track's lane,
/// instead of its top layer or as one of its own (TRK-23).
pub(super) enum SourcesPick {
    /// A project chosen to open alone.
    Project(OpenedProject),
    /// `host`'s hidden layer of this run peeked, and how.
    Peek(LaneTrack, RunId, PeekMode),
    /// `host`'s peeked layer dropped, back to its own top layer.
    PeekTop(LaneTrack),
}

impl Pass<'_> {
    /// `track`'s project band (TRK-22): its colour and its project's name for a tooltip; none for a lane kept with
    /// no project of its own, or one the host leaves uncoloured.
    pub(super) fn band(&self, track: LaneTrack) -> Option<(Color32, String)> {
        let project = track.project?;
        let colour = self.sources.colours.as_ref()?(project)?;
        let name = self.sources.names.as_ref().map_or_else(|| short_id(project), |n| n.named(project).name);
        Some((colour, name))
    }

    /// Paints `track`'s project band in `colour`, `width` points wide at the head `rect`'s near edge, and records it
    /// for its tooltip and for [Timeline::project_band].
    pub(super) fn paint_band(&mut self, painter: &Painter, track: LaneTrack, rect: Rect, width: f32, (colour, name): (Color32, String)) {
        let band = Rect::from_min_size(rect.left_top(), vec2(width, rect.height()));
        painter.rect_filled(band, 0.0, colour);
        self.sources.bands.push(Band { track, rect: band, colour, name });
    }

    /// Paints `track`'s unsaved mark at `x` from the head `rect`'s near edge (CORE-188), if it has one; its width.
    pub(super) fn paint_unsaved(&mut self, painter: &Painter, theme: &Theme, track: LaneTrack, rect: Rect, x: f32) -> f32 {
        self.sources.unsaved.paint(painter, theme, track, rect, x)
    }

    /// Paints `track`'s badge in `room`, if it has one; where the name's room ends.
    pub(super) fn paint(&mut self, painter: &Painter, theme: &Theme, track: LaneTrack, room: &Room<'_>) -> f32 {
        let colour = self.band(track).map(|(c, _)| c);
        let Some(names) = &self.sources.names else { return room.right };
        let store = self.store;
        let apart = &self.sources.apart;
        let lane = self.sources.lanes.entry(track).or_insert_with(|| LaneSources::read(store, track, apart, names));
        let Some(badge) = &lane.badge else { return room.right };
        let font = theme.tick_font();
        let width = |t: &str| painter.layout_no_wrap(t.to_owned(), font.clone(), theme.colors.ink).size().x;
        let high = painter.layout_no_wrap("Ag".to_owned(), font.clone(), theme.colors.ink).size().y + 2.0;
        let chip = |t: &str| {
            if t.is_empty() {
                ICON_PX + 2.0 * PAD_PX
            } else {
                ICON_PX + 3.0 * PAD_PX + width(t)
            }
        };
        let name_w = painter.layout_no_wrap(room.label.to_owned(), theme.label_font(), theme.colors.ink).size().x;
        let inline = room.right - room.at.x - name_w.min(NAME_KEEP_PX) - GAP_PX;
        let line_h = painter.layout_no_wrap("Ag".to_owned(), theme.label_font(), theme.colors.ink).size().y;
        let y2 = room.at.y + line_h + 4.0;
        let second = (room.below && y2 + high <= room.head.bottom() - 2.0).then_some(room.right2 - room.at.x);
        let fits = |avail: f32| badge.forms.iter().find(|f| chip(f) <= avail).map(String::as_str);
        let full = badge.forms.first().map_or("", String::as_str);
        let (text, line2) = if chip(full) <= inline {
            (full, false)
        } else if let Some(t) = second.and_then(fits).filter(|t| fits(inline).is_none_or(|i| i.len() < t.len())) {
            (t, true)
        } else if let Some(t) = fits(inline) {
            (t, false)
        } else if chip("") <= inline || second.is_none() {
            ("", false)
        } else {
            ("", true)
        };
        let w = chip(text);
        let rect = if line2 {
            Rect::from_min_size(Pos2::new(room.at.x, y2), vec2(w, high))
        } else {
            Rect::from_min_size(Pos2::new(room.right - w, room.at.y - 1.0), vec2(w, high))
        };
        paint_badge(painter, theme, badge, (rect, text), colour);
        self.sources.painted.push(Painted { track, rect, text: text.to_owned() });
        if line2 { room.right } else { rect.left() - GAP_PX }
    }
}

/// The colours of `tone`: its ink and its fill.
fn tone_colours(theme: &Theme, tone: Tone) -> (Color32, Color32) {
    let c = &theme.colors;
    match tone {
        Tone::Missing => (c.error, c.error_bg),
        Tone::Hidden => (c.warn, c.warn_bg),
        Tone::Referenced | Tone::Runs => (c.ink2, c.raised),
    }
}

/// The badge in `rect`: two sheets stacked, the layers' icon, and `text` after it; `colour`'s band inside its near
/// edge, for the lane's own project (TRK-22).
fn paint_badge(painter: &Painter, theme: &Theme, badge: &Badge, (rect, text): (Rect, &str), colour: Option<Color32>) {
    let (ink, fill) = tone_colours(theme, badge.tone);
    let stroke = Stroke::new(theme.sizes.hairline_px, ink);
    painter.rect(rect, theme.sizes.corner_px, fill, stroke, StrokeKind::Inside);
    if let Some(colour) = colour {
        let w = theme.sizes.project_band_badge_px.min(PAD_PX - 1.0);
        let band = Rect::from_min_size(rect.left_top() + vec2(1.0, 1.0), vec2(w, rect.height() - 2.0));
        painter.rect_filled(band, 0.0, colour);
    }
    let icon = Rect::from_min_size(Pos2::new(rect.left() + PAD_PX, rect.center().y - 4.5), vec2(ICON_PX, 9.0));
    let back = Rect::from_min_size(icon.min + vec2(3.0, 0.0), vec2(7.0, 6.0));
    let front = Rect::from_min_size(icon.min + vec2(0.0, 3.0), vec2(7.0, 6.0));
    painter.rect(back, 1.0, fill, stroke, StrokeKind::Inside);
    painter.rect(front, 1.0, ink, stroke, StrokeKind::Inside);
    if !text.is_empty() {
        let g = painter.layout_no_wrap(text.to_owned(), theme.tick_font(), ink);
        painter.galley(Pos2::new(icon.right() + PAD_PX, rect.center().y - g.size().y / 2.0), g, ink);
    }
}

/// A row's state in its tone's ink: missing in the error colour, hidden dimmed.
fn state_text(theme: &Theme, row: &SourceRow) -> RichText {
    let c = &theme.colors;
    let colour = if row.missing {
        c.error
    } else if row.hidden_by.is_some() {
        c.ink3
    } else {
        c.ink2
    };
    RichText::new(row.state()).color(colour)
}

/// `named`'s button that opens it alone, disabled with its reason beside it where it does not; the project chosen.
fn open_button(ui: &mut Ui, named: &Named) -> Option<ProjectId> {
    match &named.open {
        Open::Alone(id) => {
            let resp = ui.button(OPEN_ALONE_LABEL).on_hover_text(format!("Opens {} alone, read only.", named.name));
            resp.clicked().then_some(*id)
        }
        Open::Off(why) => {
            ui.add_enabled(false, Button::new(OPEN_ALONE_LABEL)).on_disabled_hover_text(why);
            ui.add(Label::new(RichText::new(why).weak()).wrap());
            None
        }
    }
}

/// `row`'s peek buttons, disabled with why when they would do nothing or match `peeking` already (TRK-23); the one
/// clicked, if any.
fn peek_buttons(ui: &mut Ui, (host, row): (LaneTrack, &SourceRow), peeking: Option<(RunId, PeekMode)>) -> Option<Pick> {
    let mode_button = |ui: &mut Ui, label, mode| -> bool {
        let active = peeking == Some((row.run, mode));
        let resp = ui.add_enabled(!active, Button::new(label));
        if active {
            resp.on_disabled_hover_text("Already shown this way.");
            false
        } else {
            resp.clicked()
        }
    };
    if mode_button(ui, PEEK_INSTEAD_LABEL, PeekMode::Instead) {
        return Some(Pick::Peek(host, row.run, PeekMode::Instead));
    }
    if mode_button(ui, PEEK_EXTRA_LABEL, PeekMode::Extra) {
        return Some(Pick::Peek(host, row.run, PeekMode::Extra));
    }
    None
}

/// The opener of lane `host`'s layers, named `name`: each top first with its project, state and span, a hidden
/// layer's peek buttons among them, and every project referenced folded beneath; the project chosen to open alone,
/// or a hidden layer peeked (TRK-23). `peeking` is the layer `host`'s lane already peeks, if any.
fn opener(
    ui: &mut Ui,
    theme: &Theme,
    (host, name, lane): (LaneTrack, &str, &LaneSources),
    names: &ProjectNames,
    peeking: Option<(RunId, PeekMode)>,
) -> Option<Pick> {
    ui.set_max_width(360.0);
    let mut chosen = None;
    ui.label(RichText::new(format!("Layers of {name}")).font(theme.heading_font()));
    ui.label(RichText::new("Top first: at each time the topmost layer there is drawn.").weak());
    if peeking.is_some() && ui.button(PEEK_TOP_LABEL).clicked() {
        chosen = Some(Pick::PeekTop(host));
    }
    for row in &lane.rows {
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if let Some(run) = &row.run_name {
                ui.label(RichText::new(run).strong());
                ui.label(RichText::new(format!("in {}", row.data_in.name)).weak());
            } else {
                ui.label(RichText::new(&row.data_in.name).strong());
            }
            ui.label(state_text(theme, row));
            ui.label(RichText::new(if row.range.is_some() { "over a span" } else { "at all times" }).weak());
        });
        let mut from = Vec::new();
        if let Some(by) = &row.shown_by {
            from.push(format!("put by {}", by.name));
        }
        if !row.via.is_empty() {
            let via: Vec<&str> = row.via.iter().map(|n| n.name.as_str()).collect();
            from.push(format!("via {}", via.join(", ")));
        }
        if !from.is_empty() {
            ui.label(RichText::new(from.join(" · ")).weak());
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(id) = open_button(ui, &row.data_in) {
                chosen = Some(Pick::Project(id));
            }
            if row.hidden_by.is_some()
                && let Some(pick) = peek_buttons(ui, (host, row), peeking)
            {
                chosen = Some(pick);
            }
        });
    }
    let all = names.referenced();
    ui.separator();
    CollapsingHeader::new(format!("Every project referenced ({})", all.len()))
        .default_open(false)
        .show(ui, |ui| {
            if all.is_empty() {
                ui.label(RichText::new("This project references none.").weak());
            }
            for named in &all {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&named.name).strong());
                    if let Some(id) = open_button(ui, named) {
                        chosen = Some(Pick::Project(id));
                    }
                });
            }
        });
    chosen
}

impl Timeline {
    /// Names projects for the lanes' source badges and their layers (TL-204), from the next frame on: none leaves each
    /// the name of the file it was found or recorded at.
    pub fn set_project_names(&mut self, names: Option<NameHook>) {
        self.sources.hook = names;
        self.sources.names = None;
    }

    /// Names runs for the lanes' source badges and their layers (TL-241), from the next frame on: a lane holding
    /// several runs the host names says so in its badge, and each of its rows names its run. None names no run.
    pub fn set_run_names(&mut self, names: Option<RunNameHook>) {
        self.sources.run_hook = names;
        self.sources.names = None;
    }

    /// Where `track`'s source badge was drawn last frame, and the text drawn in it, empty for its icon alone; none
    /// for a lane without one, or off screen.
    pub fn source_badge(&self, track: impl Into<LaneTrack>) -> Option<(Rect, &str)> {
        let track = track.into();
        self.sources.painted.iter().find(|p| p.track == track).map(|p| (p.rect, p.text.as_str()))
    }

    /// `track`'s layers with where each comes from, as its head read them last.
    pub fn lane_sources(&self, track: impl Into<LaneTrack>) -> Option<&LaneSources> {
        let track = track.into();
        self.sources.lanes.get(&track)
    }

    /// Colours projects at their lanes' heads and source badges (TRK-22), from the next frame on: none leaves a lane
    /// as today. The colour is always the host's.
    pub fn set_project_colours(&mut self, colours: Option<ColourHook>) {
        self.sources.colours = colours;
    }

    /// Where `track`'s project band was drawn last frame, and its colour; none for a lane without one.
    pub fn project_band(&self, track: impl Into<LaneTrack>) -> Option<(Rect, Color32)> {
        let track = track.into();
        self.sources.bands.iter().find(|b| b.track == track).map(|b| (b.rect, b.colour))
    }

    /// Where `track`'s unsaved mark was drawn last frame (CORE-188), and the unsaved run it marks; none for a lane
    /// without one.
    pub fn unsaved_mark(&self, track: impl Into<LaneTrack>) -> Option<(Rect, RunId)> {
        self.sources.unsaved.of(track.into())
    }
}
