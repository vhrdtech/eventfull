//! A lane's menu, one panel (TL-317), opened by a secondary click on its head or a track lane's body (TL-257) or a
//! click on its gear, the same for a track's lane and a view lane (TL-202). From the top:
//!
//! - The header: the lane's name, kind, colour and state, with Pinned (TRK-20), its fold to one line (TL-313) and Hide.
//! - The host's entries for the lane's track (TL-176) or the view's own ([host]): the settings of the analysis that
//!   computed the lane, then the analyses as tiles and any other entry as a plain line.
//! - Look ([look]): how the lane draws its track.
//! - Orientation ([turns]): what the numbers of its track mean as one (TL-389), where they are, and the host's entries for it.
//! - Numbers ([numbers]): how it writes its values.
//! - One greyed line naming what a lane of its kind can never use, each name with its reason on hover.
//! - The bottom line: the hidden lanes (TRK-25), Reset size and an edit track's sync lock (TL-165).
//!
//! A setting only the lane's state rules out keeps its row, greyed, and says why. Settings write the layout and leave
//! the menu open. With a clip writer set (TL-192) the menu reports the sync lock instead of writing it: the host keeps
//! the lock where it keeps the clips.

mod host;
mod look;
mod numbers;
mod pictures;
mod turns;

use std::sync::Arc;

use egui::{Color32, Ui};
use eventfull_core::{ColourFamily, ColourHint, Element};
use eventfull_store::{LaneTrack, TrackFacts, TrackShape};
use eventfull_view::colour::LaneColour;
use eventfull_view::heatmap::{ColourMap, LevelsShown};
use eventfull_view::icons::{LaneForm, OrientationPart};
use eventfull_view::numbers::LaneNumbers;
use eventfull_view::status::LaneStatus;
use eventfull_view::{LaneDef, LayoutOwned, Orientation};
use ve_theme::menu::{Header, IconButton, LinkButton, NotFor, PANEL_WIDTH, footer, menu_panel};
use ve_theme::paint::Gradient;
use ve_theme::props::Segmented;

use super::applies::{LaneKind, NO_ICON_WHY, Setting};
use super::heads::LaneAction;
use super::hidden::Hidden;
use super::lane_id::LaneId;
use super::splits::{HeldNumbers, NumberShape};
use super::status::state_mark;
use crate::lane::orientation::LaneOrientation;
use crate::theme::Theme;
use host::Holds;
pub(super) use host::entries;
pub use host::{LaneActionControl, LaneActionGroup, LaneInput};
pub use pictures::{LanePicture, PicturePart, PicturePoint};
pub(super) use turns::ConventionAsked;

/// Colours a heat map's strip is drawn through.
const MAP_STOPS: u8 = 16;
/// The button that folds a lane to one line (TL-313).
pub const FOLD_LANE_LABEL: &str = "Folded to one line";
/// Why a setting waits for the lane's first layout.
const NOT_LAID_OUT: &str = "Not laid out yet: shown once the lane is drawn.";

/// What the menu knows of a lane besides its track, as last laid out.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Laid {
    /// Whether its items may show elsewhere than their start; None before its first layout or for a lane that is not
    /// an events lane.
    pub moves: Option<bool>,
    /// What it draws, which says the settings that apply ([Setting]); None before its first layout.
    pub kind: Option<LaneKind>,
    /// Whether it draws packets as rows, time running down (TL-99).
    pub packets: bool,
    /// Whether no icon says anything of its values: it has no form but its kind's.
    pub no_icon: bool,
    /// Whether the project is open to read only: nothing about its tracks can be put.
    pub read_only: bool,
    /// The numbers its track's items hold and that track, whose graphs they draw as (TRK-9); None before its first layout.
    pub numbers: Option<(HeldNumbers, LaneTrack)>,
    /// Graphs of its items' numbers stand beside it.
    pub split: bool,
    /// The colour the view gave it (TL-161); None before its first layout.
    pub colour: Option<LaneColour>,
    /// Its size across in points as last drawn, its icon row's included.
    pub thick: Option<f32>,
    /// Its icon row's size in points as last drawn, where it draws as icons and data (TL-186).
    pub icons: Option<f32>,
    /// Which way time runs: the lane's size is set for it.
    pub orientation: Orientation,
    /// Whether it draws overlapping items in rows (TL-199).
    pub rows: bool,
    /// Whether it shares its lane and value range with tracks overlaid on it (TRK-18): its channels draw overlaid.
    pub shared: bool,
    /// Whether a heat-map lane draws its levels in decibels; None before its first layout or for any other lane.
    pub decibels: Option<bool>,
    /// The levels a heat-map lane shows where its own settings leave it to the view (TL-294).
    pub levels_default: LevelsShown,
    /// A value it draws, for the digits' sample (TL-45).
    pub value: Option<f64>,
}

