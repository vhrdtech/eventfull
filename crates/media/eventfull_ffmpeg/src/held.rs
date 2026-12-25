//! A packet's bytes held where they lie, and the FFmpeg packet a decoder takes over them without a copy.
//!
//! [`PacketBytes`] wraps any owner of bytes (a slice of a mapped file and its hold, a `Vec`, an `Arc<[u8]>`) in a
//! counted FFmpeg buffer whose free callback drops the owner. A packet made over it points into those bytes:
//! `avcodec_send_packet` takes another reference to the buffer instead of a copy, and a decoder that keeps the packet
//! past the call (frame threads, a hardware queue) keeps the owner alive. The buffer is read-only, so FFmpeg copies
//! the bytes only where a step must write into them, which no decoder of a whole packet does.
//!
//! FFmpeg's bitstream readers read up to [`PACKET_PADDING`] bytes past a packet's end, so the owner's bytes end with
//! that many zero bytes after the packet; [`PacketBytes::new`] checks them.

use core::ffi::c_void;
use core::fmt;
use core::ops::Deref;
use core::ptr::NonNull;

use ffmpeg_next::Packet;
use ffmpeg_next::ffi::{
    AV_BUFFER_FLAG_READONLY, AV_INPUT_BUFFER_PADDING_SIZE, AVBufferRef, AVPacketSideDataType, av_buffer_create, av_buffer_unref,
    av_packet_new_side_data, av_packet_ref,
};
use ffmpeg_next::packet::{Mut, Ref};

use crate::error::{FfmpegError, ff};

/// The zero bytes that follow a packet's bytes: FFmpeg's input padding, which its bitstream readers may read.
pub const PACKET_PADDING: usize = AV_INPUT_BUFFER_PADDING_SIZE as usize;

/// The largest packet a decoder takes, bytes: FFmpeg counts a packet's size in an `int`.
pub const PACKET_BYTES_MAX: usize = i32::MAX as usize - PACKET_PADDING;

/// Why bytes cannot be held for a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketBytesError {
    /// The bytes do not end with [`PACKET_PADDING`] zero bytes.
    Padding {
        /// The bytes given, padding included.
        len: usize,
    },
    /// The packet is longer than [`PACKET_BYTES_MAX`].
    TooLong {
        /// The packet's bytes, padding not included.
        len: usize,
    },
    /// FFmpeg could not allocate the buffer's bookkeeping.
    NoMemory,
}

impl fmt::Display for PacketBytesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Padding { len } => write!(f, "{len} bytes do not end with {PACKET_PADDING} zero bytes of padding"),
            Self::TooLong { len } => write!(f, "a packet of {len} bytes is longer than FFmpeg takes"),
            Self::NoMemory => f.write_str("FFmpeg could not allocate a packet's buffer"),
        }
    }
}

impl core::error::Error for PacketBytesError {}

/// A packet's bytes in memory they are not copied out of, kept alive by their owner until FFmpeg lets go.
///
/// It derefs to the packet's bytes, the padding not included. Moving it into a packet costs no copy; FFmpeg's small
/// buffer records and one box for the owner are the only allocations.
pub struct PacketBytes {
    /// A counted, read-only buffer over the owner's bytes, padding included.
    buf: NonNull<AVBufferRef>,
    /// The packet's bytes, padding not included.
    len: usize,
}

// SAFETY: the buffer's bytes are read-only and its owner is Send and Sync (`new`'s bounds); FFmpeg counts references
// to a buffer atomically, so the last one may go on any thread.
#[expect(unsafe_code, reason = "a counted, read-only FFmpeg buffer over an owner that is Send and Sync")]
unsafe impl Send for PacketBytes {}
// SAFETY: as for Send: through `&self` the bytes are only read.
#[expect(unsafe_code, reason = "a counted, read-only FFmpeg buffer over an owner that is Send and Sync")]
unsafe impl Sync for PacketBytes {}

impl fmt::Debug for PacketBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PacketBytes").field("len", &self.len).finish_non_exhaustive()
    }
}

/// Drop the owner FFmpeg's buffer kept: its free callback, called once when the last reference goes.
///
/// # Safety
///
/// `opaque` is the pointer `Box::<T>::into_raw` gave in [`PacketBytes::new`], and this is its only call.
#[expect(unsafe_code, reason = "FFmpeg's free callback hands back the owner as a raw pointer")]
unsafe extern "C" fn drop_owner<T>(opaque: *mut c_void, _data: *mut u8) {
    // SAFETY: the caller's contract: `opaque` is the box `new` leaked, given back once.
    drop(unsafe { Box::from_raw(opaque.cast::<T>()) });
}

