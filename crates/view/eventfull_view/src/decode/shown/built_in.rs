//! A decoder of this process behind the contract that scripts and modules answer.

use eventfull_show_api::{
    BatchItemOwned, BatchOwned, Colour, DETAILS_MAX, DetailRowOwned, Severity as Bad, ShownBatchOwned, ShownItemOwned, ShownValueOwned,
    SummaryOwned,
};

use super::{ShowAsk, ShowHost, ShowReply, ShowWhat};
use crate::decode::{Tooltip, TrackDecoder};
use crate::events::Severity;
use crate::series::Digits;
use crate::texts::Texts;

/// Answers at once by a decoder of this process.
#[derive(Debug, Clone)]
pub struct BuiltIn(pub TrackDecoder);

impl ShowHost for BuiltIn {
    fn ask(&self, ask: ShowAsk, reply: ShowReply) {
        match ask.what {
            ShowWhat::Items(batch) => reply.items(show_items(&self.0, &batch)),
            // the card of a group counts kinds and gaps of its own
            ShowWhat::Summary(_) => reply.summary(SummaryOwned::default()),
        }
    }
}

/// How `decoder` shows the items of `batch`, in the words of the contract.
pub fn show_items(decoder: &TrackDecoder, batch: &BatchOwned) -> ShownBatchOwned {
    let digits = Digits::new(batch.digits).unwrap_or_default();
    let decoder = decoder.clone().with_digits(digits);
    let (mut texts, mut tooltip) = (Texts::default(), Tooltip::default());
    let items = batch.items.iter().map(|item| show(&decoder, item, (&mut texts, &mut tooltip)));
    ShownBatchOwned { items: items.collect() }
}

fn show(decoder: &TrackDecoder, item: &BatchItemOwned, (texts, tooltip): (&mut Texts, &mut Tooltip)) -> ShownItemOwned {
    let (payload, flags) = (item.payload.as_slice(), item.flags);
    texts.clear();
    let start = texts.list_start();
    decoder.labels(payload, flags, texts);
    let mut labels = texts.list(texts.list_since(start));
    let label = labels.next().unwrap_or_default().to_owned();
    let mut row = String::new();
    let has_row = decoder.key(payload, flags, &mut row);
    tooltip.clear();
    tooltip.item(0);
    decoder.tooltip(payload, flags, tooltip);
    let card = tooltip.items().next();
    let quick = card.map(|card| card.quick());
    let unit = quick.and_then(|quick| quick.key).map(|key| key.unit.to_owned());
    let rows = quick.into_iter().flat_map(|quick| quick.fields.into_iter().flatten());
    let rows = rows.chain(card.into_iter().flat_map(|card| card.left_out()));
    ShownItemOwned {
        label,
        short: labels.next().unwrap_or_default().to_owned(),
        colour: decoder.category(payload, flags).and_then(Colour::of_category),
        severity: match decoder.severity(payload, flags) {
            Severity::Normal => Bad::Normal,
            Severity::Warning => Bad::Warning,
            Severity::Error => Bad::Error,
        },
        row: has_row.then_some(row),
        value: decoder
            .level(payload, flags)
            .map(|number| ShownValueOwned { number, unit: unit.unwrap_or_default() }),
        details: rows
            .take(DETAILS_MAX)
            .map(|row| DetailRowOwned {
                name: row.name.to_owned(),
                value: row.value.to_owned(),
                unit: row.unit.to_owned(),
            })
            .collect(),
    }
}
