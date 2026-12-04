//! A lane's menu, opened by a secondary click on its name: the lane's own settings of the layout.
//!
//! Where an events lane draws an item alone (TL-142): where it shows, a packet at its presentation time, or at its
//! start, the packets in decode order. A lane whose items show at their start has the choice disabled, saying why.
//!
//! How many significant digits any lane writes its values with (TL-45): one fewer, one more, or back to the default;
//! and where a series lane counts them, at its range's larger bound or over its span.
//!
//! What a series lane writes at the cursor between two samples (TRK-2): the last sample held, the line between them,
//! or both.
//!
//! How wide a series lane writes its numbers (TL-157): as each value needs, or fixed by its range's bound, padded with
//! figure spaces or zeros.

use egui::{Button, Ui};
use eventfull_core::TrackId;
use eventfull_store::{TrackFacts, TrackShape};
use eventfull_view::events::ItemTime;
use eventfull_view::series::{CursorReadout, Digits, DigitsFrom, NumberWidth, Padding};
use eventfull_view::{LaneDef, LayoutOwned};

/// What the menu knows of a lane besides its track: whether its items may show elsewhere than their start, as last
/// laid out; None before its first layout or for a lane that is not an events lane.
pub(super) type Moves = Option<bool>;

/// The menu of `track`'s lane, its choices written into `layout`.
pub(super) fn show(ui: &mut Ui, (track, facts): (TrackId, Option<&TrackFacts>), moves: Moves, layout: &mut LayoutOwned) {
    let why = match (facts.map(|f| f.kind), moves) {
        (Some(TrackShape::Events { .. }), Some(true)) => None,
        (Some(TrackShape::Events { .. }), Some(false)) => Some("Its items show at their start: their decoder gives no other time."),
        (Some(TrackShape::Events { .. }), None) => Some("Not laid out yet: shown once the lane is drawn."),
        (Some(TrackShape::Series { .. }), _) => Some("A series lane draws samples at their ticks."),
        (None, _) => Some("The track is not in the catalogue."),
    };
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
    digits(ui, track, layout);
    digits_from(ui, (track, facts), layout);
    width(ui, (track, facts), layout);
    ui.separator();
    readout(ui, (track, facts), layout);
}

/// The significant digits of `track`'s lane (TL-45), written into `layout`; the menu stays open for the next step.
fn digits(ui: &mut Ui, track: TrackId, layout: &mut LayoutOwned) {
    let def = layout.lane(track);
    let now = def.map_or(Digits::DEFAULT, LaneDef::digits);
    let set = def.is_some_and(|d| d.digits.is_some());
    ui.label("Value digits").on_hover_text(
        "Significant digits of the lane's values: its labels and decoded fields take this many, the value at the cursor and \
         tooltips one more. Ticks and ranges are round numbers, written exactly.",
    );
    let mut chosen = None;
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
    if let Some(d) = chosen {
        layout.lane_mut(track).set_digits(d);
    }
}

/// Where `track`'s lane counts its digits (TL-45), written into `layout`: a series lane's choice, the menu left open.
fn digits_from(ui: &mut Ui, (track, facts): (TrackId, Option<&TrackFacts>), layout: &mut LayoutOwned) {
    let why = match facts.map(|f| f.kind) {
        Some(TrackShape::Series { .. }) => None,
        Some(TrackShape::Events { .. }) => Some("An events lane counts a decoded float's digits at the float itself."),
        None => Some("The track is not in the catalogue."),
    };
    let now = layout.lane(track).map_or(DigitsFrom::Span, |d| d.digits_from);
    let mut chosen = now;
    ui.label("Digits counted over");
    ui.add_enabled_ui(why.is_none(), |ui| {
        ui.radio_value(&mut chosen, DigitsFrom::Span, DigitsFrom::Span.name()).on_hover_text(
            "At the range's larger bound, or over its span where that writes more decimals: on 1000.1 to 1000.3, three \
             digits write 1000.100. The default.",
        );
        ui.radio_value(&mut chosen, DigitsFrom::Bound, DigitsFrom::Bound.name())
            .on_hover_text("At the range's larger bound only: on 1000.1 to 1000.3, three digits write 1000.");
    })
    .response
    .on_disabled_hover_text(why.unwrap_or_default());
    if chosen != now {
        layout.lane_mut(track).digits_from = chosen;
    }
}

/// How wide `track`'s lane writes its numbers (TL-157), written into `layout`: a series lane's choice, the menu left
/// open.
fn width(ui: &mut Ui, (track, facts): (TrackId, Option<&TrackFacts>), layout: &mut LayoutOwned) {
    let why = match facts.map(|f| f.kind) {
        Some(TrackShape::Series { .. }) => None,
        Some(TrackShape::Events { .. }) => Some("An events lane's decoder writes its own labels."),
        None => Some("The track is not in the catalogue."),
    };
    let now = layout.lane(track).map_or(NumberWidth::Natural, |d| d.width);
    let mut chosen = now;
    let spaces = NumberWidth::Fixed { padding: Padding::FigureSpace };
    let zeros = NumberWidth::Fixed { padding: Padding::Zeros };
    ui.label("Number width");
    ui.add_enabled_ui(why.is_none(), |ui| {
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
    .on_disabled_hover_text(why.unwrap_or_default());
    if chosen != now {
        layout.lane_mut(track).width = chosen;
    }
}

/// What `track`'s lane writes at the cursor between two samples (TRK-2), written into `layout`: a series lane's
/// choice, the menu left open.
fn readout(ui: &mut Ui, (track, facts): (TrackId, Option<&TrackFacts>), layout: &mut LayoutOwned) {
    let why = match facts.map(|f| f.kind) {
        Some(TrackShape::Series { .. }) => None,
        Some(TrackShape::Events { .. }) => Some("An events lane has no value between its items."),
        None => Some("The track is not in the catalogue."),
    };
    let now = layout.lane(track).map_or(CursorReadout::Held, |d| d.cursor_readout);
    let mut chosen = now;
    ui.label("Cursor between samples");
    ui.add_enabled_ui(why.is_none(), |ui| {
        ui.radio_value(&mut chosen, CursorReadout::Held, CursorReadout::Held.name()).on_hover_text(
            "The last sample at or before the cursor, its dot ringed and its age beside it: one value, steady as the \
             cursor crosses samples. The default.",
        );
        ui.radio_value(&mut chosen, CursorReadout::Interpolated, CursorReadout::Interpolated.name())
            .on_hover_text("The line between the two samples at the cursor; bits hold.");
        ui.radio_value(&mut chosen, CursorReadout::Neighbours, CursorReadout::Neighbours.name())
            .on_hover_text("Both samples, the one before and the one after the cursor.");
    })
    .response
    .on_disabled_hover_text(why.unwrap_or_default());
    if chosen != now {
        layout.lane_mut(track).cursor_readout = chosen;
    }
}