/// What a lane's menu chose that the widget acts on.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Chosen {
    /// The id of the host's entry chosen.
    pub host: Option<String>,
    /// The sync lock asked for, where a clip writer takes it: on or off.
    pub sync_lock: Option<bool>,
    /// What the track's numbers mean as an orientation (TL-389), asked for.
    pub convention: Option<ConventionAsked>,
}

/// What a lane's menu holds besides the settings every lane has: a track lane's own, or a view lane's (TL-202).
pub(super) enum Of<'a> {
    /// A track's lane: its facts, as last laid out, and whether a clip writer takes its sync lock.
    Track {
        facts: Option<&'a TrackFacts>,
        laid: Laid,
        /// What its numbers say of an orientation; none before its first layout.
        turns: Option<&'a Arc<LaneOrientation>>,
        /// The numbers one can be made of; none before the first layout with the menu open.
        offered: Option<&'a [OrientationPart]>,
        writes_lock: bool,
    },
    /// A view lane, as measured this frame.
    View(&'a super::views::Measured),
}

/// What the menu's header says of the lane.
pub(super) struct Head<'a> {
    /// Its name.
    pub name: &'a str,
    /// Its kind in a line.
    pub line: &'a str,
    /// Its states (TL-243), the most pressing one marked.
    pub status: &'a LaneStatus,
}

/// The menu of `lane`, any lane's, under `head`: its settings and its choices written into `layout`, `entries` the
/// host's for a track's lane or the view's own, `hidden` the lanes left out. Gives what the widget acts on. A track's
/// sync lock is written into `layout` unless a clip writer takes it: then it is given.
pub(super) fn show(
    ui: &mut Ui,
    theme: &Theme,
    (lane, head, of, entries): (&LaneId, &Head<'_>, Of<'_>, &[LaneAction]),
    hidden: &[Hidden],
    o: Orientation,
    layout: &mut LayoutOwned,
) -> Chosen {
    menu_panel(ui, PANEL_WIDTH, |ui| {
        let (pinned_default, view_rows) = match &of {
            Of::Track { .. } => (false, false),
            Of::View(m) => (m.pinned, m.rows.0 > 0),
        };
        let track = match (&of, lane.track()) {
            (Of::Track { facts, laid, turns, offered, .. }, Some(track)) => {
                let (facts, laid, turns, offered) = (*facts, *laid, *turns, *offered);
                Some(TrackMenu { theme, lane, track, facts, laid, turns, offered })
            }
            _ => None,
        };
        header(ui, theme, (lane, head, track.as_ref()), pinned_default, layout);
        let host = host::groups(ui, theme, entries, (track.as_ref().map_or(Holds::View, TrackMenu::holds), head.status));
        let of_turns: Vec<&LaneAction> = entries.iter().filter(|e| e.group == LaneActionGroup::Orientation).collect();
        let (convention, of_turns) = if let Some(menu) = &track {
            menu.show(ui, &of_turns, layout)
        } else {
            look::view_rows(ui, lane, view_rows, layout);
            (None, turns::orientation_entries(ui, theme, &of_turns))
        };
        let host = host.or(of_turns);
        let mut sync_lock = None;
        let sync = track.as_ref().map_or(Err(SYNC_LOCK_OFF), |menu| match menu.off(Setting::SyncLock, layout) {
            Some(why) => Err(why),
            None => Ok(layout.lane(menu.track).is_none_or(LaneDef::sync_locked)),
        });
        if let Some(on) = bottom(ui, theme, (lane, o, sync), hidden, layout) {
            match (&of, lane.track()) {
                (Of::Track { writes_lock: false, .. }, Some(track)) => layout.lane_mut(track).sync_off = !on,
                _ => sync_lock = Some(on),
            }
        }
        Chosen { host, sync_lock, convention }
    })
    .inner
}

