//! Decoders keyed by item type (TL-90): what an event lane shows of an item's payload.
//!
//! An app implements [Decoder] for each item type it knows and registers it in [Decoders] under the type's identity,
//! [ItemType]: the crate that defines it and its path in that crate, as a track's [TypeRefOwned] names them. The
//! bundle a track names is left out of the identity: every change to an API tree changes its bundle's hash, so a
//! store written by an older build names the same type by another hash, and the decoder still reads its items, as
//! wire_weaver's evolution rules let a type read its older values. A decoder gives an item's labels, longest first,
//! into the [Texts] an event lane keeps ([EventLaneInput::look](crate::events::EventLaneInput::look)); its colour
//! category (TL-40); and its tooltip lines, name and value, into a [Tooltip]. Each text takes the lane's significant
//! digits (TL-45), to write its floats with: [float] writes one so.
//!
//! A type whose items need other items of their run, such as ids named in another track, registers a
//! [DecoderFactory] instead ([Decoders::register_per_run]). It is given the run, as a [RunAt], and makes that run's
//! decoder once: [Decoders::for_run_track] picks a track's decoder in a run, and a lane of several runs keeps one per
//! layer ([LayerDecoders]). A track picked without its run ([Decoders::for_track]) takes the fallbacks.
//!
//! A type with no decoder is shown by the look its run keeps of the track's items (MOD-21): a module states it, and the
//! file alone is enough. [Decoders::for_run_def] and [Decoders::for_described_def] know the track, and take the look of
//! its own output; where only the type is known, the first output's counts.
//!
//! A type with neither falls back, in this order:
//!
//! 1. its fields by name, decoded by wire_weaver's dynamic decoder (`ww_self`, W1) from the bundle the track names:
//!    the one its run carries ([Decoders::for_described_track], [Decoders::for_run_track]), exact for an item of any
//!    age, else one given to [Decoders::add_bundle] with that hash, else the newest given of the type's crate
//!    whose wire version reads the type's ([eventfull_core::reads_wire]), without the fields an older item may lack;
//!    A type found in none of them is read as the program knows it ([Decoders::set_known_types], TL-358);
//! 2. the payload as text, when it is UTF-8 with no control characters;
//! 3. the payload's bytes in hex.
//!
//! A WireWeaver track that names no item type takes the type of the stream at its path, from the same bundles in the
//! same order: a struct or an enum decodes as if the track named it, a bare number by the stream's name.
//!
//! [Decoders::for_track] picks one per track, once; [LaneDecoder] reads payloads by ordinal from a track's
//! [EventReads](eventfull_store::EventReads) and gives `look` and tooltips, a group's listing up to [TOOLTIP_ITEMS_MAX] items, and what a
//! [Group] holds of each kind. Everything is
//! `Send + Sync`, for a lane laid out on any thread. A registered decoder, the text and the hex fallback allocate
//! nothing once the buffers they write into have grown; the fields fallback builds a value tree per call.
//!
//! ```
//! use std::sync::Arc;
//! use eventfull_view::decode::{Decoder, Decoders, ItemType, Tooltip, float};
//! use eventfull_view::series::Digits;
//! use eventfull_view::Texts;
//!
//! /// Payload: a big-endian f32 temperature in degrees.
//! struct Temperature;
//!
//! impl Decoder for Temperature {
//!     fn labels(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Texts) {
//!         if let Ok(b) = <[u8; 4]>::try_from(payload) {
//!             let t = f64::from(f32::from_be_bytes(b));
//!             out.list_fmt(format_args!("temperature {} C", float(t, digits)));
//!             out.list_fmt(format_args!("{}", float(t, digits)));
//!         }
//!     }
//!
//!     fn tooltip(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Tooltip) {
//!         if let Ok(b) = <[u8; 4]>::try_from(payload) {
//!             out.row("temperature", format_args!("{}", float(f64::from(f32::from_be_bytes(b)), digits))).unit("C");
//!         }
//!     }
//! }
//!
//! let ty = ItemType::new("sensors", "Temperature");
//! let mut decoders = Decoders::default();
//! decoders.register(ty.clone(), Arc::new(Temperature));
//!
//! let payload = 23.456_f32.to_be_bytes();
//! let track = decoders.for_type(Some(&ty));
//! let mut texts = Texts::default();
//! let start = texts.list_start();
//! track.labels(&payload, 0, &mut texts);
//! let labels: Vec<&str> = texts.list(texts.list_since(start)).collect();
//! assert_eq!(labels, ["temperature 23.5 C", "23.5"]);
//!
//! // a lane set to five digits
//! let five = track.clone().with_digits(Digits::new(5).expect("in range"));
//! let start = texts.list_start();
//! five.labels(&payload, 0, &mut texts);
//! assert_eq!(texts.list(texts.list_since(start)).next(), Some("temperature 23.456 C"));
//!
//! // a type nobody registered: text, else hex
//! let other = decoders.for_type(None);
//! texts.clear();
//! other.labels(&[0xFF, 0x01], 0, &mut texts);
//! assert_eq!(texts.list(texts.list_since(0)).next(), Some("FF 01"));
//! ```

mod burst;
mod cells;
mod fallback;
mod fields;
mod graph;
mod group;
mod lacking;
mod lane;
mod looks;
mod media;
mod number;
mod packet;
mod resolution;
mod run;
mod run_bundles;
mod run_look;
mod shown;
mod tooltip;

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt::{self, Write as _};
use std::sync::Arc;

use eventfull_core::TrackId;
use eventfull_field::{find_stored, known_stream, known_type, stream_item};
use eventfull_store::describe::{Described, track_def_id};
use eventfull_time::Tick;
use ww_self::{ApiBundleOwned, TypeOwned};
use ww_tape::{ItemsOwned, TrackDefOwned, TypeRefOwned};

