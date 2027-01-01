//! The lanes' heads in the widget (TL-312): what each lane has to say put into a [LaneHead], and where its parts went
//! kept for the pointer.

use egui::{Color32, Painter, Rect, Ui};
use eventfull_core::ClockKey;
use eventfull_store::{LaneTrack, TrackFacts, TrackShape};
use eventfull_view::Orientation;
use eventfull_view::arrange::{Slot, SlotKind};
use eventfull_view::icons::LaneForm;
use eventfull_view::sources::{Badge, Tone};
use eventfull_view::status::LaneStatus;

use super::expected::ExpectedLane;
use super::heads::HeadRow;
use super::layers;
use super::list::TrackWords;
use super::{Content, LaneId, split_across};
use crate::cut::Cut;
use crate::head::{self, Buttons, ExtrasAt, HeadBadge, HeadChip, HeadGrid, HeadIcon, HeadState, LaneHead, Rail};
use crate::lane::layout::LaneBody;
use crate::lane_view::COMMENTS_VIEW;
use crate::{events, heatmap, series};

/// What the light of a lane says when a layer's data is missing.
pub(super) const MISSING_TIP: &str = "a layer's data is missing: see the source badge";

/// What a head says first of a lane whose saved form is icons, where none fits its track.
pub(super) const NO_ICON: &str = "no icon fits";

/// What a head says first of a lane whose items are shown by their plain fields because what shows them failed.
pub(super) const SHOW_FAULT: &str = "plain fields";

/// A chip as painted: its lane's track, its layer's, and its value at the cursor.
pub(super) struct ChipAt {
    pub(super) host: LaneTrack,
    pub(super) track: LaneTrack,
    pub(super) rect: Rect,
    pub(super) value: String,
    pub(super) colour: Color32,
}

/// A chip as read for its lane: its layer's track, value at the cursor, colour, and whether it is drawn.
struct ChipRead {
    track: LaneTrack,
    value: String,
    /// It has room for a value, one there or not.
    keeps_room: bool,
    colour: Color32,
    drawn: bool,
}

impl Content<'_, '_> {
    /// The head of `slot` at `rect`: a clock's comb head, an expected lane's, or a track's, with the host's widgets in
    /// `ui`, when given (TL-215).
    pub(super) fn any_head(&mut self, ui: Option<&mut Ui>, painter: &Painter, slot: &Slot, (rect, o): (Rect, Orientation)) {
        if self.in_strip() {
            self.strip_head(painter, slot, (rect, o));
            return;
        }
        match &slot.kind {
            SlotKind::Clock(key) => {
                let name = self.clock_name(*key);
                let cuts = crate::ruler::paint_clock_head(painter, (rect, o), self.theme, name, "no map · own origin");
                if let Some(ui) = ui {
                    crate::cut::show(ui, &cuts);
                }
            }
            SlotKind::View(id) => self.view_head(ui.as_deref(), painter, (slot, id), (rect, o)),
            SlotKind::Track(t) => {
                if let Some(facts) = self.list.tracks.get(*t) {
                    self.track_head(ui, painter, (slot, facts), (rect, o));
                } else if let Some(e) = self.expected.waiting(&self.list.tracks, *t) {
                    self.expected_head(ui, painter, (slot, *t, e), (rect, o));
                }
            }
            SlotKind::Group { .. } => {}
        }
    }

    /// The name of the clock `key`.
    pub(super) fn clock_name(&self, key: ClockKey) -> &str {
        self.list.clocks.iter().find(|c| c.clock.key() == key).map_or("clock", |c| c.clock.label())
    }

    /// Whether the buttons of `lane`'s head at `rect` show: while the pointer is on it, or one of them is in use. While a lane's edge is
    /// held that lane's show and no other's, wherever the pointer is.
    fn buttons(&self, ui: Option<&Ui>, lane: &LaneId, rect: Rect) -> Buttons {
        let info = self.info_open.contains(lane);
        let on = match self.resizing {
            Some(held) => held == lane,
            None => ui.is_some_and(|ui| ui.rect_contains_pointer(rect)),
        };
        if on || info || self.raising || self.held.contains(lane) {
            Buttons::Shown { info }
        } else {
            Buttons::Hidden
        }
    }

