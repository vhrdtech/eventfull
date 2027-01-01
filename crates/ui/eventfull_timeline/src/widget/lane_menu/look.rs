//! Look in a lane's menu: how the lane draws its track.
//!
//! - Numbers as (TRK-9): the items themselves, a graph of each number in them, or both.
//! - Draw as (TL-162): as its kind draws it, as icons of its value at regular times, or as both in two rows, whose sizes
//!   share the lane's (TL-186). The button beside it makes its numbers an orientation (TL-389).
//! - Channels (TL-292): overlaid on one scale, a lane each, or as their count picks.
//! - Rows (TL-199): how many rows of overlapping items show before the rest fold into the last, or all.
//! - Placed at (TL-142): where an item shows, a packet at its presentation time, or at its start, in decode order.
//! - Value range (TL-308): fixed, or by the values the window shows, whether zero stays in the middle, and whether it
//!   is always in the range.
//! - Colour (TL-161): a palette entry or a colour of its own; a click on the one its name picks goes back to it. A heat
//!   map has its colour map instead (TL-258), its levels (TL-294) and which end of its fixed axis is low (TL-270).

use egui::{Color32, Ui, vec2};
use eventfull_view::LayoutOwned;
use eventfull_view::colour::{HUES, LaneColour, PALETTE};
use eventfull_view::events::{ItemTime, ROWS_MAX};
use eventfull_view::heatmap::{AxisDirection, ColourMap, LEVEL_SPANS, LevelsShown};
use eventfull_view::icons::{ICON_MIN_PX, LaneForm};
use eventfull_view::numbers::LaneNumbers;
use eventfull_view::series::{AutoRange, Channels};
use ve_theme::menu::{
    ColorMap, ColorMapRow, ColorPick, ColorRow, CountField, Group, IconButton, Level, LevelBar, LinkButton, Row, SplitBar, Swatch,
};

use super::turns::ConventionAsked;
use super::{Choice, LaneKind, LanePicture, NO_ICON_WHY, Setting, TrackMenu, choice, choose, gradient};
use crate::widget::PAIR_DATA_MIN_PX;
use crate::widget::lane_id::LaneId;
use crate::widget::splits::{HeldCounters, HeldNumbers, NumberShape};

/// The side of an icon button beside a choice and its gap, in points.
const TOGGLE_PX: f32 = 32.0;
/// The height of a choice, in points.
const CHOICE_PX: f32 = 24.0;
/// The decibels below the top the levels' scale covers; its left end stands for every level.
const SCALE_DB: f32 = 150.0;
/// The stop that shows every level, after those of [LEVEL_SPANS].
const ALL_LEVELS: usize = LEVEL_SPANS.len();

/// Why a lane has no rows to fold: it lays out none, `rows` false, and its `fold`, the rows shown and whether it is open,
/// is closed.
pub(super) fn fold_off(rows: bool, (_, open): (u16, bool)) -> Option<&'static str> {
    (!rows && !open).then_some("Its items do not overlap: the lane draws them in one row.")
}

/// Look of a view lane, which lays out `rows` or not: its fold.
pub(super) fn view_rows(ui: &mut Ui, lane: &LaneId, rows: bool, layout: &mut LayoutOwned) {
    let off = fold_off(rows, lane.fold(layout));
    Group::new("Look").show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        fold(ui, lane, off, layout);
    });
}

/// The row of how many rows of overlapping items `lane` shows before the rest fold, and whether the fold is open
/// (TL-199), written into `layout`.
fn fold(ui: &mut Ui, lane: &LaneId, off: Option<&'static str>, layout: &mut LayoutOwned) {
    let (max, open) = lane.fold(layout);
    Row::new(Setting::Fold.name())
        .tooltip("The rows past this many fold into the last one, which names what it holds.")
        .disabled_because(off)
        .show(ui, |ui| {
            let mut n = u32::from(max);
            let count = CountField::new("Rows before folding", &mut n, 1..=u32::from(ROWS_MAX)).text(open.then_some("all"));
            if ui.add(count).changed() {
                lane.set_rows_max(layout, u16::try_from(n).unwrap_or(ROWS_MAX));
                lane.set_rows_open(layout, false);
            }
            let all = LinkButton::new("Show all rows")
                .on(open)
                .tooltip("Every row shows, none folded: the lane grows to them.");
            if ui.add(all).clicked() {
                lane.set_rows_open(layout, !open);
            }
        });
}

