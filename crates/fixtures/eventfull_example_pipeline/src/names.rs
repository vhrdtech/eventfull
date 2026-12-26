//! A setting that is a text: rules that name pulses by their height.

use std::ops::RangeInclusive;

use eventfull_pipeline::{Error, Events, Group, Info, Look, Outputs, Pipeline, Planning, Port, Result, Spot, Tracks, items};
use shrink_wrap::prelude::*;

use crate::Pulse;

/// The most rules: each pulse is compared with all of them.
const RULES_MAX: usize = 100;

/// A pulse with a name.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Named<'i> {
    /// The name that the rules give it.
    pub name: &'i str,
}

items!(NamedOwned);

/// Which pulse has which name.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct NameSettings<'i> {
    /// One rule in a line: a name, `=`, and the lowest and the highest height, as in `low = 0..999`. The first rule that
    /// fits counts. A line that starts with `#` is a comment.
    pub rules: &'i str,
}

impl Default for NameSettingsOwned {
    fn default() -> Self {
        Self { rules: "low = 0..999\nhigh = 1000..65535\n".to_owned() }
    }
}

impl Group for NameSettingsOwned {
    const ID: &'static str = "org.example.pipelines.names";
    const LABEL: &'static str = "Names";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::NameSettings);
}

/// The output, as [Names::info] lists it.
const NAMES: Port = Port(0);

/// Names pulses by their height.
pub struct Names {
    rules: Vec<Rule>,
}

impl Pipeline for Names {
    type Settings = NameSettingsOwned;

    fn info() -> Info {
        Info::new("names", "Names", "Names pulses by their height. A pulse that no rule fits is left out.")
            .menu("Examples")
            .takes::<Pulse>("pulses", "Pulses")
            .gives::<NamedOwned>("names", "Names", Look::line("{name}"))
    }

    fn plan(settings: &NameSettingsOwned, _tracks: &Tracks, _plan: &mut Planning) -> Result<()> {
        // a mistake in the text is told before anything runs
        rules(&settings.rules).map(drop)
    }

    fn start(settings: NameSettingsOwned, _tracks: &Tracks) -> Result<Self> {
        Ok(Self { rules: rules(&settings.rules)? })
    }

    fn events(&mut self, _from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        for item in items.read::<Pulse>() {
            if let Some(rule) = self.rules.iter().find(|rule| rule.heights.contains(&item.value.height)) {
                out.put(NAMES, item.start..item.end, &NamedOwned { name: rule.name.clone() })?;
            }
        }
        Ok(())
    }
}

/// The pulses of these heights have this name.
struct Rule {
    name: String,
    heights: RangeInclusive<u16>,
}

/// The rules of a text.
fn rules(text: &str) -> Result<Vec<Rule>> {
    let mut rules = Vec::new();
    for (line, number) in text.lines().zip(1..) {
        let line = Line { text: line, number };
        if line.text.trim().is_empty() || line.text.trim_start().starts_with('#') {
            continue;
        }
        if rules.len() == RULES_MAX {
            return Err(line.wrong(0, format!("There are more than {RULES_MAX} rules.")));
        }
        rules.push(line.rule()?);
    }
    Ok(rules)
}

/// A line of the text.
#[derive(Clone, Copy)]
struct Line<'a> {
    text: &'a str,
    /// Its number, 1 and up
    number: u32,
}

impl Line<'_> {
    fn rule(self) -> Result<Rule> {
        let Some((name, heights)) = self.text.split_once('=') else {
            return Err(self.wrong(self.text.len(), "A `=` is missing after the name."));
        };
        if name.trim().is_empty() {
            return Err(self.wrong(0, "The name is missing before the `=`."));
        }
        let heights_at = name.len() + 1;
        let Some((lowest, highest)) = heights.split_once("..") else {
            return Err(self.wrong(heights_at, "The heights must be two numbers with `..` between them."));
        };
        let highest_at = heights_at + lowest.len() + 2;
        let (lowest, highest) = (self.height(heights_at, lowest)?, self.height(highest_at, highest)?);
        if highest < lowest {
            return Err(self.wrong(highest_at, "The highest height is less than the lowest."));
        }
        Ok(Rule { name: name.trim().to_owned(), heights: lowest..=highest })
    }

    /// The height that `text` says, which begins at byte `at` of the line.
    fn height(self, at: usize, text: &str) -> Result<u16> {
        let blank = text.len() - text.trim_start().len();
        text.trim()
            .parse::<u16>()
            .map_err(|e| self.wrong(at + blank, format!("A height is a whole number from 0 to {}: {e}.", u16::MAX)))
    }

    /// The error at byte `at` of the line, for `reason`, a sentence.
    fn wrong(self, at: usize, reason: impl Into<String>) -> Error {
        // a person counts characters from 1, not bytes from 0
        let before = self.text.char_indices().take_while(|(byte, _)| *byte < at).count();
        let column = u32::try_from(before).map_or(u32::MAX, |before| before.saturating_add(1));
        Error::setting(NameSettingsOwned::ID, "rules", reason, Some(Spot { line: self.number, column }))
    }
}