    /// Keeps where `lane`'s buttons are, shown or not: the keyboard reaches them either way.
    fn keep_buttons(&mut self, lane: &LaneId, grid: &HeadGrid) {
        if let Some((gear, info)) = grid.buttons() {
            self.gears.push((lane.clone(), gear));
            self.info_buttons.push((lane.clone(), info));
        }
    }

    /// The head of view lane `id` at `rect` (TL-202), as a track's.
    fn view_head(&mut self, ui: Option<&Ui>, painter: &Painter, (slot, id): (&Slot, &str), (rect, o): (Rect, Orientation)) {
        let Some(name) = self.views.views.measured(id).map(|m| m.name.clone()) else {
            return;
        };
        self.views.record(id, Some(rect), None);
        let lane = LaneId::View(id.to_owned());
        let kind = if id == COMMENTS_VIEW { HeadIcon::Comments } else { HeadIcon::View };
        let buttons = self.buttons(ui, &lane, rect);
        let reached = self.reached(ui, &lane, (rect, buttons));
        let arrow = self.lane_folds.arrow(&lane, &name, (HeadGrid::new(rect, o, slot.depth, false).icon, reached));
        let head = LaneHead {
            depth: slot.depth,
            buttons,
            ..LaneHead::new(arrow.unwrap_or(kind), &name)
        };
        let painted = head::paint(painter, self.theme, &head, (rect, o));
        self.keep_buttons(&lane, &painted.grid);
    }

    /// The head of an expected lane `e` of track `t`, not in the store yet (TL-171): its muted name and light, and the
    /// host's widgets in `ui`, when given (TL-215).
    fn expected_head(
        &mut self,
        ui: Option<&mut Ui>,
        painter: &Painter,
        (slot, t, e): (&Slot, LaneTrack, &ExpectedLane),
        (rect, o): (Rect, Orientation),
    ) {
        let grid = HeadGrid::new(rect, o, slot.depth, false);
        let lane = LaneId::Track(t);
        let reached = self.reached(ui.as_deref(), &lane, (rect, self.buttons(ui.as_deref(), &lane, rect)));
        let arrow = self.lane_folds.arrow(&lane, e.name(), (grid.icon, reached));
        let extras = self.host_widgets(ui, painter, (t, e.name()), &grid);
        let word = HeadState::NoData.short().unwrap_or_default();
        let head = LaneHead {
            muted: true,
            value: Some((&word, HeadState::NoData.ink(self.theme))),
            depth: slot.depth,
            state: Some(HeadState::NoData),
            extras: extras.map(|(_, at)| at),
            ..LaneHead::new(arrow.unwrap_or(shape_icon(e.shape)), e.name())
        };
        let painted = head::paint(painter, self.theme, &head, (rect, o));
        self.lights.painted(t, grid.light, (LaneStatus::default(), Some(super::expected::NO_DATA)));
        self.head_rows.push(HeadRow {
            track: t,
            icon: head.icon,
            kind: shape_icon(e.shape),
            name: painted.name,
            extras: extras.map(|(r, _)| r),
            facts: None,
            no_icon: false,
            keep: None,
            scale: None,
            own: Vec::new(),
            cuts: Vec::new(),
        });
    }

    /// The host's widgets on the head of `t`, named `name` (TL-215).
    fn host_widgets(
        &mut self,
        ui: Option<&mut Ui>,
        painter: &Painter,
        (t, name): (LaneTrack, &str),
        grid: &HeadGrid,
    ) -> Option<(Rect, ExtrasAt)> {
        if grid.buttons().is_none() && grid.line(0).is_none() {
            return None;
        }
        let row = self.head_extras.as_mut()?;
        let name = painter.layout_no_wrap(name.to_owned(), self.theme.label_font(), self.theme.colors.ink);
        row.show(ui?, painter.clip_rect(), t, (grid, name.size().x))
    }

