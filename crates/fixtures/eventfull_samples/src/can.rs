//! CAN frames as an events track.
//!
//! Each frame an item with its id, fault and data in the payload, errors and warnings in the flags; a decoder that
//! names a frame in labels from longest to shortest; frame 2's zooms and its group glyph board.

use std::fmt;

use eventfull_datagen::Rng;
use eventfull_datagen::can::{Fault, Frame, IDS, busy, traffic};
use eventfull_store::{JoinedReads, StoreError};
use eventfull_time::{FloatSecs, Tick};

use crate::{EventsRun, Item, SampleError, events_run, ns_clock};

/// The flag of a frame with a CRC error.
pub const FLAG_CRC: u32 = 1;
/// The flag of a frame with a warning.
pub const FLAG_WARNING: u32 = 2;
/// The flag of a frame with a form error.
pub const FLAG_FORM: u32 = 4;
/// The flags of the errors.
pub const FLAG_ERROR: u32 = FLAG_CRC | FLAG_FORM;
/// Each flag's bit and short name, as a decoder names them for a lane's labels.
pub const FLAG_NAMES: [(u8, &str); 3] = [(0, "CRC"), (1, "warning"), (2, "form")];
/// A frame's colour category, [Named::category], sits in its flags from this bit ...
pub const CATEGORY_SHIFT: u8 = 8;
/// ... this many bits wide.
pub const CATEGORY_WIDTH: u8 = 2;

/// The payload's head before the data bytes: id (2 bytes, little end first), fault, stuff bit.
const HEAD_BYTES: usize = 4;

/// What a frame is called, longest label first, and its colour category.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    /// Labels from longest to shortest (TL-43).
    pub labels: Vec<String>,
    /// The category its id colours it with, 0 to 3.
    pub category: u8,
}

fn payload(f: &Frame) -> Vec<u8> {
    let [lo, hi] = f.id.to_le_bytes();
    let (fault, bit) = match f.fault {
        Fault::None => (0, 0),
        Fault::Warning => (1, 0),
        Fault::Crc { stuff_bit } => (2, stuff_bit),
        Fault::Form => (3, 0),
    };
    let mut p = vec![lo, hi, fault, bit];
    p.extend_from_slice(&f.data);
    p
}

fn flags(f: &Frame) -> u32 {
    match f.fault {
        Fault::None => 0,
        Fault::Warning => FLAG_WARNING,
        Fault::Crc { .. } => FLAG_CRC,
        Fault::Form => FLAG_FORM,
    }
}

/// `f` as an item of `can0.frames`, its payload the one [name] reads.
pub fn item(f: &Frame) -> Item {
    let p = payload(f);
    Item {
        start: Tick(f.start),
        end: Tick(f.end),
        flags: flags(f) | (u32::from(name(&p).category) << CATEGORY_SHIFT),
        payload: p,
    }
}

/// A finished run of `frames` as the 1 GHz track `can0.frames`.
pub fn run(frames: &[Frame]) -> Result<EventsRun, SampleError> {
    events_run(ns_clock()?, "can0.frames", frames.iter().map(item))
}

/// A finished run of `items`, in start order, as the 1 GHz track `can0.frames`; the frames need not all be in memory at
/// once.
///
/// Written into a scratch folder deleted with the run, never cached: not for a run kept to a process's end.
pub fn stream(items: impl IntoIterator<Item = Item>) -> Result<EventsRun, SampleError> {
    crate::events_scratch(ns_clock()?, "can0.frames", items)
}

/// The first `frames` frames of `eventfull_datagen::can::busy(seed, every_s, per_burst, error_share)` as [run]
/// writes them, from the [cache](crate::cache): streamed into it once, never held in memory.
pub fn busy_run(seed: u64, (every_s, per_burst, error_share): (f64, f64, f64), frames: usize) -> Result<EventsRun, SampleError> {
    let key = crate::cache::Key::new("can.busy")
        .u64(seed)
        .u64(every_s.to_bits())
        .u64(per_burst.to_bits())
        .u64(error_share.to_bits())
        .u64(frames as u64);
    crate::events_cached(&key, ns_clock()?, "can0.frames", || {
        Ok(busy(seed, FloatSecs::of(every_s), per_burst, error_share).take(frames).map(|f| item(&f)))
    })
}

/// Frame 2's run of `seed` (`eventfull_datagen::can::traffic`) as [run] writes it.
pub fn frame2_run(seed: u64) -> Result<EventsRun, SampleError> {
    let key = crate::cache::Key::new("can.frame2").u64(seed);
    crate::events_cached(&key, ns_clock()?, "can0.frames", || Ok(traffic(seed).iter().map(item).collect::<Vec<_>>()))
}

