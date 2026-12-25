//! Texts a person sees.

use eventfull_module_api::misleads;

#[cfg(feature = "std")]
use crate::{NAME_MAX, SENTENCE_MAX};

/// Whether `text` can be shown as it is: not blank, at most `max` bytes, no character that [misleads].
pub fn is_text(text: &str, max: usize) -> bool {
    text.len() <= max && !text.trim().is_empty() && !text.chars().any(misleads)
}

/// `text` as a dialog can show it: each character that misleads is a space, and what is over [SENTENCE_MAX] is cut.
#[cfg(feature = "std")]
pub fn sentence(text: &str) -> String {
    shown(text, SENTENCE_MAX)
}

/// `text` as the name of a table, a column or a condition: as [sentence], but at most [NAME_MAX]. A blank one stays blank,
/// which is no name.
#[cfg(feature = "std")]
pub fn name(text: &str) -> String {
    shown(text.trim(), NAME_MAX)
}

#[cfg(feature = "std")]
fn shown(text: &str, max: usize) -> String {
    // a space is one byte, so the text only gets shorter
    let mut text: String = text.chars().map(|c| if misleads(c) { ' ' } else { c }).collect();
    if text.len() > max {
        text.truncate(text.floor_char_boundary(max - '…'.len_utf8()));
        text.push('…');
    }
    text
}