use crate::digits::StackText;
use crate::events::{FlagTable, Severity};
use crate::icons::{IconKey, IconRenderer, IconRenderers, IconTrack};
use crate::known_types::{self, KnownTypes};
use crate::series::{Digits, LaneDigits, SeriesLook};
use crate::texts::Texts;

pub use burst::{BURST_ENERGY_UNIT, burst_about, burst_type};
pub use cells::{CELLS_MAX, Cell, CellValue, Cells, WHOLE_CHARS_MAX};
pub use graph::{ARRAY_GRAPHS_MAX, GRAPH_FIELDS_MAX, GraphFields};
pub use group::{GROUP_BYTES_MAX, GROUP_ITEMS_MAX, Gaps, Group, GroupItems, GroupKind, Level, SummaryRow};
pub use lane::{LAST_OF_KIND_BYTES_MAX, LAST_OF_KIND_ITEMS_MAX, LaneDecoder, TOOLTIP_ITEMS_MAX, listed_near};
pub use looks::{ItemLooks, LOOKS_ITEMS_MAX};
use media::{KeyDecoder, PacketDecoder};
pub use media::{key_type, packet_type};
pub use number::NumberField;
pub use packet::{Direction, FieldMut, PACKET_FIELDS_MAX, Packet, PacketField};
pub use run::{DecoderFactory, LayerDecoders, RunAt};
use run_bundles::RunBundles;
use run_look::RunLooks;
pub use shown::{
    BuiltIn, SHOWN_KEPT_MAX, SUMMARY_KEPT_MAX, ShowAsk, ShowHost, ShowReply, ShowWhat, ShownBy, ShownType, WANTED_BYTES_MAX, WANTED_MAX,
    show_items,
};
pub use tooltip::{RowMut, Tooltip, TooltipItem};

/// An item type's identity: the crate defining it and its path in that crate, whatever bundle a track names it by.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemType {
    krate: String,
    path: String,
}

impl ItemType {
    /// The type at `path` (modules from the crate root and the type's name, `::` between them) of the crate whose id
    /// is `krate` (its package name, as a bundle's `FullVersion` names it).
    pub fn new(krate: &str, path: &str) -> Self {
        Self { krate: krate.to_owned(), path: path.to_owned() }
    }

    /// The id of the crate defining it.
    pub fn krate(&self) -> &str {
        &self.krate
    }

    /// Its path in the crate.
    pub fn path(&self) -> &str {
        &self.path
    }
}

impl From<&TypeRefOwned> for ItemType {
    fn from(t: &TypeRefOwned) -> Self {
        Self::new(&t.krate.crate_id, &t.path)
    }
}

/// A bundle [Decoders::add_bundle] took: its ApiHash and its root crate, whose types an app registers decoders for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedBundle {
    /// The ApiHash a track names the bundle by.
    pub hash: [u8; 8],
    /// The id of the crate at the bundle's root.
    pub krate: String,
}

impl AddedBundle {
    /// The item type at `path` of the bundle's root crate.
    pub fn item(&self, path: &str) -> ItemType {
        ItemType::new(&self.krate, path)
    }
}

/// What a lane shows of the items of one type, from their payloads.
///
/// Called while a lane is laid out, often: write into the buffers given and keep any scratch in the decoder, so a
/// warm frame allocates nothing.
///
/// The texts take the lane's significant digits ([crate::LaneDef::digits], TL-45) in `digits`: a label the lane's
/// own, a tooltip and a packet one more ([Digits::readout]). A decoder writes its floats to them, by [float] or its
/// own rule; integers, ids and bytes stay exact.
pub trait Decoder: Send + Sync {
    /// Lists the item's labels into `out`, longest first: full, short, id (TL-43), each by [Texts::list_str] or
    /// [Texts::list_fmt], floats to `digits` significant digits. None fits: none is drawn.
    fn labels(&self, payload: &[u8], flags: u32, digits: u8, out: &mut Texts);

    /// The item's colour category, 0 and up, from its payload (TL-40); None leaves the lane's colour.
    fn category(&self, _payload: &[u8], _flags: u32) -> Option<u8> {
        None
    }

    /// Adds the item's tooltip lines to `out`, name and value, by [Tooltip::line], floats to `digits` significant
    /// digits.
    fn tooltip(&self, payload: &[u8], flags: u32, digits: u8, out: &mut Tooltip);

    /// Fills `out`, given empty, with the item's fields as table cells (AX-1): a name each, and a number with its
    /// unit, an integer, a flag or a text. An instance table sorts by them. False, by default, leaves the table the
    /// item's longest label as one text cell.
    fn cells(&self, _payload: &[u8], _flags: u32, _out: &mut Cells) -> bool {
        false
    }

    /// What the field `name` of [Self::cells] measures, in plain words: the tooltip over its column in an instance
    /// table (AX-1). None, by default, leaves the column its name alone.
    fn about(&self, _name: &str) -> Option<&str> {
        None
    }

    /// Whether its items read as packets: a lane of [LaneLook::Auto](crate::packets::LaneLook::Auto) draws them as
    /// packet rows with time down. False by default.
    fn packets(&self) -> bool {
        false
    }

    /// Fills `out`, cleared, with the item as a packet (E14): direction, id, length, name or note, fields with their
    /// units, bit ranges and raw values, and the bytes shown raw. False, by default, leaves it to the bytes fallback:
    /// the payload's length and bytes, its text as the name. Floats to `digits` significant digits.
    fn packet(&self, _payload: &[u8], _flags: u32, _digits: u8, _out: &mut Packet) -> bool {
        false
    }

