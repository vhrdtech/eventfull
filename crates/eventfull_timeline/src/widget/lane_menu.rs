//! A lane's menu, opened by a secondary click on its head or a track lane's body (TL-257) or a click on its gear, the
//! same for a track's lane and a view lane (TL-202): the host's entries for the lane's track (TL-176) or the view's
//! own, then the lane's settings of the layout. Every lane has Pinned (TRK-20), its fold to one line (TL-313), Hide, its rows' fold and Reset size; a
//! track's lane has its own settings among them.
//!
//! A host's entry is a command of the host on the track: a choice closes the menu and the widget reports it. An entry
//! that does nothing now shows disabled, saying why. An entry may sit in submenus the host names, such as Analyse,
//! and a choice among others shows ticked where it holds (TL-226).
//!
//! Where an events lane draws an item alone (TL-142): where it shows, a packet at its presentation time, or at its
//! start, the packets in decode order. A lane whose items show at their start has the choice disabled, saying why.
//!
//! How many significant digits any lane writes its values with (TL-45): one fewer, one more, or back to the default;
//! and where a series lane counts them, at its range's larger bound or over its span.
//!
//! How a series lane ranges its value axis (TL-308): fixed, or by the values the window shows, to their min and max or to
//! round values; and whether zero stays in the middle.
//!
//! What a series lane writes at the cursor between two samples (TRK-2): the last sample held, the line between them,
//! or both.
//!
//! How a series lane of more than one value per sample draws them (TL-292): overlaid on one scale, a lane each, or as
//! their count picks; a sound track's channels among them. Any other lane has the choice disabled, saying why.
//!
//! How wide a series lane writes its numbers (TL-157): as each value needs, or fixed by its range's bound, padded with
//! figure spaces or zeros.
//!
//! How the lane draws its track (TL-162): as its kind draws it, as icons of its value at regular times, or as both in
//! two rows (TL-186), for a series or a state track; any other has the choice disabled, saying why. A lane drawn as
//! both sets each row's size; any other lane has the sizes disabled, saying why.
//!
//! The lane's colour (TL-161): a palette entry or a colour of its own over the hue the view picked, and back to it. A
//! heat-map lane has its colour map instead (TL-258): the theme's, or one of the others, and back to the theme's; one
//! in decibels has the levels its colours cover too (TL-294), any other has them disabled, saying why.
//!
//! How many rows of overlapping items an events lane shows before the rest fold into its last row, and whether the
//! fold is open (TL-199); a lane whose items do not overlap has the choice disabled, saying why.
//!
//! An edit track's sync lock (TL-165): whether a ripple on another edit track moves its clips too. With a clip writer
//! set (TL-192) the menu reports the change instead of writing the layout: the host keeps the lock where it keeps the
//! clips.

use egui::{Button, Checkbox, Color32, DragValue, Sense, Stroke, StrokeKind, Ui, vec2};
use eventfull_store::LaneTrack;
use eventfull_store::{TrackFacts, TrackShape};
use eventfull_view::colour::{HUES, LaneColour, PALETTE};
use eventfull_view::events::{ItemTime, ROWS_MAX};
use eventfull_view::heatmap::{AxisDirection, ColourMap, LEVEL_SPANS, LevelsShown};
use eventfull_view::icons::LaneForm;
use eventfull_view::series::{AutoRange, Channels, CursorReadout, Digits, DigitsFrom, NumberWidth, Padding};
use eventfull_view::{LaneDef, LayoutOwned, Orientation};

use super::applies::{LaneKind, Setting};
use super::heads::LaneAction;
use super::lane_id::LaneId;
use crate::theme::Theme;

/// The choice that folds a lane to one line (TL-313).
pub const FOLD_LANE_LABEL: &str = "Folded to one line";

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
    /// Points across the lanes' area shows, as last laid out: the icon and data rows' size cap follows it (TL-135).
    pub view_px: f32,
    /// Whether it shares its lane and value range with tracks overlaid on it (TRK-18): its channels draw overlaid.
    pub shared: bool,
    /// Whether a heat-map lane draws its levels in decibels; None before its first layout or for any other lane.
    pub decibels: Option<bool>,
    /// The levels a heat-map lane shows where its own settings leave it to the view (TL-294).
    pub levels_default: LevelsShown,
}

/// Why `setting` cannot be changed on the lane of `track`, of `facts`, as `laid`; None where it can.
fn why_off(setting: Setting, track: LaneTrack, (facts, laid): (Option<&TrackFacts>, &Laid), layout: &LayoutOwned) -> Option<&'static str> {
    if facts.is_none() {
        return Some("The track is not in the catalogue.");
    }
    let Some(kind) = laid.kind else {
        return Some("Not laid out yet: shown once the lane is drawn.");
    };
    setting.why_not(kind, layout.lane(track).map_or(LaneForm::Auto, |d| d.form))
}

/// What a lane's menu chose that the widget acts on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Chosen {
    /// The id of the host's entry chosen.
    pub host: Option<String>,
    /// The sync lock asked for, where a clip writer takes it: on or off.
    pub sync_lock: Option<bool>,
}

