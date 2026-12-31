//! Tests of the calls on files that are no camera: the kernel refuses a video call of them, which is all that can be
//! seen of the unsafe code without one. No test opens a video device.
#![cfg(all(target_os = "linux", target_pointer_width = "64"))]

use std::fs::File;
use std::io::{ErrorKind, Write, pipe};
use std::os::fd::AsFd;
use std::time::Duration;

use eventfull_v4l2_sys::{CALL_BYTES_MAX, Call, Device, Queue, Ready, VIDEO_CAPTURE};

/// `ENOTTY`: the file knows no such call.
const NO_SUCH_CALL: Option<i32> = Some(25);

fn no_camera() -> Device {
    Device::of(File::open("/dev/null").expect("a file that is no camera"))
}

#[test]
fn a_file_that_is_no_camera_refuses_every_call() {
    let device = no_camera();
    for call in Call::ALL {
        assert!(call.size() <= CALL_BYTES_MAX, "{}", call.name());
        let mut bytes = vec![0; call.size()];
        let error = device.call(call, &mut bytes).expect_err(call.name());
        assert_eq!(error.raw_os_error(), NO_SUCH_CALL, "{}", call.name());
    }
    let error = Queue::new(&device, 4).err().expect("no buffers");
    assert_eq!(error.raw_os_error(), NO_SUCH_CALL);
}

#[test]
fn a_call_about_a_queue_is_made_of_frames_in_one_plane() {
    // any other kind's bytes can hold pointers
    for (call, at) in [
        (Call::SetFormat, 0),
        (Call::GetFormat, 0),
        (Call::SetParm, 0),
        (Call::GetParm, 0),
        (Call::EnumFormats, 4),
    ] {
        let mut bytes = vec![0xff; call.size()];
        drop(no_camera().call(call, &mut bytes));
        assert_eq!(bytes.get(at..at + 4), Some(&VIDEO_CAPTURE.to_ne_bytes()[..]), "{}", call.name());
    }
}

#[test]
#[should_panic(expected = "as long as its number says")]
fn bytes_of_another_length_are_not_asked() {
    drop(no_camera().call(Call::GetControl, &mut [0; 4]));
}

#[test]
fn a_file_that_is_not_there_is_not_opened() {
    let error = Device::open(std::path::Path::new("/dev/null/none")).expect_err("no such file");
    assert_eq!(error.kind(), ErrorKind::NotADirectory);
}

#[test]
fn a_wait_ends_with_a_byte_and_with_its_time() {
    // an empty pipe stands for a camera without a frame
    let (camera, _held) = pipe().expect("a pipe");
    let device = Device::of(File::from(std::os::fd::OwnedFd::from(camera)));
    let (wake, mut waker) = pipe().expect("a pipe");
    assert_eq!(device.wait(wake.as_fd(), Duration::ZERO).expect("waits"), Ready::default());
    waker.write_all(&[1]).expect("wakes");
    assert_eq!(device.wait(wake.as_fd(), Duration::MAX).expect("waits"), Ready { woken: true, ..Ready::default() });
}
