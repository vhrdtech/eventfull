//! The model of a settings group: what its fields are.

use std::collections::BTreeSet;
use std::fmt;

use eventfull_module_api::{INITIAL_MAX, MODEL_MAX, SettingsGroupOwned, misleads};
use shrink_wrap::DeserializeShrinkWrapOwned;
use ww_json::Codec;
use ww_self::generics::prepare;
use ww_self::visit::{self, Visit};
use ww_self::{ApiBundleOwned, FieldsOwned, FieldsValueOwned, TypeOwned, ValueOwned, VariantOwned};

use crate::layers::{WHY_SHOWN_MAX, object_fields, shown};

/// The keys a settings file sets in place of a value (`{ unset_to_none = true }`): no field can have such a name.
pub(crate) const UNSET_TO_NONE: &str = "unset_to_none";
/// See [UNSET_TO_NONE]: keeps the value of the layer below.
pub(crate) const USE_PARENT: &str = "use_parent";

/// The most memory the defaults of one group take, in bytes. A type can make a large value of no bytes at all, and every
/// group of a module keeps its own.
const DEFAULTS_MAX: usize = 1 << 20;

/// The longest name of a field or a variant, in bytes. The path of a field repeats the names above it.
const NAME_MAX: usize = 128;

/// What failed underneath, as a text of its own: the messages of ww_self repeat names that the module chose.
type Cause = Box<dyn std::error::Error + Send + Sync>;

/// `why` as a [Cause], cut and made harmless.
fn cause(why: impl fmt::Display) -> Cause {
    shown(&why.to_string(), WHY_SHOWN_MAX).into()
}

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
    /// Bytes that are too many or no bundle, types that don't hold together, a name of a field or a variant that is too
    /// long or hides characters, a bundle that names no struct of named fields, or defaults that are not a value of it,
    /// take too much memory or have no text.
    pub fn read(group: &SettingsGroupOwned) -> Result<Self, ModelError> {
        if group.model.len() > MODEL_MAX || group.initial.len() > INITIAL_MAX {
            return Err(ModelError::TooLong);
        }
        let mut bundle = ApiBundleOwned::from_ww_bytes_owned(&group.model).map_err(ModelError::Bundle)?;
        // everything that walks the types relies on this check: indices, cycles, depth, generic uses
        prepare(&mut bundle).map_err(|why| ModelError::Types(cause(why)))?;
        check_names(&bundle)?;
        let ty = described_type(&bundle).ok_or(ModelError::NoType)?;
        let defaults = ValueOwned::des_shrink_wrap_dyn(&group.initial, &ty, &bundle).map_err(|why| ModelError::Defaults(cause(why)))?;
        if memory(&defaults) > DEFAULTS_MAX {
            return Err(ModelError::DefaultsTooLarge);
        }
        // a value that can't be written, as one of a type this host has no definition of, could never reach the module
        defaults.ser_shrink_wrap_dyn(&ty, &bundle).map_err(|why| ModelError::Defaults(cause(why)))?;
        let model = Self { id: group.id.clone(), bundle, ty, defaults };
        if object_fields(&model, &model.ty).is_none() {
            return Err(ModelError::NoType);
        }
        // the form shows them as text, and so does a layer that sets one of them back
        Codec::new(&model.bundle)
            .to_json(&model.defaults, &model.ty)
            .map_err(|why| ModelError::Defaults(cause(why)))?;
        Ok(model)
    }

    /// The group's id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The types the group's struct reaches: what [ww_json::Codec] takes.
    ///
    /// The names of fields and variants are checked. The documentation and the names of types are text of the module as
    /// it came: an app takes out what [misleads] and cuts it before a person sees it.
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

/// Refuses a name of a field or a variant that is too long or hides characters.
///
/// So it does with a field name that would make a path of [crate::Merged::from] ambiguous or that a settings file can't set.
fn check_names(bundle: &ApiBundleOwned) -> Result<(), ModelError> {
    let mut names = Names { refused: Ok(()) };
    for location in &bundle.types {
        names.visit_type_location(location);
    }
    names.refused
}

/// Goes over every struct and variant of the types, those inside the type of a field too.
struct Names {
    /// The first wrong name.
    refused: Result<(), ModelError>,
}

impl<'ast> Visit<'ast> for Names {
    fn visit_variant(&mut self, variant: &'ast VariantOwned) {
        if self.refused.is_ok() {
            if is_name(&variant.ident) {
                visit::visit_variant(self, variant);
            } else {
                self.refused = Err(ModelError::VariantName(name_shown(&variant.ident)));
            }
        }
    }

    fn visit_fields(&mut self, fields: &'ast FieldsOwned) {
        if self.refused.is_ok() {
            self.refused = check_field_names(fields);
            visit::visit_fields(self, fields);
        }
    }
}

