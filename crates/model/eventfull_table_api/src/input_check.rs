//! The tables and settings of a request against what a step or a chart says it takes.

use eventfull_module_api::GroupValueOwned;

use crate::breach::require;
use crate::{Breach, InputInfoOwned, InputOwned, KindNeeded, KindOwned, NAME_MAX, ROWS_MAX, Stored, TABLES_MAX, Tally, What, at_most};

/// Whether `tables` are what `inputs` need: as many of each, those of the first input first, with their columns in the
/// order of the needs.
///
/// # Errors
///
/// The first thing that is wrong with them.
pub fn check_inputs(tables: &[InputOwned], inputs: &[InputInfoOwned]) -> Result<(), Breach> {
    at_most(What::Table, tables.len(), TABLES_MAX)?;
    require(tables.is_sorted_by_key(|table| table.input), Breach::Unfit(What::Table))?;
    let known = tables.last().is_none_or(|table| usize::from(table.input) < inputs.len());
    require(known, Breach::NoPlace(What::Table))?;
    for (n, input) in inputs.iter().enumerate() {
        let tables = tables.iter().filter(|table| usize::from(table.input) == n).count();
        require(tables >= usize::from(input.tables_min), Breach::TooFew(What::Table))?;
        at_most(What::Table, tables, usize::from(input.tables_max))?;
    }
    let mut tally = Tally::default();
    for table in tables {
        let input = inputs.get(usize::from(table.input)).ok_or(Breach::NoPlace(What::Table))?;
        table.check(input, &mut tally)?;
    }
    Ok(())
}

/// Whether `given` has each settings group in `named`, and no other.
///
/// # Errors
///
/// One is missing, or there are others.
pub fn check_settings(given: &[GroupValueOwned], named: &[String]) -> Result<(), Breach> {
    require(given.len() == named.len(), Breach::Unfit(What::Setting))?;
    let is_given = |id: &String| given.iter().any(|group| group.group == *id);
    require(named.iter().all(is_given), Breach::NoPlace(What::Setting))
}

impl InputOwned {
    fn check(&self, info: &InputInfoOwned, tally: &mut Tally) -> Result<(), Breach> {
        tally.text(What::Table, &self.name, NAME_MAX)?;
        tally.columns(&self.columns.iter().map(|column| &column.column).collect::<Vec<_>>())?;
        tally.conditions(&self.conditions)?;
        require(self.rows <= ROWS_MAX, Breach::TooMany { what: What::Row, has: self.rows, max: ROWS_MAX })?;
        require(self.columns.is_sorted_by_key(|column| column.need), Breach::Unfit(What::Column))?;
        for column in &self.columns {
            let need = info.needs.get(usize::from(column.need)).ok_or(Breach::NoPlace(What::Column))?;
            let right = match (need.kind, &column.column.kind) {
                (KindNeeded::Number, KindOwned::Number { stored }) => *stored == Stored::F64,
                (KindNeeded::Date, KindOwned::Date) | (KindNeeded::Text, KindOwned::Text | KindOwned::Choice { .. }) => true,
                _ => false,
            };
            require(right, Breach::Unfit(What::Column))?;
        }
        for (n, need) in info.needs.iter().enumerate() {
            let columns = self.columns.iter().filter(|column| usize::from(column.need) == n).count();
            require(columns >= usize::from(need.columns_min), Breach::TooFew(What::Column))?;
            at_most(What::Column, columns, usize::from(need.columns_max))?;
        }
        Ok(())
    }
}