/// Frame v02's run of `seed` (`eventfull_datagen::can::packets`): frame 2's with two frames on one tick and a 64-byte
/// CAN FD frame by its CRC error.
pub fn packets_run(seed: u64) -> Result<EventsRun, SampleError> {
    let key = crate::cache::Key::new("can.packets").u64(seed);
    crate::events_cached(&key, ns_clock()?, "can0.frames", || {
        Ok(eventfull_datagen::can::packets(seed).iter().map(item).collect::<Vec<_>>())
    })
}

/// The labels of a frame from its payload: `0x123 [8] 11 22 ..`, `0x123 [8]`, `123`; an error frame names its
/// error. A payload too short for a frame is named "?".
pub fn name(payload: &[u8]) -> Named {
    let mut labels = Vec::new();
    let category = write_labels(payload, |a| labels.push(a.to_string()));
    Named { labels, category }
}

/// Gives each label of a frame from its payload to `label`, longest first, as [name] names them, allocating nothing;
/// returns its colour category.
pub fn write_labels(payload: &[u8], mut label: impl FnMut(fmt::Arguments<'_>)) -> u8 {
    let (Some(&[lo, hi, fault, bit]), Some(data)) = (payload.get(..HEAD_BYTES), payload.get(HEAD_BYTES..)) else {
        label(format_args!("?"));
        return 0;
    };
    let id = u16::from_le_bytes([lo, hi]);
    let category = category(id);
    match fault {
        2 => {
            label(format_args!("0x{id:03X} CRC error, stuff bit {bit}"));
            label(format_args!("0x{id:03X} CRC error"));
            label(format_args!("CRC"));
            label(format_args!("!"));
        }
        3 => {
            label(format_args!("0x{id:03X} form error"));
            label(format_args!("form err"));
            label(format_args!("!"));
        }
        _ => {
            let more = if data.len() > 2 { " .." } else { "" };
            label(format_args!("0x{id:03X} [{}] {}{more}", data.len(), Shown(data)));
            label(format_args!("0x{id:03X} [{}]", data.len()));
            label(format_args!("{id:03X}"));
        }
    }
    category
}

/// A frame's first two data bytes in hex: `11 22`.
struct Shown<'a>(&'a [u8]);

impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, b) in self.0.iter().take(2).enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{b:02X}")?;
        }
        Ok(())
    }
}

/// The name of item `ordinal` of `reads`, a track [run] wrote; "?" for an item without a payload.
pub fn name_of(reads: &JoinedReads<'_>, ordinal: u64) -> Result<Named, StoreError> {
    Ok(name(&reads.with_payload(ordinal, <[u8]>::to_vec)?.unwrap_or_default()))
}

/// Gives each label of item `ordinal` of `reads` to `label`, as [name_of] names it, reading its payload in place and
/// allocating nothing.
pub fn write_labels_of(reads: &JoinedReads<'_>, ordinal: u64, mut label: impl FnMut(fmt::Arguments<'_>)) -> Result<(), StoreError> {
    if reads.with_payload(ordinal, |p| write_labels(p, &mut label))?.is_none() {
        write_labels(&[], label);
    }
    Ok(())
}

/// One of frame 2's zooms: a window and what it shows.
#[derive(Clone, Copy, Debug)]
pub struct Zoom {
    /// The window's start, from tick 0.
    pub start: FloatSecs,
    /// The window's span.
    pub span: FloatSecs,
    /// What it shows, the frame's caption.
    pub what: &'static str,
}

/// The time of the CRC error in frame 2's run of `seed`, from tick 0, the centre of zooms 2 to 5.
pub fn frame2_error(seed: u64) -> FloatSecs {
    let v = traffic(seed);
    let at = v.iter().find(|f| matches!(f.fault, Fault::Crc { .. })).map_or(0, |f| f.start);
    FloatSecs::of(at as f64 / 1e9)
}

/// Frame 2's five zooms of the run of `seed`: the whole run, then 2 s, 100 ms, 6 ms and 1.4 ms around its CRC error.
pub fn frame2_zooms(seed: u64) -> [Zoom; 5] {
    let te = frame2_error(seed).get();
    [
        Zoom {
            start: FloatSecs::of(0.0),
            span: FloatSecs::of(120.0),
            what: "whole run: two busy stretches as groups, idle heartbeats stay single",
        },
        Zoom {
            start: FloatSecs::of(te - 1.0),
            span: FloatSecs::of(2.0),
            what: "bursts as groups of 5 to 12, one with an error",
        },
        Zoom {
            start: FloatSecs::of(te - 0.05),
            span: FloatSecs::of(0.1),
            what: "the transition: frames 3 to 4 px wide merge when the gap is under 3 px",
        },
        Zoom {
            start: FloatSecs::of(te - 0.0025),
            span: FloatSecs::of(0.006),
            what: "single frames with short labels",
        },
        Zoom {
            start: FloatSecs::of(te - 0.0006),
            span: FloatSecs::of(0.0014),
            what: "single frames with full labels; the error has its own",
        },
    ]
}

