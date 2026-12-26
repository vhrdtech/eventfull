//! The example pipelines of the guide to modules (MOD-22): one over items, one over samples, one with a text setting.
#![forbid(unsafe_code)]

mod bursts;
mod level;
mod names;

pub use bursts::{Burst, BurstSettings, Bursts, Pause, Pulse};
pub use level::{Above, Level, LevelSettings};
pub use names::{NameSettings, NameSettingsOwned, Named, NamedOwned, Names};

use eventfull_pipeline::Module;

/// The module: its pipelines and their settings.
pub fn module() -> Module {
    Module::new("org.example.pipelines", "Example pipelines", "1.0.0", "MIT OR Apache-2.0")
        .pipeline::<Bursts>()
        .pipeline::<Level>()
        .pipeline::<Names>()
}
