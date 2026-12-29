//! A lane head's source badge and its layers opener (TL-204): where a track's layers come from, drawn on its head when
//! a layer lies in another project, is hidden or is missing, and listed on a click with each project opened alone.
//!
//! The badge sits under the name, after the chips of overlaid layers: its longest text that fits, else its icon alone,
//! its full text the tooltip.
//! The opener lists every layer top first, hidden ones included, and every project referenced; a project that does not
//! open alone shows its button disabled with the reason beside it. A project's layers are one row with their runs
//! folded under it (TL-327), and a list higher than the window scrolls inside it.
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
    Button, CollapsingHeader, Color32, CursorIcon, Label, Popup, PopupCloseBehavior, Rect, RichText, Role, ScrollArea, Sense, Ui,
    WidgetInfo,
};
use eventfull_core::{ProjectId, RunId};
use eventfull_store::{Apart, LaneTrack, Store, Tracks};
use eventfull_time::{Clock, ClockKey};
use eventfull_view::sources::{Badge, LaneSources, NameHook, Named, Open, ProjectNames, RunNameHook, SourceGroup, SourceRow, short_id};

use super::heads::MENU_EDGE_PX;
use super::{PeekMode, Timeline};
use crate::theme::Theme;

/// The label of a hidden layer's button that shows it instead of the lane's top layer (TRK-23).
pub const PEEK_INSTEAD_LABEL: &str = "Show instead";
/// The label of a hidden layer's button that shows it as a lane of its own under its track (TRK-23).
pub const PEEK_EXTRA_LABEL: &str = "Show as its own lane";
/// The label of the button that drops a layer peeked from the opener, back to the lane's own top layer (TRK-23).
pub const PEEK_TOP_LABEL: &str = "Back to the top layer";

/// The label a badge gives assistive tools, before its full text.
pub const BADGE_LABEL: &str = "Layer sources";
/// The width of a lane's layers list, in points.
const LIST_WIDTH_PX: f32 = 360.0;

/// The label of a project's button that opens it alone.
pub const OPEN_ALONE_LABEL: &str = "Open alone";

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
    /// or a hidden layer peeked in its lane, as `peeking` has it pinned already (TRK-23). `clocks` gives the clocks the
    /// layers' times are written on. Every project band painted gets its tooltip here too (TRK-22).
    pub(super) fn frame(
        &self,
        ui: &Ui,
        theme: &Theme,
        (tracks, clocks): (&Tracks, Clocks<'_, '_>),
        store: &Store,
        peeking: impl Fn(LaneTrack) -> Option<(RunId, PeekMode)>,
    ) -> Option<SourcesPick> {
        for b in &self.bands {
            ui.interact(b.rect, ui.scope_id().with(("eventfull-project-band", b.track)), Sense::hover())
                .on_hover_text(&b.name);
        }
        let names = self.names.as_ref()?;
        let mut chosen = None;
        for p in &self.painted {
            let Some(lane) = self.lanes.get(&p.track) else { continue };
            let Some(badge) = &lane.badge else { continue };
            let full = badge.forms.first().map_or("", String::as_str);
            let resp = ui.interact(p.rect, ui.scope_id().with(("eventfull-layer-badge", p.track)), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{BADGE_LABEL}: {full}")));
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            let resp = resp.on_hover_text(format!("{full}\nA click lists the lane's layers."));
            let name = tracks.get(p.track).map_or("", |f| f.display.as_str());
            let picked = Popup::from_toggle_button_response(&resp)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    crate::theme::compact(ui);
                    let room = ui.ctx().content_rect().height() - 2.0 * MENU_EDGE_PX;
                    let list = ScrollArea::vertical().max_height(room).min_scrolled_height(room);
                    let of = Opened { host: p.track, name, lane, names, clocks };
                    list.show(ui, |ui| opener(ui, theme, &of, peeking(p.track))).inner
                });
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

    /// Records `track`'s project band, the `rail` of its head, for its tooltip and for [Timeline::project_band].
    pub(super) fn band_painted(&mut self, track: LaneTrack, rail: Rect, (colour, name): (Color32, String)) {
        self.sources.bands.push(Band { track, rect: rail, colour, name });
    }

    /// The unsaved marks (CORE-188).
    pub(super) fn unsaved(&mut self) -> &mut super::unsaved::Marks {
        &mut self.sources.unsaved
    }

    /// `track`'s badge, if its layers have something to say.
    pub(super) fn badge(&mut self, track: LaneTrack) -> Option<Badge> {
        let names = self.sources.names.as_ref()?;
        let (store, apart) = (self.store, &self.sources.apart);
        let lane = self.sources.lanes.entry(track).or_insert_with(|| LaneSources::read(store, track, apart, names));
        lane.badge.clone()
    }

    /// Records `track`'s badge painted at `rect` with `text`.
    pub(super) fn badge_painted(&mut self, track: LaneTrack, rect: Rect, text: String) {
        self.sources.painted.push(Painted { track, rect, text });
    }
}

