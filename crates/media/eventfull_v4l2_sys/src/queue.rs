//! [Queue]: a driver's frame buffers, mapped, and lent one at a time.

use std::io;
use std::mem::{offset_of, size_of};
use std::ptr::NonNull;

use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};

use crate::call::{DEQUEUE_BUFFER, QUERY_BUFFER, QUEUE_BUFFER, REQUEST_BUFFERS, STREAM_OFF, STREAM_ON, VIDEO_CAPTURE};
use crate::device::Device;
use crate::layout::{Buffer, RequestBuffers};

/// Most buffers mapped of a driver; it may offer more.
pub const BUFFERS_MAX: u32 = 32;

/// Most bytes of one buffer mapped: a driver that says more is refused.
pub const BUFFER_BYTES_MAX: usize = 64 << 20;

/// `V4L2_MEMORY_MMAP`: the driver's own memory, mapped.
const MEMORY_MMAP: u32 = 1;

/// What the driver answers about a buffer: a `struct v4l2_buffer`, by the places of [Buffer].
pub type BufferBytes = [u8; size_of::<Buffer>()];

/// One buffer of the driver, mapped to be read.
struct Mapping {
    start: NonNull<u8>,
    len: usize,
    /// Whether the driver has it: it may write to it, so nobody reads it.
    queued: bool,
}

// SAFETY: a mapping belongs to the process, not to the thread that made it; the pointer is only used through the `Queue`
// that owns it.
unsafe impl Send for Mapping {}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: `start` and `len` are those of one successful `mmap`, unmapped here alone. No slice of it is left: a
        // `Filled` borrows the queue that owns this mapping, so the queue cannot be dropped before it.
        let unmapped = unsafe { munmap(self.start.as_ptr().cast(), self.len) };
        debug_assert!(unmapped.is_ok(), "a whole mapping unmaps: {unmapped:?}");
    }
}

/// A driver's buffers for frames, all mapped. Dropping it stops the camera, unmaps them and gives them up.
pub struct Queue<'d> {
    device: &'d Device,
    buffers: Vec<Mapping>,
    /// What the driver said of its first buffer.
    first: BufferBytes,
}

/// What [Queue::take] got.
pub enum Taken<'q, 'd> {
    /// A filled buffer.
    Filled(Filled<'q, 'd>),
    /// None is filled yet.
    Nothing,
    /// The driver named a buffer it does not have, or one it never got: its number.
    Strange(u32),
}

/// A buffer the driver filled, lent until it is given back.
///
/// It borrows the queue, so no other buffer is taken and none is unmapped meanwhile. Dropping it gives it back too, and
/// loses an error of that.
pub struct Filled<'q, 'd> {
    queue: &'q mut Queue<'d>,
    index: u32,
    reply: BufferBytes,
    back: bool,
}

/// A buffer request of `index` for the driver's own mapped memory.
fn request(index: u32) -> BufferBytes {
    let mut bytes = [0; size_of::<Buffer>()];
    put(&mut bytes, offset_of!(Buffer, index), index);
    put(&mut bytes, offset_of!(Buffer, kind), VIDEO_CAPTURE);
    put(&mut bytes, offset_of!(Buffer, memory), MEMORY_MMAP);
    bytes
}

fn put(bytes: &mut [u8], at: usize, value: u32) {
    bytes
        .get_mut(at..at + 4)
        .expect("a field lies in its structure")
        .copy_from_slice(&value.to_ne_bytes());
}

fn get(bytes: &[u8], at: usize) -> u32 {
    let field = bytes.get(at..).and_then(|rest| rest.first_chunk()).expect("a field lies in its structure");
    u32::from_ne_bytes(*field)
}

