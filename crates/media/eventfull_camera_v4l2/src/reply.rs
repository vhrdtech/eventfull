//! A driver's answers read out of their bytes, and the bytes of what is asked. Nothing is judged here but text.

use std::mem::offset_of;

use eventfull_camera_in::Interval;
use eventfull_v4l2_sys::Call;
use eventfull_v4l2_sys::layout::{
    Buffer, Capability, Control, Event, EventSubscription, Format, FormatDesc, IntervalEnum, QueryControl, QueryMenu, SizeEnum, StreamParm,
};
use exact_units::{Micros, Secs};

use crate::driver::{Calls, Errno};

/// The number at `at`; 0 past the end, which is what the kernel leaves in a field it does not fill.
pub(crate) fn u32_at(bytes: &[u8], at: usize) -> u32 {
    bytes.get(at..).and_then(|rest| rest.first_chunk()).map_or(0, |field| u32::from_ne_bytes(*field))
}

/// The number at `at`; 0 past the end.
fn i64_at(bytes: &[u8], at: usize) -> i64 {
    bytes.get(at..).and_then(|rest| rest.first_chunk()).map_or(0, |field| i64::from_ne_bytes(*field))
}

/// The text in the `len` bytes at `at`, up to its first zero: what is not UTF-8 replaced, control characters left out.
fn text_at(bytes: &[u8], at: usize, len: usize) -> String {
    let field = bytes.get(at..).unwrap_or_default();
    let field = field.get(..len).unwrap_or(field);
    let end = field.iter().position(|byte| *byte == 0).unwrap_or(field.len());
    let text = String::from_utf8_lossy(field.get(..end).unwrap_or_default());
    text.trim().chars().filter(|c| !c.is_control()).collect()
}

/// The bytes of a call, to be filled and asked.
pub(crate) struct Asked {
    call: Call,
    bytes: Vec<u8>,
}

impl Asked {
    pub(crate) fn new(call: Call) -> Self {
        Self { call, bytes: vec![0; call.size()] }
    }

    /// Writes `value` at `at`.
    pub(crate) fn with(mut self, at: usize, value: u32) -> Self {
        let field = self.bytes.get_mut(at..).and_then(|rest| rest.first_chunk_mut()).expect("a field lies in its call");
        *field = value.to_ne_bytes();
        self
    }

    /// Asks `driver`; its answer is the bytes.
    pub(crate) fn ask(mut self, driver: &impl Calls) -> Result<Vec<u8>, Errno> {
        driver.call(self.call, &mut self.bytes)?;
        Ok(self.bytes)
    }
}

/// `VIDIOC_QUERYCAP`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DeviceInfo {
    pub(crate) driver: String,
    pub(crate) card: String,
    pub(crate) bus: String,
    pub(crate) version: u32,
    /// What this node of the device can do.
    pub(crate) can: u32,
}

impl DeviceInfo {
    pub(crate) fn ask(driver: &impl Calls) -> Result<Self, Errno> {
        let reply = Asked::new(Call::Capability).ask(driver)?;
        let all = u32_at(&reply, offset_of!(Capability, capabilities));
        let node = u32_at(&reply, offset_of!(Capability, device_caps));
        Ok(Self {
            driver: text_at(&reply, offset_of!(Capability, driver), 16),
            card: text_at(&reply, offset_of!(Capability, card), 32),
            bus: text_at(&reply, offset_of!(Capability, bus_info), 32),
            version: u32_at(&reply, offset_of!(Capability, version)),
            can: if all & 0x8000_0000 == 0 { all } else { node },
        })
    }

    /// The version as the kernel counts it: `6.12.0`.
    pub(crate) fn version(&self) -> String {
        format!("{}.{}.{}", self.version >> 16 & 0xff, self.version >> 8 & 0xff, self.version & 0xff)
    }
}