/// What a lane's menu holds besides the settings every lane has: a track lane's own, or a view lane's (TL-202).
pub(super) enum Of<'a> {
    /// A track's lane: its facts, as last laid out, and whether a clip writer takes its sync lock.
    Track {
        facts: Option<&'a TrackFacts>,
        laid: Laid,
        writes_lock: bool,
    },
    /// A view lane, as measured this frame.
    View(&'a super::views::Measured),
}

/// The menu of `lane`, any lane's (TL-187, TL-202): `entries` first (the host's for a track's lane, TL-176, or the
/// view's own), then whether it stands in the pinned area (TRK-20), Hide, its rows' fold (TL-199) and its size back to
/// the default, which every lane has, with a track lane's own settings among them; its choices written into
/// `layout`. Gives the entry chosen. A track's sync lock is written into `layout` too unless a clip writer takes it
/// (`writes_lock`): then it is reported.
pub(super) fn show(
    ui: &mut Ui,
    theme: &Theme,
    (lane, of, entries): (&LaneId, Of<'_>, &[LaneAction]),
    hidden: &[(LaneId, String)],
    o: Orientation,
    layout: &mut LayoutOwned,
) -> Chosen {
    let picked = host_entries(ui, entries);
    let (pinned_default, rows) = match &of {
        Of::Track { laid, .. } => (false, laid.rows),
        Of::View(m) => (m.pinned, m.rows.0 > 0),
    };
    place(ui, lane, pinned_default, layout);
    super::unhide::show(ui, hidden, layout);
    ui.separator();
    let mut sync = None;
    let mut fold_off = None;
    if let (Of::Track { facts, laid, writes_lock }, Some(track)) = (&of, lane.track()) {
        let off = |setting, layout: &LayoutOwned| why_off(setting, track, (*facts, laid), layout);
        match sync_lock(ui, track, off(Setting::SyncLock, layout), layout) {
            Some(on) if *writes_lock => sync = Some(on),
            Some(on) => layout.lane_mut(track).sync_off = !on,
            None => {}
        }
        ui.separator();
        form(ui, track, off(Setting::DrawAs, layout), layout);
        self::rows(ui, theme, (track, off(Setting::IconRows, layout)), *laid, layout);
        ui.separator();
        fold_off = off(Setting::Fold, layout);
    }
    fold(ui, lane, (rows, fold_off), layout);
    size(ui, lane, o, layout);
    if let (Of::Track { facts, laid, .. }, Some(track)) = (&of, lane.track()) {
        ui.separator();
        track_settings(ui, theme, (track, *facts, *laid), layout);
    }
    Chosen { host: picked, sync_lock: sync }
}

/// Whether `lane` stands in the pinned area (TRK-20), `pinned_default` while the layout says nothing of it, its fold (TL-313), and Hide,
/// which leaves it out until it is shown again ([super::unhide]); written into `layout`.
fn place(ui: &mut Ui, lane: &LaneId, pinned_default: bool, layout: &mut LayoutOwned) {
    let pinned = lane.pinned(layout, pinned_default);
    let mut pin = pinned;
    ui.checkbox(&mut pin, "Pinned")
        .on_hover_text("The lane stands above the scrolling lanes and stays while they scroll.");
    if pin != pinned {
        lane.set_pinned(layout, pin);
    }
    let folded = lane.folded(layout);
    let mut fold = folded;
    ui.add_enabled(!layout.lanes_stay_open, Checkbox::new(&mut fold, FOLD_LANE_LABEL))
        .on_hover_text("The lane is one line: its name, its light and one value.")
        .on_disabled_hover_text("Lanes do not fold: turn it on in the view settings, under Lanes.");
    if fold != folded {
        lane.set_folded(layout, fold);
    }
    if ui
        .button("Hide lane")
        .on_hover_text("Leaves the lane out until it is shown again, with Show hidden lane in any lane's menu.")
        .clicked()
    {
        lane.hide(layout);
        ui.close();
    }
}

/// `lane`'s size back to its default, disabled until a person sized it: a drag on its edge sets it again.
fn size(ui: &mut Ui, lane: &LaneId, o: Orientation, layout: &mut LayoutOwned) {
    ui.separator();
    let reset = ui
        // spirit-level: allow(ui-destructive-unconfirmed) it drops one lane's size, set again with one drag
        .add_enabled(lane.size_px(layout, o).is_some(), Button::new("Reset size"))
        .on_hover_text("The lane's size back to its default.")
        .on_disabled_hover_text("The lane has its default size: a drag on its edge sizes it.");
    if reset.clicked() {
        lane.set_size_px(layout, o, None, true);
    }
}

/// A track lane's own settings: where its items are drawn, its digits, number width, readout and colour.
fn track_settings(ui: &mut Ui, theme: &Theme, (track, facts, laid): (LaneTrack, Option<&TrackFacts>, Laid), layout: &mut LayoutOwned) {
    let off = |setting, layout: &LayoutOwned| why_off(setting, track, (facts, &laid), layout);
    let why = off(Setting::ItemTime, layout).or(match laid.moves {
        _ if laid.packets => Some("Packet rows run in decode order while time runs down."),
        Some(true) => None,
        Some(false) => Some("Its items show at their start: their decoder gives no other time."),
        None => Some("Not laid out yet: shown once the lane is drawn."),
    });
    let time = layout.lane(track).map_or(ItemTime::Shown, |d| d.time);
    ui.label("Items drawn at");
    let mut chosen = time;
    ui.add_enabled_ui(why.is_none(), |ui| {
        ui.radio_value(&mut chosen, ItemTime::Shown, "presentation time")
            .on_hover_text("Where each item shows: a packet at its frame's presentation time, its keyframe's key on it.");
        ui.radio_value(&mut chosen, ItemTime::Start, "decode order")
            .on_hover_text("At each item's start: packets at their decode time, in the order they decode.");
    })
    .response
    .on_disabled_hover_text(why.unwrap_or_default());
    if chosen != time {
        layout.lane_mut(track).time = chosen;
        ui.close();
    }
    ui.separator();
    value_range(ui, (track, facts), off(Setting::ValueRange, layout), layout);
    ui.separator();
    digits(ui, track, off(Setting::Digits, layout), layout);
    digits_from(ui, track, off(Setting::DigitsFrom, layout), layout);
    width(ui, track, off(Setting::NumberWidth, layout), layout);
    ui.separator();
    readout(ui, track, off(Setting::Readout, layout), layout);
    channels(ui, (track, facts, laid.shared), off(Setting::Channels, layout), layout);
    ui.separator();
    let colour_off = off(Setting::Colour, layout);
    ui.add_enabled_ui(colour_off.is_none(), |ui| {
        if laid.kind == Some(LaneKind::HeatMap) {
            heat_map(ui, theme, track, layout);
        } else {
            colour(ui, theme, (track, facts, laid.colour), layout);
        }
    })
    .response
    .on_disabled_hover_text(colour_off.unwrap_or_default());
    levels(ui, track, (laid.decibels, laid.levels_default), off(Setting::Levels, layout), layout);
    fixed_axis(ui, track, off(Setting::FixedAxis, layout), layout);
}

/// How many rows of overlapping items `lane` shows before the rest fold, and whether the fold is open (TL-199),
/// written into `layout`; disabled where it is `off`, saying why, and for a lane not drawn in `rows`.
fn fold(ui: &mut Ui, lane: &LaneId, (rows, off): (bool, Option<&'static str>), layout: &mut LayoutOwned) {
    let (max, open) = lane.fold(layout);
    let why = off.or((!rows && !open).then_some("Its items do not overlap: the lane draws them in one row."));
    ui.add_enabled_ui(why.is_none(), |ui| {
        ui.horizontal(|ui| {
            let label = ui.label("Rows before folding");
            let mut n = max;
            ui.add(DragValue::new(&mut n).range(1..=ROWS_MAX))
                .labelled_by(label.id)
                .on_hover_text("The rows past this many fold into the last one, which names what it holds.");
            if n != max {
                lane.set_rows_max(layout, n);
            }
        });
        let mut all = open;
        ui.checkbox(&mut all, "Show all rows")
            .on_hover_text("Every row shows, none folded: the lane grows to them.");
        if all != open {
            lane.set_rows_open(layout, all);
        }
    })
    .response
    .on_disabled_hover_text(why.unwrap_or_default());
}

/// The host's entries, a separator after them; the id of the one chosen, which closes the menu.
fn host_entries(ui: &mut Ui, host: &[LaneAction]) -> Option<String> {
    let all: Vec<&LaneAction> = host.iter().collect();
    let chosen = entries(ui, &all, 0);
    if !host.is_empty() {
        ui.separator();
    }
    chosen
}

/// `host`'s entries at submenu depth `depth` (TL-226): an entry deeper in shows in the submenu its name at `depth`
/// opens, where the first entry of that submenu stands; the id of the one chosen.
pub(super) fn entries(ui: &mut Ui, host: &[&LaneAction], depth: usize) -> Option<String> {
    let mut chosen = None;
    let mut shown: Vec<&str> = Vec::new();
    for entry in host {
        match entry.menu.get(depth) {
            None => chosen = entry_button(ui, entry).or(chosen),
            Some(name) if !shown.contains(&name.as_str()) => {
                shown.push(name);
                let inner: Vec<&LaneAction> = host.iter().copied().filter(|e| e.menu.get(depth) == Some(name)).collect();
                let picked = ui.menu_button(name.as_str(), |ui| entries(ui, &inner, depth + 1)).inner.flatten();
                chosen = picked.or(chosen);
            }
            Some(_) => {}
        }
    }
    chosen
}

/// One host entry: a button, ticked where it is a choice that holds; its id when clicked, which closes the menu.
fn entry_button(ui: &mut Ui, entry: &LaneAction) -> Option<String> {
    let button = match entry.checked {
        Some(on) => Button::selectable(on, entry.label.as_str()),
        None => Button::new(entry.label.as_str()),
    };
    let resp = ui.add_enabled(entry.off.is_none(), button);
    let resp = match &entry.off {
        Some(why) => resp.on_disabled_hover_text(format!("{why}\n{}", entry.hover)),
        None => resp.on_hover_text(entry.hover.as_str()),
    };
    resp.clicked().then(|| {
        ui.close();
        entry.id.clone()
    })
}

/// Whether a ripple on another edit track moves `track`'s clips (TL-165), as `layout` holds it; the lock asked for
/// when it changed. Disabled where it is `off`, saying why.
fn sync_lock(ui: &mut Ui, track: LaneTrack, off: Option<&'static str>, layout: &LayoutOwned) -> Option<bool> {
    let now = layout.lane(track).is_none_or(LaneDef::sync_locked);
    let mut on = now;
    ui.add_enabled(off.is_none(), Checkbox::new(&mut on, "Sync lock"))
        .on_hover_text(
            "A ripple delete on another edit track moves this lane's clips too, so picture and sound stay in sync. Off \
             keeps them in place: a music bed under the cuts.",
        )
        .on_disabled_hover_text(off.unwrap_or_default());
    (on != now).then_some(on)
}

/// How `track`'s lane draws its track (TL-162, TL-203), written into `layout`: as its kind draws it, or as icons;
/// disabled where it is `off`, saying why; the menu closes on a change, as the lane changes under it.
fn form(ui: &mut Ui, track: LaneTrack, off: Option<&'static str>, layout: &mut LayoutOwned) {
    let now = layout.lane(track).map_or(LaneForm::Auto, |d| d.form);
    let mut chosen = now;
    ui.label("Draw as");
    ui.add_enabled_ui(off.is_none(), |ui| {
        ui.radio_value(&mut chosen, LaneForm::Auto, LaneForm::Auto.name())
            .on_hover_text("Lines and envelopes for a series, bands for states. The default.");
        ui.radio_value(&mut chosen, LaneForm::Icons, LaneForm::Icons.name()).on_hover_text(
            "Small icons of the value at regular times, like a video's thumbnails: an angle as a needle, x and y as a \
             dot in a box, a state as its colour. Events take an icon at each item, with room beside it for a text. \
             The icon nearest the cursor shows the value there.",
        );
        ui.radio_value(&mut chosen, LaneForm::IconsAndData, LaneForm::IconsAndData.name()).on_hover_text(
            "Both in one lane: a row of icons, and under it the lines, bands or events as its kind draws them, on one \
             time axis with one cursor.",
        );
    })
    .response
    .on_disabled_hover_text(off.unwrap_or_default());
    if chosen != now {
        layout.lane_mut(track).form = chosen;
        ui.close();
    }
}

/// The sizes of the icon row and the data row of `track`'s lane (TL-186), as `laid` last drew it, written into
/// `layout`: the icon row's own setting and the lane's size, their sum. Disabled, saying why, for a lane drawn
/// otherwise, with the sizes it would take drawn as both, and where they are `off`. Each row is at most [super::heads::lane_across_max_px] of
/// `laid`'s view, as the lane's own drag is (TL-135).
fn rows(ui: &mut Ui, theme: &Theme, (track, off): (LaneTrack, Option<&'static str>), laid: Laid, layout: &mut LayoutOwned) {
    let Some(thick) = laid.thick else { return };
    let o = laid.orientation;
    let def = layout.lane(track);
    let (rows, why) = if let Some(icons) = laid.icons {
        ((icons, thick - icons), None)
    } else {
        // drawn as both, a lane of its default size adds the icon row, one of a set size splits it
        let icons = def.and_then(|d| d.icons_px).map_or(theme.sizes.lane_medium_px, f32::from);
        let set = def.and_then(|d| d.size_px(o)).is_some();
        let data = if set { (thick - icons).max(super::PAIR_DATA_MIN_PX) } else { thick };
        ((icons, data), Some("Only a lane drawn as icons and data has rows: choose it above."))
    };
    let why = off.or(why);
    let row_max_px = super::heads::lane_across_max_px(laid.view_px);
    let px = |v: f32| v.round().clamp(0.0, f32::from(row_max_px)) as u16;
    let (icons, data) = (px(rows.0), px(rows.1));
    let (mut new_icons, mut new_data) = (icons, data);
    let data_min = super::PAIR_DATA_MIN_PX as u16;
    let icon_range = eventfull_view::icons::ICON_MIN_PX as u16..=row_max_px;
    ui.add_enabled_ui(why.is_none(), |ui| {
        ui.horizontal(|ui| {
            ui.label("Icon row");
            ui.add(DragValue::new(&mut new_icons).range(icon_range).suffix(" pt"))
                .on_hover_text("The icon row's size across the lane; the data row keeps its own.");
        });
        ui.horizontal(|ui| {
            ui.label("Data row");
            ui.add(DragValue::new(&mut new_data).range(data_min..=row_max_px).suffix(" pt"))
                .on_hover_text("The data row's size across the lane; the icon row keeps its own.");
        });
    })
    .response
    .on_disabled_hover_text(why.unwrap_or_default());
    if why.is_none() && (new_icons, new_data) != (icons, data) {
        let lane = layout.lane_mut(track);
        lane.icons_px = Some(new_icons);
        lane.set_size_px(o, Some(new_icons.saturating_add(new_data)));
    }
}

/// The side of a palette entry's swatch in the menu, and the lanes' background around its colour, in points.
const SWATCH_PX: f32 = 14.0;
const SWATCH_INSET_PX: f32 = 3.0;

/// Swatches per row of the menu's palette: the general hues in two rows, the fault hues in a third.
const SWATCHES_PER_ROW: u8 = HUES / 2;

/// The length of a colour map's strip in the menu, the gap before its name, in points, and the colours it shows.
const MAP_STRIP_PX: f32 = 72.0;
const MAP_GAP_PX: f32 = 6.0;
const MAP_STRIP_STEPS: u16 = 24;

/// The colour of `track`'s lane (TL-161), now `now` as the view gave it, written into `layout`: a palette entry, a
/// colour of its own, or back to what the view picks; the menu stays open.
fn colour(ui: &mut Ui, theme: &Theme, (track, facts, now): (LaneTrack, Option<&TrackFacts>, Option<LaneColour>), layout: &mut LayoutOwned) {
    let hint = facts.and_then(|f| f.hints.colour);
    let chosen = layout.lane(track).and_then(|d| d.colour);
    let now = chosen.or(now);
    let from = match (chosen, hint.and_then(|h| h.hue)) {
        (Some(_), _) => "Lane colour, chosen here".to_owned(),
        (None, Some(_)) => "Lane colour, from the producer".to_owned(),
        (None, None) => "Lane colour, picked by name".to_owned(),
    };
    let label = match now {
        Some(c) => format!("{from}: {}", c.name()),
        None => from,
    };
    ui.label(label).on_hover_text(
        "Each lane takes a hue of its own, picked by its name so it stays the same from run to run; lanes shown together \
         take different hues while the palette has free ones. Channels named x, y, z take red, green and blue. A choice \
         here wins over the pick and the producer's hint.",
    );
    let mut picked = None;
    egui::Grid::new(("eventfull-lane-colours", track)).spacing(vec2(2.0, 2.0)).show(ui, |ui| {
        for index in 0..PALETTE {
            let c = LaneColour::palette(index);
            if swatch(ui, theme.colors.lane(c), (&c.name(), now == Some(c)), theme).clicked() {
                picked = Some(Some(c));
            }
            if index + 1 == HUES || (index < HUES && (index + 1) % SWATCHES_PER_ROW == 0) {
                ui.end_row();
            }
        }
        ui.end_row();
    });
    ui.horizontal(|ui| {
        let [r, g, b] = now.and_then(LaneColour::custom_rgb).unwrap_or_else(|| {
            let c = now.map_or(theme.colors.ink2, |c| theme.colors.lane(c));
            [c.r(), c.g(), c.b()]
        });
        let mut rgb = [r, g, b];
        let resp = egui::color_picker::color_edit_button_srgb(ui, &mut rgb);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ColorButton, true, "own colour"));
        if resp.changed() {
            picked = Some(Some(LaneColour::rgb(rgb[0], rgb[1], rgb[2])));
        }
        ui.label("own colour");
        let back = if hint.and_then(|h| h.hue).is_some() {
            "producer's hue"
        } else {
            "hue picked by name"
        };
        let reset = ui
            // spirit-level: allow(ui-destructive-unconfirmed) it drops one colour choice, picked again with one click
            .add_enabled(chosen.is_some(), Button::new("reset"))
            .on_hover_text(format!("Back to the {back}"))
            .on_disabled_hover_text(format!("The lane takes the {back}: a swatch or an own colour enables it."));
        if reset.clicked() {
            picked = Some(None);
        }
    });
    if let Some(c) = picked {
        layout.lane_mut(track).colour = c;
    }
}

/// The colour map of `track`'s heat-map lane (TL-258), written into `layout`: the theme's, or one chosen here, and back
/// to the theme's. A heat-map lane draws its levels in it, never in a lane colour.
fn heat_map(ui: &mut Ui, theme: &Theme, track: LaneTrack, layout: &mut LayoutOwned) {
    let chosen = layout.lane(track).and_then(|d| d.heat_map);
    let own = theme.colors.heat_map;
    let now = chosen.unwrap_or(own);
    let from = if chosen.is_some() { "chosen here" } else { "the theme's" };
    ui.label(format!("Colour map, {from}: {}", now.name())).on_hover_text(
        "The colours the lane draws its levels with, low to high. The theme's map starts near its background, so a \
         quiet stretch reads as background. A choice here is kept with the lane's settings.",
    );
    let mut picked = None;
    for map in ColourMap::ALL {
        let name = if map == own {
            format!("{} (theme's)", map.name())
        } else {
            map.name().to_owned()
        };
        if map_row(ui, theme, map, (&name, map == now)).clicked() && map != now {
            picked = Some(Some(map));
        }
    }
    let reset = ui
        // spirit-level: allow(ui-destructive-unconfirmed) it drops one colour map choice, picked again with one click
        .add_enabled(chosen.is_some(), Button::new("reset"))
        .on_hover_text(format!("Back to the theme's map, {}", own.name()))
        .on_disabled_hover_text("The lane takes the theme's map: a choice above enables it.");
    if reset.clicked() {
        picked = Some(None);
    }
    if let Some(m) = picked {
        layout.lane_mut(track).heat_map = m;
    }
}

/// Which way the fixed axis of `track`'s heat-map lane runs (TL-270), written into `layout`: rising, or falling with
/// its low end on top.
fn fixed_axis(ui: &mut Ui, track: LaneTrack, off: Option<&'static str>, layout: &mut LayoutOwned) {
    let was = layout.lane(track).map_or(AxisDirection::Rising, |d| d.fixed_axis);
    let mut on_top = was == AxisDirection::Falling;
    ui.add_enabled(off.is_none(), Checkbox::new(&mut on_top, "Low end on top"))
        .on_hover_text(
            "Draws the fixed axis falling: its low end at the top, or at the right while time runs down, as a list read \
             from the top. Off, it rises, as a spectrogram's frequency. Kept with the lane's settings.",
        )
        .on_disabled_hover_text(off.unwrap_or_default());
    let now = if on_top { AxisDirection::Falling } else { AxisDirection::Rising };
    if now != was {
        layout.lane_mut(track).fixed_axis = now;
    }
}

/// A row of colour map `map`: a strip of its colours, low to high, and `name`, outlined when `current`; takes a click.
fn map_row(ui: &mut Ui, theme: &Theme, map: ColourMap, (name, current): (&str, bool)) -> egui::Response {
    // the menu's own text colour: a menu takes egui's style, not the lanes' theme
    let ink = ui.visuals().text_color();
    let galley = ui.painter().layout_no_wrap(name.to_owned(), egui::TextStyle::Button.resolve(ui.style()), ink);
    let size = vec2(MAP_STRIP_PX + MAP_GAP_PX + galley.size().x, SWATCH_PX.max(galley.size().y));
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let strip = egui::Rect::from_min_size(rect.min + vec2(0.0, (rect.height() - SWATCH_PX) / 2.0), vec2(MAP_STRIP_PX, SWATCH_PX));
    let p = ui.painter();
    let steps = f32::from(MAP_STRIP_STEPS);
    for k in 0..MAP_STRIP_STEPS {
        let (k0, k1) = (f32::from(k), f32::from(k + 1));
        let cell = egui::Rect::from_x_y_ranges(
            strip.left() + strip.width() * k0 / steps..=strip.left() + strip.width() * k1 / steps,
            strip.y_range(),
        );
        let [r, g, b] = map.colour(f64::from((k0 + 0.5) / steps)).unwrap_or_default();
        p.rect_filled(cell, 0.0, Color32::from_rgb(r, g, b));
    }
    let stroke = if current || resp.hovered() {
        Stroke::new(theme.sizes.selection_px, theme.colors.accent)
    } else {
        Stroke::new(theme.sizes.hairline_px, theme.colors.line)
    };
    p.rect_stroke(strip, theme.sizes.corner_small_px, stroke, StrokeKind::Outside);
    let text_at = egui::pos2(strip.right() + MAP_GAP_PX, rect.center().y - galley.size().y / 2.0);
    p.galley(text_at, galley, ink);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, current, name));
    resp.on_hover_text(map.about())
}

