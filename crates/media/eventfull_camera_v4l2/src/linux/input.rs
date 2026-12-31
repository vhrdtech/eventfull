//! [V4l2Input]: the PC's cameras.

use std::path::Path;

use eventfull_camera_in::{Access, Ask, CameraInput, ControlSettingOwned, ControlValueOwned, ListedOwned, ProbeOwned, RefusalOwned};
use eventfull_v4l2_sys::Device;
use rustix::fs::{Access as Rights, access, fstat, major, minor};

use super::stream::V4l2Stream;
use crate::BACKEND;
use crate::controls::set_control;
use crate::driver::Errno;
use crate::open::{probe, set};
use crate::system::{Found, Roots, cameras, holders, listed};

/// The cameras of the PC behind Video4Linux.
#[derive(Debug, Clone, Default)]
pub struct V4l2Input {
    roots: Roots,
}

/// Whether this user may open the device file `node`: the video group, or the seat's list.
fn may_open(node: &Path) -> Access {
    match access(node, Rights::READ_OK | Rights::WRITE_OK) {
        Ok(()) => Access::Allowed,
        Err(rustix::io::Errno::ACCESS | rustix::io::Errno::PERM) => Access::Denied,
        Err(_) => Access::Unreadable,
    }
}

impl V4l2Input {
    /// The backend over the PC's own files.
    pub fn new() -> Self {
        Self::default()
    }

    /// The backend over files elsewhere, laid out as the PC's.
    pub fn at(roots: Roots) -> Self {
        Self { roots }
    }

    /// Opens the camera `id`, and makes sure the file opened is still that camera's.
    fn device(&self, id: &str) -> Result<(Found, Device), RefusalOwned> {
        let found = cameras(&self.roots).into_iter().find(|found| found.camera.id == id);
        let found = found.ok_or_else(|| RefusalOwned::NoSuchCamera { id: id.to_owned() })?;
        let refused = |error: std::io::Error| match Errno::from(error) {
            Errno::NOENT => RefusalOwned::Gone,
            errno => self.told(&found, errno.refusal("open")),
        };
        let device = Device::open(&found.node).map_err(refused)?;
        let opened = fstat(&device).map_err(|errno| Errno(errno.raw_os_error()).refusal("fstat"))?.st_rdev;
        if [major(opened), minor(opened)] != found.numbers {
            return Err(RefusalOwned::Gone);
        }
        Ok((found, device))
    }

    /// `refusal`, naming who has the camera when it is busy.
    fn told(&self, found: &Found, refusal: RefusalOwned) -> RefusalOwned {
        if !matches!(refusal, RefusalOwned::Busy { .. }) {
            return refusal;
        }
        let own = std::process::id();
        let holders = holders(&self.roots, std::slice::from_ref(&found.node)).remove(&found.node).unwrap_or_default();
        RefusalOwned::Busy {
            holders: holders.into_iter().filter(|holder| holder.process != own).collect(),
        }
    }
}

impl CameraInput for V4l2Input {
    type Stream = V4l2Stream;

    fn backend(&self) -> &'static str {
        BACKEND
    }

    fn cameras(&self) -> Result<Vec<ListedOwned>, RefusalOwned> {
        Ok(listed(&self.roots, may_open))
    }

    fn probe(&self, id: &str) -> Result<ProbeOwned, RefusalOwned> {
        let (found, device) = self.device(id)?;
        probe(&device, found.camera)
    }

    fn open(&self, id: &str, ask: Ask) -> Result<V4l2Stream, RefusalOwned> {
        let (found, device) = self.device(id)?;
        let opened = set(&device, ask).and_then(|set| V4l2Stream::open(id, device, set));
        opened.map_err(|refusal| self.told(&found, refusal))
    }

    fn set_control(&self, id: &str, control: u32, setting: &ControlSettingOwned) -> Result<ControlValueOwned, RefusalOwned> {
        let (_, device) = self.device(id)?;
        set_control(&device, control, setting)
    }
}