/// The memory `value` takes, in bytes, without calling itself.
pub(crate) fn memory(value: &ValueOwned) -> usize {
    let mut bytes = 0_usize;
    let mut left = vec![value];
    while let Some(value) = left.pop() {
        bytes = bytes.saturating_add(size_of::<ValueOwned>());
        if let ValueOwned::Enum { variant, .. } = value {
            bytes = bytes.saturating_add(variant.len());
        }
        match value {
            ValueOwned::String(text) => bytes = bytes.saturating_add(text.len()),
            ValueOwned::Raw(raw) => bytes = bytes.saturating_add(raw.len()),
            ValueOwned::Vec(items) | ValueOwned::Array(items) | ValueOwned::Tuple(items) => left.extend(items),
            ValueOwned::Struct { fields } | ValueOwned::Enum { fields, .. } => match fields {
                FieldsValueOwned::Named(fields) => {
                    for (name, value) in fields {
                        bytes = bytes.saturating_add(size_of::<String>()).saturating_add(name.len());
                        left.push(value);
                    }
                }
                FieldsValueOwned::Unnamed(fields) => left.extend(fields),
                FieldsValueOwned::Unit => {}
            },
            ValueOwned::Option(Some(inner)) | ValueOwned::Result(Ok(inner) | Err(inner)) => left.push(inner),
            _ => {}
        }
    }
    bytes
}

/// [check_names] of one struct or variant.
fn check_field_names(fields: &FieldsOwned) -> Result<(), ModelError> {
    let FieldsOwned::Named(fields) = fields else { return Ok(()) };
    let mut seen = BTreeSet::new();
    // a relocated flag has the name of its field
    for field in fields.iter().filter(|field| !field.is_flag()) {
        let name = field.ident.as_deref().unwrap_or_default();
        if !is_name(name) || name == UNSET_TO_NONE || name == USE_PARENT || !seen.insert(name) {
            return Err(ModelError::FieldName(name_shown(name)));
        }
    }
    Ok(())
}

/// Whether a field or a variant can have this name: a short one of letters, digits, `_` and `#`, all of them seen. Some
/// letters draw nothing.
fn is_name(name: &str) -> bool {
    let is_part = |c: char| (c.is_alphanumeric() || c == '_' || c == '#') && !misleads(c);
    !name.is_empty() && name.len() <= NAME_MAX && name.chars().all(is_part)
}

/// A refused name for the person.
fn name_shown(name: &str) -> String {
    // `escape_debug` leaves a letter that draws nothing as it is
    let escaped = |c: char| {
        if misleads(c) {
            c.escape_unicode().to_string()
        } else {
            c.escape_debug().to_string()
        }
    };
    name.chars().take(NAME_SHOWN_MAX).map(escaped).collect()
}

/// The most characters of a refused name an error repeats.
const NAME_SHOWN_MAX: usize = 64;

/// Why the model of a settings group can't be used.
#[derive(Debug)]
#[non_exhaustive]
pub enum ModelError {
    /// The model or the defaults are longer than [MODEL_MAX] or [INITIAL_MAX].
    TooLong,
    /// The bytes are no model.
    Bundle(shrink_wrap::Error),
    /// The types of the model don't hold together.
    Types(Cause),
    /// A field has a name no setting can have, one longer than 128 bytes, or the name of another one.
    FieldName(String),
    /// A variant has a name longer than 128 bytes or with other characters than letters, digits and `_`.
    VariantName(String),
    /// The model describes no struct of named fields.
    NoType,
    /// The defaults are not a value of the struct, or have no text.
    Defaults(Cause),
    /// The defaults take more than 1 MiB of memory.
    DefaultsTooLarge,
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong => f.write_str("the model of the settings or its defaults are too long"),
            Self::Bundle(_) => f.write_str("the model of the settings can't be read"),
            Self::Types(_) => f.write_str("the types in the model of the settings don't hold together"),
            Self::FieldName(name) => write!(f, "the model of the settings has a field that can't be named `{name}`"),
            Self::VariantName(name) => write!(f, "the model of the settings has a choice that can't be named `{name}`"),
            Self::NoType => f.write_str("the model of the settings describes no struct"),
            Self::Defaults(_) => f.write_str("the defaults of the settings don't fit their model"),
            Self::DefaultsTooLarge => write!(f, "the defaults of the settings take more than {} KiB of memory", DEFAULTS_MAX >> 10),
        }
    }
}

impl std::error::Error for ModelError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Bundle(cause) => Some(cause),
            Self::Types(cause) | Self::Defaults(cause) => Some(&**cause),
            Self::TooLong | Self::FieldName(_) | Self::VariantName(_) | Self::NoType | Self::DefaultsTooLarge => None,
        }
    }
}
