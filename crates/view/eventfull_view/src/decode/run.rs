//! Decoders made per run (TL-90): a type whose items name other items of their run, and the decoders of a lane's
//! layers, each its run's.

use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::RunReader;
use eventfull_store::describe::track_def_id;

use super::{Decoder, TrackDecoder};
use crate::events::FlagTable;

/// The run a [DecoderFactory] makes a decoder for: its id and its reader.
///
/// A run being written is read as its files hold it at the call: its sealed items, not those its writer still
/// holds.
#[derive(Clone, Copy)]
pub struct RunAt<'r> {
    id: RunId,
    reader: &'r RunReader,
}

impl<'r> RunAt<'r> {
    /// Run `id` read by `reader`.
    pub fn new(id: RunId, reader: &'r RunReader) -> Self {
        Self { id, reader }
    }

    /// The run's id.
    pub fn id(&self) -> RunId {
        self.id
    }

    /// The run's reader: its tracks' items, definitions and typed items.
    pub fn reader(&self) -> &'r RunReader {
        self.reader
    }

    /// The id of the run's track labelled `label`; None when the run has none. The first by number where several are.
    pub fn track(&self, label: &str) -> Option<TrackId> {
        self.reader.events.described().tracks.values().find(|d| d.label == label).map(track_def_id)
    }
}

/// Makes the [Decoder] of one item type for each run it reads: for a type whose items need other items of their run
/// to decode, such as ids whose names a run keeps in a track of its own.
///
/// Called once per run and type, not per frame: read what the decoder needs here and keep it in the decoder.
pub trait DecoderFactory: Send + Sync {
    /// The decoder of the type's items in `run`; None leaves them to the type's fallbacks (fields, text, hex).
    fn for_run(&self, run: RunAt<'_>) -> Option<Arc<dyn Decoder>>;
}

/// The decoders of a lane's items: one for the items of every layer, or one per layer, its run's.
///
/// What a lane asks of all its items ([Self::moves], [Self::keyed], [Self::packets]) holds when it holds for any
/// layer's decoder.
#[derive(Clone, Copy)]
pub enum LayerDecoders<'a> {
    /// One decoder for the items of every layer.
    One(&'a TrackDecoder),
    /// A decoder per layer, in the layers' order ([EventLayers::Many](crate::events::EventLayers::Many)). A layer past
    /// the last decoder takes text or hex.
    Each(&'a [TrackDecoder]),
}

/// The text-or-hex decoder of a layer without one of its own.
static BYTES: TrackDecoder = TrackDecoder::BYTES;

impl<'a> From<&'a TrackDecoder> for LayerDecoders<'a> {
    fn from(d: &'a TrackDecoder) -> Self {
        Self::One(d)
    }
}

impl<'a> From<&'a [TrackDecoder]> for LayerDecoders<'a> {
    fn from(d: &'a [TrackDecoder]) -> Self {
        Self::Each(d)
    }
}

impl<'a> From<&'a Vec<TrackDecoder>> for LayerDecoders<'a> {
    fn from(d: &'a Vec<TrackDecoder>) -> Self {
        Self::Each(d)
    }
}

impl<'a> LayerDecoders<'a> {
    /// The decoder of the items of layer `index`.
    pub fn of(self, index: usize) -> &'a TrackDecoder {
        match self {
            Self::One(d) => d,
            Self::Each(ds) => ds.get(index).unwrap_or(&BYTES),
        }
    }

    /// Each decoder.
    fn all(self) -> impl Iterator<Item = &'a TrackDecoder> {
        let (one, each) = match self {
            Self::One(d) => (Some(d), &[][..]),
            Self::Each(ds) => (None, ds),
        };
        one.into_iter().chain(each)
    }

    /// What the bits in the flags of the lane's items mean ([TrackDecoder::flags]): that of the first layer that says. The
    /// layers of a track are outputs of one name, whose bits have one meaning.
    pub fn flags(self) -> Option<&'a FlagTable> {
        self.all().find_map(TrackDecoder::flags)
    }

    /// Whether an item may show elsewhere than its start ([TrackDecoder::moves]).
    pub fn moves(self) -> bool {
        self.all().any(TrackDecoder::moves)
    }

    /// Whether items carry keys ([TrackDecoder::keyed]).
    pub fn keyed(self) -> bool {
        self.all().any(TrackDecoder::keyed)
    }

    /// Whether items read as packets ([TrackDecoder::packets]).
    pub fn packets(self) -> bool {
        self.all().any(TrackDecoder::packets)
    }

    /// Why the items of a layer are shown by their plain fields only, the first layer's that says ([TrackDecoder::fault]).
    pub fn fault(self) -> Option<Arc<str>> {
        self.all().find_map(TrackDecoder::fault)
    }

    /// Whether a lane draws a lone item by its severity ([TrackDecoder::marks_severity]).
    pub fn marks_severity(self) -> bool {
        self.all().any(TrackDecoder::marks_severity)
    }

    /// Whether a registered decoder or a look decodes any layer's items ([super::DecoderKind::Registered]): the only kind
    /// that gives colour categories.
    pub fn registered(self) -> bool {
        self.all().any(|d| d.kind() == super::DecoderKind::Registered)
    }
}