/// A swatch of `fill` on the lanes' background, as a lane draws it, that takes a click; named `name` for screen readers
/// and tooltips, outlined when `current`.
fn swatch(ui: &mut Ui, fill: Color32, (name, current): (&str, bool), theme: &Theme) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(SWATCH_PX, SWATCH_PX), Sense::click());
    let stroke = if current || resp.hovered() {
        Stroke::new(theme.sizes.selection_px, theme.colors.accent)
    } else {
        Stroke::new(theme.sizes.hairline_px, theme.colors.line)
    };
    ui.painter().rect(rect, theme.sizes.corner_px, theme.colors.bg, stroke, StrokeKind::Outside);
    ui.painter().rect_filled(rect.shrink(SWATCH_INSET_PX), theme.sizes.corner_small_px, fill);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, current, name));
    resp.on_hover_text(name)
}

/// How `track`'s series lane ranges its value axis (TL-308), written into `layout`, the menu left open; disabled, saying
/// why, for a lane without a value axis to range.
fn value_range(ui: &mut Ui, (track, facts): (LaneTrack, Option<&TrackFacts>), off: Option<&'static str>, layout: &mut LayoutOwned) {
    let bits = facts.and_then(|f| f.values.as_ref()?.element.element()) == Some(eventfull_core::Element::Bool);
    let why = off.or(bits.then_some("Bits are 0 or 1: there is no range to follow."));
    let def = layout.lane(track);
    let now = def.map_or((AutoRange::Off, false), |d| (d.auto_range, d.symmetric));
    let mut chosen = now;
    ui.label("Value range");
    ui.add_enabled_ui(why.is_none(), |ui| {
        for (auto, hint) in [
            (
                AutoRange::Off,
                "The whole track's range, or the bounds set for the lane, whatever the window shows. The default.",
            ),
            (
                AutoRange::MinMax,
                "From the lowest to the highest value in the window, as it pans, zooms and grows.",
            ),
            (AutoRange::Round, "The round range around the values in the window, as it pans, zooms and grows."),
        ] {
            ui.radio_value(&mut chosen.0, auto, auto.name()).on_hover_text(hint);
        }
        ui.checkbox(&mut chosen.1, "symmetric about zero").on_hover_text(
            "Zero stays in the middle: negative and positive values take the same scale. Off, each side takes the room it needs.",
        );
    })
    .response
    .on_disabled_hover_text(why.unwrap_or_default());
    if chosen != now {
        let d = layout.lane_mut(track);
        (d.auto_range, d.symmetric) = chosen;
    }
}