/// `VIDIOC_ENUM_FMT`: pixel format `index`.
pub(crate) struct PixelsReply {
    pub(crate) name: String,
    pub(crate) code: u32,
    pub(crate) compressed: bool,
}

impl PixelsReply {
    pub(crate) fn ask(driver: &impl Calls, index: u32) -> Result<Self, Errno> {
        let reply = Asked::new(Call::EnumFormats).with(offset_of!(FormatDesc, index), index).ask(driver)?;
        Ok(Self {
            name: text_at(&reply, offset_of!(FormatDesc, description), 32),
            code: u32_at(&reply, offset_of!(FormatDesc, pixels)),
            compressed: u32_at(&reply, offset_of!(FormatDesc, flags)) & 1 != 0,
        })
    }
}

/// What a list of sizes or intervals has at one place: `[a, b]` once, or the least, the most and the step.
pub(crate) struct ListReply {
    /// 1 for one entry alone, 2 and 3 for a range.
    pub(crate) kind: u32,
    pub(crate) numbers: [u32; 6],
}

impl ListReply {
    fn read(reply: &[u8], kind: usize, numbers: usize) -> Self {
        Self {
            kind: u32_at(reply, kind),
            numbers: std::array::from_fn(|i| u32_at(reply, numbers + i * 4)),
        }
    }

    /// `VIDIOC_ENUM_FRAMESIZES`: size `index` of `pixels`.
    pub(crate) fn sizes(driver: &impl Calls, pixels: u32, index: u32) -> Result<Self, Errno> {
        let asked = Asked::new(Call::EnumSizes)
            .with(offset_of!(SizeEnum, index), index)
            .with(offset_of!(SizeEnum, pixels), pixels);
        Ok(Self::read(&asked.ask(driver)?, offset_of!(SizeEnum, kind), offset_of!(SizeEnum, sizes)))
    }

    /// `VIDIOC_ENUM_FRAMEINTERVALS`: interval `index` of `pixels` at `size`.
    pub(crate) fn intervals(driver: &impl Calls, pixels: u32, size: [u32; 2], index: u32) -> Result<Self, Errno> {
        let [width, height] = size;
        let asked = Asked::new(Call::EnumIntervals)
            .with(offset_of!(IntervalEnum, index), index)
            .with(offset_of!(IntervalEnum, pixels), pixels)
            .with(offset_of!(IntervalEnum, width), width)
            .with(offset_of!(IntervalEnum, height), height);
        Ok(Self::read(&asked.ask(driver)?, offset_of!(IntervalEnum, kind), offset_of!(IntervalEnum, intervals)))
    }
}

/// `struct v4l2_pix_format`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FormatReply {
    pub(crate) pixels: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) field: u32,
    pub(crate) stride: u32,
    pub(crate) space: u32,
    /// Matrix, range and transfer; 0 each where the driver does not fill them.
    pub(crate) more: [u32; 3],
}

/// `V4L2_PIX_FMT_PRIV_MAGIC`: the fields after `priv` count.
const PRIVATE_MAGIC: u32 = 0xfeed_cafe;

/// `V4L2_FIELD_NONE`: whole pictures, not every other row.
pub(crate) const FIELD_NONE: u32 = 1;

impl FormatReply {
    fn read(reply: &[u8]) -> Self {
        let more = u32_at(reply, offset_of!(Format, private)) == PRIVATE_MAGIC;
        let of = |at| if more { u32_at(reply, at) } else { 0 };
        Self {
            pixels: u32_at(reply, offset_of!(Format, pixels)),
            width: u32_at(reply, offset_of!(Format, width)),
            height: u32_at(reply, offset_of!(Format, height)),
            field: u32_at(reply, offset_of!(Format, field)),
            stride: u32_at(reply, offset_of!(Format, bytes_per_line)),
            space: u32_at(reply, offset_of!(Format, colour_space)),
            more: [
                of(offset_of!(Format, matrix)),
                of(offset_of!(Format, range)),
                of(offset_of!(Format, transfer)),
            ],
        }
    }

