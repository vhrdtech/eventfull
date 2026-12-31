//! The structures of `linux/videodev2.h` this crate hands to the kernel, for their sizes and the places of their
//! fields.
//!
//! No value of them is ever made: calls carry plain bytes, and a reader takes the numbers out by these places.

use core::mem::{offset_of, size_of};

/// `struct v4l2_capability`.
#[repr(C)]
pub struct Capability {
    pub driver: [u8; 16],
    pub card: [u8; 32],
    pub bus_info: [u8; 32],
    pub version: u32,
    pub capabilities: u32,
    pub device_caps: u32,
    pub reserved: [u32; 3],
}

/// `struct v4l2_fmtdesc`.
#[repr(C)]
pub struct FormatDesc {
    pub index: u32,
    pub kind: u32,
    pub flags: u32,
    pub description: [u8; 32],
    pub pixels: u32,
    pub mbus_code: u32,
    pub reserved: [u32; 3],
}

/// `struct v4l2_format` holding a `struct v4l2_pix_format`; its union is 200 bytes long and aligned to 8.
#[repr(C)]
pub struct Format {
    pub kind: u32,
    pub padding: u32,
    pub width: u32,
    pub height: u32,
    pub pixels: u32,
    pub field: u32,
    pub bytes_per_line: u32,
    pub size_image: u32,
    pub colour_space: u32,
    pub private: u32,
    pub flags: u32,
    pub matrix: u32,
    pub range: u32,
    pub transfer: u32,
    pub rest: [u64; 19],
}

/// `struct v4l2_requestbuffers`.
#[repr(C)]
pub struct RequestBuffers {
    pub count: u32,
    pub kind: u32,
    pub memory: u32,
    pub capabilities: u32,
    pub flags: u8,
    pub reserved: [u8; 3],
}

/// `struct v4l2_buffer`.
#[repr(C)]
pub struct Buffer {
    pub index: u32,
    pub kind: u32,
    pub bytes_used: u32,
    pub flags: u32,
    pub field: u32,
    pub seconds: i64, // spirit-level: allow(C0033) the kernel's structure, for its place alone
    pub micros: i64,  // spirit-level: allow(C0033) the kernel's structure, for its place alone
    pub timecode: [u32; 4],
    pub sequence: u32,
    pub memory: u32,
    pub offset: u32,
    pub offset_rest: u32,
    pub length: u32,
    pub reserved2: u32,
    pub reserved: u32,
}

/// `struct v4l2_streamparm` holding a `struct v4l2_captureparm`.
#[repr(C)]
pub struct StreamParm {
    pub kind: u32,
    pub capability: u32,
    pub capture_mode: u32,
    pub interval_num: u32,
    pub interval_den: u32, // spirit-level: allow(C0033) the kernel's structure, for its place alone
    pub rest: [u32; 46],
}

/// `struct v4l2_frmsizeenum`: one size in `a` and `b`, or the least, the most and the step of the width in `a`, `b`
/// and `c`, then of the height.
#[repr(C)]
pub struct SizeEnum {
    pub index: u32,
    pub pixels: u32,
    pub kind: u32,
    pub sizes: [u32; 6],
    pub reserved: [u32; 2],
}

/// `struct v4l2_frmivalenum`: one interval, or the least, the most and the step.
#[repr(C)]
pub struct IntervalEnum {
    pub index: u32,
    pub pixels: u32,
    pub width: u32,
    pub height: u32,
    pub kind: u32,
    pub intervals: [u32; 6],
    pub reserved: [u32; 2],
}

/// `struct v4l2_control`.
#[repr(C)]
pub struct Control {
    pub id: u32,
    pub value: i32,
}

/// `struct v4l2_query_ext_ctrl`.
#[repr(C)]
pub struct QueryControl {
    pub id: u32,
    pub kind: u32,
    pub name: [u8; 32],
    pub min: i64,
    pub max: i64,
    pub step: u64,
    pub default: i64,
    pub flags: u32,
    pub elem_size: u32,
    pub elems: u32,
    pub dims: u32,
    pub dim: [u32; 4],
    pub reserved: [u32; 32],
}

/// `struct v4l2_querymenu`, packed in the header: its name starts at byte 8 either way.
#[repr(C)]
pub struct QueryMenu {
    pub id: u32,
    pub index: u32,
    pub name: [u8; 32],
    pub reserved: u32,
}

