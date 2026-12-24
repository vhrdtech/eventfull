//! What the trial module says about itself.

use eventfull_module_api::{NeedsOwned, ServedOwned, SettingsGroupOwned, ShapeOwned};
use eventfull_module_trial_api::{CONTRACT, Ending, SETTINGS_MODEL, TrialSettingsOwned, VERSION};
use exact_units::Bytes;
use shrink_wrap::SerializeShrinkWrapOwned;
use ww_version::{FullVersionOwned, VersionOwned};

/// The id of the trial module's own settings group.
pub const GROUP: &str = "tech.vhrd.trial";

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
        model: SETTINGS_MODEL.to_vec(),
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
