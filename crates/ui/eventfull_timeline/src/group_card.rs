//! The card over a group of items (TL-55): its kinds with a bar each, or the gaps and levels of its one kind, then the
//! item nearest the pointer.

use egui::{Color32, Label, RichText, Sense, TextWrapMode, Ui, vec2};
use eventfull_time::Tick;
use eventfull_view::card::{CardClock, GroupCard, KindRow, Mark, Row, Tone};
use eventfull_view::time_text::clock_time;

use crate::card::{
    COLUMN_GAP_PX, GLYPH_CORNER_PX, ItemsCard, LINE_GAP_PX, Quick, SWATCH_PX, VALUE_GAP_PX, glyph, mark_ink, quick_room, read_note,
    shown_at, small_font, title, width,
};
use crate::cut::fit;
use crate::theme::Theme;

/// The bar of the kind with the most items: its length and thickness, in points.
const SHARE_PX: (f32, f32) = (80.0, 6.0);
/// Lines the note on how far the group was read wraps to at most.
const NOTE_LINES_MAX: usize = 2;

/// Draws `group`, the card of the items of `card`.
pub(crate) fn group(ui: &mut Ui, theme: &Theme, group: &GroupCard, card: &ItemsCard<'_>) {
    Quick::show(ui, theme, |c| {
        let key = (!group.key.is_empty()).then(|| (group.key.clone(), Tone::Plain));
        c.title(&group.title, key, |ui, theme| {
            glyph(ui, theme, group.mark);
            if group.mark != Mark::None {
                ui.add_space(VALUE_GAP_PX);
            }
        });
        if let Some(t) = group.time {
            c.time(CardClock { clock: card.clock, point: card.point }.stretch(t));
        }
        if let Some(whole) = &group.whole {
            quiet(c, &whole.says);
        }
        if !group.kinds.is_empty() {
            kinds(c.ui, theme, &group.kinds);
        }
        let fields: Vec<Row<'_>> = group
            .fields
            .iter()
            .map(|f| Row {
                heading: None,
                name: f.name,
                value: &f.value,
                unit: &f.unit,
                mark: Mark::None,
            })
            .collect();
        c.fields(&fields);
        let summary = group.summary.iter().map(|s| Row {
            heading: None,
            name: &s.name,
            value: &s.value,
            unit: &s.unit,
            mark: Mark::None,
        });
        c.fields(&summary.collect::<Vec<_>>());
        nearest(c, card, &group.far);
        if let Some(read) = read_note(card.checked, card.unread) {
            c.text(&read, NOTE_LINES_MAX);
        }
    });
}

/// The rows of a group's `kinds`: each with its colour, its name, its count ending where the others end, and its bar.
fn kinds(ui: &mut Ui, theme: &Theme, kinds: &[KindRow]) {
    ui.add_space(LINE_GAP_PX);
    let (name_font, count_font) = (theme.ui_font(), theme.label_font());
    let c = &theme.colors;
    let counts = kinds.iter().map(|k| width(ui, &k.count, &count_font)).fold(0.0, f32::max);
    let lead = SWATCH_PX + VALUE_GAP_PX;
    let room = quick_room(theme) - lead - counts - SHARE_PX.0 - 2.0 * COLUMN_GAP_PX;
    let names: Vec<String> = kinds.iter().map(|k| fit(ui.painter(), &k.name, &name_font, room).0).collect();
    let name_px = names.iter().map(|n| width(ui, n, &name_font)).fold(0.0, f32::max);
    for (k, name) in kinds.iter().zip(&names) {
        let own = mark_ink(theme, k.mark).unwrap_or(c.ink3);
        let (ink, bar) = match k.tone {
            Tone::Plain => (c.ink, own),
            Tone::Warn => (c.warn, c.warn),
            Tone::Error => (c.error, c.error),
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let left = ui.cursor().min.x;
            let go_to = |ui: &mut Ui, x: f32| ui.add_space((left + x - ui.cursor().min.x).max(0.0));
            swatch(ui, bar);
            go_to(ui, lead);
            ui.label(RichText::new(name).font(name_font.clone()).color(ink));
            go_to(ui, lead + name_px + COLUMN_GAP_PX + counts - width(ui, &k.count, &count_font));
            ui.label(RichText::new(&k.count).font(count_font.clone()).color(ink));
            go_to(ui, lead + name_px + 2.0 * COLUMN_GAP_PX + counts);
            let (rect, _) = ui.allocate_exact_size(vec2(SHARE_PX.0, SHARE_PX.1), Sense::hover());
            let mut filled = rect;
            // a kind that is there shows, however few it holds
            let least = if k.fill_permille == 0 { 0.0 } else { 1.0 };
            filled.set_width((rect.width() * f32::from(k.fill_permille) / 1000.0).max(least));
            ui.painter().rect_filled(filled, GLYPH_CORNER_PX, bar);
        });
    }
}

/// A square of `colour`, a kind's sign.
fn swatch(ui: &mut Ui, colour: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(SWATCH_PX, SWATCH_PX), Sense::hover());
    ui.painter().rect_filled(rect, GLYPH_CORNER_PX, colour);
}

/// A line in the quiet ink of notes.
fn quiet(c: &mut Quick<'_>, says: &str) {
    c.parts(None, |ui, theme, _| {
        ui.label(RichText::new(says).font(small_font(theme)).color(theme.colors.ink3));
    });
}

/// The line of the item nearest the pointer: its time in full, how `far` it is where that is said, and its title; none where it does not read.
fn nearest(c: &mut Quick<'_>, card: &ItemsCard<'_>, far: &str) {
    let Some((at, it)) = card.items.iter().enumerate().find(|(_, it)| it.ordinal == card.near) else {
        return;
    };
    let time = clock_time(card.clock, Tick(shown_at(card, at, it)), None).to_string();
    let (says, mark) = title(card.tooltip, it.ordinal);
    c.parts(None, |ui, theme, room| {
        let colors = &theme.colors;
        let end = ui.cursor().min.x + room;
        ui.label(RichText::new("nearest").font(small_font(theme)).color(colors.ink3));
        ui.add_space(VALUE_GAP_PX);
        ui.label(RichText::new(time).font(theme.label_font()).color(colors.ink2));
        if !far.is_empty() {
            ui.add_space(VALUE_GAP_PX);
            ui.label(RichText::new(far).font(small_font(theme)).color(colors.ink3));
        }
        ui.add_space(COLUMN_GAP_PX);
        let ink = mark_ink(theme, mark).unwrap_or(colors.ink);
        let (says, _) = fit(ui.painter(), &says, &theme.label_font(), end - ui.cursor().min.x);
        ui.add(Label::new(RichText::new(says).font(theme.label_font()).color(ink)).wrap_mode(TextWrapMode::Extend));
    });
}