/// What Hide does on the lane of items whose numbers have graphs beside it.
const HIDE_ITEMS: &str =
    "Hide lane: the graphs of its numbers stay. Numbers as, in the menu of one of them, brings it back: Items and graphs.";
/// Why a view lane has no sync lock.
const SYNC_LOCK_OFF: &str = "Only an edit track has clips a ripple could move.";

/// The header: `head` with the lane's colour or colour map and its state, Pinned (`pinned_default` while the layout
/// says nothing of it), its fold and Hide, written into `layout`.
fn header(
    ui: &mut Ui,
    theme: &Theme,
    (lane, head, track): (&LaneId, &Head<'_>, Option<&TrackMenu<'_>>),
    pinned_default: bool,
    layout: &mut LayoutOwned,
) {
    let mut header = Header::new(head.name).subtitle(head.line);
    if let Some(menu) = track {
        header = match menu.laid.kind {
            Some(LaneKind::HeatMap) => header.color_map(gradient(menu.heat_map(layout))),
            _ => match menu.colour(layout) {
                Some(c) => header.color(theme.colors.lane(c)),
                None => header,
            },
        };
    }
    if let Some(top) = head.status.top() {
        header = match state_mark(top) {
            Some(mark) => header.state(mark, head.status.tip()),
            None => header.subtitle(top.line()),
        };
    }
    let cursor = theme.colors.accent;
    header.show(ui, |ui| {
        // the graphs of its numbers are the same track: they stay
        let beside = track.filter(|menu| menu.laid.split);
        let hide = IconButton::new(LanePicture::HIDE.picture(cursor), "Hide lane").tooltip(if beside.is_some() {
            HIDE_ITEMS
        } else {
            "Hide lane: left out until it is shown again, from Hidden at the bottom of any lane's menu."
        });
        if ui.add(hide).clicked() {
            match beside {
                Some(menu) => layout.lane_mut(menu.track).numbers = LaneNumbers::GraphsOnly,
                None => lane.hide(layout),
            }
            ui.close();
        }
        let folded = lane.folded(layout);
        let fold = IconButton::new(LanePicture::FOLD.picture(cursor), FOLD_LANE_LABEL)
            .on(folded)
            .tooltip("Folded to one line: the lane is its name, its light and one value.")
            .disabled_because(layout.lanes_stay_open.then_some("Lanes do not fold: turn it on in the view settings, under Lanes."));
        if ui.add(fold).clicked() {
            lane.set_folded(layout, !folded);
        }
        let pinned = lane.pinned(layout, pinned_default);
        let pin = IconButton::new(LanePicture::PIN.picture(cursor), "Pinned")
            .on(pinned)
            .tooltip("Pinned: the lane stands above the scrolling lanes and stays while they scroll.");
        if ui.add(pin).clicked() {
            lane.set_pinned(layout, !pinned);
        }
    });
}

/// The bottom line: the `hidden` lanes to show again, `lane`'s size back to its default for `o`, and whether a ripple
/// on another edit track moves its clips, `sync`, or why it has no such lock. The lock asked for when clicked.
fn bottom(
    ui: &mut Ui,
    theme: &Theme,
    (lane, o, sync): (&LaneId, Orientation, Result<bool, &'static str>),
    hidden: &[Hidden],
    layout: &mut LayoutOwned,
) -> Option<bool> {
    let cursor = theme.colors.accent;
    let mut asked = None;
    footer(
        ui,
        |ui| {
            super::unhide::show(ui, LanePicture::SHOW.picture(cursor), hidden, layout);
            let sized = lane.size_px(layout, o).is_some();
            let reset = LinkButton::new("Reset size")
                .picture(LanePicture::SIZE.picture(cursor))
                .tooltip("The lane's size back to its default.")
                .disabled_because((!sized).then_some("The lane has its default size: a drag on its edge sizes it."));
            if ui.add(reset).clicked() {
                lane.set_size_px(layout, o, None, true);
            }
        },
        |ui| {
            let lock = LinkButton::new("Sync lock")
                .picture(LanePicture::LOCK.picture(cursor))
                .on(sync == Ok(true))
                .tooltip(
                    "A ripple delete on another edit track moves this lane's clips too, so picture and sound stay in \
                     sync. Off keeps them in place: a music bed under the cuts.",
                )
                .disabled_because(sync.err());
            if ui.add(lock).clicked() {
                asked = sync.ok().map(|on| !on);
            }
        },
    );
    asked
}

/// A track's lane in its menu.
struct TrackMenu<'a> {
    theme: &'a Theme,
    lane: &'a LaneId,
    track: LaneTrack,
    facts: Option<&'a TrackFacts>,
    laid: Laid,
    turns: Option<&'a Arc<LaneOrientation>>,
    offered: Option<&'a [OrientationPart]>,
}