    /// The head of the track of `facts` in `slot` at `rect`.
    fn track_head(&mut self, ui: Option<&mut Ui>, painter: &Painter, (slot, facts): (&Slot, &TrackFacts), (rect, o): (Rect, Orientation)) {
        let Some(t) = slot.track() else { return };
        let lane = LaneId::Track(t);
        let thick = match o {
            Orientation::Horizontal => rect.height(),
            Orientation::Vertical => rect.width(),
        };
        self.plan(t, thick);
        // a track without a lane of its items shows its sources at its first graph (TRK-9)
        let tracks = &self.list.tracks;
        let first = tracks.field(t).filter(|f| f.index == 0 && tracks.split(f.of) != Some(true));
        let shows_sources = tracks.field(t).is_none() || first.is_some();
        let sources_of = tracks.track_of(t);
        let badge = shows_sources.then(|| self.sources.badge(sources_of)).flatten();
        let (status, missing) = self.lane_status(t);
        let state = HeadState::of(&status, missing);
        let band = self.sources.band(t);
        let rail = match &band {
            _ if self.sources.unsaved().has(t) => Rail::Unsaved,
            Some((colour, _)) => Rail::Project(*colour),
            None => Rail::None,
        };
        let buttons = self.buttons(ui.as_deref(), &lane, rect);
        let scaled = self.scaled(t);
        let grid = HeadGrid::new(rect, o, slot.depth, scaled);
        let reached = self.reached(ui.as_deref(), &lane, (rect, buttons));
        let arrow = self.lane_folds.arrow(&lane, &facts.display, (grid.icon, reached));
        let extras = self.host_widgets(ui, painter, (t, leaf(facts)), &grid);
        let read = self.chips_read();
        let active = self.active.get(&t).copied().unwrap_or(t);
        // a state that needs a look takes the place of the value at the cursor
        let value = if let Some(said) = state.and_then(|s| Some((s.short()?, s.ink(self.theme)))) {
            said
        } else {
            let bands = self.bands(active);
            layers::readout(self.list.lanes.get(&active), (self.cursor, &bands), 1, self.readout);
            (self.readout.clone(), self.theme.colors.ink)
        };
        let tracks = &self.list.tracks;
        let chips: Vec<HeadChip<'_>> = read
            .iter()
            .filter_map(|c| {
                let f = tracks.get(c.track)?;
                Some(HeadChip {
                    name: leaf(f),
                    value: &c.value,
                    keeps_room: c.keeps_room,
                    colour: c.colour,
                    active: c.track == active,
                    drawn: c.drawn,
                })
            })
            .collect();
        let body = self.list.lanes.get(&t);
        let levels = match body {
            Some(LaneBody::Heatmap(l)) => Some((l.range_texts(), self.heat_maps.get(&t).copied().unwrap_or_default())),
            _ => None,
        };
        let words = self.list.words.get(&t);
        let host_facts = self.head_facts.get(&t);
        let facts_said = host_facts.map(|f| f.text.as_str()).or(words.map(|w| w.facts.as_str())).unwrap_or_default();
        // a saved layout may ask for icons that say nothing of this track
        let icons_asked = || self.asks.iter().any(|a| a.track == t && a.form != LaneForm::Auto);
        let no_icon = words.is_some_and(|w| w.no_icon) && icons_asked();
        let without = no_icon.then(|| format!("{NO_ICON} \u{b7} {facts_said}"));
        let facts_said = without.as_deref().unwrap_or(facts_said);
        // items shown by their plain fields where a script or a module should show them (TL-375)
        let fault = self.list.show_faults.get(&t);
        let faulted = fault.map(|why| format!("{SHOW_FAULT} \u{b7} {why}"));
        let facts_said = faulted.as_deref().unwrap_or(facts_said);
        // what is wrong with the values its icons show: a quaternion that is no rotation (TL-389)
        let row = self.list.icon_rows.get(&t).or(body);
        let said = match row {
            Some(LaneBody::Icons(lane)) => lane.note.as_deref(),
            _ => None,
        };
        let noted = said
            .or_else(|| words?.orientation.as_ref()?.fault().filter(|_| icons_asked()))
            .map(|note| format!("{note} \u{b7} {facts_said}"));
        let facts_said = noted.as_deref().unwrap_or(facts_said);
        let kind = icon(self.pictures.has(t), chips.len(), body, (facts, words));
        let head = LaneHead {
            colour: self.colours.get(&t).map(|h| self.theme.colors.lane(h.colour)),
            depth: slot.depth,
            scaled,
            state,
            rail,
            buttons,
            extras: extras.map(|(_, at)| at),
            chips: &chips,
            badge: badge.as_ref().map(|badge: &Badge| HeadBadge { badge, project: band.as_ref().map(|(c, _)| *c) }),
            facts: facts_said,
            legend: levels.as_ref().map(|((lo, hi), map)| (lo.as_str(), hi.as_str(), *map)),
            value: Some((&value.0, value.1)),
            keep: self.keeps.mark(t),
            ..LaneHead::new(arrow.unwrap_or(kind), leaf(facts))
        };
        let mut painted = head::paint(painter, self.theme, &head, (rect, o));
        // the facts a card explains carry their words for assistive tools, cut or not
        if let Some(rect) = painted.facts.filter(|_| no_icon || fault.is_some() || noted.is_some() || host_facts.is_some())
            && painted.cuts.iter().all(|c| c.rect != rect)
        {
            painted.cuts.push(Cut { rect, shown: facts_said.to_owned(), full: facts_said.to_owned() });
        }
        let mut cuts = self.scale(painter, t, &painted.grid, o);
        cuts.extend(painted.value.filter(|c| c.shown != c.full));
        cuts.extend(painted.cuts);
        let mut own: Vec<Rect> = Vec::new();
        if state.is_some() {
            let missing = missing.then_some(MISSING_TIP);
            self.lights.painted(t, painted.grid.light, (status, missing));
        }
        for (n, r) in &painted.chips {
            if let Some(c) = read.get(*n) {
                self.chips.push(ChipAt {
                    host: t,
                    track: c.track,
                    rect: *r,
                    value: c.value.clone(),
                    colour: c.colour,
                });
            }
        }
        if let Some((r, text)) = painted.badge {
            own.push(r);
            self.sources.badge_painted(sources_of, r, text);
        }
        self.sources.unsaved().painted(t, painted.grid.rail);
        if rail != Rail::None {
            own.push(painted.grid.rail.with_max_x(painted.grid.icon.left()));
        }
        if let Some(band) = band {
            self.sources.band_painted(t, painted.grid.rail, band);
        }
        self.keep_buttons(&lane, &painted.grid);
        self.head_rows.push(HeadRow {
            track: t,
            icon: head.icon,
            kind,
            name: painted.name,
            extras: extras.map(|(r, _)| r),
            facts: painted.facts,
            no_icon,
            keep: painted.keep,
            scale: (scaled && !painted.grid.column).then_some(painted.grid.scale),
            own,
            cuts,
        });
    }