    /// `VIDIOC_S_FMT`: sets `pixels` in `size`; returns what the driver set.
    pub(crate) fn set(driver: &impl Calls, pixels: u32, size: [u32; 2]) -> Result<Self, Errno> {
        let [width, height] = size;
        let asked = Asked::new(Call::SetFormat)
            .with(offset_of!(Format, width), width)
            .with(offset_of!(Format, height), height)
            .with(offset_of!(Format, pixels), pixels)
            .with(offset_of!(Format, field), FIELD_NONE)
            .with(offset_of!(Format, private), PRIVATE_MAGIC);
        Ok(Self::read(&asked.ask(driver)?))
    }
}

/// `V4L2_CAP_TIMEPERFRAME`: the interval can be set.
const CAP_TIMEPERFRAME: u32 = 0x1000;

/// `VIDIOC_G_PARM`, or `VIDIOC_S_PARM` for `interval`: the interval set; `None` where the driver has none to set or
/// tells one that cannot be.
pub(crate) fn interval(driver: &impl Calls, interval: Option<Interval>) -> Result<Option<Interval>, Errno> {
    let asked = match interval {
        None => Asked::new(Call::GetParm),
        Some(interval) => Asked::new(Call::SetParm)
            .with(offset_of!(StreamParm, interval_num), interval.num())
            .with(offset_of!(StreamParm, interval_den), interval.den()),
    };
    let reply = match asked.ask(driver) {
        Ok(reply) => reply,
        Err(Errno::NOTTY | Errno::INVAL) => return Ok(None),
        Err(errno) => return Err(errno),
    };
    let set = [
        u32_at(&reply, offset_of!(StreamParm, interval_num)),
        u32_at(&reply, offset_of!(StreamParm, interval_den)),
    ];
    Ok((u32_at(&reply, offset_of!(StreamParm, capability)) & CAP_TIMEPERFRAME != 0)
        .then_some(set)
        .and_then(|[num, den]| Interval::new(num, den)))
}

/// `struct v4l2_query_ext_ctrl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ControlReply {
    pub(crate) id: u32,
    pub(crate) kind: u32,
    pub(crate) name: String,
    pub(crate) min: i64,
    pub(crate) max: i64,
    pub(crate) step: i64,
    pub(crate) default: i64,
    pub(crate) flags: u32,
}

/// `V4L2_CTRL_FLAG_NEXT_CTRL`: the control after the number.
pub(crate) const NEXT_CONTROL: u32 = 0x8000_0000;

impl ControlReply {
    /// `VIDIOC_QUERY_EXT_CTRL`: control `id`, or the one after it with [NEXT_CONTROL].
    pub(crate) fn ask(driver: &impl Calls, id: u32) -> Result<Self, Errno> {
        let reply = Asked::new(Call::QueryControl).with(offset_of!(QueryControl, id), id).ask(driver)?;
        Ok(Self {
            id: u32_at(&reply, offset_of!(QueryControl, id)),
            kind: u32_at(&reply, offset_of!(QueryControl, kind)),
            name: text_at(&reply, offset_of!(QueryControl, name), 32),
            min: i64_at(&reply, offset_of!(QueryControl, min)),
            max: i64_at(&reply, offset_of!(QueryControl, max)),
            step: i64_at(&reply, offset_of!(QueryControl, step)),
            default: i64_at(&reply, offset_of!(QueryControl, default)),
            flags: u32_at(&reply, offset_of!(QueryControl, flags)),
        })
    }
}

/// `VIDIOC_QUERYMENU`: entry `index` of control `id`: its name, or its number for a list of numbers.
pub(crate) fn menu_entry(driver: &impl Calls, id: u32, index: u32, numbers: bool) -> Result<String, Errno> {
    let asked = Asked::new(Call::QueryMenu)
        .with(offset_of!(QueryMenu, id), id)
        .with(offset_of!(QueryMenu, index), index);
    let reply = asked.ask(driver)?;
    let at = offset_of!(QueryMenu, name);
    Ok(if numbers {
        i64_at(&reply, at).to_string()
    } else {
        text_at(&reply, at, 32)
    })
}

