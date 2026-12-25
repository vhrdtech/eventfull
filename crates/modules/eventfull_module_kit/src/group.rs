//! Groups of settings, as an author writes them and as they travel.

use eventfull_module_api::{GroupValueOwned, SettingsGroupOwned};
use shrink_wrap::prelude::*;

/// A group of settings: one struct with an id.
pub trait Group: SerializeShrinkWrapOwned + DeserializeShrinkWrapOwned + Default {
    /// Its id. That of a module's own group is the module's id, or starts with it and a dot.
    const ID: &'static str;
    /// Its name in a window.
    const LABEL: &'static str;
    /// Its fields and their docs, from which an app builds the form: `ww_api::type_bundle!(crate::MySettings)`, in a crate
    /// whose manifest has `[package.metadata.wire_weaver]` with its `wire` version.
    const MODEL: &'static [u8];

    /// Checks what the types cannot say.
    ///
    /// # Errors
    ///
    /// The field that cannot be used, and why, as a sentence.
    fn check(&self) -> Result<(), (&'static str, String)> {
        Ok(())
    }
}

/// A setting that cannot be used. Each contract has an error for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// The id of its group.
    pub group: &'static str,
    /// The name of the field, empty for the whole group.
    pub field: String,
    /// Why, as a sentence.
    pub reason: String,
}

impl Refused {
    /// A field of `G` that cannot be used; `reason` is a sentence.
    pub fn of<G: Group>(field: &str, reason: impl Into<String>) -> Self {
        Self { group: G::ID, field: field.to_owned(), reason: reason.into() }
    }
}

/// The group as a module's shape describes it, with its defaults.
///
/// # Errors
///
/// Defaults that cannot be written as bytes: a fault of the group.
pub fn describe<G: Group>() -> Result<SettingsGroupOwned, shrink_wrap::Error> {
    Ok(SettingsGroupOwned {
        id: G::ID.to_owned(),
        label: G::LABEL.to_owned(),
        model: G::MODEL.to_vec(),
        initial: G::default().to_ww_bytes_owned()?,
    })
}

/// `group` as a request holds it.
///
/// # Errors
///
/// Values that cannot be written as bytes.
pub fn value<G: Group>(group: &G) -> Result<GroupValueOwned, shrink_wrap::Error> {
    Ok(GroupValueOwned { group: G::ID.to_owned(), value: group.to_ww_bytes_owned()? })
}

/// The group `G` out of the `settings` of a request, checked. A host sends every group that was named.
///
/// # Errors
///
/// A group that was not sent, bytes that are no such group, or a field that cannot be used.
pub fn read<G: Group>(settings: &[GroupValueOwned]) -> Result<G, Refused> {
    let given = settings.iter().find(|given| given.group == G::ID);
    let given = given.ok_or_else(|| Refused::of::<G>("", "The settings were not sent."))?;
    let group = G::from_ww_bytes_owned(&given.value).map_err(|e| Refused::of::<G>("", format!("The settings cannot be read: {e:?}.")))?;
    group.check().map_err(|(field, reason)| Refused::of::<G>(field, reason))?;
    Ok(group)
}
