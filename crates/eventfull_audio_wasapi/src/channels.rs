//! Channel names from the speaker positions a format's channel mask gives.

/// WAVE_FORMAT_EXTENSIBLE's speaker positions, bit 0 first.
const POSITIONS: [&str; 18] = [
    "front left",
    "front right",
    "front centre",
    "low frequency",
    "back left",
    "back right",
    "front left of centre",
    "front right of centre",
    "back centre",
    "side left",
    "side right",
    "top centre",
    "top front left",
    "top front centre",
    "top front right",
    "top back left",
    "top back centre",
    "top back right",
];

/// The names of `channels` channels under `mask`: each set bit's position in order, then channel numbers for channels
/// the mask leaves unnamed; empty when the mask names none.
pub(crate) fn channel_names(mask: u32, channels: u16) -> Vec<String> {
    if mask == 0 {
        return Vec::new();
    }
    let named = POSITIONS
        .iter()
        .enumerate()
        .filter(|&(bit, _)| mask & (1 << bit) != 0)
        .map(|(_, name)| (*name).to_owned());
    let mut names: Vec<String> = named.take(usize::from(channels)).collect();
    let first_unnamed = names.len() + 1;
    names.extend((first_unnamed..=usize::from(channels)).map(|n| format!("channel {n}")));
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mask_names_its_positions_in_order() {
        assert_eq!(channel_names(0x3, 2), ["front left", "front right"]);
        assert_eq!(channel_names(0x603, 4), ["front left", "front right", "side left", "side right"]);
    }

    #[test]
    fn channels_past_the_mask_are_numbered() {
        assert_eq!(channel_names(0x4, 3), ["front centre", "channel 2", "channel 3"]);
        assert_eq!(channel_names(0, 2), Vec::<String>::new());
    }
}
