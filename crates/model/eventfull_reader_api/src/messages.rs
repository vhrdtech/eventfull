//! What a request and an answer must be, checked on both sides.

use std::collections::BTreeSet;

use eventfull_table_api::{
    Breach, ColumnOwned, Expected, KindOwned, NAME_MAX, NoteOwned, Places, ROWS_MAX, Role, SENTENCE_MAX, Stored, TABLES_MAX, Tally, What,
    at_most, require,
};

use crate::{
    AXES_MAX, AxisOwned, AxisPlacesOwned, Extent, FILE_NAME_MAX, FileHeadOwned, FileInfoOwned, FoundOwned, HEAD_BYTES_MAX, LEFT_OUT_MAX,
    LeftOutOwned, PLACES_MAX, PartOwned, PartShapeOwned, RECORDINGS_MAX, ReadBreach, ReaderInfoOwned, RecognisedOwned, RequestOwned,
    RestOwned, Sure,
};

impl FileInfoOwned {
    /// Whether its name is one, without a folder. It may hold characters that mislead: it is a name on a disk.
    ///
    /// # Errors
    ///
    /// The name is empty, too long, or has a folder in it.
    pub fn check(&self) -> Result<(), ReadBreach> {
        let right = !self.name.is_empty() && self.name.len() <= FILE_NAME_MAX && !self.name.contains(['/', '\\', '\0']);
        if right { Ok(()) } else { Err(ReadBreach::FileName) }
    }
}

impl FileHeadOwned {
    /// Whether it has as many first bytes as it must.
    ///
    /// # Errors
    ///
    /// The name is none, or the bytes are more or fewer.
    pub fn check(&self) -> Result<(), ReadBreach> {
        self.file.check()?;
        let due = self.file.size.min(HEAD_BYTES_MAX as u64);
        let given = self.head.len() as u64;
        if given == due {
            Ok(())
        } else {
            Err(ReadBreach::Given { given, asked: due })
        }
    }
}

impl RequestOwned {
    /// Whether it is a request for the reader `info`, with all its settings. What they say is for the module to check.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with it.
    pub fn check(&self, info: &ReaderInfoOwned) -> Result<(), ReadBreach> {
        self.file.check()?;
        require(self.settings.len() == info.settings.len(), Breach::Unfit(What::Setting))?;
        let given = |id: &String| self.settings.iter().any(|group| group.group == *id);
        require(info.settings.iter().all(given), Breach::NoPlace(What::Setting))?;
        Ok(())
    }
}

impl RecognisedOwned {
    /// Whether it can be the answer of a module with so many `readers`.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with it.
    pub fn check(&self, readers: usize) -> Result<(), Breach> {
        at_most(What::Guess, self.guesses.len(), readers)?;
        let (mut tally, mut known) = (Tally::default(), BTreeSet::new());
        for guess in &self.guesses {
            require(usize::from(guess.reader) < readers, Breach::NoPlace(What::Guess))?;
            require(known.insert(guess.reader), Breach::Twice(What::Guess))?;
            require(!matches!(guess.sure, Sure::Unknown(_)), Breach::Newer(What::Guess))?;
            tally.text(What::Guess, &guess.reason, SENTENCE_MAX)?;
        }
        Ok(())
    }
}

impl FoundOwned {
    /// Whether it can be what a file of `size` bytes holds.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with it.
    pub fn check(&self, size: u64) -> Result<(), Breach> {
        require(!self.parts.is_empty() || !self.recordings.is_empty(), Breach::TooFew(What::Table))?;
        at_most(What::Table, self.parts.len(), TABLES_MAX)?;
        at_most(What::Recording, self.recordings.len(), RECORDINGS_MAX)?;
        let (mut tally, mut places) = (Tally::default(), 0);
        for part in &self.parts {
            tally.text(What::Table, &part.name, NAME_MAX)?;
            tally.conditions(&part.conditions)?;
            tally.columns(&part.columns().iter().collect::<Vec<_>>())?;
            part.check_size(&mut tally, &mut places)?;
        }
        for recording in &self.recordings {
            recording.check(&mut tally)?;
        }
        check_said(&mut tally, &self.notes, &self.left_out, &self.columns(), size)
    }

    /// How many columns each part has in its blocks.
    pub(crate) fn columns(&self) -> Vec<usize> {
        self.parts.iter().map(|part| part.columns().len()).collect()
    }
}

impl RestOwned {
    /// Whether it can be the end of a file of `size` bytes whose parts have so many `columns` each.
    pub(crate) fn check(&self, size: u64, columns: &[usize]) -> Result<(), Breach> {
        check_said(&mut Tally::default(), &self.notes, &self.left_out, columns, size)
    }
}