/// The span of [glyph_board], from tick 0.
pub const BOARD_SPAN: FloatSecs = FloatSecs::of(1.0);

/// Frame 2's group glyph board over [BOARD_SPAN].
///
/// A frame alone, groups of 10, 100 and 10 000, a group with a warning ORed in, two errors beside the big group that
/// merge with each other, and an error alone.
pub fn glyph_board() -> Vec<Frame> {
    let frame = |t: f64, len: f64, id: u16, fault: Fault| Frame {
        start: (t * 1e9) as i64,
        end: ((t + len) * 1e9) as i64,
        id,
        data: vec![0x11, 0x22],
        fault,
    };
    let mut v = vec![frame(0.02, 0.002, 0x123, Fault::None)];
    // 10 and 100 about a millisecond apart, so they merge; 10 000 denser toward their start
    for (a, n) in [(0.12, 10u32), (0.27, 100)] {
        let mut r = Rng::new(u64::from(n));
        v.extend((0..n).map(|k| frame(a + 0.001 * (f64::from(k) + 0.5 * r.unit()), 0.0005, 0x2A0, Fault::None)));
    }
    let mut r = Rng::new(10_000);
    v.extend((0..10_000).map(|_| frame(0.50 + 0.2 * r.unit().powf(1.6), 0.0005, 0x2A0, Fault::None)));
    v.extend((0..20).map(|k| frame(0.78 + f64::from(k) * 0.002, 0.0005, 0x301, if k == 7 { Fault::Warning } else { Fault::None })));
    for t in [0.715, 0.717, 0.93] {
        v.push(frame(t, 0.0005, 0x0C4, Fault::Crc { stuff_bit: 41 }));
    }
    v.sort_by_key(|f| f.start);
    v
}

/// A frame's head and data, read from an item's payload as [item] writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRead<'a> {
    /// The 11-bit id.
    pub id: u16,
    /// What went wrong, if anything.
    pub fault: Fault,
    /// The data bytes.
    pub data: &'a [u8],
}

/// Where a frame's data bytes start in its payload.
pub const DATA_FROM: usize = HEAD_BYTES;

/// The frame `payload` holds; None for a payload too short for one.
pub fn frame_of(payload: &[u8]) -> Option<FrameRead<'_>> {
    let (&[lo, hi, fault, bit], data) = (payload.get(..HEAD_BYTES)?.first_chunk::<4>()?, payload.get(HEAD_BYTES..)?);
    let fault = match fault {
        1 => Fault::Warning,
        2 => Fault::Crc { stuff_bit: bit },
        3 => Fault::Form,
        _ => Fault::None,
    };
    Some(FrameRead { id: u16::from_le_bytes([lo, hi]), fault, data })
}

/// One signal of a message: `bits` bits from bit `start` of the data, the first byte's lowest bit first, scaled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Signal {
    /// Its name.
    pub name: &'static str,
    /// Its unit; empty for none.
    pub unit: &'static str,
    /// Its first bit.
    pub start: u32,
    /// How many bits, 1 to 32.
    pub bits: u32,
    /// Two's complement.
    pub signed: bool,
    /// The value is `raw × scale + offset`.
    pub scale: f64,
    /// ... and the offset.
    pub offset: f64,
    /// Decimals the value shows.
    pub decimals: usize,
}

impl Signal {
    /// Its bits, from and to.
    pub fn bit_range(&self) -> core::ops::Range<u32> {
        self.start..self.start + self.bits
    }

    /// Its raw bits in `data`; None where the data is too short for them.
    pub fn raw(&self, data: &[u8]) -> Option<u32> {
        let end = usize::try_from(self.start + self.bits).ok()?;
        if end > data.len() * 8 || self.bits == 0 || self.bits > 32 {
            return None;
        }
        let mut word = [0u8; 8];
        for (w, d) in word.iter_mut().zip(data) {
            *w = *d;
        }
        let v = (u64::from_le_bytes(word) >> self.start) & ((1u64 << self.bits) - 1);
        u32::try_from(v).ok()
    }

