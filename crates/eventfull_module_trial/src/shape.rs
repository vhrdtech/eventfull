//! What the trial module says about itself.

use eventfull_module_api::{NeedsOwned, ServedOwned, SettingsGroupOwned, ShapeOwned};
use eventfull_module_trial_api::bundle::SOURCE_BUNDLE;
use eventfull_module_trial_api::{CONTRACT, Ending, TrialSettingsOwned, VERSION};
use exact_units::Bytes;
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};
use ww_self::ApiBundleOwned;
use ww_version::{FullVersionOwned, VersionOwned};

/// The id of the trial module's own settings group.
pub const GROUP: &str = "tech.vhrd.trial";

/// The model of the group: a bundle whose root names the struct and has no items.
fn model() -> Vec<u8> {
    // TODO(MOD-6): ww_api::type_bundle!(eventfull_module_trial_api::TrialSettings)
    let Ok(mut bundle) = ApiBundleOwned::from_ww_bytes_owned(SOURCE_BUNDLE) else {
        return vec![];
    };
    bundle.root.trait_name = "TrialSettings".into();
    bundle.root.items.clear();
    bundle.to_ww_bytes_owned().unwrap_or_default()
}

/// The settings group of the trial module, with its defaults.
pub fn group() -> SettingsGroupOwned {
    let initial = TrialSettingsOwned {
        separator: ",".into(),
        digits: None,
        header: true,
        ending: Ending::Lf,
    };
    SettingsGroupOwned {
        id: GROUP.into(),
        label: "Text".into(),
        model: model(),
        initial: initial.to_ww_bytes_owned().unwrap_or_default(),
    }
}

/// The shape of the trial module.
pub fn shape() -> ShapeOwned {
    ShapeOwned {
        module: "tech.vhrd.trial".into(),
        label: "Trial".into(),
        version: "1.0.0".into(),
        licence: "MIT OR Apache-2.0".into(),
        serves: vec![ServedOwned {
            contract: FullVersionOwned {
                crate_id: CONTRACT.id.into(),
                version: VersionOwned::new(0, 0, 0),
            },
            wire: VERSION,
            about: vec![],
        }],
        groups: vec![group()],
        needs: NeedsOwned { memory: Some(Bytes::new(256 << 20)), ..NeedsOwned::default() },
    }
}
