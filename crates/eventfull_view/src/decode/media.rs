//! The decoders of `eventfull_core`'s own media items (TL-124): a packet track's [Packet]s and its keys track's
//! [Key]s, registered in every [Decoders](super::Decoders) by default.
//!
//! A packet reads as its frame type and size to the lane's digits, `IDR 12.3 kB`, coloured by its frame type, and shows at its frame's
//! presentation tick, not at its start, the decode tick; a key as its frame type and the item it names. A payload that does not decode shows no label, and says so in its tooltip.

use std::fmt;

use eventfull_core::{FrameType, KEY_PATH, Key, PACKET_PATH, Packet, StreamMedia};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;

use super::{Decoder, ItemType, Tooltip};
use crate::card::{Mark, Size, size_fill_permille};
use crate::texts::Texts;

/// The item type of a packet track.
pub fn packet_type() -> ItemType {
    ItemType::new(eventfull_core::crate_version().crate_id, PACKET_PATH)
}

/// The item type of a keys track.
pub fn key_type() -> ItemType {
    ItemType::new(eventfull_core::crate_version().crate_id, KEY_PATH)
}

/// The short name of a frame type, as a label starts.
fn frame_name(t: FrameType) -> &'static str {
    match t {
        FrameType::Idr => "IDR",
        FrameType::I => "I",
        FrameType::P => "P",
        FrameType::B => "B",
        FrameType::Picture => "picture",
        FrameType::Sound => "sound",
        FrameType::Other => "other",
        // a type of a later version of the contract
        FrameType::Unknown(_) => "frame",
    }
}

/// Writes the kind of an item of frame type `t` into `out`, with `what` the item is: `IDR frame`. Always true, as an item
/// that decodes has a kind.
fn frame_kind(t: FrameType, what: &str, out: &mut String) -> bool {
    out.extend([frame_name(t), what]);
    true
}

/// The colour category of a frame type: the pictures a decode starts at apart from the predicted ones.
fn frame_category(t: FrameType) -> Option<u8> {
    match t {
        FrameType::Idr => Some(0),
        FrameType::I => Some(1),
        FrameType::P => Some(2),
        FrameType::B => Some(3),
        FrameType::Picture | FrameType::Sound | FrameType::Other | FrameType::Unknown(_) => None,
    }
}

/// A packet's bytes, its padding left out.
fn payload_len(p: &Packet<'_>) -> usize {
    p.padded.len().saturating_sub(eventfull_core::PACKET_PADDING)
}

/// The decoder of a packet track's items.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PacketDecoder;

impl Decoder for PacketDecoder {
    fn labels(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Texts) {
        let Ok(p) = Packet::from_ww_bytes(payload) else { return };
        let size = Size(payload_len(&p) as u64);
        let (value, unit) = (size.value_to(digits), size.unit());
        match p.frame_type {
            FrameType::Sound | FrameType::Other => out.list_fmt(format_args!("{value} {unit}")),
            t => {
                out.list_fmt(format_args!("{} {value} {unit}", frame_name(t)));
                out.list_str(frame_name(t));
            }
        }
    }

    fn category(&self, payload: &[u8], _flags: u32) -> Option<u8> {
        Packet::from_ww_bytes(payload).ok().and_then(|p| frame_category(p.frame_type))
    }

    fn item_kind(&self, payload: &[u8], _flags: u32, out: &mut String) -> bool {
        Packet::from_ww_bytes(payload).is_ok_and(|p| frame_kind(p.frame_type, " frame", out))
    }

    fn moves(&self) -> bool {
        true
    }

    /// A packet starts at its decode tick and shows at its frame's presentation tick: drawn there, a keyframe's key
    /// sits on its packet.
    fn shown_at(&self, payload: &[u8], _flags: u32) -> Option<Tick> {
        Packet::from_ww_bytes(payload).ok().and_then(|p| p.frame)
    }

