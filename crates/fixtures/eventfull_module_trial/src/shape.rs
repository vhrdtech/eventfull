//! What the trial module says about itself.

use eventfull_module_api::{
    CALL_CONTRACT, ColumnOwned, Effect, Element, EntryOwned, FitsOwned, ItemTypeOwned, NeedsOwned, PermissionKindOwned, PermissionOwned,
    PlaceOwned, RunsOwned, ServedOwned, SettingsGroupOwned, ShapeOwned,
};
use eventfull_module_trial_api::{CONTRACT, Ending, SETTINGS_MODEL, TrialSettingsOwned, VERSION};
use exact_units::Bytes;
use shrink_wrap::SerializeShrinkWrapOwned;
use ww_si::Second;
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
        pause: Second::milli(5u8),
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
        serves: vec![
            ServedOwned {
                contract: FullVersionOwned {
                    crate_id: CONTRACT.id.into(),
                    version: VersionOwned::new(0, 0, 0),
                },
                wire: VERSION,
                about: vec![],
            },
            calls(),
        ],
        groups: vec![group()],
        needs: NeedsOwned {
            permissions: vec![
                PermissionOwned {
                    kind: PermissionKindOwned::Memory(Bytes::new(256 << 20)),
                    required: false,
                    reason: "Large tables stay in memory.".into(),
                },
                PermissionOwned {
                    kind: PermissionKindOwned::TemporaryFiles(Bytes::new(16 << 20)),
                    required: false,
                    reason: "Tables larger than that wait on the disk.".into(),
                },
            ],
            ..NeedsOwned::default()
        },
        entries: entries(),
    }
}

/// The contract of the call that a menu entry makes. The trial module answers no call: only what it says is read.
fn calls() -> ServedOwned {
    ServedOwned {
        contract: FullVersionOwned {
            crate_id: CALL_CONTRACT.into(),
            version: VersionOwned::new(0, 0, 0),
        },
        wire: VERSION,
        about: vec![],
    }
}

/// The menu entries of the trial module: every kind of place and of run once.
fn entries() -> Vec<EntryOwned> {
    let frames = FitsOwned::Events {
        types: vec![ItemTypeOwned {
            crate_id: "trial_items".into(),
            path: "bus::Frame".into(),
            wire: VERSION,
        }],
    };
    let samples = FitsOwned::Series { elements: vec![Element::I16, Element::F32] };
    let load = ColumnOwned { name: "load current".into(), unit: "mA".into() };
    vec![
        EntryOwned {
            id: "count".into(),
            label: "Count the frames".into(),
            help: "Counts the frames of the lane, or of what is selected in it.".into(),
            places: vec![
                PlaceOwned::Lane { fits: vec![frames, samples] },
                PlaceOwned::Selection { fits: vec![] },
                PlaceOwned::Modules,
            ],
            group: 0,
            runs: RunsOwned::Work { contract: CONTRACT.id.into(), name: "count".into() },
        },
        EntryOwned {
            id: "open-table".into(),
            label: "Open the table beside the lanes".into(),
            help: "Asks the app to show the table in a tile of its own.".into(),
            places: vec![PlaceOwned::Table { columns: vec![load] }],
            group: 0,
            runs: RunsOwned::Host {
                command: "table.open-beside".into(),
                arguments: vec![1, 2, 3],
                takes_clicked: true,
            },
        },
        EntryOwned {
            id: "panel".into(),
            label: "Show the state of the device".into(),
            help: "Opens a panel with the state of the device, read once a second.".into(),
            places: vec![PlaceOwned::Device { api: "trial_device_api".into(), wire: VERSION }],
            group: 1,
            runs: RunsOwned::Panel { id: "state".into() },
        },
        EntryOwned {
            id: "forget".into(),
            label: "Forget what was counted".into(),
            help: "Sets the counters of the module back. The counts are lost.".into(),
            places: vec![PlaceOwned::Modules],
            group: 1,
            runs: RunsOwned::Call { name: "forget".into(), effect: Effect::Destructive },
        },
    ]
}