    /// Whether an item may show elsewhere than its start: [Self::shown_at] is asked for each item drawn alone. False
    /// by default.
    fn moves(&self) -> bool {
        false
    }

    /// Where the item shows on its track's clock when that is not its start: a packet's presentation tick, where the
    /// item starts at its decode tick. None, by default, draws it at its start.
    fn shown_at(&self, _payload: &[u8], _flags: u32) -> Option<Tick> {
        None
    }

    /// Whether its items carry keys: a lane draws a row per key, in order of each key's first item (TL-199). False by
    /// default: overlapping items are packed into the fewest rows.
    fn keyed(&self) -> bool {
        false
    }

    /// Writes the item's key into `out`, given empty: what its row is named by, a piece's id (TL-199). False, by
    /// default, for an item without one; such items share one row.
    fn key(&self, _payload: &[u8], _flags: u32, _out: &mut String) -> bool {
        false
    }

    /// Writes the item's kind into `out`, given empty, as people name it: `0x123`, `IDR frame`. A card says how long
    /// before the item the last one of its kind was (TL-55). By default its key; false for an item without a kind.
    fn item_kind(&self, payload: &[u8], flags: u32, out: &mut String) -> bool {
        self.key(payload, flags, out)
    }

    /// How bad the item is, from its payload: a frame refused, a checksum that does not match. A group's card counts a
    /// kind's bad items apart and names them always (TL-55). Normal by default.
    fn severity(&self, _payload: &[u8], _flags: u32) -> Severity {
        Severity::Normal
    }

    /// How strong the item is, in any one unit that orders the lane's items: a burst's peak. A group's card shows the
    /// key value ([RowMut::key]) of its strongest and its weakest item (TL-55). None by default.
    fn level(&self, _payload: &[u8], _flags: u32) -> Option<f64> {
        None
    }

    /// Whether a lane draws an item alone in the colour of its [Self::severity] where its flags say nothing of it. False by
    /// default: the flags tell the errors at any zoom, this only where an item is drawn alone.
    fn marks_severity(&self) -> bool {
        false
    }

    /// Whether what the other calls say of the item stays so. False while an answer to come changes it: a lane keeps
    /// nothing of the item then, and is laid out again at another [Decoders::answered] (TL-375). True by default.
    fn ready(&self, _payload: &[u8], _flags: u32) -> bool {
        true
    }

    /// The same decoder for a lane of `digits`, where what it gives hangs on them beyond the texts of a call. None, by
    /// default, for one that takes them with each call.
    fn at_digits(&self, _digits: Digits) -> Option<Arc<dyn Decoder>> {
        None
    }

    /// Why it shows the plain fields of every item in place of what it is there for; the lane says so (TL-375). None by
    /// default.
    fn fault(&self) -> Option<Arc<str>> {
        None
    }

    /// Whether it has something to say of a group's items together, by [Self::summary]. False by default.
    fn summarises(&self) -> bool {
        false
    }

    /// Adds to `out` what a group's card says of its items together (TL-375). False while the answer is on its way.
    fn summary(&self, _group: GroupItems, _out: &mut Vec<SummaryRow>) -> bool {
        true
    }

    /// Adds to `out` the numbers the item carries (AX-2): what a histogram or a table column of its track may read,
    /// each by a path [Self::number] takes. None by default.
    fn numbers(&self, _payload: &[u8], _flags: u32, _out: &mut Vec<NumberField>) {}

    /// The number at `path` of the item, one [Self::numbers] lists, in its unit. None by default.
    fn number(&self, _payload: &[u8], _flags: u32, _path: &str) -> Option<f64> {
        None
    }
}

/// `x` to `digits` significant digits, for a [Decoder]'s texts.
///
/// Written the way a lane writes a float without a unit ([LaneDigits::of_value]), trailing zeros dropped: "0.561",
/// "1", "−12.3e−6"; a dash for NaN.
pub fn float(x: f64, digits: u8) -> impl fmt::Display {
    fmt::from_fn(move |f| {
        let mut t = StackText::<64>::new();
        write!(t, "{}", LaneDigits::of_value(x, digits, "").value_shown(x, ""))?;
        let text = t.as_str();
        let (digits, power) = text.split_at(text.find('e').unwrap_or(text.len()));
        let digits = if digits.contains('.') {
            digits.trim_end_matches('0').trim_end_matches('.')
        } else {
            digits
        };
        write!(f, "{digits}{power}")
    })
}

/// A host's looks of series tracks: the look of the track with a label, or none ([Decoders::set_series_looks]).
pub type SeriesLooks = Arc<dyn Fn(&str) -> Option<Arc<SeriesLook>> + Send + Sync>;

/// Why a bundle was not taken.
#[derive(Debug)]
pub enum DecodeError {
    /// The bytes are not a `ww_self` API bundle, or its generic types do not resolve.
    Bundle(Box<dyn Error + Send + Sync>),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bundle(_) => f.write_str("not an API bundle, or one whose generic types do not resolve"),
        }
    }
}

impl Error for DecodeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Bundle(e) => Some(e.as_ref()),
        }
    }
}

/// The decoders an app registered, by item type, and the API bundles the fields fallback reads types from.
///
/// Its default holds the decoders of `eventfull_core`'s own media items: a packet track's packets ([packet_type])
/// and a keys track's keys ([key_type]).
#[derive(Clone)]
pub struct Decoders {
    by_type: BTreeMap<ItemType, Registered>,
    /// The bundles given, by ApiHash.
    bundles: BTreeMap<Vec<u8>, Arc<ApiBundleOwned>>,
    /// The runs' own bundles decoded so far, shared by every clone.
    of_runs: Arc<RunBundles>,
    /// The host's look of a series track, by its label.
    series: Option<SeriesLooks>,
    /// The renderers of icon lanes, by track label and type (TL-162).
    icons: IconRenderers,
    /// The definitions the program holds, for the types a run only names.
    known: KnownTypes,
    /// What shows the items of single tracks (TL-375).
    shown: BTreeMap<TrackId, ShownBy>,
}

