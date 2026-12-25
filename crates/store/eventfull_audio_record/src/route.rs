//! [Route]: which channels of a stream are recorded, and onto which tracks.
//!
//! A track that holds every channel says nothing of them; one that holds some names them in its [CHANNELS_DIMENSION],
//! counted from 1 as a card's sockets are: `2`, `1-4,6`.

use eventfull_audio_in::Format;
use exact_units::Index;
use exact_units::units::Channel;

use crate::error::RecordError;

/// The dimension of a samples' track that names the channels it holds, when it does not hold them all.
pub(crate) const CHANNELS_DIMENSION: &str = "channels";

/// How the channels recorded are put on tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Spread {
    /// One track holds them all, a value of each per sample.
    #[default]
    Together,
    /// A track each.
    Apart,
}

/// Which channels of a stream are recorded, and onto which tracks: all of them on one by default.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Route {
    /// How the channels recorded are put on tracks.
    pub spread: Spread,
    /// The channels left out, counted from 0; the device delivers them all the same. One the stream lacks is ignored.
    pub off: Vec<Index<Channel, u16>>,
}

impl Route {
    /// The channels of each samples' track of a stream in `format`, in ascending order.
    pub(crate) fn tracks(&self, format: &Format) -> Result<Vec<Vec<Index<Channel, u16>>>, RecordError> {
        let on: Vec<_> = (0..format.channels.get()).map(Index::new).filter(|channel| !self.off.contains(channel)).collect();
        if on.is_empty() {
            return Err(RecordError::NoChannel { format: *format });
        }
        Ok(match self.spread {
            Spread::Together => vec![on],
            Spread::Apart => on.into_iter().map(|channel| vec![channel]).collect(),
        })
    }
}

/// `channels`, ascending, as [CHANNELS_DIMENSION] names them.
pub(crate) fn text_of(channels: &[Index<Channel, u16>]) -> String {
    let follows = |a: &Index<Channel, u16>, b: &Index<Channel, u16>| a.get().checked_add(1) == Some(b.get());
    let part = |run: &[Index<Channel, u16>]| match run {
        [] => String::new(),
        [one] => (u32::from(one.get()) + 1).to_string(),
        [first, .., last] => format!("{}-{}", u32::from(first.get()) + 1, u32::from(last.get()) + 1),
    };
    channels.chunk_by(follows).map(part).collect::<Vec<_>>().join(",")
}

/// The channels `text` names, of a stream of `count`; none for a text that names none or one the stream lacks.
pub(crate) fn channels_of(text: &str, count: u16) -> Option<Vec<Index<Channel, u16>>> {
    let mut channels: Vec<Index<Channel, u16>> = Vec::new();
    for part in text.split(',') {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        let (first, last): (u16, u16) = (first.parse().ok()?, last.parse().ok()?);
        let after = channels.last().is_none_or(|before| before.get() < first.saturating_sub(1));
        if first == 0 || first > last || last > count || !after {
            return None;
        }
        channels.extend((first - 1..last).map(Index::new));
    }
    Some(channels)
}
