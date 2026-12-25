//! What one message holds, counted and checked part by part.

use std::collections::BTreeSet;

use crate::breach::require;
use crate::{
    Breach, CHOICES_MAX, COLUMNS_MAX, CONDITIONS_MAX, ColumnOwned, ConditionOwned, ConditionValueOwned, KindOwned, NAME_MAX, NOTES_MAX,
    NoteLevel, NoteOwned, Place, Role, SENTENCE_MAX, Stored, TEXTS_BYTES_MAX, What, is_text,
};

/// Counts and checks the parts of one message, of all its tables together.
#[derive(Debug, Clone, Default)]
pub struct Tally {
    columns: usize,
    choices: usize,
    conditions: usize,
    notes: usize,
    texts: usize,
}

/// What a note or a figure may be about.
#[derive(Debug, Clone, Copy, Default)]
pub struct Places<'a> {
    /// How many columns each table has.
    pub tables: &'a [usize],
    /// How many bands there are.
    pub bands: usize,
}

impl Places<'_> {
    /// Whether what one of `what` is about is there.
    ///
    /// # Errors
    ///
    /// It is not, or it is of a newer kind.
    pub fn check(self, what: What, place: Place) -> Result<(), Breach> {
        let there = match place {
            Place::All => true,
            Place::Table(table) => usize::from(table) < self.tables.len(),
            Place::Column(at) => {
                let columns = self.tables.get(usize::from(at.table));
                columns.is_some_and(|columns| usize::from(at.column) < *columns)
            }
            Place::Band(band) => usize::from(band) < self.bands,
            Place::Unknown(_) => return Err(Breach::Newer(what)),
        };
        require(there, Breach::NoPlace(what))
    }
}

impl Tally {
    /// Counts a text of `what` that must not be blank, at most `max` bytes long.
    ///
    /// # Errors
    ///
    /// It can't be shown, or the message holds too much text.
    pub fn text(&mut self, what: What, text: &str, max: usize) -> Result<(), Breach> {
        require(is_text(text, max), Breach::Text(what))?;
        count(&mut self.texts, text.len(), What::Texts, TEXTS_BYTES_MAX)
    }

    /// Counts a unit; an empty one is none.
    ///
    /// # Errors
    ///
    /// It can't be shown, or the message holds too much text.
    pub fn unit(&mut self, unit: &str) -> Result<(), Breach> {
        if unit.is_empty() {
            Ok(())
        } else {
            self.text(What::Unit, unit, NAME_MAX)
        }
    }

    /// Counts the columns of one table and checks them against each other.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with them.
    pub fn columns(&mut self, columns: &[&ColumnOwned]) -> Result<(), Breach> {
        require(!columns.is_empty(), Breach::TooFew(What::Column))?;
        count(&mut self.columns, columns.len(), What::Column, COLUMNS_MAX)?;
        let mut names = BTreeSet::new();
        for &column in columns {
            self.text(What::Column, &column.name, NAME_MAX)?;
            require(names.insert(column.name.as_str()), Breach::Twice(What::Column))?;
            self.unit(&column.unit)?;
            self.kind(column)?;
            match column.role {
                Role::ErrorOf(of) => {
                    let of = *columns.get(usize::from(of)).ok_or(Breach::NoPlace(What::Role))?;
                    let numbers = is_number(of) && is_number(column);
                    let of_a_value = !matches!(of.role, Role::ErrorOf(_));
                    require(numbers && of_a_value && of.unit == column.unit, Breach::Unfit(What::Role))?;
                }
                Role::Unknown(_) => return Err(Breach::Newer(What::Role)),
                Role::Independent | Role::Measured | Role::Label => {}
            }
        }
        Ok(())
    }

    fn kind(&mut self, column: &ColumnOwned) -> Result<(), Breach> {
        match &column.kind {
            KindOwned::Number { stored: Stored::Unknown(_) } | KindOwned::Unknown(_) => return Err(Breach::Newer(What::Column)),
            KindOwned::Number { .. } => return Ok(()),
            KindOwned::Date | KindOwned::Text => {}
            KindOwned::Choice { choices } => {
                require(!choices.is_empty(), Breach::TooFew(What::Choice))?;
                count(&mut self.choices, choices.len(), What::Choice, CHOICES_MAX)?;
                let mut known = BTreeSet::new();
                for choice in choices {
                    self.text(What::Choice, choice, NAME_MAX)?;
                    require(known.insert(choice), Breach::Twice(What::Choice))?;
                }
            }
        }
        require(column.unit.is_empty(), Breach::Unfit(What::Unit))
    }

    /// Counts the conditions of one table and checks them against each other.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with them.
    pub fn conditions(&mut self, conditions: &[ConditionOwned]) -> Result<(), Breach> {
        count(&mut self.conditions, conditions.len(), What::Condition, CONDITIONS_MAX)?;
        let mut names = BTreeSet::new();
        for condition in conditions {
            self.text(What::Condition, &condition.name, NAME_MAX)?;
            require(names.insert(&condition.name), Breach::Twice(What::Condition))?;
            match &condition.value {
                ConditionValueOwned::Number { value, unit } => {
                    require(value.is_finite(), Breach::Number(What::Condition))?;
                    self.unit(unit)?;
                }
                ConditionValueOwned::Text(text) => self.text(What::Condition, text, SENTENCE_MAX)?,
                ConditionValueOwned::Unknown(_) => return Err(Breach::Newer(What::Condition)),
            }
        }
        Ok(())
    }

    /// Counts `notes` about what is at `places`.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with them.
    pub fn notes(&mut self, notes: &[NoteOwned], places: Places<'_>) -> Result<(), Breach> {
        count(&mut self.notes, notes.len(), What::Note, NOTES_MAX)?;
        for note in notes {
            self.text(What::Note, &note.text, SENTENCE_MAX)?;
            require(!matches!(note.level, NoteLevel::Unknown(_)), Breach::Newer(What::Note))?;
            places.check(What::Note, note.place)?;
        }
        Ok(())
    }
}

/// Adds `more` of `what` to `so_far`.
fn count(so_far: &mut usize, more: usize, what: What, max: usize) -> Result<(), Breach> {
    *so_far = so_far.saturating_add(more);
    at_most(what, *so_far, max)
}

/// Whether there are at most `max` of `what`.
///
/// # Errors
///
/// There are more.
pub fn at_most(what: What, has: usize, max: usize) -> Result<(), Breach> {
    require(has <= max, Breach::TooMany { what, has: has as u64, max: max as u64 })
}

fn is_number(column: &ColumnOwned) -> bool {
    matches!(column.kind, KindOwned::Number { .. })
}