/// The significant digits of `track`'s lane (TL-45), written into `layout`; the menu stays open for the next step.
fn digits(ui: &mut Ui, track: LaneTrack, off: Option<&'static str>, layout: &mut LayoutOwned) {
    let def = layout.lane(track);
    let now = def.map_or(Digits::DEFAULT, LaneDef::digits);
    let set = def.is_some_and(|d| d.digits.is_some());
    ui.label("Value digits").on_hover_text(
        "Significant digits of the lane's values: its labels and decoded fields take this many, the value at the cursor and \
         tooltips one more. Ticks and ranges are round numbers, written exactly.",
    );
    let mut chosen = None;
    ui.add_enabled_ui(off.is_none(), |ui| {
        ui.horizontal(|ui| {
            let fewer = ui
                .add_enabled(now.fewer().is_some(), Button::new("\u{2212}"))
                .on_hover_text("One digit fewer")
                .on_disabled_hover_text(format!("{} digit is the fewest: one more enables it.", Digits::MIN));
            if fewer.clicked() {
                chosen = now.fewer().map(Some);
            }
            ui.label(format!("{}, {} at the cursor", now.get(), now.readout()));
            let more = ui
                .add_enabled(now.more().is_some(), Button::new("+"))
                .on_hover_text("One digit more")
                .on_disabled_hover_text(format!("{} digits are the most an f64 holds: one fewer enables it.", Digits::MAX));
            if more.clicked() {
                chosen = now.more().map(Some);
            }
            let reset = ui
                .add_enabled(set, Button::new("default"))
                .on_hover_text(format!("Back to {} digits, the default", Digits::DEFAULT.get()))
                .on_disabled_hover_text("The lane writes the default digits: a step with − or + enables it.");
            if reset.clicked() {
                chosen = Some(None);
            }
        });
    })
    .response
    .on_disabled_hover_text(off.unwrap_or_default());
    if let Some(d) = chosen {
        layout.lane_mut(track).set_digits(d);
    }
}