fn strange(what: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

impl<'d> Queue<'d> {
    /// Asks `device` for `count` buffers of the format set, at most [BUFFERS_MAX], maps what it gives and hands all of
    /// them to the driver.
    ///
    /// # Errors
    ///
    /// The driver's; `InvalidData` for an answer that cannot be: no buffer, one of no length or past
    /// [BUFFER_BYTES_MAX].
    pub fn new(device: &'d Device, count: u32) -> io::Result<Self> {
        let mut asked = [0; size_of::<RequestBuffers>()];
        put(&mut asked, offset_of!(RequestBuffers, count), count.min(BUFFERS_MAX));
        put(&mut asked, offset_of!(RequestBuffers, kind), VIDEO_CAPTURE);
        put(&mut asked, offset_of!(RequestBuffers, memory), MEMORY_MMAP);
        device.numbered(REQUEST_BUFFERS, &mut asked)?;
        let given = get(&asked, offset_of!(RequestBuffers, count));
        // from here on a drop gives the buffers up
        let mut queue = Self { device, buffers: Vec::new(), first: request(0) };
        if given == 0 {
            return Err(strange("the driver has no buffer to give".to_owned()));
        }
        for index in 0..given.min(BUFFERS_MAX) {
            let mut bytes = request(index);
            device.numbered(QUERY_BUFFER, &mut bytes)?;
            if index == 0 {
                queue.first = bytes;
            }
            let len = get(&bytes, offset_of!(Buffer, length)) as usize;
            if len == 0 || len > BUFFER_BYTES_MAX {
                return Err(strange(format!("a buffer of {len} bytes")));
            }
            let offset = u64::from(get(&bytes, offset_of!(Buffer, offset)));
            // SAFETY: the kernel picks the address (a null hint, no MAP_FIXED), so no memory of the program is touched.
            // The kernel refuses a length past the buffer.
            let start = unsafe { mmap(std::ptr::null_mut(), len, ProtFlags::READ, MapFlags::SHARED, device, offset) }?;
            let start = NonNull::new(start.cast()).ok_or_else(|| strange("a buffer at address 0".to_owned()))?;
            queue.buffers.push(Mapping { start, len, queued: false });
        }
        for index in 0..queue.len() {
            queue.give(index)?;
        }
        Ok(queue)
    }

    /// How many buffers there are.
    ///
    /// # Panics
    ///
    /// Never: more than [`BUFFERS_MAX`] are never mapped.
    pub fn len(&self) -> u32 {
        u32::try_from(self.buffers.len()).expect("at most BUFFERS_MAX are mapped")
    }

    /// Whether there is none; [Self::new] refuses that.
    pub fn is_empty(&self) -> bool {
        self.buffers.is_empty()
    }

    /// What the driver said of its first buffer before any frame: its flags tell the clock of the frames' times.
    pub fn first(&self) -> &BufferBytes {
        &self.first
    }

    /// Starts the camera.
    ///
    /// # Errors
    ///
    /// The driver's.
    pub fn start(&mut self) -> io::Result<()> {
        self.device.numbered(STREAM_ON, &mut VIDEO_CAPTURE.to_ne_bytes())
    }

    /// Takes the next filled buffer from the driver, without waiting for one.
    ///
    /// # Errors
    ///
    /// The driver's.
    pub fn take(&mut self) -> io::Result<Taken<'_, 'd>> {
        let mut reply = request(0);
        match self.device.numbered(DEQUEUE_BUFFER, &mut reply) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(Taken::Nothing),
            Err(error) => return Err(error),
        }
        let index = get(&reply, offset_of!(Buffer, index));
        match self.buffers.get_mut(index as usize) {
            Some(buffer) if buffer.queued => buffer.queued = false,
            _ => return Ok(Taken::Strange(index)),
        }
        Ok(Taken::Filled(Filled { queue: self, index, reply, back: false }))
    }

    /// Gives buffer `index` to the driver, to be filled.
    fn give(&mut self, index: u32) -> io::Result<()> {
        let buffer = self.buffers.get_mut(index as usize).expect("the index is one of a mapped buffer");
        // before the call: from it on the driver may write
        buffer.queued = true;
        let given = self.device.numbered(QUEUE_BUFFER, &mut request(index));
        buffer.queued = given.is_ok();
        given
    }
}

impl Drop for Queue<'_> {
    fn drop(&mut self) {
        // an error here has nobody to go to: the device is gone, and with it the stream
        let stopped = self.device.numbered(STREAM_OFF, &mut VIDEO_CAPTURE.to_ne_bytes());
        self.buffers.clear();
        let mut none = [0; size_of::<RequestBuffers>()];
        put(&mut none, offset_of!(RequestBuffers, kind), VIDEO_CAPTURE);
        put(&mut none, offset_of!(RequestBuffers, memory), MEMORY_MMAP);
        let freed = self.device.numbered(REQUEST_BUFFERS, &mut none);
        drop((stopped, freed));
    }
}

impl Filled<'_, '_> {
    /// What the driver said of the buffer.
    pub fn reply(&self) -> &BufferBytes {
        &self.reply
    }

    /// The whole buffer as mapped; the driver's [Buffer] says how many of its bytes are the frame.
    ///
    /// # Panics
    ///
    /// Never: its index is checked when it is taken.
    pub fn bytes(&self) -> &[u8] {
        let buffer = self.queue.buffers.get(self.index as usize).expect("the index was one of a mapped buffer");
        // SAFETY: `start` and `len` are one live mapping made to be read, since the queue that unmaps it is borrowed by
        // `self`. The driver handed the buffer over and does not write to it until it is given back, which takes `self`
        // by value or drops it, after the last use of this slice. Bytes have no invalid values and no alignment.
        // `len` is at most BUFFER_BYTES_MAX, far below isize::MAX.
        unsafe { std::slice::from_raw_parts(buffer.start.as_ptr(), buffer.len) }
    }

    /// Gives the buffer back to the driver, to be filled again.
    ///
    /// # Errors
    ///
    /// The driver's; the buffer is then out of use until the queue is dropped.
    pub fn give_back(mut self) -> io::Result<()> {
        self.back = true;
        self.queue.give(self.index)
    }
}

impl Drop for Filled<'_, '_> {
    fn drop(&mut self) {
        if !self.back {
            // a failure shows at the next take: the driver has one buffer less
            drop(self.queue.give(self.index));
        }
    }
}