/// `state`, a row's or a group's, in its tone's ink: anything missing in the error colour, all hidden dimmed.
fn state_text(theme: &Theme, state: String, rows: &[&SourceRow]) -> RichText {
    let c = &theme.colors;
    let colour = if rows.iter().any(|r| r.missing) {
        c.error
    } else if rows.iter().all(|r| r.hidden_by.is_some()) {
        c.ink3
    } else {
        c.ink2
    };
    RichText::new(state).color(colour)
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

/// A hidden `row`'s peek buttons, disabled with why when they match `peeking` already (TRK-23); the one clicked, if
/// any. A layer shown has none.
fn peek_buttons(ui: &mut Ui, (host, row): (LaneTrack, &SourceRow), peeking: Option<(RunId, PeekMode)>) -> Option<Pick> {
    row.hidden_by.as_ref()?;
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

/// The clocks a layers list writes times on, by key; none for one the widget draws no lane on.
pub(super) type Clocks<'a, 'c> = &'a dyn Fn(ClockKey) -> Option<&'c Clock>;

/// The lane whose layers an opener lists.
struct Opened<'a, 'c> {
    host: LaneTrack,
    /// The lane's name.
    name: &'a str,
    lane: &'a LaneSources,
    names: &'a ProjectNames,
    clocks: Clocks<'a, 'c>,
}

/// A project's layers as one row: its name, state and the time they cover, its button, and its runs in a fold where
/// there are several (TL-327). A lone layer's peek buttons stand in the row itself.
fn group_row(ui: &mut Ui, theme: &Theme, of: &Opened<'_, '_>, group: &SourceGroup<'_>, peeking: Option<(RunId, PeekMode)>) -> Option<Pick> {
    let mut chosen = None;
    let lone = match group.rows.as_slice() {
        [row] => Some(*row),
        _ => None,
    };
    ui.horizontal_wrapped(|ui| {
        if let Some(run) = lone.and_then(|r| r.run_name.as_ref()) {
            ui.label(RichText::new(run).strong());
            ui.label(RichText::new(format!("in {}", group.data_in.name)).weak());
        } else {
            ui.label(RichText::new(&group.data_in.name).strong());
        }
        ui.label(state_text(theme, group.state(), &group.rows));
        ui.label(RichText::new(group.coverage(of.clocks)).weak());
    });
    let way = group.way();
    if let Some(way) = &way {
        ui.label(RichText::new(way).weak());
    }
    ui.horizontal_wrapped(|ui| {
        if let Some(id) = open_button(ui, group.data_in) {
            chosen = Some(Pick::Project(id));
        }
        if let Some(pick) = lone.and_then(|row| peek_buttons(ui, (of.host, row), peeking)) {
            chosen = Some(pick);
        }
    });
    if lone.is_none() {
        let runs = group.runs();
        let title = format!("{runs} {} of {}", if runs == 1 { "run" } else { "runs" }, group.data_in.name);
        CollapsingHeader::new(title)
            .id_salt((of.host, group.data_in.id))
            .default_open(false)
            .show(ui, |ui| {
                for row in &group.rows {
                    if let Some(pick) = run_row(ui, theme, of, (row, way.is_none()), peeking) {
                        chosen = Some(pick);
                    }
                }
            });
    }
    chosen
}

/// A run in its project's fold: its name, state and times, the way it is shown where `own_way` asks for it, and a
/// hidden one's peek buttons.
fn run_row(
    ui: &mut Ui,
    theme: &Theme,
    of: &Opened<'_, '_>,
    (row, own_way): (&SourceRow, bool),
    peeking: Option<(RunId, PeekMode)>,
) -> Option<Pick> {
    ui.horizontal_wrapped(|ui| {
        ui.label(row.run_label());
        ui.label(state_text(theme, row.state(), &[row]));
        ui.label(RichText::new(row.times(of.clocks)).weak());
        if let Some(way) = own_way.then(|| row.way()).flatten() {
            ui.label(RichText::new(way).weak());
        }
        peek_buttons(ui, (of.host, row), peeking)
    })
    .inner
}

/// The opener of a lane's layers: a row for each project whose data they show, top first, its runs folded under it,
/// and every project referenced folded beneath; the project chosen to open alone, or a hidden layer peeked (TRK-23).
/// `peeking` is the layer the lane already peeks, if any.
fn opener(ui: &mut Ui, theme: &Theme, of: &Opened<'_, '_>, peeking: Option<(RunId, PeekMode)>) -> Option<Pick> {
    ui.set_max_width(LIST_WIDTH_PX);
    let mut chosen = None;
    ui.label(RichText::new(format!("Layers of {}", of.name)).font(theme.heading_font()));
    ui.label(RichText::new("Top first: at each time the topmost layer there is drawn.").weak());
    if peeking.is_some() && ui.button(PEEK_TOP_LABEL).clicked() {
        chosen = Some(Pick::PeekTop(of.host));
    }
    for group in of.lane.groups() {
        ui.separator();
        if let Some(pick) = group_row(ui, theme, of, &group, peeking) {
            chosen = Some(pick);
        }
    }
    let all = of.names.referenced();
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