    /// The state of `t`'s lane as the store and the host say it, and whether a layer's data is missing.
    pub(super) fn lane_status(&mut self, t: LaneTrack) -> (LaneStatus, bool) {
        let missing = self.sources.badge(t).is_some_and(|b| b.tone == Tone::Missing);
        (self.lights.status(self.list.tracks.track_of(t), self.list.statuses.get(&t)), missing)
    }

    /// The chips of the lane planned: one per layer, none for a lane of one track.
    fn chips_read(&mut self) -> Vec<ChipRead> {
        if self.parts.len() < 2 {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(self.parts.len());
        for part in self.parts.iter() {
            let body = part.drawn.then(|| self.list.lanes.get(&part.track)).flatten();
            let bands = self.bands(part.track);
            layers::readout(body, (self.cursor, &bands), layers::READOUT_CHANNELS_MAX, self.readout);
            out.push(ChipRead {
                track: part.track,
                value: self.readout.clone(),
                keeps_room: self.cursor.is_some() && matches!(body, Some(LaneBody::Events(_) | LaneBody::Series(_))),
                colour: series::layer_colour(self.theme, part.layer, 0, &[]),
                drawn: part.drawn,
            });
        }
        out
    }

    /// Whether the lane planned of `t` has a scale in its head.
    fn scaled(&self, t: LaneTrack) -> bool {
        match self.list.lanes.get(&t) {
            Some(LaneBody::Series(_) | LaneBody::Heatmap(_)) => true,
            Some(LaneBody::Events(l)) => !l.rows.is_empty(),
            _ => self.series_on(0).is_some(),
        }
    }

    /// Paints the scale of the lane planned of `t` in its place in `grid`: the values of its first series, a heat map's
    /// fixed axis, or its rows' keys. The texts it cut.
    fn scale(&mut self, painter: &Painter, t: LaneTrack, grid: &HeadGrid, o: Orientation) -> Vec<Cut> {
        let thick = match o {
            Orientation::Horizontal => grid.head.height(),
            Orientation::Vertical => grid.head.width(),
        };
        if grid.column {
            return Vec::new();
        }
        // in a lane drawn as icons and data, the data row's scale (TL-186)
        let data = split_across(grid.head, self.icons_px(t).min(thick), o).1;
        if let Some((_, lane)) = self.series_on(0) {
            return series::paint_value_axis(painter, data, o, self.theme, lane);
        }
        match self.list.lanes.get(&t) {
            Some(LaneBody::Series(lane)) => series::paint_value_axis(painter, data, o, self.theme, lane),
            Some(LaneBody::Heatmap(lane)) => heatmap::paint_axis(painter, data, o, self.theme, lane),
            Some(LaneBody::Events(lane)) if !lane.rows.is_empty() => {
                let scale = events::paint_row_scale(painter, (data, o), self.theme, lane);
                if let Some(r) = scale.fold.filter(|r| painter.clip_rect().intersects(*r)) {
                    self.folds.push((t, r));
                }
                scale.cuts
            }
            _ => Vec::new(),
        }
    }
}

/// The name of `facts`' track: the last segment of its path.
pub(super) fn leaf(facts: &TrackFacts) -> &str {
    facts.path.last().map_or(facts.display.as_str(), String::as_str)
}

/// What a lane stored as `shape` shows until it is laid out.
pub(crate) fn shape_icon(shape: TrackShape) -> HeadIcon {
    match shape {
        TrackShape::Series { .. } => HeadIcon::Series,
        TrackShape::Grid { .. } => HeadIcon::Heatmap,
        TrackShape::Events { .. } => HeadIcon::Events,
    }
}

/// What a lane shows: its `pictures`, its `layers` where it has several, else its `body`, else how its track is stored.
pub(super) fn icon(pictures: bool, layers: usize, body: Option<&LaneBody>, (facts, words): (&TrackFacts, Option<&TrackWords>)) -> HeadIcon {
    if layers > 1 {
        return HeadIcon::Layers;
    }
    match body {
        _ if pictures => HeadIcon::Pictures,
        Some(LaneBody::Pictures(_)) => HeadIcon::Pictures,
        Some(LaneBody::Clips(_)) => HeadIcon::Clips,
        Some(LaneBody::Packets(_)) => HeadIcon::Packets,
        Some(LaneBody::Icons(_)) => HeadIcon::Icons,
        Some(LaneBody::Heatmap(_)) => HeadIcon::Heatmap,
        Some(LaneBody::Series(l)) if l.digital => HeadIcon::Bits,
        _ if words.is_some_and(|w| w.states) => HeadIcon::States,
        _ => shape_icon(facts.kind),
    }
}