impl PacketBytes {
    /// Hold `padded`: a packet's bytes followed by [`PACKET_PADDING`] zero bytes, which this checks.
    ///
    /// `padded` stays where it is: its bytes are read in place until FFmpeg's last reference to them is gone, then
    /// it is dropped on whichever thread let go. A slice of a mapped file with its hold, an `Arc<[u8]>` and a
    /// `Vec<u8>` all serve.
    #[expect(
        unsafe_code,
        reason = "an FFmpeg buffer over the owner's bytes, its free callback dropping the owner"
    )]
    pub fn new<T>(padded: T) -> Result<Self, PacketBytesError>
    where
        T: Deref<Target = [u8]> + Send + Sync + 'static,
    {
        let owner = Box::new(padded);
        // one deref gives the pointer, the length and the bytes checked: a safe `Deref` may answer differently twice
        let bytes: &[u8] = &owner;
        let (data, total) = (bytes.as_ptr().cast_mut(), bytes.len());
        let len = total.checked_sub(PACKET_PADDING).ok_or(PacketBytesError::Padding { len: total })?;
        if len > PACKET_BYTES_MAX {
            return Err(PacketBytesError::TooLong { len });
        }
        if bytes.get(len..).is_none_or(|tail| tail.iter().any(|b| *b != 0)) {
            return Err(PacketBytesError::Padding { len: total });
        }
        let opaque = Box::into_raw(owner);
        // SAFETY: `data` and `total` are the bytes the owner's deref gave, which stay where they are while the owner
        // lives: the box never moves its contents, and nothing gets `&mut` to it. The owner lives until the free callback drops it,
        // once, when the last reference to the buffer goes. The buffer is read-only: FFmpeg never writes through
        // `data`, and copies the bytes where a step must write. `drop_owner::<T>` matches the box's type.
        let buf = unsafe { av_buffer_create(data, total, Some(drop_owner::<T>), opaque.cast(), AV_BUFFER_FLAG_READONLY) };
        let Some(buf) = NonNull::new(buf) else {
            // SAFETY: FFmpeg made no buffer, so it never calls the callback: the box is still ours, from into_raw.
            drop(unsafe { Box::from_raw(opaque) });
            return Err(PacketBytesError::NoMemory);
        };
        Ok(Self { buf, len })
    }

    /// The packet's bytes and its padding, as FFmpeg reads them.
    #[expect(unsafe_code, reason = "the bytes of the FFmpeg buffer this holds a reference to")]
    fn padded(&self) -> &[u8] {
        // SAFETY: the reference this holds keeps the buffer and its owner alive, and its bytes unchanged: the
        // buffer is read-only. Its `data` and `size` are the owner's bytes, as `new` gave them.
        unsafe {
            let buf = self.buf.as_ref();
            core::slice::from_raw_parts(buf.data, buf.size)
        }
    }

    /// Move the bytes into a packet: its data and buffer are these, nothing copied.
    #[expect(unsafe_code, reason = "ffmpeg-next has no interface to give a packet a buffer")]
    pub(crate) fn into_packet(self) -> Packet {
        let this = core::mem::ManuallyDrop::new(self);
        let mut packet = Packet::empty();
        // SAFETY: `packet` is blank: no buffer, no data. Its buffer becomes the reference `this` held, which the
        // packet now owns and lets go of when dropped; `this` is not dropped, so the reference goes once. FFmpeg's
        // packet takes its bytes from its buffer: data at the buffer's start, `len` bytes and the padding after.
        unsafe {
            let p = &mut *packet.as_mut_ptr();
            p.buf = this.buf.as_ptr();
            p.data = (*p.buf).data;
            p.size = i32::try_from(this.len).expect("new refuses packets past PACKET_BYTES_MAX");
        }
        packet
    }
}

impl Deref for PacketBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.padded().get(..self.len).expect("the padded bytes hold the packet")
    }
}

impl Drop for PacketBytes {
    #[expect(unsafe_code, reason = "lets go of the FFmpeg buffer reference it holds")]
    fn drop(&mut self) {
        let mut buf = self.buf.as_ptr();
        // SAFETY: the reference is this value's own, let go of once here; FFmpeg frees the buffer, and calls the free
        // callback, when it was the last.
        unsafe { av_buffer_unref(&raw mut buf) };
    }
}

/// Another packet over the same buffer as `packet`, with its timestamps, flags and side data; its bytes are not
/// copied where they are in a counted buffer.
///
/// ffmpeg-next's `Clone` of a packet also makes it writable, which copies a read-only buffer such as a
/// [`PacketBytes`] one.
pub(crate) fn share(packet: &Packet) -> Result<Packet, FfmpegError> {
    let mut out = Packet::empty();
    // SAFETY: `out` is blank, as av_packet_ref needs its destination; `packet` is only read. A packet without a
    // counted buffer is copied into a new one.
    #[expect(unsafe_code, reason = "ffmpeg-next has no interface for a new reference to a packet")]
    let r = unsafe { av_packet_ref(out.as_mut_ptr(), packet.as_ptr()) };
    if r < 0 {
        return Err(ff("share a packet")(ffmpeg_next::Error::from(r)));
    }
    Ok(out)
}

