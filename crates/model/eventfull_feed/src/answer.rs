//! What the answer of an attach says of the inputs.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use eventfull_feed_api::{AttachedOwned, Bad, Input, Next, WantedOwned};
use ww_tape::{ItemNum, TrackNum};

/// Why an answer does not belong to its attach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerError {
    /// It is bad by itself.
    Bad(Bad),
    /// It goes on with a track that was not attached, or wants signals of one.
    NotAttached(TrackNum),
    /// It goes on before the first item that was attached.
    TooEarly {
        /// The track.
        track: TrackNum,
        /// Where it goes on.
        item: ItemNum,
        /// The first item attached.
        first_item: ItemNum,
    },
}

impl fmt::Display for AnswerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bad(_) => f.write_str("the answer of the attach is bad"),
            Self::NotAttached(track) => write!(f, "track {}: named in the answer and was not attached", track.get()),
            Self::TooEarly { track, item, first_item } => {
                write!(f, "track {}: goes on at item {}, attached from item {}", track.get(), item.get(), first_item.get())
            }
        }
    }
}

impl Error for AnswerError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Bad(e) => Some(e),
            Self::NotAttached(_) | Self::TooEarly { .. } => None,
        }
    }
}

/// Where the source of an attach with `inputs` goes on after `answer`, for [Begin::go_on](crate::Begin::go_on).
///
/// - Every program that attaches reads the answer with it: the module is not trusted.
/// - A position in another run than the one attached says nothing of this one, so the track starts at its first item.
/// - Whether the position lies past the last item is for the source to say.
pub fn go_on(inputs: &[Input], answer: &AttachedOwned) -> Result<Vec<Next>, AnswerError> {
    answer.check().map_err(AnswerError::Bad)?;
    let inputs: BTreeMap<TrackNum, &Input> = inputs.iter().map(|i| (i.track, i)).collect();
    let mut next = Vec::with_capacity(answer.go_on.len());
    for position in &answer.go_on {
        let (track, item) = (position.track, position.next_item);
        let input = inputs.get(&track).ok_or(AnswerError::NotAttached(track))?;
        if input.run != position.run {
            continue;
        }
        if item < input.first_item {
            return Err(AnswerError::TooEarly { track, item, first_item: input.first_item });
        }
        // a bank goes on by its tick, and may have had no change so far
        if item > input.first_item || position.known_to.is_some() {
            next.push(Next { track, item, known_to: position.known_to });
        }
    }
    Ok(next)
}

/// The signals that the source of an attach with `inputs` picks after `answer`, for [Begin::wanted](crate::Begin::wanted).
///
/// Whether a track is a bank and has the signals is for the source to say.
pub fn wanted(inputs: &[Input], answer: &AttachedOwned) -> Result<Vec<WantedOwned>, AnswerError> {
    answer.check().map_err(AnswerError::Bad)?;
    match answer.wanted.iter().find(|w| inputs.iter().all(|i| i.track != w.track)) {
        Some(other) => Err(AnswerError::NotAttached(other.track)),
        None => Ok(answer.wanted.clone()),
    }
}