impl TrackMenu<'_> {
    /// The rows of `settings`, those of Look a lane of this kind has. Gives the convention asked for (TL-389).
    pub(super) fn look(&self, ui: &mut Ui, settings: &[Setting], layout: &mut LayoutOwned) -> Option<ConventionAsked> {
        let mut asked = None;
        if settings.is_empty() {
            return asked;
        }
        Group::new("Look").show(ui, |ui| {
            for &setting in settings {
                let off = self.off(setting, layout);
                let row = Row::new(self.label(setting)).disabled_because(off);
                match setting {
                    Setting::ShownAs => _ = row.show(ui, |ui| self.shown_as(ui, layout)),
                    Setting::DrawAs => asked = row.show(ui, |ui| self.form(ui, layout)).inner,
                    Setting::IconRows => _ = row.show(ui, |ui| self.icon_rows(ui, layout)),
                    Setting::Channels => _ = row.show(ui, |ui| self.channels(ui, layout)),
                    Setting::Fold => fold(ui, self.lane, off, layout),
                    Setting::ItemTime => _ = row.show(ui, |ui| self.item_time(ui, layout)),
                    Setting::ValueRange => _ = row.show(ui, |ui| self.value_range(ui, layout)),
                    Setting::Colour if self.laid.kind == Some(LaneKind::HeatMap) => _ = row.show(ui, |ui| self.colour_map(ui, layout)),
                    Setting::Colour => _ = row.show(ui, |ui| self.lane_colour(ui, layout)),
                    Setting::Levels => self.levels(ui, off, layout),
                    Setting::FixedAxis => _ = row.show(ui, |ui| self.fixed_axis(ui, layout)),
                    // in the bottom line and in Numbers
                    Setting::SyncLock | Setting::Digits | Setting::DigitsFrom | Setting::NumberWidth | Setting::Readout => {}
                }
            }
        });
        asked
    }

    fn label(&self, setting: Setting) -> &'static str {
        match setting {
            Setting::Colour if self.laid.kind == Some(LaneKind::HeatMap) => "Colours",
            _ => setting.name(),
        }
    }

    /// How the numbers in the track's items draw (TRK-9). A graph's menu sets it for its whole track: the way back to one
    /// lane.
    fn shown_as(&self, ui: &mut Ui, layout: &mut LayoutOwned) {
        let (held, track) = self.laid.numbers.unwrap_or((HeldNumbers::default(), self.track));
        let mut choices = vec![choice(
            LaneNumbers::Items,
            Some(LanePicture::MARKS),
            "Items",
            "One lane of the items as they are: marks, or a band from each state to the next.",
        )];
        if held.shape != NumberShape::One {
            choices.push(choice(
                LaneNumbers::Graphs,
                Some(LanePicture::BOTH),
                "Items and graphs",
                "A graph for each number, with its own unit and scale, and beside them the items' lane where they hold more \
                 than numbers.",
            ));
        }
        choices.push(choice(
            LaneNumbers::GraphsOnly,
            Some(LanePicture::LINE),
            "Graphs",
            "A graph for each number, with its own unit and scale, and no lane of the items.",
        ));
        let counters = layout.lane(track).is_some_and(|d| d.counters);
        let only_counters = held.counters == HeldCounters::All;
        let now = match layout.numbers(track) {
            _ if only_counters && !counters => LaneNumbers::Items,
            LaneNumbers::Graphs if held.shape == NumberShape::One => LaneNumbers::GraphsOnly,
            now => now,
        };
        let room = vec2(ui.available_width() - TOGGLE_PX, CHOICE_PX);
        let picked = ui.allocate_ui(room, |ui| choose(ui, self.theme, &now, choices)).inner;
        if let Some(numbers) = picked {
            let lane = layout.lane_mut(track);
            lane.numbers = numbers;
            // graphs asked for where every number is a counter are graphs of those
            lane.counters |= only_counters && numbers.graphs();
        }
        let off = match held.counters {
            HeldCounters::None => Some("None of its numbers only counts items: each has a graph."),
            _ if !now.graphs() => Some("The lane shows its items as they are: choose graphs first."),
            _ => None,
        };
        let too = IconButton::new(LanePicture::COUNTERS.picture(self.theme.colors.accent), "Counters too")
            .on(counters && off.is_none())
            .tooltip(
                "Counters too: a graph also for each number that only counts items, an index or a sequence number. Off, only \
                 what was measured has one.",
            )
            .disabled_because(off);
        if ui.add(too).clicked() {
            layout.lane_mut(track).counters = !counters;
        }
    }

    /// How the lane draws its track, and beside it whether the track's numbers are an orientation (TL-389).
    fn form(&self, ui: &mut Ui, layout: &mut LayoutOwned) -> Option<ConventionAsked> {
        let (picture, label) = match self.laid.kind {
            Some(LaneKind::Events) => (LanePicture::MARKS, "Marks"),
            Some(LaneKind::States) => (LanePicture::BANDS, "Bands"),
            _ => (LanePicture::LINE, "Line"),
        };
        let choices = vec![
            choice(
                LaneForm::Auto,
                Some(picture),
                label,
                "As its kind: lines and envelopes for a series, bands for states. The default.",
            ),
            choice(
                LaneForm::Icons,
                Some(LanePicture::ICONS),
                "Icons",
                "Small icons of the value at regular times, like a video's thumbnails: an angle as a needle, x and y as a \
                 dot in a box, a state as its colour. Events take an icon at each item, with room beside it for a text. \
                 The icon nearest the cursor shows the value there.",
            ),
            choice(
                LaneForm::IconsAndData,
                Some(LanePicture::BOTH),
                "Both",
                "Icons and data in one lane: a row of icons, and under it the lines, bands or events as its kind draws \
                 them, on one time axis with one cursor.",
            ),
        ];
        let now = self.form_drawn(layout);
        let room = vec2(ui.available_width() - TOGGLE_PX, CHOICE_PX);
        let picked = ui.allocate_ui(room, |ui| {
            let pick = ui.add_enabled_ui(!self.laid.no_icon, |ui| choose(ui, self.theme, &now, choices));
            pick.response.on_disabled_hover_text(NO_ICON_WHY);
            pick.inner
        });
        if let Some(form) = picked.inner {
            layout.lane_mut(self.track).form = form;
        }
        self.orientation_button(ui, layout)
    }

    /// The icon row's and the data row's share of the lane (TL-186), as last drawn: the icon row's own setting and the
    /// lane's size. A lane drawn otherwise shows the sizes it would take.
    fn icon_rows(&self, ui: &mut Ui, layout: &mut LayoutOwned) {
        let Some(thick) = self.laid.thick else { return };
        let o = self.laid.orientation;
        let def = layout.lane(self.track);
        let default = || def.and_then(|d| d.icons_px).map_or(self.theme.sizes.lane_medium_px, f32::from);
        let icons = self.laid.icons.unwrap_or_else(default).round();
        let total = thick.round().max(icons + PAIR_DATA_MIN_PX);
        let mut left = icons;
        let bar = SplitBar::new("Row sizes", &mut left, total, ICON_MIN_PX as f32..=total - PAIR_DATA_MIN_PX)
            .text(format!("{icons}"), format!("data {} pt", total - icons))
            .tooltip("The icon row's and the data row's sizes across the lane: drag the line between them. The lane's edge sizes both.");
        if ui.add(bar).changed() {
            let lane = layout.lane_mut(self.track);
            // whole points of a lane, far under the type's bounds
            lane.icons_px = Some(left as u16);
            lane.set_size_px(o, Some(total as u16));
        }
    }

    fn channels(&self, ui: &mut Ui, layout: &mut LayoutOwned) {
        let choices = vec![
            choice(
                Channels::Auto,
                Some(LanePicture::AUTO),
                "Auto",
                "As the track's producer asks, else by their count: up to two overlaid, three or more a lane each; I and Q \
                 a lane each. The default.",
            ),
            choice(
                Channels::Overlay,
                Some(LanePicture::OVERLAID),
                "Overlaid",
                "All channels in one lane, one over the other on one scale.",
            ),
            choice(
                Channels::Lanes,
                Some(LanePicture::STACKED),
                "Stacked",
                "A lane each: one lane per channel, stacked, each on the same scale.",
            ),
        ];
        let now = layout.lane(self.track).map_or(Channels::Auto, |d| d.channels);
        if let Some(channels) = choose(ui, self.theme, &now, choices) {
            layout.lane_mut(self.track).channels = channels;
        }
    }

    fn item_time(&self, ui: &mut Ui, layout: &mut LayoutOwned) {
        let choices = vec![
            choice(
                ItemTime::Shown,
                None,
                "Shown",
                "Presentation time: where each item shows, a packet at its frame's presentation time, its keyframe's key on it.",
            ),
            choice(
                ItemTime::Start,
                None,
                "Decoded",
                "Decode order: at each item's start, packets at their decode time, in the order they decode.",
            ),
        ];
        let now = layout.lane(self.track).map_or(ItemTime::Shown, |d| d.time);
        if let Some(time) = choose(ui, self.theme, &now, choices) {
            layout.lane_mut(self.track).time = time;
        }
    }

    fn value_range(&self, ui: &mut Ui, layout: &mut LayoutOwned) {
        let choices = vec![
            choice(
                AutoRange::Off,
                None,
                "Fixed",
                "The whole track's range, or the bounds set for the lane, whatever the window shows. The default.",
            ),
            choice(
                AutoRange::MinMax,
                None,
                "Min max",
                "From the lowest to the highest value in the window, as it pans, zooms and grows.",
            ),
            choice(
                AutoRange::Round,
                None,
                "Round",
                "The round range around the values in the window, as it pans, zooms and grows.",
            ),
        ];
        let def = layout.lane(self.track);
        let auto = def.map_or(AutoRange::Off, |d| d.auto_range);
        let (symmetric, with_zero) = def.map_or((false, false), |d| (d.symmetric, d.with_zero));
        let room = vec2(ui.available_width() - 2.0 * TOGGLE_PX, CHOICE_PX);
        let picked = ui.allocate_ui(room, |ui| choose(ui, self.theme, &auto, choices)).inner;
        if let Some(auto) = picked {
            layout.lane_mut(self.track).auto_range = auto;
        }
        let include = IconButton::new(LanePicture::WITH_ZERO.picture(self.theme.colors.accent), "Zero in range")
            .on(with_zero)
            .tooltip("Zero in range: the range always reaches zero, so a small change looks small. Off, it fits the values.")
            .disabled_because(symmetric.then_some("Symmetric about zero keeps zero in the range already."));
        if ui.add(include).clicked() {
            layout.lane_mut(self.track).with_zero = !with_zero;
        }
        let zero = IconButton::new(LanePicture::SYMMETRIC.picture(self.theme.colors.accent), "Symmetric about zero")
            .on(symmetric)
            .tooltip(
                "Symmetric about zero: zero stays in the middle, negative and positive values take the same scale. Off, \
                 each side takes the room it needs.",
            );
        if ui.add(zero).clicked() {
            layout.lane_mut(self.track).symmetric = !symmetric;
        }
    }

    /// The lane's colour (TL-161): a palette entry or one of its own. The one the lane takes without a choice drops the
    /// choice.
    fn lane_colour(&self, ui: &mut Ui, layout: &mut LayoutOwned) {
        let default = self.colour_default();
        let palette: Vec<LaneColour> = (0..PALETTE).map(LaneColour::palette).collect();
        let hinted = self.facts.is_some_and(|f| f.hints.colour.is_some_and(|h| h.hue.is_some()));
        let from = if hinted { "the producer's" } else { "picked by the lane's name" };
        let swatches: Vec<Swatch> = palette
            .iter()
            .map(|&c| {
                let name = c.name();
                let tooltip = if Some(c) == default {
                    format!("{name}, {from}: a click goes back to it")
                } else {
                    name.clone()
                };
                Swatch { color: self.theme.colors.lane(c), name, tooltip }
            })
            .collect();
        let now = self.colour(layout);
        let shown = now.map_or(self.theme.colors.ink2, |c| self.theme.colors.lane(c));
        let was = match now.and_then(LaneColour::index) {
            Some(i) => ColorPick::Listed(i),
            None => ColorPick::Own(shown),
        };
        let mut pick = was;
        ColorRow::new(&mut pick, &swatches)
            .divide_before(usize::from(HUES))
            .own("A colour of its own: opens the picker")
            .show(ui);
        if pick == was {
            return;
        }
        let chosen = match pick {
            ColorPick::Listed(i) => palette.get(i).copied(),
            ColorPick::Own(c) => Some(own_colour(c)),
        };
        layout.lane_mut(self.track).colour = chosen.filter(|c| Some(*c) != default);
    }

    /// The colour map of a heat-map lane (TL-258), which it draws its levels in, never in a lane colour. The theme's
    /// drops the choice.
    fn colour_map(&self, ui: &mut Ui, layout: &mut LayoutOwned) {
        let own = self.theme.colors.heat_map;
        let maps: Vec<ColorMap> = ColourMap::ALL
            .iter()
            .map(|&map| {
                let mut row = ColorMap::new(map.name(), gradient(map));
                row.tooltip = if map == own {
                    format!("{}, the theme's: a click goes back to it. {}", map.name(), map.about())
                } else {
                    format!("{}: {}", map.name(), map.about())
                };
                row
            })
            .collect();
        let now = self.heat_map(layout);
        let was = ColourMap::ALL.iter().position(|m| *m == now).unwrap_or(ColourMap::ALL.len());
        let mut pick = was;
        ColorMapRow::new(&mut pick, &maps).show(ui);
        if pick != was {
            layout.lane_mut(self.track).heat_map = ColourMap::ALL.get(pick).copied().filter(|m| *m != own);
        }
    }

    /// Which levels a heat-map lane's colours cover (TL-294), two rows: how far below the top, and whether they start at
    /// the quietest area's average instead. What the view shows by default drops the choice.
    fn levels(&self, ui: &mut Ui, off: Option<&'static str>, layout: &mut LayoutOwned) {
        let default = self.laid.levels_default;
        let now = layout.lane(self.track).and_then(|d| d.levels()).unwrap_or(default);
        let mut stops: Vec<Level> = LEVEL_SPANS
            .iter()
            .map(|s| Level::new(s.get().to_string(), 1.0 - f32::from(s.get()) / SCALE_DB))
            .collect();
        stops.push(Level::new("all", 0.0));
        let was = match now {
            LevelsShown::Span(span) => LEVEL_SPANS.iter().position(|s| *s == span).unwrap_or(stops.len()),
            LevelsShown::All => ALL_LEVELS,
            LevelsShown::Quietest => stops.len(),
        };
        let mut pick = was;
        Row::new(Setting::Levels.name()).disabled_because(off).show(ui, |ui| {
            ui.add(
                LevelBar::new("Levels shown", &mut pick, &stops, &gradient(self.heat_map(layout)))
                    .caption("dB below top")
                    .tooltip(format!(
                        "The colours cover the levels from the loudest down this far, or to the quietest area's average where \
                         that is higher; anything fainter takes the lowest colour. All hides nothing. Default: {}.",
                        levels_name(default)
                    )),
            );
        });
        let mut chosen = match LEVEL_SPANS.get(pick) {
            _ if pick == was => None,
            Some(span) => Some(LevelsShown::Span(*span)),
            None => Some(LevelsShown::All),
        };
        let from_top = match default {
            LevelsShown::Quietest => LevelsShown::All,
            top => top,
        };
        let choices: Vec<Choice<bool>> = vec![
            choice(false, None, "Below top", "The colours start as far below the loudest level as set above."),
            choice(
                true,
                None,
                "Quietest area",
                "The colours start at the average level of the quietest area: more contrast, and anything fainter takes the \
                 lowest colour.",
            ),
        ];
        Row::new("Start at").disabled_because(off).show(ui, |ui| {
            if let Some(quiet) = choose(ui, self.theme, &(now == LevelsShown::Quietest), choices) {
                chosen = Some(if quiet { LevelsShown::Quietest } else { from_top });
            }
        });
        if let Some(levels) = chosen {
            layout.lane_mut(self.track).set_levels((levels != default).then_some(levels));
        }
    }

    fn fixed_axis(&self, ui: &mut Ui, layout: &mut LayoutOwned) {
        let choices = vec![
            choice(
                AxisDirection::Rising,
                Some(LanePicture::UP),
                "Bottom",
                "The fixed axis rises, as a spectrogram's frequency. The default.",
            ),
            choice(
                AxisDirection::Falling,
                Some(LanePicture::DOWN),
                "Top",
                "Low end on top, or at the right while time runs down: the fixed axis falls, as a list read from the top.",
            ),
        ];
        let now = layout.lane(self.track).map_or(AxisDirection::Rising, |d| d.fixed_axis);
        if let Some(axis) = choose(ui, self.theme, &now, choices) {
            layout.lane_mut(self.track).fixed_axis = axis;
        }
    }
}

fn own_colour(c: Color32) -> LaneColour {
    LaneColour::rgb(c.r(), c.g(), c.b())
}

/// What the menu calls `levels`.
fn levels_name(levels: LevelsShown) -> String {
    match levels {
        LevelsShown::All => "all".to_owned(),
        LevelsShown::Quietest => "from the quietest area's average".to_owned(),
        LevelsShown::Span(span) => format!("{} dB below the top", span.get()),
    }
}