/// FFmpeg's kind of side data numbered `kind`, where it has one.
#[expect(unsafe_code, reason = "a number turned into FFmpeg's enum of side data kinds")]
pub(crate) fn side_data_kind(kind: u32) -> Option<AVPacketSideDataType> {
    const { assert!(AVPacketSideDataType::AV_PKT_DATA_PALETTE as u32 == 0, "FFmpeg numbers side data kinds from 0") };
    (kind < AVPacketSideDataType::AV_PKT_DATA_NB as u32).then(|| {
        // SAFETY: FFmpeg's header numbers its side data kinds 0, 1, 2 ... up to AV_PKT_DATA_NB without a gap, each a
        // variant of the enum, which is the size of a u32; `kind` is below AV_PKT_DATA_NB.
        unsafe { core::mem::transmute::<u32, AVPacketSideDataType>(kind) }
    })
}

/// Add side data of FFmpeg's kind `kind` to `packet`, a copy of `data`; a kind FFmpeg does not know is skipped.
pub(crate) fn add_side_data(packet: &mut Packet, kind: u32, data: &[u8]) -> Result<(), FfmpegError> {
    let Some(kind) = side_data_kind(kind) else {
        return Ok(());
    };
    // SAFETY: `packet` is a valid packet; FFmpeg allocates `data.len()` bytes and the padding, owned by the packet,
    // and answers null where it cannot; the copy writes exactly `data.len()` bytes into them.
    #[expect(unsafe_code, reason = "ffmpeg-next has no interface to add a packet's side data")]
    let added = unsafe {
        let dst = av_packet_new_side_data(packet.as_mut_ptr(), kind, data.len());
        if !dst.is_null() {
            core::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
        }
        !dst.is_null()
    };
    if added {
        Ok(())
    } else {
        Err(ff("add a packet's side data")(ffmpeg_next::Error::Other {
            errno: ffmpeg_next::util::error::ENOMEM,
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// Bytes that count their drops.
    struct Owner {
        bytes: Vec<u8>,
        dropped: Arc<AtomicUsize>,
    }

    impl Deref for Owner {
        type Target = [u8];

        fn deref(&self) -> &[u8] {
            &self.bytes
        }
    }

    impl Drop for Owner {
        fn drop(&mut self) {
            self.dropped.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn padded(packet: &[u8]) -> Vec<u8> {
        let mut bytes = packet.to_vec();
        bytes.resize(packet.len() + PACKET_PADDING, 0);
        bytes
    }

    #[test]
    fn bytes_without_their_padding_are_refused() {
        assert_eq!(
            PacketBytes::new(vec![0u8; PACKET_PADDING - 1]).err(),
            Some(PacketBytesError::Padding { len: PACKET_PADDING - 1 })
        );
        let mut dirty = padded(b"abc");
        *dirty.last_mut().expect("padding") = 1;
        assert_eq!(PacketBytes::new(dirty).err(), Some(PacketBytesError::Padding { len: 3 + PACKET_PADDING }));
        assert_eq!(
            &*PacketBytes::new(padded(b"abc")).expect("held"),
            b"abc",
            "the packet's bytes, padding not included"
        );
        assert_eq!(&*PacketBytes::new(padded(b"")).expect("held"), b"", "an empty packet");
    }

    #[test]
    fn a_packet_reads_the_owners_bytes_in_place_and_drops_it_once() {
        let dropped = Arc::new(AtomicUsize::new(0));
        let owner = Owner { bytes: padded(b"a picture"), dropped: Arc::clone(&dropped) };
        let at = owner.bytes.as_ptr();
        let held = PacketBytes::new(owner).expect("held");
        assert_eq!(held.as_ptr(), at, "the bytes are where the owner keeps them");
        let packet = held.into_packet();
        assert_eq!(packet.data().map(<[u8]>::as_ptr), Some(at), "the packet points into them");
        assert_eq!(packet.size(), 9);
        let shared = share(&packet).expect("shared");
        assert_eq!(shared.data().map(<[u8]>::as_ptr), Some(at), "a shared packet too: no copy of a read-only buffer");
        drop(packet);
        assert_eq!(dropped.load(Ordering::SeqCst), 0, "the shared packet keeps the owner");
        drop(shared);
        assert_eq!(dropped.load(Ordering::SeqCst), 1, "the last reference drops it, once");

        let unused = PacketBytes::new(Owner { bytes: padded(b"x"), dropped: Arc::clone(&dropped) }).expect("held");
        drop(unused);
        assert_eq!(dropped.load(Ordering::SeqCst), 2, "bytes never made a packet drop their owner too");
    }

    #[test]
    fn side_data_kinds_past_ffmpegs_are_skipped() {
        assert_eq!(side_data_kind(0), Some(AVPacketSideDataType::AV_PKT_DATA_PALETTE));
        assert_eq!(side_data_kind(AVPacketSideDataType::AV_PKT_DATA_NB as u32), None);
        let mut packet = PacketBytes::new(padded(b"p")).expect("held").into_packet();
        add_side_data(&mut packet, u32::MAX, b"unknown").expect("skipped");
        add_side_data(&mut packet, AVPacketSideDataType::AV_PKT_DATA_NEW_EXTRADATA as u32, b"extra").expect("added");
        assert_eq!(packet.side_data().count(), 1, "only the kind FFmpeg knows");
    }
}
