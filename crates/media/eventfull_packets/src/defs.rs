//! The definitions of a packet track and of its keys track.

use eventfull_core::{EventsDef, ItemsOwned, KEY_PATH, PACKET_PATH, TrackId, TypeRefOwned, track_key};
use ww_tape::{ClockNum, DimensionOwned, Ends, Segment, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat};

/// An item of a packet track is a keyframe ([Packet::keyframe](eventfull_core::Packet::keyframe)).
pub const FLAG_KEYFRAME: u32 = 1;

/// An item of a packet track is an IDR picture: a decode starts there.
pub const FLAG_IDR: u32 = 1 << 1;

/// An item of a packet track carries its stream's setup ([Packet::setup](eventfull_core::Packet::setup)).
pub const FLAG_SETUP: u32 = 1 << 2;

/// What names a packet track and its keys track in a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacketTrackSpec {
    /// The packet track's number in its run.
    pub number: u32,
    /// The keys track's number, None for a stream with no keyframe index (sound, where every packet is one).
    pub keys_number: Option<u32>,
    /// The number of the run's media clock, which the items' ticks are on.
    pub clock: u32,
    /// The packet track's key; the keys track's is derived from it.
    pub key: TrackKey,
    /// The packet track's label: `src.video`; the keys track's is `src.video.keys`.
    pub label: String,
    /// The tracks' dimensions.
    pub dimensions: Vec<DimensionOwned>,
}

/// A packet track of a run to read, and its keys track where it has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackIds {
    pub packets: TrackId,
    pub keys: Option<TrackId>,
}

/// A packet track's definition and its keys track's.
#[derive(Debug, Clone, PartialEq)]
pub struct PacketTrackDefs {
    pub packets: TrackDefOwned,
    pub keys: Option<TrackDefOwned>,
}

impl PacketTrackDefs {
    /// The definitions `spec` names.
    pub fn new(spec: &PacketTrackSpec) -> Self {
        let packets = def(spec.number, spec, spec.key, &spec.label, PACKET_PATH, EventsDef { ends: Ends::Spans, flags: true });
        let keys = spec.keys_number.map(|n| {
            let key = track_key(spec.key.id().get(), &[Segment::Name("keys")]);
            def(n, spec, key, &format!("{}.keys", spec.label), KEY_PATH, EventsDef::INSTANTS)
        });
        Self { packets, keys }
    }

    /// The packet track's id.
    pub fn packets_id(&self) -> TrackId {
        eventfull_store::describe::track_def_id(&self.packets)
    }

    /// The keys track's id.
    pub fn keys_id(&self) -> Option<TrackId> {
        self.keys.as_ref().map(eventfull_store::describe::track_def_id)
    }
}

fn def(number: u32, spec: &PacketTrackSpec, key: TrackKey, label: &str, item: &str, kind: EventsDef) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(number),
        key,
        clock: ClockNum::new(spec.clock),
        dimensions: spec.dimensions.clone(),
        items: ItemsOwned::ShrinkWrap(item_type(item)),
        label: label.to_owned(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(kind),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// The type of `eventfull_core` at `path`, as a track names its items' type.
pub fn item_type(path: &str) -> TypeRefOwned {
    eventfull_core::type_ref_owned(path)
}

/// Whether `def`'s items are `eventfull_core`'s type at `path`, of any version of the crate.
pub fn is_item_type(def: &TrackDefOwned, path: &str) -> bool {
    matches!(&def.items, ItemsOwned::ShrinkWrap(t) if t.krate.crate_id == eventfull_core::crate_version().crate_id && t.path == path)
}
