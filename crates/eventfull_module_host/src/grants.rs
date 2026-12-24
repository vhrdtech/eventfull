//! What the person granted a module.

use eventfull_module_api::{PermissionKindOwned, ShapeOwned};
use exact_units::Bytes;

/// The person's own act: a press of the button in the app's dialog that names the module and what it asks for.
///
/// An app makes one in that one place, so a review finds every other use by the name of
/// [by_the_person](Self::by_the_person). Never make one for a script, a command, an agent or a test of an app's dialog.
/// The core can't prove who pressed: a program with the person's rights can change the kept list itself.
#[derive(Debug)]
#[non_exhaustive]
pub struct PersonsAct;

impl PersonsAct {
    /// The person did it, just now, in front of the app.
    pub const fn by_the_person() -> Self {
        Self
    }
}

/// What the person granted one module. The default is nothing.
///
/// Devices are not here yet: the first contract that gives them adds them, by what a device is and not by its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Grants {
    /// The most memory. `None`: what the host gives by itself.
    pub memory: Option<Bytes<u64>>,
    /// The most bytes in files it writes while it works, all together. `None`: it writes no file.
    pub temporary_files: Option<Bytes<u64>>,
    /// Computing on the GPU.
    pub gpu: bool,
    /// Network connections.
    pub network: bool,
    /// Running where this system can't keep it out of the person's files: Windows, macOS, Linux without Landlock. The dialog
    /// asks for it apart, with a clear warning: the module then reaches all the person can. [start](crate::start) refuses it
    /// without. It counts on the PC it was given on, so an app keeps its list per PC.
    pub unprotected: bool,
}

impl Grants {
    /// Whether `kind` is granted. Memory and files are with the amount asked for or more. A device never is, nor a kind that this
    /// app does not know.
    pub fn covers(&self, kind: &PermissionKindOwned) -> bool {
        match kind {
            PermissionKindOwned::Memory(asked) => self.memory.is_some_and(|granted| *asked <= granted),
            PermissionKindOwned::TemporaryFiles(asked) => self.temporary_files.is_some_and(|granted| *asked <= granted),
            PermissionKindOwned::Gpu => self.gpu,
            PermissionKindOwned::Network => self.network,
            PermissionKindOwned::Device(_) | PermissionKindOwned::Newer(_) => false,
        }
    }

    /// What `shape` can't work without and has not got. Such a module is not started.
    pub fn missing(&self, shape: &ShapeOwned) -> Vec<PermissionKindOwned> {
        let asked = shape.needs.permissions.iter();
        asked.filter(|one| one.required && !self.covers(&one.kind)).map(|one| one.kind.clone()).collect()
    }

    /// What `shape` asks for and has got, as the module is told.
    pub fn given(&self, shape: &ShapeOwned) -> Vec<PermissionKindOwned> {
        let asked = shape.needs.permissions.iter();
        asked.filter(|one| self.covers(&one.kind)).map(|one| one.kind.clone()).collect()
    }
}
