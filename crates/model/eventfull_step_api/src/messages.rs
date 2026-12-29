//! What a request, a plan and an answer must be, checked on both sides.

use std::collections::BTreeSet;

use eventfull_table_api::{
    Breach, ColumnAt, KindOwned, NAME_MAX, Places, ROWS_MAX, Role, TABLES_MAX, Tally, What, at_most, check_inputs, check_settings, require,
};

use crate::{
    BAND_PAIRS_MAX, BANDS_MAX, BandPair, FIGURES_MAX, FindingsOwned, LIMITS_MAX, MARKS_MAX, OutputColumnOwned, OutputOwned, PlanOwned,
    Relation, RequestOwned, Rows, StepInfoOwned,
};

impl RequestOwned {
    /// Whether it is a request for the step `info`: the tables and columns it needs, in their order, and all its settings.
    /// What the settings say is for the module to check.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with it.
    pub fn check(&self, info: &StepInfoOwned) -> Result<(), Breach> {
        check_inputs(&self.tables, &info.inputs)?;
        check_settings(&self.settings, &info.settings)
    }

    /// The column at `at`, if there is one.
    pub fn column(&self, at: ColumnAt) -> Option<&eventfull_table_api::ColumnOwned> {
        let table = self.tables.get(usize::from(at.table))?;
        table.columns.get(usize::from(at.column)).map(|column| &column.column)
    }
}

impl PlanOwned {
    /// Whether it can be what a step gives for `request`, which was checked before.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with it.
    pub fn check(&self, request: &RequestOwned) -> Result<(), Breach> {
        at_most(What::Table, self.tables.len(), TABLES_MAX)?;
        let mut tally = Tally::default();
        let mut replaced = Vec::new();
        for table in &self.tables {
            tally.text(What::Table, &table.name, NAME_MAX)?;
            tally.columns(&table.columns.iter().map(|column| &column.column).collect::<Vec<_>>())?;
            tally.conditions(&table.conditions)?;
            match table.rows {
                Rows::Of { table } => require(usize::from(table) < request.tables.len(), Breach::NoPlace(What::Row))?,
                Rows::Own { rows } => {
                    let has = rows.unwrap_or(0);
                    require(has <= ROWS_MAX, Breach::TooMany { what: What::Row, has, max: ROWS_MAX })?;
                }
                Rows::Unknown(_) => return Err(Breach::Newer(What::Row)),
            }
            for column in &table.columns {
                if let Relation::Replaces(of) = column.relation {
                    require(!replaced.contains(&of), Breach::Twice(What::Column))?;
                    replaced.push(of);
                }
                table.relation(request, column)?;
            }
        }
        tally.notes(&self.notes, Places { tables: &self.columns(), bands: 0 })
    }

    /// How many columns each table has.
    fn columns(&self) -> Vec<usize> {
        self.tables.iter().map(|table| table.columns.len()).collect()
    }
}

impl OutputOwned {
    /// Whether `column`, one of its own, can be to the request what it says.
    fn relation(&self, request: &RequestOwned, column: &OutputColumnOwned) -> Result<(), Breach> {
        let own = matches!(self.rows, Rows::Own { .. });
        let (of, right) = match column.relation {
            Relation::New => return Ok(()),
            Relation::Replaces(of) => (of, own || has_rows_of(self.rows, of)),
            Relation::TakenFrom(of) => (of, has_rows_of(self.rows, of) && same_numbers(request, of, &column.column)),
            Relation::Over(of) => {
                let along = has_rows_of(self.rows, of) || (own && self.has_axis());
                (of, along && same_numbers(request, of, &column.column))
            }
            Relation::Unknown(_) => return Err(Breach::Newer(What::Column)),
        };
        require(request.column(of).is_some(), Breach::NoPlace(What::Column))?;
        require(right, Breach::Unfit(What::Column))
    }

    /// Whether it has a column to draw the others along: without one they have no place in a plot.
    fn has_axis(&self) -> bool {
        let mut columns = self.columns.iter().map(|column| &column.column);
        columns.any(|column| column.role == Role::Independent && matches!(column.kind, KindOwned::Number { .. }))
    }
}

/// Whether `rows` are those of the table of `of`.
fn has_rows_of(rows: Rows, of: ColumnAt) -> bool {
    matches!(rows, Rows::Of { table } if table == of.table)
}

/// Whether `column` and the one at `of` are numbers in the same unit.
fn same_numbers(request: &RequestOwned, of: ColumnAt, column: &eventfull_table_api::ColumnOwned) -> bool {
    let number = |kind: &KindOwned| matches!(kind, KindOwned::Number { .. });
    request
        .column(of)
        .is_some_and(|of| number(&of.kind) && number(&column.kind) && of.unit == column.unit)
}

impl FindingsOwned {
    /// Whether they can be what a step found in `request` with `plan`, both checked before.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with them.
    pub fn check(&self, request: &RequestOwned, plan: &PlanOwned) -> Result<(), Breach> {
        at_most(What::Band, self.bands.len(), BANDS_MAX)?;
        at_most(What::Mark, self.marks.len(), MARKS_MAX)?;
        at_most(What::Figure, self.figures.len(), FIGURES_MAX)?;
        at_most(What::Limit, self.limits.len(), LIMITS_MAX)?;
        let mut tally = Tally::default();
        for band in &self.bands {
            band.check(&mut tally, |at| is_number(request, at))?;
        }
        check_pairs(&self.band_pairs, self.bands.len())?;
        for mark in &self.marks {
            mark.check(&mut tally, |at| is_number(request, at))?;
        }
        let columns = plan.columns();
        let places = Places { tables: &columns, bands: self.bands.len() };
        for figure in &self.figures {
            tally.text(What::Figure, &figure.name, NAME_MAX)?;
            tally.unit(&figure.unit)?;
            places.check(What::Figure, figure.place)?;
            require(figure.number.is_right(), Breach::Number(What::Figure))?;
        }
        for limit in &self.limits {
            tally.text(What::Limit, &limit.name, NAME_MAX)?;
            tally.unit(&limit.unit)?;
            places.check(What::Limit, limit.place)?;
            let is_share = (1..CERTAIN_PPM).contains(&limit.confidence.get());
            require(limit.at_most.is_finite() && is_share, Breach::Number(What::Limit))?;
        }
        tally.notes(&self.notes, places)
    }
}

/// Whether `pairs` are not too many, and each is of two of the `bands` bands, the smaller place first, is there once, and has right numbers.
fn check_pairs(pairs: &[BandPair], bands: usize) -> Result<(), Breach> {
    at_most(What::BandPair, pairs.len(), BAND_PAIRS_MAX)?;
    let mut seen = BTreeSet::new();
    for pair in pairs {
        require(pair.one < pair.other, Breach::PairOrder)?;
        // the place of `one` is smaller
        require(usize::from(pair.other) < bands, Breach::NoPlace(What::BandPair))?;
        require(seen.insert((pair.one, pair.other)), Breach::Twice(What::BandPair))?;
        let numbers = [pair.area_correlation, pair.height_correlation];
        // a NaN lies in no range
        let right = numbers.into_iter().flatten().all(|correlation| (-1.0..=1.0).contains(&correlation));
        require(right, Breach::Number(What::BandPair))?;
    }
    Ok(())
}

/// All, in ppm: no limit is that sure.
const CERTAIN_PPM: u32 = 1_000_000;

/// Whether a column of numbers went in at `at`.
fn is_number(request: &RequestOwned, at: ColumnAt) -> bool {
    request.column(at).is_some_and(|column| matches!(column.kind, KindOwned::Number { .. }))
}
