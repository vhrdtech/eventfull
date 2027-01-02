//! The host's entries in a lane's menu (TL-176), or a view lane's own, as each asks to be drawn (TL-317): the settings
//! of the analysis that computed the lane in a group of their own, analyses as tiles, choices and stops as one control a
//! row, anything else as a plain line. Those for the orientation go to the lane menu's group of it. An entry that does
//! nothing now shows disabled, saying why.

use egui::containers::menu::SubMenu;
use egui::{Button, Id, Ui};
use eventfull_view::status::{LaneState, LaneStatus};
use ve_theme::menu::{Group, LinkButton, Row, StopSlider, Tile, Tiles};
use ve_theme::props::Segmented;

use super::LanePicture;
use crate::theme::Theme;
use crate::widget::heads::LaneAction;
use crate::widget::status::state_mark;

/// Tiles in a line.
const TILES: usize = 5;
/// Room for a stop's name beside its slider: a character's and the most, in points.
const STOP_CHARACTER_PX: f32 = 7.0;
const STOP_NAME_MAX_PX: f32 = 120.0;

/// Which part of a lane's menu an entry shows in.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LaneActionGroup {
    /// Analyse: what can be started from the lane.
    #[default]
    Analyse,
    /// The settings and commands of what computed the lane, under this title (`Spectrogram`), with the lane's state.
    Computed(String),
    /// Orientation: what the host offers for what the track's numbers mean as an orientation (TL-389), under the rows of its
    /// convention. They show on a lane without one too. It takes settings and plain lines; a tile belongs to Analyse.
    Orientation,
}

/// How an entry of a lane's menu shows. In the selection's menu every entry is a plain one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LaneActionControl {
    /// A line of text, in the submenus of [`LaneAction::menu`].
    #[default]
    Text,
    /// A tile, the picture over the label, for something that takes a lane of this input; those for another input are
    /// folded away. Entries with a [`LaneAction::menu`] are one tile of its last name, which lists them when clicked.
    Tile(LaneInput),
    /// One of the few values of a setting: entries whose [`LaneAction::menu`] ends in the same name are the segments of
    /// one row of that name, the [`LaneAction::checked`] one chosen. The menu stays open.
    Choice,
    /// One of the many ordered values of a setting: as [`Self::Choice`], the stops of one slider.
    Stops,
}

/// What an analysis takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneInput {
    /// A series track's samples.
    Samples,
    /// An events track's items.
    Events,
}

/// What a lane holds, which says the tiles it can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Holds {
    /// A track an analysis takes as this input.
    Input(LaneInput),
    /// A track no analysis takes: a grid, or one not in the catalogue.
    Other,
    /// No track: a view lane.
    View,
}

impl Holds {
    /// Whether a tile for `input` shows without unfolding.
    fn fits(self, input: LaneInput) -> bool {
        self == Self::View || self == Self::Input(input)
    }
}

/// `entries` in their groups, on a lane that `holds` this and has `status`; the id of the one chosen.
pub(super) fn groups(ui: &mut Ui, theme: &Theme, all: &[LaneAction], (holds, status): (Holds, &LaneStatus)) -> Option<String> {
    let mut chosen = None;
    let mut titles: Vec<&str> = Vec::new();
    for entry in all {
        let LaneActionGroup::Computed(title) = &entry.group else { continue };
        if titles.contains(&title.as_str()) {
            continue;
        }
        titles.push(title.as_str());
        let own: Vec<&LaneAction> = all.iter().filter(|e| e.group == entry.group).collect();
        let mut group = Group::new(title.as_str());
        if let Some(top) = status.top() {
            if let Some(mark) = state_mark(top) {
                group = group.state(mark, status.tip());
            }
            if matches!(top, LaneState::Computing { .. }) {
                group = group.note(top.line());
            }
        }
        chosen = group.show(ui, |ui| settings(ui, theme, &own)).inner.or(chosen);
    }
    let rest: Vec<&LaneAction> = all.iter().filter(|e| e.group == LaneActionGroup::Analyse).collect();
    analyse(ui, theme, &rest, holds).or(chosen)
}

/// The `own` entries of a group: a row per setting, then its commands in a line.
pub(super) fn settings(ui: &mut Ui, theme: &Theme, own: &[&LaneAction]) -> Option<String> {
    if own.is_empty() {
        return None;
    }
    let chosen = rows(ui, theme, own);
    ui.horizontal_wrapped(|ui| links(ui, theme, own)).inner.or(chosen)
}