fn check_said(tally: &mut Tally, notes: &[NoteOwned], left_out: &[LeftOutOwned], columns: &[usize], size: u64) -> Result<(), Breach> {
    tally.notes(notes, Places { tables: columns, bands: 0 })?;
    at_most(What::LeftOut, left_out.len(), LEFT_OUT_MAX)?;
    for one in left_out {
        tally.text(What::LeftOut, &one.text, SENTENCE_MAX)?;
        require(one.at.is_none_or(|at| at.is_within(size)), Breach::NoPlace(What::LeftOut))?;
    }
    Ok(())
}

impl Extent {
    /// Whether it lies within a file of `size` bytes.
    pub fn is_within(self, size: u64) -> bool {
        self.at.checked_add(self.len).is_some_and(|end| end <= size)
    }
}

impl PartOwned {
    /// The columns its blocks have: a table's own, for a grid one with its cells, or two for complex ones.
    pub fn columns(&self) -> Vec<ColumnOwned> {
        match &self.shape {
            PartShapeOwned::Table { columns, .. } => columns.clone(),
            PartShapeOwned::Grid { cells, .. } => {
                let column = |name: String| ColumnOwned {
                    name,
                    unit: cells.unit.clone(),
                    role: Role::Measured,
                    kind: KindOwned::Number { stored: cells.stored },
                };
                let mut columns = vec![column(cells.name.clone())];
                if cells.complex {
                    // told apart by a name of their own, which no person sees; a long name stays within the limit
                    columns.push(column("imaginary part".to_owned()));
                    if let Some(real) = columns.first_mut()
                        && real.name == "imaginary part"
                    {
                        "real part".clone_into(&mut real.name);
                    }
                }
                columns
            }
            PartShapeOwned::Unknown(_) => Vec::new(),
        }
    }

    /// How many rows its blocks have together, where known. A grid has one per cell.
    pub fn rows(&self) -> Option<u64> {
        match &self.shape {
            PartShapeOwned::Table { rows, .. } => *rows,
            PartShapeOwned::Grid { axes, .. } => Some(axes.iter().fold(1, |cells: u64, axis| cells.saturating_mul(axis.places.len()))),
            PartShapeOwned::Unknown(_) => None,
        }
    }

    /// What its blocks must be, as the part at `at`.
    pub(crate) fn expected(&self, at: u16) -> Expected {
        Expected::new(at, &self.columns(), self.rows())
    }

    fn check_size(&self, tally: &mut Tally, places: &mut usize) -> Result<(), Breach> {
        if let PartShapeOwned::Grid { axes, cells } = &self.shape {
            require(!axes.is_empty(), Breach::TooFew(What::Axis))?;
            at_most(What::Axis, axes.len(), AXES_MAX)?;
            require(!matches!(cells.stored, Stored::Unknown(_)), Breach::Newer(What::Column))?;
            let mut names = BTreeSet::new();
            for axis in axes {
                tally.text(What::Axis, &axis.name, NAME_MAX)?;
                require(names.insert(&axis.name), Breach::Twice(What::Axis))?;
                tally.unit(&axis.unit)?;
                axis.check()?;
                if let AxisPlacesOwned::Listed(listed) = &axis.places {
                    *places = places.saturating_add(listed.len());
                    at_most(What::Axis, *places, PLACES_MAX)?;
                }
            }
        }
        let has = self.rows().unwrap_or(0);
        require(has <= ROWS_MAX, Breach::TooMany { what: What::Row, has, max: ROWS_MAX })
    }
}

impl AxisOwned {
    /// Whether its places are finite and rise or fall all the way.
    fn check(&self) -> Result<(), Breach> {
        require(!matches!(self.places, AxisPlacesOwned::Unknown(_)), Breach::Newer(What::Axis))?;
        require(!self.places.is_empty(), Breach::TooFew(What::Axis))?;
        let right = match &self.places {
            AxisPlacesOwned::Regular { first, step, count } => {
                first.is_finite() && *step != 0.0 && (first + step * f64::from(*count)).is_finite()
            }
            AxisPlacesOwned::Listed(listed) => {
                listed.iter().all(|place| place.is_finite()) && (listed.is_sorted_by(|a, b| a < b) || listed.is_sorted_by(|a, b| a > b))
            }
            AxisPlacesOwned::Unknown(_) => false,
        };
        require(right, Breach::Number(What::Axis))
    }
}

impl AxisPlacesOwned {
    /// How many there are.
    pub const fn len(&self) -> u64 {
        match self {
            Self::Regular { count, .. } => *count as u64,
            Self::Listed(listed) => listed.len() as u64,
            Self::Unknown(_) => 0,
        }
    }

    /// Whether there is none.
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