impl TrackMenu<'_> {
    /// Look, Orientation with the host's entries `of_turns`, Numbers and the line of what a lane of this kind can never use.
    /// Gives the convention asked for, and the id of the entry chosen.
    fn show(&self, ui: &mut Ui, of_turns: &[&LaneAction], layout: &mut LayoutOwned) -> (Option<ConventionAsked>, Option<String>) {
        let never = |setting: &Setting| self.laid.kind.and_then(|kind| setting.why_never(kind));
        let shown = |settings: &[Setting]| -> Vec<Setting> { settings.iter().copied().filter(|s| never(s).is_none()).collect() };
        let asked = self.look(ui, &shown(&Setting::LOOK), layout);
        let (convention, chosen) = self.orientation(ui, of_turns);
        let asked = convention.or(asked);
        self.numbers(ui, &shown(&Setting::NUMBERS), layout);
        let Some(kind) = self.laid.kind else { return (asked, chosen) };
        let mut line = NotFor::new(format!("Not for {}:", kind.name()));
        for setting in Setting::LOOK.iter().chain(&Setting::NUMBERS) {
            if let Some(why) = never(setting) {
                line = line.item(setting.name(), why);
            }
        }
        line.show(ui);
        (asked, chosen)
    }

    /// What the track holds, as an analysis takes it.
    fn holds(&self) -> Holds {
        // a graph of the items' numbers has the shape of a series, its track holds events (TRK-9)
        if self.laid.kind == Some(LaneKind::Graph) {
            return Holds::Input(LaneInput::Events);
        }
        match self.facts.map(|f| f.kind) {
            Some(TrackShape::Series { .. }) => Holds::Input(LaneInput::Samples),
            Some(TrackShape::Events { .. }) => Holds::Input(LaneInput::Events),
            Some(TrackShape::Grid { .. }) | None => Holds::Other,
        }
    }

    /// Why `setting` cannot be changed on the lane now; None where it can.
    fn off(&self, setting: Setting, layout: &LayoutOwned) -> Option<&'static str> {
        if self.facts.is_none() {
            return Some("The track is not in the catalogue.");
        }
        let Some(kind) = self.laid.kind else {
            return Some(NOT_LAID_OUT);
        };
        let form = self.form_drawn(layout);
        setting
            .why_never(kind)
            // an orientation turns smoothly at the cursor where the readout is interpolated
            .or_else(|| setting.off_as_icons(form).filter(|_| !(setting == Setting::Readout && self.is_orientation())))
            .or_else(|| self.off_by_state(setting, layout))
    }

    /// The form the lane draws in: the one `layout` holds, or its kind's where no icon fits its values.
    fn form_drawn(&self, layout: &LayoutOwned) -> LaneForm {
        let kept = layout.lane(self.track).map_or(LaneForm::Auto, |d| d.form);
        if self.laid.no_icon { LaneForm::Auto } else { kept }
    }

    /// Why the lane as laid out rules `setting` out.
    fn off_by_state(&self, setting: Setting, layout: &LayoutOwned) -> Option<&'static str> {
        let laid = &self.laid;
        match setting {
            Setting::ShownAs => self.numbers_off(layout),
            // its button makes an orientation of plain numbers
            Setting::DrawAs if laid.no_icon && self.may_be_orientation() => None,
            Setting::DrawAs | Setting::IconRows if laid.no_icon => Some(NO_ICON_WHY),
            Setting::IconRows if laid.thick.is_none() => Some(NOT_LAID_OUT),
            Setting::IconRows => laid
                .icons
                .is_none()
                .then_some("Only a lane drawn as icons and data has rows: choose Both in Draw as."),
            Setting::Fold => look::fold_off(laid.rows, self.lane.fold(layout)),
            Setting::ItemTime if laid.packets => Some("Packet rows run in decode order while time runs down."),
            Setting::ItemTime => match laid.moves {
                Some(true) => None,
                Some(false) => Some("Its items show at their start: their decoder gives no other time."),
                None => Some(NOT_LAID_OUT),
            },
            Setting::ValueRange => (self.element() == Some(Element::Bool)).then_some("Bits are 0 or 1: there is no range to follow."),
            Setting::Channels if self.lines() < 2 => Some("One value per sample: nothing to overlay or split."),
            Setting::Channels => laid.shared.then_some("Tracks overlaid on this lane share its scale: its channels draw overlaid."),
            Setting::Levels => match laid.decibels {
                Some(true) => None,
                Some(false) => Some("The lane draws counts or values below zero on a linear scale, not decibels."),
                None => Some(NOT_LAID_OUT),
            },
            Setting::SyncLock
            | Setting::DrawAs
            | Setting::Digits
            | Setting::DigitsFrom
            | Setting::NumberWidth
            | Setting::Readout
            | Setting::Colour
            | Setting::FixedAxis => None,
        }
    }

    /// Why the items' numbers cannot draw as graphs, or no other way.
    fn numbers_off(&self, layout: &LayoutOwned) -> Option<&'static str> {
        match self.laid.numbers {
            None => Some(NOT_LAID_OUT),
            Some((HeldNumbers { shape: NumberShape::None, .. }, _)) => Some("Its items hold no numbers to draw as graphs."),
            Some(_) if self.laid.packets => Some("Packet rows show each item whole."),
            Some(_) if layout.overlay_of(self.track).is_some_and(|o| !o.layers.is_empty()) => {
                Some("Tracks are drawn over this lane: take them out for a graph of each number.")
            }
            Some(_) => None,
        }
    }

    fn element(&self) -> Option<Element> {
        self.facts?.values.as_ref()?.element.element()
    }

    /// The lines a sample of the track draws: its channels, two each where a value has two parts.
    fn lines(&self) -> usize {
        let parts = self.element().map_or(1, |e| if e.parts() == 2 { 2 } else { 1 });
        match self.facts.map(|f| f.kind) {
            Some(TrackShape::Series { channels }) => usize::from(channels) * parts,
            _ => 0,
        }
    }

    /// The colour the lane draws in: chosen in `layout`, else as the view gave it.
    fn colour(&self, layout: &LayoutOwned) -> Option<LaneColour> {
        layout.lane(self.track).and_then(|d| d.colour).or(self.laid.colour)
    }

    /// The colour the lane takes without a choice: its producer's, else its name's.
    fn colour_default(&self) -> Option<LaneColour> {
        let facts = self.facts?;
        let name = facts.path.last().map_or("", String::as_str);
        Some(LaneColour::of_hint(
            facts.hints.colour.unwrap_or_else(|| ColourHint::named(ColourFamily::Neutral, name)),
        ))
    }

    /// The colour map a heat-map lane draws in: chosen in `layout`, else the theme's.
    fn heat_map(&self, layout: &LayoutOwned) -> ColourMap {
        layout.lane(self.track).and_then(|d| d.heat_map).unwrap_or(self.theme.colors.heat_map)
    }
}

