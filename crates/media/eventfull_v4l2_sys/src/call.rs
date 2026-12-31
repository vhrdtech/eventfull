//! The calls a program may make of a driver with bytes of its own: none of them takes a pointer from these bytes.

use core::mem::size_of;

use crate::layout::{
    Buffer, Capability, Control, Event, EventSubscription, Format, FormatDesc, IntervalEnum, QueryControl, QueryMenu, RequestBuffers,
    SizeEnum, StreamParm,
};

/// The kind of queue this crate works with, `V4L2_BUF_TYPE_VIDEO_CAPTURE`: frames in one plane.
pub const VIDEO_CAPTURE: u32 = 1;

/// Most bytes a call carries: the longest of its structures.
pub const CALL_BYTES_MAX: usize = size_of::<QueryControl>();

/// Whether a call hands bytes to the kernel, gets them back, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Read,
    Write,
    Both,
}

/// The number of a call: `_IOR`, `_IOW` and `_IOWR` of `asm-generic/ioctl.h`, which x86_64 and aarch64 use alike.
const fn number(way: Way, number: u8, size: usize) -> u32 {
    let way = match way {
        Way::Write => 1,
        Way::Read => 2,
        Way::Both => 3,
    };
    assert!(size < 1 << 14, "a call's size has 14 bits");
    way << 30 | (size as u32) << 16 | (b'V' as u32) << 8 | number as u32
}

/// A call whose bytes hold numbers and texts only.
///
/// The buffer calls are not here: [crate::Queue] makes them, as a buffer could name memory of the program for the
/// kernel to write to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Call {
    /// `VIDIOC_QUERYCAP`: what the device is.
    Capability,
    /// `VIDIOC_ENUM_FMT`: one of its pixel formats.
    EnumFormats,
    /// `VIDIOC_G_FMT`: the format set.
    GetFormat,
    /// `VIDIOC_S_FMT`: sets a format, which the driver may change.
    SetFormat,
    /// `VIDIOC_G_PARM`: the interval set.
    GetParm,
    /// `VIDIOC_S_PARM`: sets an interval, which the driver may change.
    SetParm,
    /// `VIDIOC_ENUM_FRAMESIZES`: one of a pixel format's sizes.
    EnumSizes,
    /// `VIDIOC_ENUM_FRAMEINTERVALS`: one of a size's intervals.
    EnumIntervals,
    /// `VIDIOC_QUERY_EXT_CTRL`: one of its controls.
    QueryControl,
    /// `VIDIOC_QUERYMENU`: an entry of a control's list.
    QueryMenu,
    /// `VIDIOC_G_CTRL`: a control's value.
    GetControl,
    /// `VIDIOC_S_CTRL`: sets a control.
    SetControl,
    /// `VIDIOC_SUBSCRIBE_EVENT`: asks to be told of something.
    SubscribeEvent,
    /// `VIDIOC_DQEVENT`: the next thing told.
    NextEvent,
}

impl Call {
    /// Every call.
    pub const ALL: [Self; 14] = [
        Self::Capability,
        Self::EnumFormats,
        Self::GetFormat,
        Self::SetFormat,
        Self::GetParm,
        Self::SetParm,
        Self::EnumSizes,
        Self::EnumIntervals,
        Self::QueryControl,
        Self::QueryMenu,
        Self::GetControl,
        Self::SetControl,
        Self::SubscribeEvent,
        Self::NextEvent,
    ];