/// The plain ones of `all`, each a button in the panel's look, those in a submenu behind one of its name; the id of the
/// one chosen, which closes the menu.
fn links(ui: &mut Ui, theme: &Theme, all: &[&LaneAction]) -> Option<String> {
    let plain: Vec<&LaneAction> = all.iter().copied().filter(|e| e.control == LaneActionControl::Text).collect();
    let mut chosen = None;
    let mut shown: Vec<&str> = Vec::new();
    for entry in &plain {
        let Some(name) = entry.menu.first() else {
            chosen = link(ui, theme, entry).or(chosen);
            continue;
        };
        if shown.contains(&name.as_str()) {
            continue;
        }
        shown.push(name);
        let inner: Vec<&LaneAction> = plain.iter().copied().filter(|e| e.menu.first() == Some(name)).collect();
        let opener = ui.add(LinkButton::new(format!("{name} ⏵")));
        let picked = SubMenu::new().show(ui, &opener, |ui| entries(ui, &inner, 1)).and_then(|shown| shown.inner);
        chosen = picked.or(chosen);
    }
    chosen
}

/// One plain entry, lit where it is a choice that holds; its id when clicked, which closes the menu.
fn link(ui: &mut Ui, theme: &Theme, entry: &LaneAction) -> Option<String> {
    let mut link = LinkButton::new(entry.label.as_str())
        .tooltip(entry.hover.as_str())
        .disabled_because(entry.off.as_deref())
        .on(entry.checked == Some(true));
    if let Some(picture) = entry.picture {
        link = link.picture(picture.picture(theme.colors.accent));
    }
    ui.add(link).clicked().then(|| {
        ui.close();
        entry.id.clone()
    })
}

/// The entries `all` that are values of a setting: one row per setting, named by the last of their submenus.
fn rows(ui: &mut Ui, theme: &Theme, all: &[&LaneAction]) -> Option<String> {
    let mut chosen = None;
    let mut done: Vec<&[String]> = Vec::new();
    let values = |c| matches!(c, LaneActionControl::Choice | LaneActionControl::Stops);
    for entry in all.iter().filter(|e| values(e.control)) {
        if done.contains(&entry.menu.as_slice()) {
            continue;
        }
        done.push(&entry.menu);
        let of: Vec<&LaneAction> = all.iter().copied().filter(|e| e.control == entry.control && e.menu == entry.menu).collect();
        let name = entry.menu.last().map_or("", String::as_str);
        let off = of.iter().all(|e| e.off.is_some()).then(|| entry.off.clone()).flatten();
        let picked = Row::new(name)
            .disabled_because(off)
            .show(ui, |ui| match entry.control {
                LaneActionControl::Stops => stops(ui, name, &of),
                _ => segments(ui, theme, &of),
            })
            .inner;
        chosen = picked.or(chosen);
    }
    chosen
}

/// The checked one of `of`, past the end while none is.
fn checked(of: &[&LaneAction]) -> usize {
    of.iter().position(|e| e.checked == Some(true)).unwrap_or(of.len())
}

/// `of` as segments; the id of the one picked.
fn segments(ui: &mut Ui, theme: &Theme, of: &[&LaneAction]) -> Option<String> {
    let now = checked(of);
    let mut pick = now;
    let mut segments = Segmented::new(&mut pick).in_menu();
    for (i, e) in of.iter().enumerate() {
        segments = match e.picture {
            Some(picture) if e.off.is_none() => {
                let about = format!("{}: {}", e.label, e.hover);
                segments.picture_item(i, picture.picture(theme.colors.accent), "", about)
            }
            _ => segments.item_if(i, e.label.as_str(), e.hover.as_str(), e.off.as_deref()),
        };
    }
    segments.show(ui);
    if pick == now { None } else { of.get(pick).map(|e| e.id.clone()) }
}

/// `of` as the stops of a slider called `name`; the id of the one it is let go at, so a drag starts nothing on its
/// way. One that is off says why while the slider is on it.
fn stops(ui: &mut Ui, name: &str, of: &[&LaneAction]) -> Option<String> {
    let now = checked(of);
    let held_id = ui.scope_id().with(("eventfull-lane-stops", name));
    let mut pick = ui.data(|d| d.get_temp::<usize>(held_id)).unwrap_or(now);
    let shown = of.get(pick);
    let longest = of.iter().map(|e| e.label.chars().count()).max().unwrap_or_default();
    let slider = StopSlider::new(name, &mut pick, of.iter().map(|e| e.label.clone()))
        .value_text(shown.map_or("", |e| e.label.as_str()))
        .value_width((longest as f32 * STOP_CHARACTER_PX).min(STOP_NAME_MAX_PX))
        .stops_off(of.iter().map(|e| e.off.clone()))
        .tooltip(shown.map_or("", |e| e.off.as_deref().unwrap_or(&e.hover)));
    let resp = ui.add(slider);
    if resp.is_pointer_button_down_on() {
        ui.data_mut(|d| d.insert_temp(held_id, pick));
        return None;
    }
    ui.data_mut(|d| d.remove::<usize>(held_id));
    let picked = of.get(pick).filter(|e| pick != now && e.off.is_none())?;
    Some(picked.id.clone())
}

