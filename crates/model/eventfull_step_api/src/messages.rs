//! What a request, a plan and an answer must be, checked on both sides.

use eventfull_table_api::{
    Breach, ColumnAt, KindOwned, NAME_MAX, Places, ROWS_MAX, Role, Stored, TABLES_MAX, Tally, What, at_most, require,
};

use crate::{
    BANDS_MAX, BandOwned, FIGURES_MAX, FindingsOwned, InputInfoOwned, InputOwned, KindNeeded, MARKS_MAX, MarkAt, MarkOwned, Measure,
    OutputColumnOwned, OutputOwned, PlanOwned, Relation, RequestOwned, Rows, StepInfoOwned,
};

impl RequestOwned {
    /// Whether it is a request for the step `info`: the tables and columns it needs, in their order, and all its settings.
    /// What the settings say is for the module to check.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with it.
    pub fn check(&self, info: &StepInfoOwned) -> Result<(), Breach> {
        at_most(What::Table, self.tables.len(), TABLES_MAX)?;
        require(self.tables.is_sorted_by_key(|table| table.input), Breach::Unfit(What::Table))?;
        let known = self.tables.last().is_none_or(|table| usize::from(table.input) < info.inputs.len());
        require(known, Breach::NoPlace(What::Table))?;
        for (n, input) in info.inputs.iter().enumerate() {
            let tables = self.tables.iter().filter(|table| usize::from(table.input) == n).count();
            require(tables >= usize::from(input.tables_min), Breach::TooFew(What::Table))?;
            at_most(What::Table, tables, usize::from(input.tables_max))?;
        }
        let mut tally = Tally::default();
        for table in &self.tables {
            let input = info.inputs.get(usize::from(table.input)).ok_or(Breach::NoPlace(What::Table))?;
            table.check(input, &mut tally)?;
        }
        require(self.settings.len() == info.settings.len(), Breach::Unfit(What::Setting))?;
        let given = |id: &String| self.settings.iter().any(|group| group.group == *id);
        require(info.settings.iter().all(given), Breach::NoPlace(What::Setting))
    }

    /// The column at `at`, if there is one.
    pub fn column(&self, at: ColumnAt) -> Option<&eventfull_table_api::ColumnOwned> {
        let table = self.tables.get(usize::from(at.table))?;
        table.columns.get(usize::from(at.column)).map(|column| &column.column)
    }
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
        let mut tally = Tally::default();
        for band in &self.bands {
            band.check(request, &mut tally)?;
        }
        for mark in &self.marks {
            mark.check(request, &mut tally)?;
        }
        let columns = plan.columns();
        let places = Places { tables: &columns, bands: self.bands.len() };
        for figure in &self.figures {
            tally.text(What::Figure, &figure.name, NAME_MAX)?;
            tally.unit(&figure.unit)?;
            places.check(What::Figure, figure.place)?;
            require(figure.number.is_right(), Breach::Number(What::Figure))?;
        }
        tally.notes(&self.notes, places)
    }
}

/// Whether a column of numbers went in at `at`.
fn is_number(request: &RequestOwned, at: ColumnAt) -> bool {
    request.column(at).is_some_and(|column| matches!(column.kind, KindOwned::Number { .. }))
}

impl BandOwned {
    fn check(&self, request: &RequestOwned, tally: &mut Tally) -> Result<(), Breach> {
        if !self.name.is_empty() {
            tally.text(What::Band, &self.name, NAME_MAX)?;
        }
        let there = is_number(request, self.across) && is_number(request, self.of) && self.across.table == self.of.table;
        require(there, Breach::NoPlace(What::Band))?;
        let right = [self.place, self.width, self.height, self.area].into_iter().all(Measure::is_right);
        require(right && self.width.value >= 0.0, Breach::Number(What::Band))
    }
}

impl MarkOwned {
    fn check(&self, request: &RequestOwned, tally: &mut Tally) -> Result<(), Breach> {
        tally.text(What::Mark, &self.name, NAME_MAX)?;
        require(is_number(request, self.across), Breach::NoPlace(What::Mark))?;
        let right = match self.at {
            MarkAt::Point(place) => place.is_finite(),
            MarkAt::Region(region) => region.is_right(),
            MarkAt::Unknown(_) => return Err(Breach::Newer(What::Mark)),
        };
        require(right, Breach::Number(What::Mark))
    }
}

impl Measure {
    /// Whether both numbers are finite and the error is not below 0.
    pub fn is_right(self) -> bool {
        self.value.is_finite() && self.error.is_none_or(|error| error.is_finite() && error >= 0.0)
    }
}
