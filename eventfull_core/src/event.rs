use crate::time::Instant;

#[derive(Debug, PartialEq)]
pub enum EventRef<'a> {
    /// e.g. interrupt or event with no data.
    Unit,

    Bool(bool),
    /// Digital signal sample.
    Digital(DigitalKind),
    /// Digital signal edge.
    Edge(EdgeKind),

    // I8(i8),
    // I16(i16),
    // I32(i32),
    // I64(i64),
    // U8(u8),
    // U16(u16),
    // U32(u32),
    // U64(u64),
    // F16(u16),
    F32(f32),
    // F64(f64),
    /// e.g. Ethernet.
    Frame {
        type_id: u32,
        bytes: &'a [u8],
    },
    CANBusFrame {},
    I2CTransaction {},
    SPITransaction {},

    LogMessage {},

    /// e.g. UART/USART.
    BytesStream(&'a [u8]),
    // Str(&'a str),
    // Json(&'a str),
}

#[derive(Debug, PartialEq, Eq)]
pub enum EdgeKind {
    Positive,
    Negative,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DigitalKind {
    High,
    Low,
}

pub enum EventKind {
    Unit,
    Bool,
    Digital,
    Edge,
    F32,
    Frame,
    CANBusFrame,
    I2CTransaction,
    SPITransaction,
    LogMessage,
    BytesStream,
}

// viable, how to weed out events with same starts? require a run to be with unique starts only?
// pub struct EventRunRef<'a> {
//     pub kind: EventKind,
//     pub data: &'a [u8],
// }
// pub enum EventRunRef<'a> {
//     Unit,
//     Bool(&'a [u8]),
//     Digital(&'a [u8]),
//     Edge(&'a [u8]),
//     F32(&'a [f32]),
//     Frame {
//         type_ids: &'a [u32],
//         frames: GenericByteArray,
//     },
// }

// Event represents a point in time or a span on a particular [track](crate::Track).
// Event can represent a received or sent frame, packet or message. A log message or even an
// analogue sample of some physical signal.
//
// Unique ID for each Event is kept to distinguish between them.
// Arbitrary data can be attached to Events through a reference into storage array.
// #[derive(Copy, Clone, Debug, PartialEq, Eq)]
// pub struct Event {
//     /// Monotonic ID for a particular track.
//     pub event_id: EventId,
//     /// T: Store a small amount of data in-line as well as in a separate storage?
//     // data: Option<(u8, [u8; 18])>,
//     pub data: Option<StorageRef>,
// }

// A list of Events that happened consecutively with a defined period.
// More efficient representation that uses less memory.
//
// T: Add jitter or confidence interval?
// #[derive(Debug)]
// pub struct EventRun {
//     period: Instant,
//     count: u32,
//     // track_id: TrackId,
//     // first_event_id: EventId,
//     data: StorageRef,
// }

// Index into arrays used to store actual event data. Consists of an array ID and index in that array.
// Data is distributed across many arrays to avoid large allocation and for other optimisation reasons.
// #[derive(Copy, Clone, Debug, PartialEq, Eq)]
// pub struct StorageRef {
//     pub array_id: u32,
//     pub in_array_idx: u32,
// }

impl<'a> EventRef<'a> {
    pub fn size_bytes(&self) -> usize {
        match self {
            EventRef::BytesStream(bytes) => bytes.len(),
            _ => unimplemented!(),
        }
    }

    // pub fn is_const_size(&self) -> bool {
    //     match self {
    //         EventRef::U8(_) => true,
    //         EventKind::RawBytes { .. } => false,
    //         _ => unimplemented!(),
    //     }
    // }
}

/// Uniquely identifies a track on a timeline.
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct TrackId(pub String);

/// Uniquely identifies an event on a [Track](crate::Track).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct EventId {
    start: Instant,
    /// If several Events are pushed with the same start, overflow index is incremented.
    overflow: u32,
}

// Uniquely identifies an event across many timelines in the current process
// pub struct GlobalEventId