    /// The call's name in the kernel's header.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Capability => "VIDIOC_QUERYCAP",
            Self::EnumFormats => "VIDIOC_ENUM_FMT",
            Self::GetFormat => "VIDIOC_G_FMT",
            Self::SetFormat => "VIDIOC_S_FMT",
            Self::GetParm => "VIDIOC_G_PARM",
            Self::SetParm => "VIDIOC_S_PARM",
            Self::EnumSizes => "VIDIOC_ENUM_FRAMESIZES",
            Self::EnumIntervals => "VIDIOC_ENUM_FRAMEINTERVALS",
            Self::QueryControl => "VIDIOC_QUERY_EXT_CTRL",
            Self::QueryMenu => "VIDIOC_QUERYMENU",
            Self::GetControl => "VIDIOC_G_CTRL",
            Self::SetControl => "VIDIOC_S_CTRL",
            Self::SubscribeEvent => "VIDIOC_SUBSCRIBE_EVENT",
            Self::NextEvent => "VIDIOC_DQEVENT",
        }
    }

    /// Bytes the call carries.
    pub const fn size(self) -> usize {
        match self {
            Self::Capability => size_of::<Capability>(),
            Self::EnumFormats => size_of::<FormatDesc>(),
            Self::GetFormat | Self::SetFormat => size_of::<Format>(),
            Self::GetParm | Self::SetParm => size_of::<StreamParm>(),
            Self::EnumSizes => size_of::<SizeEnum>(),
            Self::EnumIntervals => size_of::<IntervalEnum>(),
            Self::QueryControl => size_of::<QueryControl>(),
            Self::QueryMenu => size_of::<QueryMenu>(),
            Self::GetControl | Self::SetControl => size_of::<Control>(),
            Self::SubscribeEvent => size_of::<EventSubscription>(),
            Self::NextEvent => size_of::<Event>(),
        }
    }

    /// The call's number.
    pub const fn number(self) -> u32 {
        let (way, at) = match self {
            Self::Capability => (Way::Read, 0),
            Self::EnumFormats => (Way::Both, 2),
            Self::GetFormat => (Way::Both, 4),
            Self::SetFormat => (Way::Both, 5),
            Self::GetParm => (Way::Both, 21),
            Self::SetParm => (Way::Both, 22),
            Self::EnumSizes => (Way::Both, 74),
            Self::EnumIntervals => (Way::Both, 75),
            Self::QueryControl => (Way::Both, 103),
            Self::QueryMenu => (Way::Both, 37),
            Self::GetControl => (Way::Both, 27),
            Self::SetControl => (Way::Both, 28),
            Self::SubscribeEvent => (Way::Write, 90),
            Self::NextEvent => (Way::Read, 89),
        };
        number(way, at, self.size())
    }

    /// Whether the call's bytes start, or go on after an index, with the kind of queue: for another kind than
    /// [VIDEO_CAPTURE] the same bytes can hold pointers, so the crate writes it itself.
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    pub(crate) const fn queue_kind_at(self) -> Option<usize> {
        match self {
            Self::GetFormat | Self::SetFormat | Self::GetParm | Self::SetParm => Some(0),
            Self::EnumFormats => Some(4),
            _ => None,
        }
    }
}

/// `VIDIOC_REQBUFS`: asks for buffers.
pub(crate) const REQUEST_BUFFERS: u32 = number(Way::Both, 8, size_of::<RequestBuffers>());
/// `VIDIOC_QUERYBUF`: where a buffer lies.
pub(crate) const QUERY_BUFFER: u32 = number(Way::Both, 9, size_of::<Buffer>());
/// `VIDIOC_QBUF`: gives a buffer to the driver.
pub(crate) const QUEUE_BUFFER: u32 = number(Way::Both, 15, size_of::<Buffer>());
/// `VIDIOC_DQBUF`: takes a filled one back.
pub(crate) const DEQUEUE_BUFFER: u32 = number(Way::Both, 17, size_of::<Buffer>());
/// `VIDIOC_STREAMON`: starts the camera.
pub(crate) const STREAM_ON: u32 = number(Way::Write, 18, size_of::<i32>());
/// `VIDIOC_STREAMOFF`: stops it.
pub(crate) const STREAM_OFF: u32 = number(Way::Write, 19, size_of::<i32>());

/// The numbers against the kernel's, as a C compiler gives them from `linux/videodev2.h` for x86_64; aarch64 has the
/// same.
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(Call::Capability.number() == 0x8068_5600, "VIDIOC_QUERYCAP");
    assert!(Call::EnumFormats.number() == 0xc040_5602, "VIDIOC_ENUM_FMT");
    assert!(Call::GetFormat.number() == 0xc0d0_5604, "VIDIOC_G_FMT");
    assert!(Call::SetFormat.number() == 0xc0d0_5605, "VIDIOC_S_FMT");
    assert!(Call::GetParm.number() == 0xc0cc_5615, "VIDIOC_G_PARM");
    assert!(Call::SetParm.number() == 0xc0cc_5616, "VIDIOC_S_PARM");
    assert!(Call::EnumSizes.number() == 0xc02c_564a, "VIDIOC_ENUM_FRAMESIZES");
    assert!(Call::EnumIntervals.number() == 0xc034_564b, "VIDIOC_ENUM_FRAMEINTERVALS");
    assert!(Call::QueryControl.number() == 0xc0e8_5667, "VIDIOC_QUERY_EXT_CTRL");
    assert!(Call::QueryMenu.number() == 0xc02c_5625, "VIDIOC_QUERYMENU");
    assert!(Call::GetControl.number() == 0xc008_561b, "VIDIOC_G_CTRL");
    assert!(Call::SetControl.number() == 0xc008_561c, "VIDIOC_S_CTRL");
    assert!(Call::SubscribeEvent.number() == 0x4020_565a, "VIDIOC_SUBSCRIBE_EVENT");
    assert!(Call::NextEvent.number() == 0x8088_5659, "VIDIOC_DQEVENT");
    assert!(REQUEST_BUFFERS == 0xc014_5608, "VIDIOC_REQBUFS");
    assert!(QUERY_BUFFER == 0xc058_5609, "VIDIOC_QUERYBUF");
    assert!(QUEUE_BUFFER == 0xc058_560f, "VIDIOC_QBUF");
    assert!(DEQUEUE_BUFFER == 0xc058_5611, "VIDIOC_DQBUF");
    assert!(STREAM_ON == 0x4004_5612, "VIDIOC_STREAMON");
    assert!(STREAM_OFF == 0x4004_5613, "VIDIOC_STREAMOFF");
};