/// Where `track`'s lane counts its digits (TL-45), written into `layout`: a series lane's choice, the menu left open.
fn digits_from(ui: &mut Ui, track: LaneTrack, off: Option<&'static str>, layout: &mut LayoutOwned) {
    let now = layout.lane(track).map_or(DigitsFrom::Span, |d| d.digits_from);
    let mut chosen = now;
    ui.label("Digits counted over");
    ui.add_enabled_ui(off.is_none(), |ui| {
        ui.radio_value(&mut chosen, DigitsFrom::Span, DigitsFrom::Span.name()).on_hover_text(
            "At the range's larger bound, or over its span where that writes more decimals: on 1000.1 to 1000.3, three \
             digits write 1000.100. The default.",
        );
        ui.radio_value(&mut chosen, DigitsFrom::Bound, DigitsFrom::Bound.name())
            .on_hover_text("At the range's larger bound only: on 1000.1 to 1000.3, three digits write 1000.");
    })
    .response
    .on_disabled_hover_text(off.unwrap_or_default());
    if chosen != now {
        layout.lane_mut(track).digits_from = chosen;
    }
}

/// How wide `track`'s lane writes its numbers (TL-157), written into `layout`: a series lane's choice, the menu left
/// open.
fn width(ui: &mut Ui, track: LaneTrack, off: Option<&'static str>, layout: &mut LayoutOwned) {
    let now = layout.lane(track).map_or(NumberWidth::Natural, |d| d.width);
    let mut chosen = now;
    let spaces = NumberWidth::Fixed { padding: Padding::FigureSpace };
    let zeros = NumberWidth::Fixed { padding: Padding::Zeros };
    ui.label("Number width");
    ui.add_enabled_ui(off.is_none(), |ui| {
        ui.radio_value(&mut chosen, NumberWidth::Natural, NumberWidth::Natural.name())
            .on_hover_text("As wide as each value needs. The default.");
        ui.radio_value(&mut chosen, spaces, spaces.name()).on_hover_text(
            "As wide as the range's bound needs, with a slot for the sign, unused digits as figure spaces: digits keep \
             their place as the value changes.",
        );
        ui.radio_value(&mut chosen, zeros, zeros.name())
            .on_hover_text("As wide as the range's bound needs, with a slot for the sign, unused digits as zeros: 007.50.");
    })
    .response
    .on_disabled_hover_text(off.unwrap_or_default());
    if chosen != now {
        layout.lane_mut(track).width = chosen;
    }
}

