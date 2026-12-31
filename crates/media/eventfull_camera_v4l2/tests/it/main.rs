//! Tests of the Video4Linux backend on answers written by hand from the kernel's documentation. No test opens a camera.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod capture;
mod probe;
mod seeds;
mod set;
#[cfg(target_os = "linux")]
mod system;

use eventfull_camera_in::CameraOwned;
use eventfull_camera_v4l2::Recorded;

/// The webcam of `tests/replies/webcam.txt`, `first` before its own answers so that they win, and `then` played once it
/// streams.
fn webcam(first: &str, then: &str) -> Recorded {
    Recorded::read(&format!("{first}\n{}\n{then}", include_str!("../replies/webcam.txt")))
}

fn camera() -> CameraOwned {
    CameraOwned {
        id: "v4l2:test:0".to_owned(),
        name: "Example".to_owned(),
        usb: None,
        driver: None,
        bus: String::new(),
    }
}