/// `struct v4l2_event` holding a `struct v4l2_event_ctrl` or a `struct v4l2_event_src_change`, whose one field lies
/// where `changes` does.
#[repr(C)]
pub struct Event {
    pub kind: u32,
    pub padding: u32,
    pub changes: u32,
    pub control_kind: u32,
    pub value: i64,
    pub flags: u32,
    pub min: i32,
    pub max: i32,
    pub step: i32,
    pub default: i32,
    pub rest: [u32; 7],
    pub pending: u32,
    pub sequence: u32,
    pub seconds: i64, // spirit-level: allow(C0033) the kernel's structure, for its place alone
    pub nanos: i64,   // spirit-level: allow(C0033) the kernel's structure, for its place alone
    pub id: u32,
    pub reserved: [u32; 8],
}

/// `struct v4l2_event_subscription`.
#[repr(C)]
pub struct EventSubscription {
    pub kind: u32,
    pub id: u32,
    pub flags: u32,
    pub reserved: [u32; 5],
}

/// Checks sizes and places against the kernel's, as a C compiler gives them from `linux/videodev2.h` for x86_64; the
/// header lays them out alike for every 64-bit target, aarch64 among them.
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<Capability>() == 104, "v4l2_capability");
    assert!(offset_of!(Capability, device_caps) == 88, "v4l2_capability.device_caps");
    assert!(size_of::<FormatDesc>() == 64, "v4l2_fmtdesc");
    assert!(offset_of!(FormatDesc, pixels) == 44, "v4l2_fmtdesc.pixelformat");
    assert!(size_of::<Format>() == 208, "v4l2_format");
    assert!(offset_of!(Format, width) == 8, "v4l2_format.fmt");
    assert!(offset_of!(Format, colour_space) == 8 + 24, "v4l2_pix_format.colorspace");
    assert!(offset_of!(Format, private) == 8 + 28, "v4l2_pix_format.priv");
    assert!(offset_of!(Format, matrix) == 8 + 36, "v4l2_pix_format.ycbcr_enc");
    assert!(offset_of!(Format, transfer) == 8 + 44, "v4l2_pix_format.xfer_func");
    assert!(size_of::<RequestBuffers>() == 20, "v4l2_requestbuffers");
    assert!(size_of::<Buffer>() == 88, "v4l2_buffer");
    assert!(offset_of!(Buffer, seconds) == 24, "v4l2_buffer.timestamp");
    assert!(offset_of!(Buffer, sequence) == 56, "v4l2_buffer.sequence");
    assert!(offset_of!(Buffer, memory) == 60, "v4l2_buffer.memory");
    assert!(offset_of!(Buffer, offset) == 64, "v4l2_buffer.m");
    assert!(offset_of!(Buffer, length) == 72, "v4l2_buffer.length");
    assert!(size_of::<StreamParm>() == 204, "v4l2_streamparm");
    assert!(size_of::<SizeEnum>() == 44, "v4l2_frmsizeenum");
    assert!(offset_of!(SizeEnum, sizes) == 12, "v4l2_frmsizeenum.discrete");
    assert!(size_of::<IntervalEnum>() == 52, "v4l2_frmivalenum");
    assert!(offset_of!(IntervalEnum, intervals) == 20, "v4l2_frmivalenum.discrete");
    assert!(size_of::<Control>() == 8, "v4l2_control");
    assert!(size_of::<QueryControl>() == 232, "v4l2_query_ext_ctrl");
    assert!(offset_of!(QueryControl, min) == 40, "v4l2_query_ext_ctrl.minimum");
    assert!(offset_of!(QueryControl, flags) == 72, "v4l2_query_ext_ctrl.flags");
    assert!(offset_of!(QueryControl, elems) == 80, "v4l2_query_ext_ctrl.elems");
    assert!(size_of::<QueryMenu>() == 44, "v4l2_querymenu");
    assert!(offset_of!(QueryMenu, name) == 8, "v4l2_querymenu.name");
    assert!(size_of::<Event>() == 136, "v4l2_event");
    assert!(offset_of!(Event, changes) == 8, "v4l2_event.u");
    assert!(offset_of!(Event, value) == 8 + 8, "v4l2_event_ctrl.value");
    assert!(offset_of!(Event, flags) == 8 + 16, "v4l2_event_ctrl.flags");
    assert!(offset_of!(Event, pending) == 72, "v4l2_event.pending");
    assert!(offset_of!(Event, id) == 96, "v4l2_event.id");
    assert!(size_of::<EventSubscription>() == 32, "v4l2_event_subscription");
};