/// What `track`'s lane writes at the cursor between two samples (TRK-2), written into `layout`: a series lane's
/// choice, the menu left open.
fn readout(ui: &mut Ui, track: LaneTrack, off: Option<&'static str>, layout: &mut LayoutOwned) {
    let now = layout.lane(track).map_or(CursorReadout::Held, |d| d.cursor_readout);
    let mut chosen = now;
    ui.label("Cursor between samples");
    ui.add_enabled_ui(off.is_none(), |ui| {
        ui.radio_value(&mut chosen, CursorReadout::Held, CursorReadout::Held.name()).on_hover_text(
            "The last sample at or before the cursor, its dot ringed where dots show and its age beside it: one value, \
             steady as the cursor crosses samples. The default.",
        );
        ui.radio_value(&mut chosen, CursorReadout::Interpolated, CursorReadout::Interpolated.name())
            .on_hover_text("The line between the two samples at the cursor; bits hold.");
        ui.radio_value(&mut chosen, CursorReadout::Neighbours, CursorReadout::Neighbours.name())
            .on_hover_text("Both samples, the one before and the one after the cursor.");
    })
    .response
    .on_disabled_hover_text(off.unwrap_or_default());
    if chosen != now {
        layout.lane_mut(track).cursor_readout = chosen;
    }
}