/// What can be started from a lane that `holds` this: tiles, those for another input behind a switch, then settings and
/// plain lines. A view lane has its own entries without a title.
fn analyse(ui: &mut Ui, theme: &Theme, all: &[&LaneAction], holds: Holds) -> Option<String> {
    if all.is_empty() {
        return None;
    }
    let tiles = tiles_of(all);
    let (own, other): (Vec<&TileOf<'_>>, Vec<&TileOf<'_>>) = tiles.iter().partition(|t| holds.fits(t.input));
    let more_id = ui.scope_id().with("eventfull-lane-analyse-more");
    let was_open = ui.data(|d| d.get_temp::<bool>(more_id)).unwrap_or(false);
    let mut open = was_open;
    let mut group = Group::new(if holds == Holds::View { "" } else { "Analyse" });
    if !other.is_empty() {
        group = group.more(more_name(&other), &mut open);
    }
    let chosen = group
        .show(ui, |ui| {
            let mut chosen = tile_grid(ui, theme, &own, "own");
            if was_open {
                chosen = tile_grid(ui, theme, &other, "other").or(chosen);
            }
            chosen = rows(ui, theme, all).or(chosen);
            links(ui, theme, all).or(chosen)
        })
        .inner;
    if open != was_open {
        ui.data_mut(|d| d.insert_temp(more_id, open));
    }
    chosen
}

/// What the switch that shows the tiles `other` calls them.
fn more_name(other: &[&TileOf<'_>]) -> &'static str {
    let events = other.iter().any(|t| t.input == LaneInput::Events);
    let samples = other.iter().any(|t| t.input == LaneInput::Samples);
    match (events, samples) {
        (true, true) => "for samples and events",
        (true, false) => "for events",
        _ => "for samples",
    }
}

/// A tile: an entry of its own, or a list of them under one name.
struct TileOf<'a> {
    name: &'a str,
    input: LaneInput,
    of: Vec<&'a LaneAction>,
}

fn tiles_of<'a>(all: &[&'a LaneAction]) -> Vec<TileOf<'a>> {
    let mut tiles: Vec<TileOf<'a>> = Vec::new();
    for entry in all {
        let LaneActionControl::Tile(input) = entry.control else { continue };
        let list = entry.menu.last();
        let same = |t: &&mut TileOf<'a>| t.input == input && t.of.first().is_some_and(|e| e.menu == entry.menu);
        if list.is_some()
            && let Some(tile) = tiles.iter_mut().find(same)
        {
            tile.of.push(entry);
        } else {
            tiles.push(TileOf { name: list.unwrap_or(&entry.label), input, of: vec![entry] });
        }
    }
    tiles
}

/// `tiles` in lines, and under them the list of the one opened; the id of the entry chosen, which closes the menu.
/// `salt` tells grids of one menu apart.
fn tile_grid(ui: &mut Ui, theme: &Theme, tiles: &[&TileOf<'_>], salt: &str) -> Option<String> {
    if tiles.is_empty() {
        return None;
    }
    let mut grid = Tiles::new(TILES);
    for tile in tiles {
        let first = tile.of.first()?;
        let off = tile.of.iter().all(|e| e.off.is_some()).then_some(first.off.as_deref()).flatten();
        let picture = first.picture.unwrap_or(LanePicture::FLASK).picture(theme.colors.accent);
        grid = grid.tile(Tile::new(picture, tile.name).tooltip(first.hover.as_str()).disabled_because(off));
    }
    let open_id: Id = ui.scope_id().with(("eventfull-lane-tile", salt));
    let mut open = ui.data(|d| d.get_temp::<String>(open_id));
    if let Some(tile) = grid.show(ui).and_then(|i| tiles.get(i)) {
        match tile.of.as_slice() {
            [only] if only.menu.is_empty() => {
                ui.close();
                return Some(only.id.clone());
            }
            _ => {
                open = (open.as_deref() != Some(tile.name)).then(|| tile.name.to_owned());
                ui.data_mut(|d| {
                    d.remove::<String>(open_id);
                    if let Some(name) = &open {
                        d.insert_temp(open_id, name.clone());
                    }
                });
            }
        }
    }
    let listed = tiles.iter().find(|t| open.as_deref() == Some(t.name))?;
    let mut chosen = None;
    for entry in &listed.of {
        chosen = link(ui, theme, entry).or(chosen);
    }
    chosen
}

/// `host`'s entries at submenu depth `depth` (TL-226): an entry deeper in shows in the submenu its name at `depth`
/// opens, where the first entry of that submenu stands; the id of the one chosen.
pub(in crate::widget) fn entries(ui: &mut Ui, host: &[&LaneAction], depth: usize) -> Option<String> {
    let mut chosen = None;
    let mut shown: Vec<&str> = Vec::new();
    for entry in host {
        match entry.menu.get(depth) {
            None => chosen = entry_button(ui, entry).or(chosen),
            Some(name) if !shown.contains(&name.as_str()) => {
                shown.push(name);
                let inner: Vec<&LaneAction> = host.iter().copied().filter(|e| e.menu.get(depth) == Some(name)).collect();
                let picked = ui
                    .menu_button(name.as_str(), |ui| {
                        crate::theme::compact(ui);
                        entries(ui, &inner, depth + 1)
                    })
                    .inner
                    .flatten();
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