impl fmt::Debug for Decoders {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decoders")
            .field("types", &self.by_type.keys().collect::<Vec<_>>())
            .field("bundles", &self.bundles.len())
            .field("series", &self.series.is_some())
            .field("icons", &self.icons)
            .field("known", &self.known)
            .field("shown", &self.shown.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Default for Decoders {
    fn default() -> Self {
        let mut d = Self {
            by_type: BTreeMap::new(),
            bundles: BTreeMap::new(),
            of_runs: Arc::default(),
            series: None,
            icons: IconRenderers::default(),
            known: KnownTypes::default(),
            shown: BTreeMap::new(),
        };
        d.register(packet_type(), Arc::new(PacketDecoder));
        d.register(burst_type(), Arc::new(burst::BurstDecoder));
        d.register(key_type(), Arc::new(KeyDecoder));
        d
    }
}

/// A type's decoder as an app registered it.
#[derive(Clone)]
enum Registered {
    /// One decoder for its items in every run.
    Payload(Arc<dyn Decoder>),
    /// A decoder made for each run.
    PerRun(Arc<dyn DecoderFactory>),
}

impl Decoders {
    /// Decodes the items of type `ty` by `decoder`, in place of any decoder or factory it had.
    pub fn register(&mut self, ty: ItemType, decoder: Arc<dyn Decoder>) {
        self.by_type.insert(ty, Registered::Payload(decoder));
    }

    /// Decodes the items of type `ty` in each run by the decoder `factory` makes for that run, in place of any
    /// decoder or factory it had: for a type whose items need other items of their run ([DecoderFactory]). Its tracks
    /// take a decoder by [Self::for_run_track]; without the run ([Self::for_track], [Self::for_type]) they fall back.
    pub fn register_per_run(&mut self, ty: ItemType, factory: Arc<dyn DecoderFactory>) {
        self.by_type.insert(ty, Registered::PerRun(factory));
    }

    /// Shows the items of the track `track` by `by`, in every run it has, in place of what shows them otherwise: the decoder
    /// of their type, the look of their run, their fields (TL-375). Until `by` has an answer, and after it failed, an item
    /// is shown as it is otherwise.
    ///
    /// It holds for a track taken with its definition: [Self::for_described_def], [Self::for_run_def].
    pub fn show_track(&mut self, track: TrackId, by: ShownBy) {
        self.shown.insert(track, by);
    }

    /// A number that is another one once an answer of [Self::show_track] came: what is laid out by these decoders is laid
    /// out again then.
    pub fn answered(&self) -> u64 {
        self.shown.values().map(ShownBy::answered).fold(0, u64::wrapping_add)
    }

    /// Whether an answer of [Self::show_track] is under way: a picture waits for it.
    pub fn is_asking(&self) -> bool {
        self.shown.values().any(ShownBy::is_asking)
    }

    /// Whether the items of a track whose items are `items`, of a run whose definitions are `described`, decode by a
    /// decoder made for their run: the caller gives [Self::for_run_track] the run.
    pub fn per_run(&self, items: &ItemsOwned, described: &Described) -> bool {
        let is_per_run = |ty: &ItemType| matches!(self.by_type.get(ty), Some(Registered::PerRun(_)));
        match item_type(items) {
            Some(ty) => is_per_run(&ItemType::from(ty)),
            None => self
                .stream_fields(items, &|hash| self.of_runs.get(described, hash, &self.known))
                .and_then(|f| f.item_type())
                .is_some_and(|ty| is_per_run(&ty)),
        }
    }

    /// Draws the icons of the tracks `key` names by `renderer`, in place of any it had (TL-162): a track's label wins
    /// over its type, and a track with neither takes a default ([DefaultIcon](crate::icons::DefaultIcon)).
    pub fn register_icons(&mut self, key: IconKey, renderer: Arc<dyn IconRenderer>) {
        self.icons.register(key, renderer);
    }

    /// The renderer of the icons of `track`: registered for its label, else its type, else its default.
    pub fn icon_renderer(&self, track: &IconTrack) -> &Arc<dyn IconRenderer> {
        self.icons.for_track(track)
    }

    /// Whether the host registered a renderer for the icons of `track`.
    pub fn has_icons(&self, track: &IconTrack) -> bool {
        self.icons.registered(track).is_some()
    }

    /// Whether an icon says something of the values of `track` ([IconRenderers::fit]).
    pub fn icons_fit(&self, track: &IconTrack) -> bool {
        self.icons.fit(track)
    }

    /// Draws the lane of each series track as `looks` says for its label, in place of the looks it had (TL-128). The
    /// host reads its own labels: which part names the track and which its dimensions or key.
    pub fn set_series_looks(&mut self, looks: SeriesLooks) {
        self.series = Some(looks);
    }

    /// Reads the types a run names without a definition as `known` has them, and says so where a definition is shown
    /// (TL-358). None are known by default.
    pub fn set_known_types(&mut self, known: KnownTypes) {
        self.known = known;
        // those decoded so far had their left out types filled in from the set before
        self.of_runs = Arc::default();
    }

    /// The definitions the program holds.
    pub fn known_types(&self) -> &KnownTypes {
        &self.known
    }

    /// The look of the series track labelled `label`; none where the host gives none.
    pub fn series_look(&self, label: &str) -> Option<Arc<SeriesLook>> {
        self.series.as_ref().and_then(|looks| looks(label))
    }

    /// Takes the API bundle `bytes` (`ww_self` `ApiBundle` in shrink_wrap, as a run's describe set holds it), for the
    /// fields fallback of the types it defines: of a track naming its hash, and of a track of its root crate named by
    /// a hash not given, whose wire version this bundle's reads ([eventfull_core::reads_wire]).
    pub fn add_bundle(&mut self, bytes: &[u8]) -> Result<AddedBundle, DecodeError> {
        let bundle = Arc::new(Self::decode_bundle(bytes)?);
        let hash = ww_self::signature::api_hash(bytes);
        let krate = bundle
            .crate_version(bundle.root.crate_idx.0)
            .map_err(|e| DecodeError::Bundle(e.into()))?
            .crate_id
            .clone();
        self.bundles.insert(hash.to_vec(), bundle);
        Ok(AddedBundle { hash, krate })
    }

    /// The API bundle `bytes` decoded, for [Self::for_track_in]: a run's own bundle, decoded once and kept by the
    /// caller for the tracks that name it. Every use of a generic type in it is instantiated, by the program that wrote
    /// it or here, so a field of a generic type (`Fixed<Ratio, Milli, u16>`) decodes.
    pub fn decode_bundle(bytes: &[u8]) -> Result<ApiBundleOwned, DecodeError> {
        Self::decode_with(bytes, &KnownTypes::default())
    }

    /// [Self::decode_bundle], the types the bundle leaves out taken from `known`.
    fn decode_with(bytes: &[u8], known: &KnownTypes) -> Result<ApiBundleOwned, DecodeError> {
        let bundle = ww_self::snapshot::decode(bytes).map_err(|e| DecodeError::Bundle(e.into()))?;
        known_types::ready(bundle, known).map_err(DecodeError::Bundle)
    }

    /// The decoder of a track whose items are `items` (its [TrackDefOwned::items](ww_tape::TrackDefOwned::items)),
    /// chosen once for the track. A typed item (a ShrinkWrap value, an item of a WireWeaver stream) gets a registered
    /// decoder, or its fields from a bundle given that defines it; anything else text or hex.
    pub fn for_track(&self, items: &ItemsOwned) -> TrackDecoder {
        self.for_track_in(items, None)
    }

    /// [Self::for_track] of a track whose run carries `run_bundle`, the bundle its type names: its fields decode by
    /// that bundle, exact for an item of any age, before any bundle given.
    pub fn for_track_in(&self, items: &ItemsOwned, run_bundle: Option<&Arc<ApiBundleOwned>>) -> TrackDecoder {
        self.choose(items, &|_| run_bundle.cloned(), None, None)
    }

    /// [Self::for_track] of a track of a run whose definitions are `described`: its fields decode by the bundle the
    /// run carries, before any bundle given. A type registered per run needs [Self::for_run_track] ([Self::per_run]).
    pub fn for_described_track(&self, items: &ItemsOwned, described: &Described) -> TrackDecoder {
        self.choose_described(items, RunLooks::new(described, None), described)
    }

    /// [Self::for_described_track] of the track `def`: where the run keeps a look for each of several outputs of one
    /// type, the track is shown by that of its own. It also tells the errors and warnings among its items
    /// ([TrackDecoder::flags]).
    pub fn for_described_def(&self, def: &TrackDefOwned, described: &Described) -> TrackDecoder {
        let plain = self.choose_described(&def.items, RunLooks::new(described, Some(def.key)), described);
        self.shown(def, plain, &|hash| self.of_runs.get(described, hash, &self.known))
    }

    /// The decoder of the track `def`: what the app shows it by, over `plain`, which shows it otherwise.
    fn shown(&self, def: &TrackDefOwned, plain: TrackDecoder, of_run: OfRun<'_>) -> TrackDecoder {
        let Some(by) = self.shown.get(&track_def_id(def)) else {
            return plain;
        };
        let ty = item_type(&def.items).cloned();
        let bundle = ty.as_ref().and_then(|ty| self.exact(&ty.bundle, of_run));
        let flags = plain.flags.clone();
        let decoder = by.decoder(ty, bundle, plain);
        TrackDecoder { flags, ..TrackDecoder::of(Chosen::Registered(decoder)) }
    }

    fn choose_described(&self, items: &ItemsOwned, looks: RunLooks<'_>, described: &Described) -> TrackDecoder {
        self.choose(items, &|hash| self.of_runs.get(described, hash, &self.known), None, Some(looks))
    }

    /// [Self::for_described_track] of a track of `run`: a type registered per run ([Self::register_per_run]) decodes
    /// by the decoder its factory makes for `run`. Called once per run and track.
    pub fn for_run_track(&self, items: &ItemsOwned, run: RunAt<'_>) -> TrackDecoder {
        self.choose_run(items, RunLooks::new(run.reader().events.described(), None), run)
    }

    /// [Self::for_run_track] of the track `def`: where the run keeps a look for each of several outputs of one type, the
    /// track is shown by that of its own. It also tells the errors and warnings among its items ([TrackDecoder::flags]).
    pub fn for_run_def(&self, def: &TrackDefOwned, run: RunAt<'_>) -> TrackDecoder {
        let described = run.reader().events.described();
        let plain = self.choose_run(&def.items, RunLooks::new(described, Some(def.key)), run);
        self.shown(def, plain, &|hash| self.of_runs.get(described, hash, &self.known))
    }

    fn choose_run(&self, items: &ItemsOwned, looks: RunLooks<'_>, run: RunAt<'_>) -> TrackDecoder {
        let of_run = |hash: &[u8]| self.of_runs.get(run.reader().events.described(), hash, &self.known);
        self.choose(items, &of_run, Some(run), Some(looks))
    }

    /// The decoder of a track whose items are `items`, of `run` where known, `of_run` giving its run's bundle and `looks`
    /// the looks the run keeps.
    fn choose(&self, items: &ItemsOwned, of_run: OfRun<'_>, run: Option<RunAt<'_>>, looks: Option<RunLooks<'_>>) -> TrackDecoder {
        let stream = self.stream_fields(items, of_run);
        let ty = item_type(items).map(ItemType::from).or_else(|| stream.as_ref()?.item_type());
        let made = match ty.and_then(|ty| self.by_type.get(&ty)) {
            Some(Registered::Payload(d)) => Some(Arc::clone(d)),
            Some(Registered::PerRun(f)) => run.and_then(|r| f.for_run(r)),
            None => None,
        };
        let look = looks.and_then(|looks| Some((looks, looks.look(item_type(items)?)?)));
        // what wrote the items set their flags, whatever decodes them
        let flags = look.as_ref().and_then(|(looks, look)| looks.flags(look));
        let by_look = || {
            let ty = item_type(items)?;
            let (_, look) = look?;
            run_look::decoder(look, ty, || self.exact(&ty.bundle, of_run))
        };
        let chosen = if let Some(d) = made.or_else(by_look) {
            Chosen::Registered(d)
        } else {
            let fields = stream.or_else(|| self.type_fields(item_type(items)?, of_run));
            fields.map_or(Chosen::Bytes, |f| Chosen::Fields(Arc::new(f)))
        };
        TrackDecoder { flags, ..TrackDecoder::of(chosen) }
    }

    /// The decoder of items of type `ty` when the track's crate version is not at hand: a registered decoder, else
    /// text or hex. The fields fallback needs [Self::for_track]; a type registered per run, [Self::for_run_track].
    pub fn for_type(&self, ty: Option<&ItemType>) -> TrackDecoder {
        match ty.and_then(|t| self.by_type.get(t)) {
            Some(Registered::Payload(d)) => TrackDecoder::of(Chosen::Registered(Arc::clone(d))),
            Some(Registered::PerRun(_)) | None => TrackDecoder::of(Chosen::Bytes),
        }
    }

    /// The fields of type `t`: from the run's bundle or the bundle given with its hash, else from the one given of
    /// its crate on the newest wire version that reads `t`'s, else as the program knows it.
    fn type_fields(&self, t: &TypeRefOwned, of_run: OfRun<'_>) -> Option<fields::Fields> {
        let found = self.exact(&t.bundle, of_run).and_then(|b| {
            let idx = find_stored(&b, &t.krate, &t.path)?;
            Some((b, idx, None))
        });
        let found = found.or_else(|| {
            let known = self.bundles.values().filter_map(|b| known_type(b, t).map(|(i, at)| (b, i, Some(at))));
            known.max_by_key(|(b, ..)| b.crate_wire(0)).map(|(b, i, at)| (Arc::clone(b), i, at))
        });
        let (bundle, idx, stored_at) = found.or_else(|| self.known.find_ready(t))?;
        let ty = TypeOwned::OutOfLine { type_idx: shrink_wrap::UNib32(idx) };
        Some(fields::Fields::new(bundle, ty, &t.path, stored_at))
    }

    /// The fields of the items of a WireWeaver stream or property whose track names no item type, by its path in the bundles
    /// [Self::type_fields] reads, in the same order; None for any other `items`.
    fn stream_fields(&self, items: &ItemsOwned, of_run: OfRun<'_>) -> Option<fields::Fields> {
        let ItemsOwned::WireWeaver { api, bundle, path, item: None, wire, .. } = items else {
            return None;
        };
        let exact = self.exact(bundle, of_run);
        if let Some(b) = &exact
            && let Some(s) = stream_item(b, path)
        {
            return Some(fields::Fields::of_stream(Arc::clone(b), s, None));
        }
        let known = self.bundles.values().filter_map(|b| Some((b, known_stream(b, (api, *wire), path)?)));
        let (b, (s, stored_at)) = known.max_by_key(|(b, _)| b.crate_wire(0))?;
        Some(fields::Fields::of_stream(Arc::clone(b), s, Some(stored_at)))
    }

    /// The bundle of ApiHash `hash`: its run's, else the one given.
    fn exact(&self, hash: &[u8], of_run: OfRun<'_>) -> Option<Arc<ApiBundleOwned>> {
        of_run(hash).or_else(|| self.bundles.get(hash).cloned())
    }
}

/// Gives the bundle a track's run carries, by the ApiHash the track names; None where the run has none.
type OfRun<'a> = &'a dyn Fn(&[u8]) -> Option<Arc<ApiBundleOwned>>;

/// The item type a track's `items` name: a ShrinkWrap value's, or a WireWeaver stream's that names one.
fn item_type(items: &ItemsOwned) -> Option<&TypeRefOwned> {
    match items {
        ItemsOwned::ShrinkWrap(ty) | ItemsOwned::WireWeaver { item: Some(ty), .. } => Some(ty),
        _ => None,
    }
}

/// How one track's items are decoded: chosen by [Decoders::for_track], cheap to clone, `Send + Sync`.
///
/// Its texts write floats to the lane's significant digits ([Self::with_digits]): labels to its digits, tooltips and
/// packets to its readout's, a registered decoder's ([Decoder]) and the fields fallback's alike.
#[derive(Clone)]
pub struct TrackDecoder {
    chosen: Chosen,
    digits: Digits,
    flags: Option<Arc<FlagTable>>,
}

#[derive(Clone)]
enum Chosen {
    Registered(Arc<dyn Decoder>),
    Fields(Arc<fields::Fields>),
    Bytes,
}

/// Which way a [TrackDecoder] decodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DecoderKind {
    /// A decoder the app registered for the type, or the look the run keeps of its items.
    Registered,
    /// Fields by name from the type's bundle, falling back to text or hex where a payload does not decode.
    Fields,
    /// Text when the payload is UTF-8, else hex.
    Bytes,
}

impl fmt::Debug for TrackDecoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TrackDecoder").field(&self.kind()).finish()
    }
}

