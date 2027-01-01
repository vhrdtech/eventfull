//! The card of a kept stretch: who asked for it, for which item and why.

use eventfull_core::{KeptNowOwned, NamedByOwned};

use super::{keep_name, why_text};

/// What the card over a kept stretch says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptCard {
    /// "Kept by I2C decode".
    pub title: String,
    /// The item it is kept for; none where it is for none.
    pub item: Option<String>,
    /// Why, as who asked for it said.
    pub why: Option<String>,
    /// What else lies there; none for a stretch alone.
    pub others: Option<String>,
}

impl KeptCard {
    /// The card of `kept`, `person` the name of who kept it by hand and `of` the name of the track its item is of. `others` more
    /// lie at the same place.
    pub fn new(kept: &KeptNowOwned, (person, of): (Option<&str>, Option<&str>), others: usize) -> Self {
        let title = match &kept.by {
            NamedByOwned::Hand => match person {
                Some(person) => format!("Kept by hand, {}", keep_name(person)),
                None => "Kept by hand".to_owned(),
            },
            NamedByOwned::Trigger(name) => format!("Kept by trigger {}", keep_name(name)),
            NamedByOwned::Judge(name) => format!("Kept by {}", keep_name(name)),
            NamedByOwned::Others | NamedByOwned::Unknown(_) => "Kept".to_owned(),
        };
        let item = kept.item.map(|i| match of {
            Some(track) => format!("item {} of {}", i.ordinal, keep_name(track)),
            None => format!("item {} of a track not shown here", i.ordinal),
        });
        let others = (others > 0).then(|| {
            let more = if others == 1 { "stretch lies" } else { "stretches lie" };
            format!("{others} more kept {more} here: zoom in to tell them apart.")
        });
        Self { title, item, why: kept.why.as_deref().and_then(why_text), others }
    }
}

#[cfg(test)]
mod tests {
    use eventfull_core::{ActorId, ItemRef, RunId, TrackId};
    use eventfull_time::Tick;

    use super::*;

    fn kept(by: NamedByOwned, why: Option<&str>) -> KeptNowOwned {
        let run = RunId { record: [1; 16], nonce: 1 };
        KeptNowOwned {
            actor: ActorId(1),
            wall: Tick(0),
            held: true,
            spans: Vec::new(),
            by,
            item: Some(ItemRef { run, track: TrackId(7), ordinal: 12 }),
            why: why.map(str::to_owned),
        }
    }

    #[test]
    fn a_card_says_who_for_which_item_and_why() {
        let c = KeptCard::new(&kept(NamedByOwned::Judge("I2C decode".to_owned()), Some("NACK at 0x50")), (None, Some("i2c")), 0);
        assert_eq!(c.title, "Kept by I2C decode");
        assert_eq!(c.item.as_deref(), Some("item 12 of i2c"));
        assert_eq!((c.why.as_deref(), c.others), (Some("NACK at 0x50"), None));
        let hand = KeptCard::new(&kept(NamedByOwned::Hand, None), (Some("Ada"), None), 2);
        assert_eq!(hand.title, "Kept by hand, Ada");
        assert_eq!(hand.item.as_deref(), Some("item 12 of a track not shown here"));
        assert_eq!(hand.others.as_deref(), Some("2 more kept stretches lie here: zoom in to tell them apart."));
        let trigger = KeptCard::new(&kept(NamedByOwned::Trigger("low\nrail".to_owned()), None), (None, None), 1);
        assert_eq!(trigger.title, "Kept by trigger low rail", "one line");
    }

    #[test]
    fn texts_of_others_are_cleaned_and_cut() {
        let why = format!("a\nb\u{202e}{}", "c".repeat(900));
        let c = KeptCard::new(&kept(NamedByOwned::Judge("j".repeat(200)), Some(&why)), (None, None), 0);
        let shown = c.why.expect("a reason");
        assert!(shown.starts_with("a bc") && shown.ends_with('\u{2026}') && shown.len() < 260, "{shown}");
        assert!(c.title.len() < 90, "{}", c.title);
        assert_eq!(
            KeptCard::new(&kept(NamedByOwned::Hand, Some(" \n")), (None, None), 0).why,
            None,
            "nothing left to say"
        );
    }
}
