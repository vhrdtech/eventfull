//! [Device]: a device file and the calls made of it.

use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::Path;
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{Mode, OFlags};
use rustix::ioctl::{Ioctl, IoctlOutput, Opcode, ioctl};

use crate::Ready;
use crate::call::{Call, VIDEO_CAPTURE};

/// An open device file of Video4Linux.
#[derive(Debug)]
pub struct Device {
    file: File,
}

/// A call's number and the bytes it reads and writes.
struct Bytes<'a> {
    number: u32,
    bytes: &'a mut [u8],
}

// SAFETY: every maker of a `Bytes` passes as many bytes as the size in `number` says (`Device::numbered` asserts it), and
// the kernel copies exactly that many in and out through the pointer. The bytes hold no pointer the kernel follows:
// `Call` has only such calls and `Device::call` sets the queue's kind, and `Queue` asks for memory the driver maps. The
// output is `()`, so nothing is read through a pointer of another type.
unsafe impl Ioctl for Bytes<'_> {
    type Output = ();

    const IS_MUTATING: bool = true;

    fn opcode(&self) -> Opcode {
        self.number as Opcode
    }

    fn as_ptr(&mut self) -> *mut c_void {
        self.bytes.as_mut_ptr().cast()
    }

    unsafe fn output_from_ptr(_: IoctlOutput, _: *mut c_void) -> rustix::io::Result<()> {
        Ok(())
    }
}

impl Device {
    /// Opens the device file at `path` for reading and writing, without waiting in later calls. This opens a camera.
    ///
    /// # Errors
    ///
    /// The system's: no such file, no permission.
    pub fn open(path: &Path) -> io::Result<Self> {
        let flags = OFlags::RDWR | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY;
        Ok(Self { file: File::from(rustix::fs::open(path, flags, Mode::empty())?) })
    }

    /// The device of an open file.
    pub fn of(file: File) -> Self {
        Self { file }
    }

    /// Makes `call` with `bytes`, which the driver changes. A call about a queue is made of [VIDEO_CAPTURE], whatever
    /// its bytes say.
    ///
    /// # Errors
    ///
    /// The driver's, by its code.
    ///
    /// # Panics
    ///
    /// When `bytes` is not as long as [Call::size].
    pub fn call(&self, call: Call, bytes: &mut [u8]) -> io::Result<()> {
        if let Some(at) = call.queue_kind_at() {
            let kind = bytes.get_mut(at..at + 4).expect("the bytes are a call's, which holds the kind here");
            kind.copy_from_slice(&VIDEO_CAPTURE.to_ne_bytes());
        }
        self.numbered(call.number(), bytes)
    }

    /// Makes the call `number` with `bytes`.
    pub(crate) fn numbered(&self, number: u32, bytes: &mut [u8]) -> io::Result<()> {
        assert_eq!(bytes.len(), (number >> 16 & 0x3fff) as usize, "a call's bytes are as long as its number says");
        // SAFETY: `Bytes` keeps what its `Ioctl` implementation states: the length was asserted above, and only
        // `Device::call` and `Queue` get here, with bytes that hold no pointer the kernel follows. A file that is no
        // video device refuses the number: 'V' numbers of this size belong to Video4Linux.
        unsafe { ioctl(&self.file, Bytes { number, bytes }) }?;
        Ok(())
    }

    /// Waits at most `wait` for a frame, an event or a byte in `wake`.
    ///
    /// # Errors
    ///
    /// The system's; an interrupted wait finds nothing instead.
    pub fn wait(&self, wake: BorrowedFd<'_>, wait: Duration) -> io::Result<Ready> {
        let asked = PollFlags::IN | PollFlags::PRI;
        let mut fds = [PollFd::new(&self.file, asked), PollFd::from_borrowed_fd(wake, PollFlags::IN)];
        let wait = Timespec {
            tv_sec: i64::try_from(wait.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: wait.subsec_nanos().into(),
        };
        match poll(&mut fds, Some(&wait)) {
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => return Ok(Ready::default()),
            Err(error) => return Err(error.into()),
        }
        let [device, wake] = fds.map(|fd| fd.revents());
        Ok(Ready {
            frame: device.contains(PollFlags::IN),
            event: device.contains(PollFlags::PRI),
            error: device.intersects(PollFlags::ERR | PollFlags::HUP | PollFlags::NVAL),
            woken: !wake.is_empty(),
        })
    }
}

impl AsFd for Device {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}