impl TrackDecoder {
    /// Text when the payload is UTF-8, else hex.
    pub(crate) const BYTES: Self = Self { chosen: Chosen::Bytes, digits: Digits::DEFAULT, flags: None };

    fn of(chosen: Chosen) -> Self {
        Self { chosen, digits: Digits::DEFAULT, flags: None }
    }

    /// The decoder writing floats to `digits`, a lane's ([crate::LaneDef::digits]).
    #[must_use]
    pub fn with_digits(mut self, digits: Digits) -> Self {
        self.digits = digits;
        if let Chosen::Registered(d) = &self.chosen
            && let Some(d) = d.at_digits(digits)
        {
            self.chosen = Chosen::Registered(d);
        }
        self
    }

    /// The decoder the app registered, or the look or the host that shows the items; None for a fallback.
    fn registered(&self) -> Option<&Arc<dyn Decoder>> {
        match &self.chosen {
            Chosen::Registered(d) => Some(d),
            Chosen::Fields(_) | Chosen::Bytes => None,
        }
    }

    /// Whether what it says of an item stays so, as [Decoder::ready]; always for a fallback.
    pub fn ready(&self, payload: &[u8], flags: u32) -> bool {
        self.registered().is_none_or(|d| d.ready(payload, flags))
    }

    /// Why it shows plain fields only, as [Decoder::fault].
    pub fn fault(&self) -> Option<Arc<str>> {
        self.registered().and_then(|d| d.fault())
    }

