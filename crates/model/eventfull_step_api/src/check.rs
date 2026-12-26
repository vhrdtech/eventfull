//! The steps of a module nobody vouches for.

use eventfull_module_api::{LABEL_MAX, Shape};
use eventfull_table_api::entry::{self, Entry, EntryPart, ensure};
use eventfull_table_api::{DRAWN_MAX, EntriesError, is_text};
use shrink_wrap::prelude::*;

use crate::{CONTRACT, DRAWN_SETTINGS_MAX, Drawn, DrawnAs, FIELD_MAX, KindNeeded, StepInfo, Steps};

impl<'i> Steps<'i> {
    /// The steps a module's checked shape names, checked too. Every settings group they name is in the shape.
    ///
    /// # Errors
    ///
    /// The module serves no steps, or the first thing that is wrong with them.
    pub fn of(shape: &Shape<'i>) -> Result<Self, EntriesError> {
        let steps = Self::read(entry::about(shape, &CONTRACT)?)?;
        for (at, step) in steps.steps.iter().enumerate() {
            step?.entry().check_groups(at, shape)?;
        }
        Ok(steps)
    }

    /// The steps in `bytes`, checked: every entry decodes, counts and lengths are within the limits, names have their
    /// forms, texts are safe to show, and every place that is named is there.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with them.
    pub fn read(bytes: &'i [u8]) -> Result<Self, EntriesError> {
        entry::check_size(bytes, 1)?;
        let steps = Steps::from_ww_bytes(bytes)?;
        entry::check_size(bytes, steps.steps.len())?;
        for (at, step) in steps.steps.iter().enumerate() {
            let step = step?;
            step.check(at)?;
            for earlier in steps.steps.iter().take(at) {
                if earlier?.id == step.id {
                    return Err(EntriesError::Twice { at });
                }
            }
        }
        Ok(steps)
    }
}

impl<'i> StepInfo<'i> {
    const fn entry(&self) -> Entry<'_, 'i> {
        Entry {
            id: self.id,
            label: self.label,
            about: self.about,
            settings: &self.settings,
        }
    }

    fn check(&self, at: usize) -> Result<(), EntriesError> {
        self.entry().check(at)?;
        ensure(is_text(self.menu, LABEL_MAX), at, EntryPart::Menu)?;
        entry::check_inputs(&self.inputs, at)?;
        // a step without a table to work on is no step
        let first = self.inputs.iter().next().transpose()?;
        ensure(first.is_some_and(|input| input.tables_min > 0), at, EntryPart::Inputs)?;
        self.check_drawn(at)
    }

    fn check_drawn(&self, at: usize) -> Result<(), EntriesError> {
        ensure(self.drawn.len() <= DRAWN_SETTINGS_MAX, at, EntryPart::Drawn)?;
        for (n, drawn) in self.drawn.iter().enumerate() {
            let drawn = drawn?;
            let same = |d: Drawn<'_>| d.group == drawn.group && d.field == drawn.field;
            let new = !self.drawn.iter().take(n).any(|d| d.is_ok_and(same));
            ensure(new && self.can_draw(&drawn)?, at, EntryPart::Drawn)?;
        }
        Ok(())
    }

    fn can_draw(&self, drawn: &Drawn<'_>) -> Result<bool, EntriesError> {
        let known = self.settings.iter().any(|group| group == Ok(drawn.group));
        let named = is_field(drawn.field) && !matches!(drawn.shape, DrawnAs::Unknown(_));
        let number = (1..=DRAWN_MAX).contains(&usize::from(drawn.items_max));
        let Some(input) = self.inputs.iter().nth(usize::from(drawn.input)) else {
            return Ok(false);
        };
        let input = input?;
        let Some(across) = input.needs.iter().nth(usize::from(drawn.across)) else {
            return Ok(false);
        };
        let across = across?;
        let one_axis = input.tables_max == 1 && across.kind == KindNeeded::Number && across.columns_min == 1 && across.columns_max == 1;
        Ok(known && named && number && one_axis)
    }
}

/// Whether `field` has the form of a field's name in a settings group.
fn is_field(field: &str) -> bool {
    field.len() <= FIELD_MAX
        && field.starts_with(|c: char| c.is_ascii_lowercase())
        && field.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
