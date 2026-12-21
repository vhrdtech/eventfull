//! An endpoint's id: `hw:CARD=<card id>,DEV=<device>`, the name ALSA opens a card's PCM device by.

use std::fmt;

/// Longest card id ALSA gives: the kernel keeps 16 bytes with the NUL.
const CARD_ID_LEN_MAX: usize = 15;

/// A capture endpoint's id: a card by its id, which stays across boots and plugs, and one of its PCM devices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HwId {
    /// The card's id (`Generic`, `U192k`): letters, digits and `_`.
    pub(crate) card: String,
    /// The PCM device of the card.
    pub(crate) device: u32,
}

impl HwId {
    /// The id of device `device` of card `card`; `None` for a card id ALSA would not give.
    pub(crate) fn new(card: &str, device: u32) -> Option<Self> {
        card_id_ok(card).then(|| Self { card: card.to_owned(), device })
    }

    /// The id in `text`; `None` for any other text, so no other ALSA device name is ever opened.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let rest = text.strip_prefix("hw:CARD=")?;
        let (card, device) = rest.split_once(",DEV=")?;
        if device.is_empty() || !device.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Self::new(card, device.parse().ok()?)
    }
}

impl fmt::Display for HwId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "hw:CARD={},DEV={}", self.card, self.device)
    }
}

/// Whether ALSA could give `card` as a card id.
fn card_id_ok(card: &str) -> bool {
    !card.is_empty() && card.len() <= CARD_ID_LEN_MAX && card.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::HwId;

    #[test]
    fn round_trips() {
        let id = HwId::new("U192k_1", 0).expect("a valid card id");
        assert_eq!(id.to_string(), "hw:CARD=U192k_1,DEV=0");
        assert_eq!(HwId::parse("hw:CARD=U192k_1,DEV=0"), Some(id));
        assert_eq!(HwId::parse("hw:CARD=Generic,DEV=12").map(|id| id.device), Some(12));
    }

    #[test]
    fn refuses_other_device_names() {
        for text in [
            "default",
            "plughw:CARD=Generic,DEV=0",
            "hw:1,0",
            "hw:CARD=Generic",
            "hw:CARD=,DEV=0",
            "hw:CARD=Gen eric,DEV=0",
            "hw:CARD=Generic,DEV=",
            "hw:CARD=Generic,DEV=+1",
            "hw:CARD=Generic,DEV=0,SUBDEV=1",
            "hw:CARD=Generic\0,DEV=0",
            "hw:CARD=ABCDEFGHIJKLMNOP,DEV=0",
        ] {
            assert_eq!(HwId::parse(text), None, "{text:?}");
        }
    }
}