    /// Whether a lane draws a lone item by its [Self::severity], as [Decoder::marks_severity].
    pub fn marks_severity(&self) -> bool {
        self.registered().is_some_and(|d| d.marks_severity())
    }

    /// Whether it has something to say of a group's items together, as [Decoder::summarises].
    pub fn summarises(&self) -> bool {
        self.registered().is_some_and(|d| d.summarises())
    }

    /// Adds what a group's card says of its items together to `out`, as [Decoder::summary].
    pub fn summary(&self, group: GroupItems, out: &mut Vec<SummaryRow>) -> bool {
        self.registered().is_none_or(|d| d.summary(group, out))
    }

    /// The significant digits its labels write floats to: [Digits::DEFAULT] unless set.
    pub fn digits(&self) -> Digits {
        self.digits
    }

    /// What the bits in the flags of its items mean, for a lane: where the look its run keeps of the track says which items
    /// are errors or warnings. None where the run does not say.
    pub fn flags(&self) -> Option<&FlagTable> {
        self.flags.as_deref()
    }

    /// Which way it decodes.
    pub fn kind(&self) -> DecoderKind {
        match &self.chosen {
            Chosen::Registered(_) => DecoderKind::Registered,
            Chosen::Fields(_) => DecoderKind::Fields,
            Chosen::Bytes => DecoderKind::Bytes,
        }
    }

