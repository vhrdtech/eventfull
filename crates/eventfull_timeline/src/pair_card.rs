//! The card over something held against another (TL-55): its outcome, its time, then the two in their colours.

use egui::Ui;
use eventfull_view::card::{CARD_TEXT_LINES_MAX, CardClock, PairCard, Row};

use crate::card::Quick;
use crate::theme::Theme;

/// Draws `card`, its ticks on `on`'s clock: its title and outcome, the time, a line in words, its rows (TL-55).
pub fn pair(ui: &mut Ui, theme: &Theme, card: &PairCard, on: CardClock<'_>) {
    Quick::show(ui, theme, |c| {
        let key = (!card.key.is_empty()).then(|| (card.key.clone(), card.tone));
        c.title(&card.title, key, |_, _| {});
        c.time(on.pair(card.time));
        if !card.text.is_empty() {
            c.text(&card.text, CARD_TEXT_LINES_MAX);
        }
        let rows: Vec<Row<'_>> = card
            .rows
            .iter()
            .map(|r| Row {
                heading: None,
                name: &r.name,
                value: &r.value,
                unit: &r.unit,
                mark: r.mark,
            })
            .collect();
        c.fields(&rows);
    });
}
