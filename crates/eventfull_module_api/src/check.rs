//! A shape from bytes nobody vouches for.

use shrink_wrap::prelude::*;

use crate::error::{Part, ShapeError};
use crate::limits::{
    ABOUT_MAX, GROUPS_MAX, ID_MAX, INITIAL_MAX, LABEL_MAX, LICENCE_MAX, MODEL_MAX, PERMISSIONS_MAX, REASON_MAX, SERVES_MAX, SHAPE_MAX,
    VERSION_MAX,
};
use crate::needs::{Device, DeviceKind, Needs, Permission, PermissionKind};
use crate::shape::{Served, SettingsGroup, Shape};

impl<'i> Shape<'i> {
    /// The shape in `bytes`, checked: every entry decodes, lengths and counts are within the limits, ids have the form
    /// of ids and are there once, and texts are safe to show. The bytes of descriptions, models and defaults are only
    /// measured: who uses them checks them.
    pub fn read(bytes: &'i [u8]) -> Result<Self, ShapeError> {
        at_most(Part::Shape, bytes.len(), SHAPE_MAX)?;
        let shape = Shape::from_ww_bytes(bytes)?;
        shape.check()?;
        Ok(shape)
    }

    fn check(&self) -> Result<(), ShapeError> {
        id(Part::Module, self.module)?;
        text(Part::Label, self.label, LABEL_MAX)?;
        text(Part::Version, self.version, VERSION_MAX)?;
        text(Part::Licence, self.licence, LICENCE_MAX)?;
        if self.serves.is_empty() {
            return Err(ShapeError::ServesNothing);
        }
        at_most(Part::Serves, self.serves.len(), SERVES_MAX)?;
        for (n, served) in self.serves.iter().enumerate() {
            let served = served?;
            served.check()?;
            once(
                Part::Contract,
                self.serves.iter().take(n).map(|s| Ok(s?.contract.crate_id)),
                served.contract.crate_id,
            )?;
        }
        at_most(Part::Groups, self.groups.len(), GROUPS_MAX)?;
        for (n, group) in self.groups.iter().enumerate() {
            let group = group?;
            group.check()?;
            once(Part::GroupId, self.groups.iter().take(n).map(|g| Ok(g?.id)), group.id)?;
        }
        self.needs.check()
    }
}

impl Served<'_> {
    fn check(&self) -> Result<(), ShapeError> {
        at_most(Part::Contract, self.contract.crate_id.len(), ID_MAX)?;
        if !is_label(self.contract.crate_id) {
            return Err(ShapeError::Id(Part::Contract));
        }
        for extra in [self.contract.version.pre, self.contract.version.build].into_iter().flatten() {
            text(Part::Contract, extra, VERSION_MAX)?;
        }
        at_most(Part::About, self.about.len(), ABOUT_MAX)
    }
}

impl SettingsGroup<'_> {
    fn check(&self) -> Result<(), ShapeError> {
        id(Part::GroupId, self.id)?;
        text(Part::GroupLabel, self.label, LABEL_MAX)?;
        at_most(Part::Model, self.model.len(), MODEL_MAX)?;
        at_most(Part::Initial, self.initial.len(), INITIAL_MAX)
    }
}

impl Needs<'_> {
    fn check(&self) -> Result<(), ShapeError> {
        at_most(Part::Permissions, self.permissions.len(), PERMISSIONS_MAX)?;
        let (mut memory, mut files, mut gpu, mut network) = (false, false, false, false);
        for permission in self.permissions.iter() {
            let Permission { kind, required: _, reason } = permission?;
            let again = match kind {
                PermissionKind::Memory(_) => core::mem::replace(&mut memory, true),
                PermissionKind::TemporaryFiles(_) => core::mem::replace(&mut files, true),
                PermissionKind::Gpu => core::mem::replace(&mut gpu, true),
                PermissionKind::Network => core::mem::replace(&mut network, true),
                PermissionKind::Device(device) => {
                    device.check()?;
                    false
                }
                PermissionKind::Newer(_) => return Err(ShapeError::Newer(Part::Permissions)),
            };
            if again {
                return Err(ShapeError::Twice(Part::Permissions));
            }
            text(Part::Reason, reason, REASON_MAX)?;
        }
        Ok(())
    }
}

impl Device<'_> {
    fn check(&self) -> Result<(), ShapeError> {
        if matches!(self.kind, DeviceKind::Newer(_)) {
            return Err(ShapeError::Newer(Part::Permissions));
        }
        text(Part::DeviceLabel, self.label, LABEL_MAX)
    }
}

/// Whether `id` has the form of a module's or a group's id: two or more parts joined by dots, each of lower-case
/// letters, digits, `-` and `_` with a letter first, at most [ID_MAX] bytes in all.
pub fn is_id(id: &str) -> bool {
    id.len() <= ID_MAX && id.contains('.') && id.split('.').all(is_label)
}

/// Whether `group` is a group of `module` alone, not one that modules share: its id is the module's, or continues it
/// after a dot.
pub fn is_own_group(module: &str, group: &str) -> bool {
    group.strip_prefix(module).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

fn is_label(part: &str) -> bool {
    part.starts_with(|c: char| c.is_ascii_lowercase())
        && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

fn at_most(part: Part, len: usize, max: usize) -> Result<(), ShapeError> {
    if len > max {
        Err(ShapeError::TooLong { part, len, max })
    } else {
        Ok(())
    }
}

fn id(part: Part, id: &str) -> Result<(), ShapeError> {
    at_most(part, id.len(), ID_MAX)?;
    if is_id(id) { Ok(()) } else { Err(ShapeError::Id(part)) }
}

fn text(part: Part, text: &str, max: usize) -> Result<(), ShapeError> {
    at_most(part, text.len(), max)?;
    if text.trim().is_empty() {
        return Err(ShapeError::Empty(part));
    }
    if text.chars().any(misleads) {
        Err(ShapeError::Text(part))
    } else {
        Ok(())
    }
}

fn once<'a>(part: Part, mut before: impl Iterator<Item = Result<&'a str, ShapeError>>, id: &str) -> Result<(), ShapeError> {
    match before.find(|earlier| earlier.as_ref().map_or(true, |e| *e == id)) {
        Some(Err(cause)) => Err(cause),
        Some(Ok(_)) => Err(ShapeError::Twice(part)),
        None => Ok(()),
    }
}

/// Whether a character could make a text in a dialog read as something it is not: controls, line and paragraph
/// separators, marks and overrides of direction, and characters without a width.
pub fn misleads(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}