/// `VIDIOC_G_CTRL`: the value of control `id`.
pub(crate) fn control_value(driver: &impl Calls, id: u32) -> Result<i32, Errno> {
    let reply = Asked::new(Call::GetControl).with(offset_of!(Control, id), id).ask(driver)?;
    Ok(u32_at(&reply, offset_of!(Control, value)).cast_signed())
}

/// `VIDIOC_S_CTRL`: sets control `id`.
pub(crate) fn set_control_value(driver: &impl Calls, id: u32, value: i32) -> Result<(), Errno> {
    let asked = Asked::new(Call::SetControl).with(offset_of!(Control, id), id);
    asked.with(offset_of!(Control, value), value.cast_unsigned()).ask(driver).map(drop)
}

/// `V4L2_EVENT_CTRL`: a control changed.
const EVENT_CONTROL: u32 = 3;

/// `V4L2_EVENT_SOURCE_CHANGE`: the picture did.
const EVENT_SOURCE: u32 = 5;

/// What to be told of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Topic {
    /// Changes of this control.
    Control(u32),
    /// Changes of the picture's size.
    Source,
}

/// `VIDIOC_SUBSCRIBE_EVENT`.
pub(crate) fn subscribe(driver: &impl Calls, topic: Topic) -> Result<(), Errno> {
    let (kind, id) = match topic {
        Topic::Control(id) => (EVENT_CONTROL, id),
        Topic::Source => (EVENT_SOURCE, 0),
    };
    let asked = Asked::new(Call::SubscribeEvent).with(offset_of!(EventSubscription, kind), kind);
    asked.with(offset_of!(EventSubscription, id), id).ask(driver).map(drop)
}

/// `struct v4l2_event`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EventReply {
    /// Control `id` has this value now.
    Control { id: u32, value: i64 },
    /// The picture's size changed.
    Source,
    /// Something else.
    Other,
}

impl EventReply {
    /// `VIDIOC_DQEVENT`: the next event; `None` when none waits.
    pub(crate) fn next(driver: &impl Calls) -> Result<Option<Self>, Errno> {
        let reply = match Asked::new(Call::NextEvent).ask(driver) {
            Ok(reply) => reply,
            Err(Errno::NOENT) => return Ok(None),
            Err(errno) => return Err(errno),
        };
        // the first bit of either says that the value, or the size, is what changed
        let changed = u32_at(&reply, offset_of!(Event, changes)) & 1 != 0;
        Ok(Some(match u32_at(&reply, offset_of!(Event, kind)) {
            EVENT_CONTROL if changed => Self::Control {
                id: u32_at(&reply, offset_of!(Event, id)),
                value: i64_at(&reply, offset_of!(Event, value)),
            },
            EVENT_SOURCE if changed => Self::Source,
            _ => Self::Other,
        }))
    }
}

/// `struct v4l2_buffer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BufferReply {
    pub(crate) used: u32,
    pub(crate) flags: u32,
    pub(crate) sequence: u32,
    pub(crate) seconds: Secs<i64>,
    pub(crate) micros: Micros<i64>,
}

impl BufferReply {
    pub(crate) fn read(reply: &[u8]) -> Self {
        Self {
            used: u32_at(reply, offset_of!(Buffer, bytes_used)),
            flags: u32_at(reply, offset_of!(Buffer, flags)),
            sequence: u32_at(reply, offset_of!(Buffer, sequence)),
            seconds: Secs::new(i64_at(reply, offset_of!(Buffer, seconds))),
            micros: Micros::new(i64_at(reply, offset_of!(Buffer, micros))),
        }
    }
}