/// How `track`'s series lane draws its channels (TL-292), written into `layout`: overlaid, a lane each, or as their
/// count picks; disabled, saying why, for a lane of one value per sample or one `shared` with overlaid tracks.
fn channels(
    ui: &mut Ui,
    (track, facts, shared): (LaneTrack, Option<&TrackFacts>, bool),
    off: Option<&'static str>,
    layout: &mut LayoutOwned,
) {
    let parts = facts
        .and_then(|f| f.values.as_ref()?.element.element())
        .map_or(1, |e| if e.parts() == 2 { 2 } else { 1 });
    let channels = match facts.map(|f| f.kind) {
        Some(TrackShape::Series { channels }) => usize::from(channels),
        _ => 0,
    };
    let why = off.or(if channels * parts < 2 {
        Some("One value per sample: nothing to overlay or split.")
    } else if shared {
        Some("Tracks overlaid on this lane share its scale: its channels draw overlaid.")
    } else {
        None
    });
    let now = layout.lane(track).map_or(Channels::Auto, |d| d.channels);
    let mut chosen = now;
    ui.label("Channels");
    ui.add_enabled_ui(why.is_none(), |ui| {
        ui.radio_value(&mut chosen, Channels::Auto, Channels::Auto.name()).on_hover_text(
            "As the track's producer asks, else by their count: up to two overlaid, three or more a lane each; I and Q \
             a lane each. The default.",
        );
        ui.radio_value(&mut chosen, Channels::Overlay, Channels::Overlay.name())
            .on_hover_text("All channels in one lane, one over the other on one scale.");
        ui.radio_value(&mut chosen, Channels::Lanes, Channels::Lanes.name())
            .on_hover_text("One lane per channel, stacked, each on the same scale.");
    })
    .response
    .on_disabled_hover_text(why.unwrap_or_default());
    if chosen != now {
        layout.lane_mut(track).channels = chosen;
    }
}