    fn tooltip(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Tooltip) {
        let p = match Packet::from_ww_bytes(payload) {
            Ok(p) => p,
            Err(e) => return out.line("packet", format_args!("does not decode: {e:?}")),
        };
        let mark = frame_mark(p.frame_type);
        out.title(format_args!("{} frame", frame_name(p.frame_type)), mark);
        out.heading("Frame");
        out.row("type", format_args!("{}", frame_name(p.frame_type))).mark(mark).in_title();
        let bytes = payload_len(&p) as u64;
        let size = Size(bytes);
        out.row("size", format_args!("{}", size.value_to(digits)))
            .unit(size.unit())
            .mark(Mark::Bar { fill_permille: size_fill_permille(bytes) })
            .key();
        out.line("keyframe", format_args!("{}", if p.keyframe { "yes" } else { "no" }));
        out.heading("Stamps");
        out.row("pts", format_args!("{}", Stamp(p.pts))).unit("ticks").main();
        out.row("dts", format_args!("{}", Stamp(p.dts))).unit("ticks");
        out.row("duration", format_args!("{}", p.duration)).unit("ticks").main();
        out.heading("Stream");
        match &p.setup {
            Some(setup) => {
                let params = &setup.params;
                out.line("setup", format_args!("here: {} {}", params.codec, Media(&params.media)));
                out.line("time base", format_args!("{}/{}", params.time_base.num, params.time_base.den));
            }
            None => out.line("setup", format_args!("item {}", p.setup_item)),
        }
        if let Some(group) = p.group {
            out.line("group", format_args!("from item {group}"));
        }
        if !p.side_data.is_empty() {
            out.line("side data", format_args!("{}", p.side_data.len()));
        }
    }
}

/// The mark of a frame type: its colour category's swatch, where it has one.
fn frame_mark(t: FrameType) -> Mark {
    frame_category(t).map_or(Mark::None, Mark::Category)
}

/// A timestamp, or `none`.
struct Stamp(Option<i64>);

impl fmt::Display for Stamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(t) => write!(f, "{t}"),
            None => f.write_str("none"),
        }
    }
}

/// What a stream's packets decode to, in a few words: `1920x1080`, `48000 Hz 2 ch`.
struct Media<'a, 'i>(&'a StreamMedia<'i>);

impl fmt::Display for Media<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            StreamMedia::Video(v) => write!(f, "{}x{}", v.width, v.height),
            StreamMedia::Sound(s) => write!(f, "{} Hz {} ch", s.rate, s.channels),
            StreamMedia::Other | StreamMedia::Unknown(_) => f.write_str("other"),
        }
    }
}

/// The decoder of a keys track's items.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct KeyDecoder;

impl Decoder for KeyDecoder {
    fn labels(&self, payload: &[u8], _flags: u32, _digits: u8, out: &mut Texts) {
        let Ok(k) = Key::from_ww_bytes(payload) else { return };
        out.list_fmt(format_args!("{} item {}", frame_name(k.frame_type), k.item));
        out.list_str(frame_name(k.frame_type));
    }

    fn category(&self, payload: &[u8], _flags: u32) -> Option<u8> {
        Key::from_ww_bytes(payload).ok().and_then(|k| frame_category(k.frame_type))
    }

    fn item_kind(&self, payload: &[u8], _flags: u32, out: &mut String) -> bool {
        Key::from_ww_bytes(payload).is_ok_and(|k| frame_kind(k.frame_type, " key", out))
    }

    fn tooltip(&self, payload: &[u8], _flags: u32, _digits: u8, out: &mut Tooltip) {
        match Key::from_ww_bytes(payload) {
            Ok(k) => {
                let mark = frame_mark(k.frame_type);
                out.title(format_args!("{} key", frame_name(k.frame_type)), mark);
                out.row("frame type", format_args!("{}", frame_name(k.frame_type))).mark(mark).in_title();
                out.line("packet", format_args!("item {}", k.item));
            }
            Err(e) => out.line("key", format_args!("does not decode: {e:?}")),
        }
    }
}
