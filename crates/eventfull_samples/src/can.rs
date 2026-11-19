//! CAN frames as an events track: each frame an item with its id, fault and data in the payload, errors and
//! warnings in the flags; and a decoder that names a frame in labels from longest to shortest.

use eventfull_datagen::can::{Fault, Frame, IDS, traffic};
use eventfull_time::Tick;

use crate::{EventsRun, Item, SampleError, events_run, ns_clock};

/// The flag of an error frame.
pub const FLAG_ERROR: u32 = 1;
/// The flag of a frame with a warning.
pub const FLAG_WARNING: u32 = 2;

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
        Fault::Crc { .. } | Fault::Form => FLAG_ERROR,
    }
}

/// Frame `f` as an item: its ticks, flags and payload.
fn item(f: &Frame) -> Item {
    Item {
        start: Tick(f.start),
        end: Tick(f.end),
        flags: flags(f),
        payload: payload(f),
    }
}

/// A finished run of `frames` as the 1 GHz track `can0.frames`.
pub fn run(frames: &[Frame]) -> Result<EventsRun, SampleError> {
    events_run(ns_clock()?, "can0.frames", frames.iter().map(item))
}

/// Frame 2's run of `seed` (`eventfull_datagen::can::traffic`) as [run] writes it.
pub fn frame2_run(seed: u64) -> Result<EventsRun, SampleError> {
    let key = crate::cache::Key::new("can.frame2").u64(seed);
    crate::events_cached(&key, ns_clock()?, "can0.frames", || Ok(traffic(seed).iter().map(item).collect()))
}

/// The labels of a frame from its payload: `0x123 [8] 11 22 ..`, `0x123 [8]`, `123`; an error frame names its
/// error. A payload too short for a frame is named "?".
pub fn name(payload: &[u8]) -> Named {
    let (Some(head), Some(data)) = (payload.get(..HEAD_BYTES), payload.get(HEAD_BYTES..)) else {
        return Named { labels: vec!["?".into()], category: 0 };
    };
    let &[lo, hi, fault, bit] = head else {
        return Named { labels: vec!["?".into()], category: 0 };
    };
    let id = u16::from_le_bytes([lo, hi]);
    let category = IDS.iter().position(|x| *x == id).map_or(0, |i| (i % 4) as u8);
    let labels = match fault {
        2 => vec![
            format!("0x{id:03X} CRC error, stuff bit {bit}"),
            format!("0x{id:03X} CRC error"),
            "CRC".into(),
            "!".into(),
        ],
        3 => vec![format!("0x{id:03X} form error"), "form err".into(), "!".into()],
        _ => {
            let shown: Vec<String> = data.iter().take(2).map(|b| format!("{b:02X}")).collect();
            let more = if data.len() > 2 { " .." } else { "" };
            vec![
                format!("0x{id:03X} [{}] {}{more}", data.len(), shown.join(" ")),
                format!("0x{id:03X} [{}]", data.len()),
                format!("{id:03X}"),
            ]
        }
    };
    Named { labels, category }
}