/// Which levels `track`'s heat-map lane shows (TL-294), written into `layout`: as the view's `default`, or its own
/// choice; disabled, saying why, for a lane whose levels are not in `decibels`.
fn levels(
    ui: &mut Ui,
    track: LaneTrack,
    (decibels, default): (Option<bool>, LevelsShown),
    off: Option<&'static str>,
    layout: &mut LayoutOwned,
) {
    let why = off.or(match decibels {
        Some(true) => None,
        Some(false) => Some("The lane draws counts or values below zero on a linear scale, not decibels."),
        None => Some("Not laid out yet: shown once the lane is drawn."),
    });
    let now = layout.lane(track).and_then(LaneDef::levels);
    let mut chosen = now;
    ui.label("Levels shown");
    ui.add_enabled_ui(why.is_none(), |ui| {
        ui.radio_value(&mut chosen, None, format!("Default ({})", levels_name(default)))
            .on_hover_text("As set for every lane without a choice of its own.");
        for levels in [LevelsShown::All, LevelsShown::Quietest].into_iter().chain(LEVEL_SPANS.map(LevelsShown::Span)) {
            ui.radio_value(&mut chosen, Some(levels), levels_name(levels)).on_hover_text(match levels {
                LevelsShown::All => "The colours cover every level the data holds, from its quietest to its loudest: nothing is hidden.",
                LevelsShown::Quietest => {
                    "The colours start at the average level of the quietest area: more contrast, and anything \
                         fainter takes the lowest colour."
                }
                LevelsShown::Span(_) => {
                    "The colours cover the levels from the loudest down this far, or to the quietest area's average \
                         where that is higher; anything fainter takes the lowest colour."
                }
            });
        }
    })
    .response
    .on_disabled_hover_text(why.unwrap_or_default());
    if chosen != now {
        layout.lane_mut(track).set_levels(chosen);
    }
}

/// What the menu calls `levels`.
fn levels_name(levels: LevelsShown) -> String {
    match levels {
        LevelsShown::All => "All".to_owned(),
        LevelsShown::Quietest => "From the quietest area's average".to_owned(),
        LevelsShown::Span(span) => format!("{} dB below the top", span.get()),
    }
}
