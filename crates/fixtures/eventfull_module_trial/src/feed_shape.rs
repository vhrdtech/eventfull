//! What the modules of the feed's trial contract say about themselves.

use eventfull_module_api::{NeedsOwned, ServedOwned, ShapeOwned};
use eventfull_module_trial_api::{FEED_CONTRACT, VERSION};
use ww_version::{FullVersionOwned, VersionOwned};

/// The shape of a module that serves the feed's trial contract, honest or not.
pub fn feed_shape() -> ShapeOwned {
    ShapeOwned {
        module: "tech.vhrd.trial.feed".into(),
        label: "Feed trial".into(),
        version: "1.0.0".into(),
        licence: "MIT OR Apache-2.0".into(),
        serves: vec![ServedOwned {
            contract: FullVersionOwned {
                crate_id: FEED_CONTRACT.id.into(),
                version: VersionOwned::new(0, 0, 0),
            },
            wire: VERSION,
            about: vec![],
        }],
        groups: vec![],
        needs: NeedsOwned::default(),
        entries: vec![],
    }
}
