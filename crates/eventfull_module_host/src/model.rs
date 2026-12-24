//! The model of a settings group: what its fields are.

use std::fmt;

use eventfull_module_api::SettingsGroupOwned;
use shrink_wrap::DeserializeShrinkWrapOwned;
use ww_self::{ApiBundleOwned, TypeOwned, ValueOwned};

/// The type of a settings group and its defaults, as its module gives them.
#[derive(Debug, Clone)]
pub struct GroupModel {
    /// The group's id.
    id: String,
    /// The types the group's struct reaches.
    bundle: ApiBundleOwned,
    /// The struct itself.
    ty: TypeOwned,
    /// The module's defaults.
    defaults: ValueOwned,
}

impl GroupModel {
    /// Reads the model and the defaults of `group`, which come from the module.
    ///
    /// # Errors
    ///
    /// Bytes that are no bundle, a bundle that names no struct, or defaults that are not a value of it.
    pub fn read(group: &SettingsGroupOwned) -> Result<Self, ModelError> {
        let bundle = ApiBundleOwned::from_ww_bytes_owned(&group.model).map_err(ModelError::Bundle)?;
        let ty = described_type(&bundle).ok_or(ModelError::NoType)?;
        let defaults =
            ValueOwned::des_shrink_wrap_dyn(&group.initial, &ty, &bundle).map_err(|cause| ModelError::Defaults(cause.to_string()))?;
        Ok(Self { id: group.id.clone(), bundle, ty, defaults })
    }

    /// The group's id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The types the group's struct reaches: what [ww_json::Codec] takes.
    pub const fn bundle(&self) -> &ApiBundleOwned {
        &self.bundle
    }

    /// The group's struct.
    pub const fn ty(&self) -> &TypeOwned {
        &self.ty
    }

    /// The module's defaults.
    pub const fn defaults(&self) -> &ValueOwned {
        &self.defaults
    }
}

/// The struct a bundle of one type describes: the root names it and has no items.
fn described_type(bundle: &ApiBundleOwned) -> Option<TypeOwned> {
    let name = &bundle.root.trait_name;
    if !bundle.root.items.is_empty() {
        return None;
    }
    let own = |ty: &TypeOwned| matches!(ty, TypeOwned::Struct(item) if item.crate_idx.0 == 0 && item.is_named(name));
    (0u32..).zip(&bundle.types).find_map(|(at, _)| match bundle.get_ty(at) {
        Ok((ty, _)) if own(ty) => Some(ty.clone()),
        _ => None,
    })
}

/// Why the model of a settings group can't be used.
#[derive(Debug)]
#[non_exhaustive]
pub enum ModelError {
    /// The bytes are no model.
    Bundle(shrink_wrap::Error),
    /// The model describes no struct.
    NoType,
    /// The defaults are not a value of the struct, with what is wrong.
    Defaults(String),
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bundle(_) => f.write_str("the model of the settings can't be read"),
            Self::NoType => f.write_str("the model of the settings describes no struct"),
            Self::Defaults(what) => write!(f, "the defaults of the settings don't fit their model: {what}"),
        }
    }
}

impl std::error::Error for ModelError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Bundle(cause) => Some(cause),
            Self::NoType | Self::Defaults(_) => None,
        }
    }
}
