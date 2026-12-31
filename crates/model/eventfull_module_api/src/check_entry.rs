//! The menu entries of a shape from bytes nobody vouches for.
//!
//! A kind that this version does not know is no fault: the shape is taken, and the host leaves that entry off.

use shrink_wrap::prelude::RefVec;

use crate::check::{at_most, is_label, once, text};
use crate::contract::CALL_CONTRACT;
use crate::entry::{Column, Entry, Fits, ItemType, Place, Runs};
use crate::error::{Part, ShapeError};
use crate::limits::{
    ARGUMENTS_MAX, ENTRY_COLUMNS_MAX, FIT_TYPES_MAX, FITS_MAX, HELP_MAX, ID_MAX, LABEL_MAX, MENU_ENTRIES_MAX, NAME_MAX, PLACES_MAX,
};
use crate::shape::Shape;

impl Shape<'_> {
    /// Checks the menu entries, once the contracts served are checked.
    pub(crate) fn check_entries(&self) -> Result<(), ShapeError> {
        at_most(Part::Entries, self.entries.len(), MENU_ENTRIES_MAX)?;
        for (n, entry) in self.entries.iter().enumerate() {
            let entry = entry?;
            entry.check()?;
            let needed = match &entry.runs {
                Runs::Work { contract, .. } => Some((Part::Work, *contract)),
                Runs::Call { .. } => Some((Part::Call, CALL_CONTRACT)),
                Runs::Panel { .. } | Runs::Host { .. } | Runs::Newer(_) => None,
            };
            if let Some((part, contract)) = needed
                && !self.serves.iter().any(|served| served.is_ok_and(|s| s.contract.crate_id == contract))
            {
                return Err(ShapeError::NotServed(part));
            }
            once(Part::EntryId, self.entries.iter().take(n).map(|e| Ok(e?.id)), entry.id)?;
        }
        Ok(())
    }
}

impl Entry<'_> {
    fn check(&self) -> Result<(), ShapeError> {
        name(Part::EntryId, self.id)?;
        text(Part::EntryLabel, self.label, LABEL_MAX)?;
        text(Part::Help, self.help, HELP_MAX)?;
        at_most(Part::Places, self.places.len(), PLACES_MAX)?;
        if self.places.is_empty() {
            return Err(ShapeError::Empty(Part::Places));
        }
        for place in self.places.iter() {
            place?.check()?;
        }
        self.runs.check()
    }
}

impl Place<'_> {
    fn check(&self) -> Result<(), ShapeError> {
        match self {
            Self::Modules | Self::Newer(_) => Ok(()),
            Self::Lane { fits } | Self::Selection { fits } => check_fits(fits),
            Self::Table { columns } => {
                at_most(Part::Columns, columns.len(), ENTRY_COLUMNS_MAX)?;
                for column in columns.iter() {
                    column?.check()?;
                }
                Ok(())
            }
            Self::Device { api, wire: _ } => name(Part::DeviceApi, api),
        }
    }
}

fn check_fits(fits: &RefVec<'_, Fits<'_>>) -> Result<(), ShapeError> {
    at_most(Part::Fits, fits.len(), FITS_MAX)?;
    for kind in fits.iter() {
        match kind? {
            Fits::Events { types } => {
                at_most(Part::ItemType, types.len(), FIT_TYPES_MAX)?;
                for ty in types.iter() {
                    ty?.check()?;
                }
            }
            Fits::Series { elements } => {
                at_most(Part::Fits, elements.len(), FIT_TYPES_MAX)?;
                for element in elements.iter() {
                    element?;
                }
            }
            Fits::Newer(_) => {}
        }
    }
    Ok(())
}

impl ItemType<'_> {
    fn check(&self) -> Result<(), ShapeError> {
        text(Part::ItemType, self.crate_id, NAME_MAX)?;
        text(Part::ItemType, self.path, NAME_MAX)
    }
}

impl Column<'_> {
    fn check(&self) -> Result<(), ShapeError> {
        text(Part::Columns, self.name, NAME_MAX)?;
        if self.unit.is_empty() {
            Ok(())
        } else {
            text(Part::Columns, self.unit, NAME_MAX)
        }
    }
}

impl Runs<'_> {
    fn check(&self) -> Result<(), ShapeError> {
        match self {
            Self::Panel { id } => name(Part::Panel, id),
            Self::Work { contract, name: work } => {
                name(Part::Work, contract)?;
                name(Part::Work, work)
            }
            Self::Host { command, arguments, takes_clicked: _ } => {
                at_most(Part::Command, command.len(), ID_MAX)?;
                if !command.split('.').all(is_label) {
                    return Err(ShapeError::Id(Part::Command));
                }
                at_most(Part::Arguments, arguments.len(), ARGUMENTS_MAX)
            }
            Self::Call { name: call, effect: _ } => name(Part::Call, call),
            Self::Newer(_) => Ok(()),
        }
    }
}

/// Whether `name` has the form of one part of an id.
fn name(part: Part, name: &str) -> Result<(), ShapeError> {
    at_most(part, name.len(), ID_MAX)?;
    if is_label(name) { Ok(()) } else { Err(ShapeError::Id(part)) }
}
