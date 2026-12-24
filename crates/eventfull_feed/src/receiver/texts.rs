//! Texts of a module, before a person sees them.
//!
//! Only what comes out of a module is looked at. An input may come from any recording, and is shown as such.

use std::error::Error;
use std::fmt;

use eventfull_feed_api::{HowOwned, REASON_MAX};
use eventfull_module_api::misleads;
use ww_tape::{DescribeOwned, FullVersionOwned, ItemsOwned, TrackDefOwned, TypeRefOwned};

/// A text of a definition that could read as something it is not.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Misleading {
    /// Which text.
    text: &'static str,
    /// The first character in it that misleads.
    found: char,
}

impl fmt::Display for Misleading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} has a character that misleads: U+{:04X}", self.text, u32::from(self.found))
    }
}

impl Error for Misleading {}

/// Refuses `definition` for a text that misleads. It is not cleaned: its bytes are what it is known by.
///
/// The name of a foreign format and a media type are not looked at here: a tape takes them in plain ASCII only. The bytes
/// of a bundle or a schema are not either: who decodes them checks the names in them.
pub(super) fn check(definition: &DescribeOwned) -> Result<(), Misleading> {
    match definition {
        DescribeOwned::Clock(clock) => plain("the label of a clock", &clock.label),
        DescribeOwned::Track(def) => track(def),
        _ => Ok(()),
    }
}

fn track(def: &TrackDefOwned) -> Result<(), Misleading> {
    plain("the label of the track", &def.label)?;
    for d in &def.dimensions {
        plain("the name of a dimension", &d.name)?;
        plain("the value of a dimension", &d.value)?;
    }
    for r in &def.relations {
        plain("the name of a relation", &r.name)?;
    }
    match &def.items {
        ItemsOwned::WireWeaver { api, item, .. } => {
            version("the API of the items", api)?;
            item.as_ref().map_or(Ok(()), |ty| type_ref("the type of the items", ty))
        }
        ItemsOwned::ShrinkWrap(ty) => type_ref("the type of the items", ty),
        ItemsOwned::Numbers { unit, .. } => unit.as_ref().map_or(Ok(()), |ty| type_ref("the unit", ty)),
        ItemsOwned::RawBytes | ItemsOwned::Foreign(_) | ItemsOwned::Unknown(_) => Ok(()),
    }
}

fn type_ref(text: &'static str, ty: &TypeRefOwned) -> Result<(), Misleading> {
    plain(text, &ty.path)?;
    version(text, &ty.krate)
}

fn version(text: &'static str, of: &FullVersionOwned) -> Result<(), Misleading> {
    let parts = [Some(&of.crate_id), of.version.pre.as_ref(), of.version.build.as_ref()];
    parts.into_iter().flatten().try_for_each(|part| plain(text, part))
}

fn plain(text: &'static str, said: &str) -> Result<(), Misleading> {
    said.chars().find(|c| misleads(*c)).map_or(Ok(()), |found| Err(Misleading { text, found }))
}

/// `how` with a reason fit to be shown.
pub(super) fn shown(how: HowOwned) -> HowOwned {
    match how {
        HowOwned::Failed(why) => HowOwned::Failed(reason(why)),
        other => other,
    }
}

/// `said` as one line of at most [REASON_MAX] bytes, without characters that mislead.
fn reason(mut said: String) -> String {
    said.truncate(said.floor_char_boundary(REASON_MAX));
    let mut text = String::with_capacity(said.len());
    for c in said.chars() {
        if c.is_whitespace() || c.is_control() {
            // one space for a run of them, none at the start
            if !text.is_empty() && !text.ends_with(' ') {
                text.push(' ');
            }
        } else if !misleads(c) {
            text.push(c);
        }
    }
    text.truncate(text.trim_end().len());
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_cut_at_a_whole_character() {
        // the frame check refuses a longer one before it comes here
        let cut = reason("é".repeat(REASON_MAX));
        assert_eq!(cut, "é".repeat(REASON_MAX / 2), "no more than the limit");
        let odd = reason(format!("a{}", "é".repeat(REASON_MAX)));
        assert_eq!(odd.len(), REASON_MAX - 1, "no half character");
    }
}