    /// Its value in `data`: raw, sign-extended when signed, times scale plus offset.
    pub fn value(&self, data: &[u8]) -> Option<f64> {
        let raw = self.raw(data)?;
        let r = if self.signed && raw >> (self.bits - 1) & 1 == 1 {
            f64::from(raw) - f64::from(1u32 << (self.bits - 1)) * 2.0
        } else {
            f64::from(raw)
        };
        Some(r * self.scale + self.offset)
    }

    /// Writes its value in `data` with its decimals: `81.5`; `-` where the data is too short.
    pub fn write_value(&self, data: &[u8], f: &mut impl fmt::Write) -> fmt::Result {
        match self.value(data) {
            Some(v) => write!(f, "{v:.*}", self.decimals),
            None => f.write_str("-"),
        }
    }

    /// Writes its raw value and scale: `0xA3 × 0.5`, `0x47 − 40`, `0xFDE × 0.1, signed`.
    pub fn write_raw(&self, data: &[u8], f: &mut impl fmt::Write) -> fmt::Result {
        let Some(raw) = self.raw(data) else { return f.write_str("-") };
        write!(f, "0x{raw:0w$X}", w = self.bits.div_ceil(4) as usize)?;
        if self.scale != 1.0 {
            write!(f, " \u{d7} {}", self.scale)?;
        }
        if self.offset < 0.0 {
            write!(f, " \u{2212} {}", -self.offset)?;
        } else if self.offset > 0.0 {
            write!(f, " + {}", self.offset)?;
        }
        if self.signed {
            f.write_str(", signed")?;
        }
        Ok(())
    }
}

/// A message by its id: its name, which way it goes, its signals.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Message {
    /// The id it travels under.
    pub id: u16,
    /// Its name.
    pub name: &'static str,
    /// Sent by the capturing node.
    pub tx: bool,
    /// Its signals.
    pub signals: &'static [Signal],
}

const fn sig(name: &'static str, unit: &'static str, (start, bits): (u32, u32), (scale, offset, decimals): (f64, f64, usize)) -> Signal {
    Signal { name, unit, start, bits, signed: false, scale, offset, decimals }
}

const fn signed(s: Signal) -> Signal {
    Signal { signed: true, ..s }
}

/// The messages of the frames [IDS] names.
pub const MESSAGES: [Message; 6] = [
    Message {
        id: 0x123,
        name: "BMS_Status",
        tx: false,
        signals: &[
            sig("soc", "%", (0, 8), (0.5, 0.0, 1)),
            sig("v", "V", (8, 16), (0.01, 0.0, 2)),
            signed(sig("i", "A", (24, 12), (0.1, 0.0, 1))),
            sig("temp", "\u{b0}C", (36, 8), (1.0, -40.0, 0)),
            sig("flags", "", (56, 8), (1.0, 0.0, 0)),
        ],
    },
    Message {
        id: 0x0C4,
        name: "Motor_Speed",
        tx: false,
        signals: &[
            sig("rpm", "rpm", (0, 16), (1.0, 0.0, 0)),
            signed(sig("torque", "N\u{b7}m", (16, 16), (0.1, 0.0, 1))),
        ],
    },
    Message {
        id: 0x2A0,
        name: "Steer_Angle",
        tx: false,
        signals: &[
            signed(sig("angle", "\u{b0}", (0, 16), (0.1, 0.0, 1))),
            signed(sig("rate", "\u{b0}/s", (16, 16), (1.0, 0.0, 0))),
        ],
    },
    Message {
        id: 0x18F,
        name: "Heartbeat",
        tx: false,
        signals: &[sig("counter", "", (0, 8), (1.0, 0.0, 0)), sig("state", "", (8, 8), (1.0, 0.0, 0))],
    },
    Message {
        id: 0x301,
        name: "Pack_Temps",
        tx: false,
        signals: &[
            sig("t0", "\u{b0}C", (0, 8), (1.0, -40.0, 0)),
            sig("t1", "\u{b0}C", (8, 8), (1.0, -40.0, 0)),
            sig("t2", "\u{b0}C", (16, 8), (1.0, -40.0, 0)),
            sig("t3", "\u{b0}C", (24, 8), (1.0, -40.0, 0)),
        ],
    },
    Message {
        id: 0x7DF,
        name: "OBD_Request",
        tx: true,
        signals: &[sig("mode", "", (0, 8), (1.0, 0.0, 0)), sig("pid", "", (8, 8), (1.0, 0.0, 0))],
    },
];

/// The message frames of `id` carry; None for an id with no message.
pub fn message(id: u16) -> Option<&'static Message> {
    MESSAGES.iter().find(|m| m.id == id)
}

/// The colour category a frame of `id` takes, as [name] gives it.
pub fn category(id: u16) -> u8 {
    IDS.iter().position(|x| *x == id).map_or(0, |i| (i % 4) as u8)
}