    /// Lists an item's labels into `out`, longest first, as [Decoder::labels].
    pub fn labels(&self, payload: &[u8], flags: u32, out: &mut Texts) {
        match &self.chosen {
            Chosen::Registered(d) => d.labels(payload, flags, self.digits.get(), out),
            Chosen::Fields(f) => {
                if !f.labels(payload, self.digits.get(), out) {
                    fallback::labels(payload, out);
                }
            }
            Chosen::Bytes => fallback::labels(payload, out),
        }
    }

    /// An item's colour category, as [Decoder::category]; None for every fallback.
    pub fn category(&self, payload: &[u8], flags: u32) -> Option<u8> {
        match &self.chosen {
            Chosen::Registered(d) => d.category(payload, flags),
            Chosen::Fields(_) | Chosen::Bytes => None,
        }
    }

    /// Whether its items read as packets, as [Decoder::packets]: a registered decoder says; the fields fallback does;
    /// text and hex do not.
    pub fn packets(&self) -> bool {
        match &self.chosen {
            Chosen::Registered(d) => d.packets(),
            Chosen::Fields(_) => true,
            Chosen::Bytes => false,
        }
    }

    /// Whether an item may show elsewhere than its start, as [Decoder::moves]; never for a fallback.
    pub fn moves(&self) -> bool {
        matches!(&self.chosen, Chosen::Registered(d) if d.moves())
    }

    /// Where an item shows when that is not its start, as [Decoder::shown_at]; None for every fallback.
    pub fn shown_at(&self, payload: &[u8], flags: u32) -> Option<Tick> {
        match &self.chosen {
            Chosen::Registered(d) => d.shown_at(payload, flags),
            Chosen::Fields(_) | Chosen::Bytes => None,
        }
    }

    /// Whether its items carry keys, as [Decoder::keyed]; never for a fallback.
    pub fn keyed(&self) -> bool {
        matches!(&self.chosen, Chosen::Registered(d) if d.keyed())
    }

    /// Writes an item's key into `out`, given empty, as [Decoder::key]; false for every fallback.
    pub fn key(&self, payload: &[u8], flags: u32, out: &mut String) -> bool {
        match &self.chosen {
            Chosen::Registered(d) => d.key(payload, flags, out),
            Chosen::Fields(_) | Chosen::Bytes => false,
        }
    }

    /// Writes an item's kind into `out`, given empty, as [Decoder::item_kind]; false for every fallback.
    pub fn item_kind(&self, payload: &[u8], flags: u32, out: &mut String) -> bool {
        match &self.chosen {
            Chosen::Registered(d) => d.item_kind(payload, flags, out),
            Chosen::Fields(_) | Chosen::Bytes => false,
        }
    }