/// The colours of `map`, low to high.
fn gradient(map: ColourMap) -> Gradient {
    let stops: Vec<Color32> = (0..=MAP_STOPS)
        .map(|k| {
            let [r, g, b] = map.colour(f64::from(k) / f64::from(MAP_STOPS)).unwrap_or_default();
            Color32::from_rgb(r, g, b)
        })
        .collect();
    Gradient::even(&stops)
}

/// One value of a row's choice: how it shows and what it does.
struct Choice<T> {
    value: T,
    picture: Option<LanePicture>,
    label: &'static str,
    about: String,
}

/// A choice of `value`, called `label`, with `about` on hover.
fn choice<T>(value: T, picture: Option<LanePicture>, label: &'static str, about: impl Into<String>) -> Choice<T> {
    Choice { value, picture, label, about: about.into() }
}

/// `now` out of `choices`; the one picked when it is another.
fn choose<T: PartialEq + Clone>(ui: &mut Ui, theme: &Theme, now: &T, choices: Vec<Choice<T>>) -> Option<T> {
    let mut pick = now.clone();
    let mut segments = Segmented::new(&mut pick).in_menu();
    for c in choices {
        segments = match c.picture {
            Some(picture) => segments.picture_item(c.value, picture.picture(theme.colors.accent), c.label, c.about),
            None => segments.item(c.value, c.label, c.about),
        };
    }
    segments.show(ui);
    (pick != *now).then_some(pick)
}