    /// How bad an item is, as [Decoder::severity]; normal for every fallback.
    pub fn severity(&self, payload: &[u8], flags: u32) -> Severity {
        match &self.chosen {
            Chosen::Registered(d) => d.severity(payload, flags),
            Chosen::Fields(_) | Chosen::Bytes => Severity::Normal,
        }
    }

    /// How strong an item is, as [Decoder::level]; None for every fallback.
    pub fn level(&self, payload: &[u8], flags: u32) -> Option<f64> {
        match &self.chosen {
            Chosen::Registered(d) => d.level(payload, flags),
            Chosen::Fields(_) | Chosen::Bytes => None,
        }
    }

    /// The numbers an item carries, as [Decoder::numbers]: a registered decoder's, or every field of the item's type
    /// that reads as a number or a quantity, nested ones by their dotted path. None for text and hex.
    pub fn numbers(&self, payload: &[u8], flags: u32) -> Vec<NumberField> {
        let mut out = Vec::new();
        match &self.chosen {
            Chosen::Registered(d) => d.numbers(payload, flags, &mut out),
            Chosen::Fields(f) => f.numbers(payload, &mut out),
            Chosen::Bytes => {}
        }
        out
    }

    /// The number at `path` of an item, one [Self::numbers] lists, in its unit; None where the item has none there.
    pub fn number(&self, payload: &[u8], flags: u32, path: &str) -> Option<f64> {
        match &self.chosen {
            Chosen::Registered(d) => d.number(payload, flags, path),
            Chosen::Fields(f) => f.number(payload, path),
            Chosen::Bytes => None,
        }
    }

    /// The number at `path` of an item as [Self::number], and what it is: its name and its unit.
    pub fn number_with_unit(&self, payload: &[u8], flags: u32, path: &str) -> Option<(f64, NumberField)> {
        match &self.chosen {
            Chosen::Registered(d) => {
                let x = d.number(payload, flags, path)?;
                let mut fields = Vec::new();
                d.numbers(payload, flags, &mut fields);
                let field = fields.into_iter().find(|f| f.path == path);
                Some((x, field.unwrap_or_else(|| NumberField::plain(path))))
            }
            Chosen::Fields(f) => f.number_with_unit(payload, path),
            Chosen::Bytes => None,
        }
    }

    /// The numbers of the item type that draw as graphs (TRK-9). None for items without a known type, and for a registered
    /// decoder's: it draws them its own way.
    pub fn graphs(&self) -> GraphFields {
        match &self.chosen {
            Chosen::Fields(f) => f.graphs(),
            Chosen::Registered(_) | Chosen::Bytes => GraphFields { rest: true, ..GraphFields::default() },
        }
    }

    /// Fills `out` with an item as a packet, as [Decoder::packet]; where it gives none, the fields fallback's or the
    /// bytes fallback's.
    pub fn packet(&self, payload: &[u8], flags: u32, out: &mut Packet) {
        out.clear();
        let done = match &self.chosen {
            Chosen::Registered(d) => d.packet(payload, flags, self.digits.readout(), out),
            Chosen::Fields(f) => f.packet(payload, self.digits.readout(), out),
            Chosen::Bytes => false,
        };
        if !done {
            out.clear();
            fallback::packet(payload, out);
        }
    }

    /// Fills `out`, cleared, with an item's fields as table cells, as [Decoder::cells]; where it gives none, the fields
    /// fallback's, else the item's longest label as the one text cell `label`.
    pub fn cells(&self, payload: &[u8], flags: u32, out: &mut Cells) {
        out.clear();
        let done = match &self.chosen {
            Chosen::Registered(d) => d.cells(payload, flags, out),
            Chosen::Fields(f) => f.cells(payload, self.digits.readout(), out),
            Chosen::Bytes => false,
        };
        if done {
            return;
        }
        out.clear();
        out.label(|texts| self.labels(payload, flags, texts));
    }

    /// What the field `name` of [Self::cells] measures, as [Decoder::about]; None for a field no decoder describes.
    pub fn about(&self, name: &str) -> Option<&str> {
        match &self.chosen {
            Chosen::Registered(d) => d.about(name),
            Chosen::Fields(_) | Chosen::Bytes => None,
        }
    }

    /// Adds an item's tooltip lines to `out`, as [Decoder::tooltip].
    pub fn tooltip(&self, payload: &[u8], flags: u32, out: &mut Tooltip) {
        match &self.chosen {
            Chosen::Registered(d) => d.tooltip(payload, flags, self.digits.readout(), out),
            Chosen::Fields(f) => {
                if !f.tooltip(payload, (self.digits.readout(), fields::TOOLTIP_FIELDS_MAX), out) {
                    fallback::tooltip(payload, out);
                }
            }
            Chosen::Bytes => fallback::tooltip(payload, out),
        }
    }

    /// Adds every field of a value to `out` where [Self::tooltip] stops at what a tooltip holds, [ALL_FIELDS_MAX] the
    /// most. False, and nothing added, for a value that does not decode: it has no text or hex in its place.
    pub(crate) fn all_fields(&self, payload: &[u8], flags: u32, out: &mut Tooltip) -> bool {
        match &self.chosen {
            Chosen::Registered(d) => {
                d.tooltip(payload, flags, self.digits.readout(), out);
                true
            }
            Chosen::Fields(f) => f.tooltip(payload, (self.digits.readout(), ALL_FIELDS_MAX), out),
            Chosen::Bytes => false,
        }
    }
}

/// The most fields [TrackDecoder::all_fields] adds: a bound on what a file can ask for.
const ALL_FIELDS_MAX: usize = 1_024;

#[cfg(test)]
mod stream_tests;
#[cfg(test)]
mod tests;
