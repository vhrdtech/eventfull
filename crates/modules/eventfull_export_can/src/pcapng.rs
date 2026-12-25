//! The capture file of Wireshark, with a frame as SocketCAN has it.
//!
//! The blocks are those of the IETF draft "PCAP Next Generation (pcapng) Capture File Format"
//! (draft-ietf-opsawg-pcapng), little endian: a Section Header Block, an Interface Description Block per bus, then an
//! Enhanced Packet Block per frame. A packet is what tcpdump's list of link types says of `LINKTYPE_CAN_SOCKETCAN`.
//!
//! A frame without data is a packet of a header alone. A stretch nobody recorded has no packets: only a fact of the track,
//! in the comments of the section, tells it from a quiet bus.

use std::io::Write as _;

use eventfull_export_module::api::{
    BlockOwned, FormatInfoOwned, LossKind, LossOwned, Place, Preview, RequestOwned, ShapeKind, Takes, VerdictOwned,
};
use eventfull_export_module::settings::{Group as _, OriginSettings, read};
use eventfull_export_module::{End, Files, Format, OutFile, Result, Writer, failed, losses};

use crate::asc::{facts, on_a_line};
use crate::candump::{Frame, Times, can_frames, facts_left_out, frames, only_file, past_zero, renamed, track};

/// Types of blocks.
const SECTION: u32 = 0x0a0d_0d0a;
const INTERFACE: u32 = 1;
const PACKET: u32 = 6;
/// Tells the byte order of a section.
const BYTE_ORDER: u32 = 0x1a2b_3c4d;
/// The length of a section that names none.
const NO_LENGTH: i64 = -1;
/// `LINKTYPE_CAN_SOCKETCAN`.
const CAN_SOCKETCAN: u16 = 227;
/// The type and the two lengths of a block.
const BLOCK_FRAME_BYTES: usize = 12;
/// Codes of options; a code has a meaning of its own in each type of block.
const END_OF_OPTIONS: u16 = 0;
const COMMENT: u16 = 1;
const SECTION_PROGRAM: u16 = 4;
const INTERFACE_NAME: u16 = 2;
const INTERFACE_RESOLUTION: u16 = 9;
const PACKET_FLAGS: u16 = 2;
/// The resolution of the times as a negative power of 10: nanoseconds.
const NANOSECONDS: u8 = 9;
/// The direction in a packet's flags.
const INBOUND: u32 = 1;
const OUTBOUND: u32 = 2;
/// The longest value of an option: its length has 16 bits.
const OPTION_BYTES_MAX: usize = 0xffff;
/// Flags above the identifier in the first four bytes of a packet.
const ID_EXTENDED: u32 = 1 << 31;
const ID_REMOTE: u32 = 1 << 30;
/// Flags of a CAN FD frame in the sixth byte of a packet, 0 for a classic one.
const FD_RATE_SWITCH: u8 = 1;
const FD_ERROR_STATE: u8 = 2;
const FD_FRAME: u8 = 4;

/// The capture file of Wireshark.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pcapng;

impl Format for Pcapng {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "pcapng".to_owned(),
            label: "pcapng for Wireshark".to_owned(),
            about:
                "A capture with an interface per bus and times to the nanosecond. Wireshark opens it and decodes the protocols above CAN."
                    .to_owned(),
            extensions: vec!["pcapng".to_owned()],
            media_type: "application/x-pcapng".to_owned(),
            takes: vec![Takes { shape: ShapeKind::CanFrames, tracks_max: 1 }],
            preview: Preview::Rows,
            settings: vec![OriginSettings::ID.to_owned()],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        let (track, buses) = track(request)?;
        let times = Times::from_1970(&track.clock)?;
        let place = Place::Track(0);
        let mut losses = Vec::new();
        if track.clock.wall_zero.is_none() {
            losses.push(losses::no_date(place));
        }
        if !times.are_whole(1) {
            losses.push(losses::time_rounded(place));
        }
        let with_facts = read::<OriginSettings>(request)?.facts;
        if with_facts && facts(request, track).iter().any(|fact| fact.len() > OPTION_BYTES_MAX) {
            let text = format!("Facts of more than {OPTION_BYTES_MAX} bytes are cut.");
            losses.push(LossOwned { place, kind: LossKind::Cut, text });
        }
        if !with_facts {
            losses.extend(facts_left_out(request, track));
        }
        losses.extend(renamed(buses, &names(buses)));
        Ok(VerdictOwned { losses, files: vec![only_file("pcapng")], about: Vec::new() })
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        let (track, buses) = track(&request)?;
        let facts = if read::<OriginSettings>(&request)?.facts {
            facts(&request, track)
        } else {
            Vec::new()
        };
        let mut packets = Packets {
            times: Times::from_1970(&track.clock)?,
            out: files.file(0),
            bytes: Vec::new(),
        };
        section(&mut packets.bytes, &request.program, &facts)?;
        for name in names(buses) {
            interface(&mut packets.bytes, &name)?;
        }
        packets.write()?;
        Ok(Box::new(packets))
    }
}

/// The names of `buses` as the options hold them: a zero would end one early.
fn names(buses: &[String]) -> Vec<String> {
    buses.iter().map(|bus| within_option(&on_a_line(bus)).to_owned()).collect()
}

/// As much of `text` as an option holds.
fn within_option(text: &str) -> &str {
    text.get(..text.floor_char_boundary(OPTION_BYTES_MAX)).unwrap_or(text)
}

/// Adds the Section Header Block: who wrote the file, and a comment per fact.
fn section(out: &mut Vec<u8>, program: &str, facts: &[String]) -> Result<()> {
    let mut body = Vec::new();
    body.extend(BYTE_ORDER.to_le_bytes());
    // version 1.0
    body.extend(1_u16.to_le_bytes());
    body.extend(0_u16.to_le_bytes());
    body.extend(NO_LENGTH.to_le_bytes());
    option(&mut body, SECTION_PROGRAM, within_option(&on_a_line(program)).as_bytes())?;
    for fact in facts {
        option(&mut body, COMMENT, within_option(fact).as_bytes())?;
    }
    option(&mut body, END_OF_OPTIONS, &[])?;
    block(out, SECTION, &body)
}

/// Adds the Interface Description Block of the bus `name`.
fn interface(out: &mut Vec<u8>, name: &str) -> Result<()> {
    let mut body = Vec::new();
    body.extend(CAN_SOCKETCAN.to_le_bytes());
    body.extend(0_u16.to_le_bytes());
    // no limit to the length of a packet
    body.extend(0_u32.to_le_bytes());
    option(&mut body, INTERFACE_NAME, name.as_bytes())?;
    option(&mut body, INTERFACE_RESOLUTION, &[NANOSECONDS])?;
    option(&mut body, END_OF_OPTIONS, &[])?;
    block(out, INTERFACE, &body)
}

/// Adds the Enhanced Packet Block of `frame`, `time` nanoseconds from zero.
fn packet(out: &mut Vec<u8>, frame: &Frame<'_>, time: u64) -> Result<()> {
    let data = socket_can(frame);
    let len = u32::try_from(data.len()).map_err(failed)?;
    let mut body = Vec::new();
    body.extend(u32::from(frame.bus).to_le_bytes());
    // the upper half of the time comes first, each half little endian
    body.extend(((time >> 32) as u32).to_le_bytes());
    body.extend((time as u32).to_le_bytes());
    // as much was captured as the packet had
    body.extend(len.to_le_bytes());
    body.extend(len.to_le_bytes());
    padded(&mut body, &data);
    let direction = if frame.flags.sent { OUTBOUND } else { INBOUND };
    option(&mut body, PACKET_FLAGS, &direction.to_le_bytes())?;
    option(&mut body, END_OF_OPTIONS, &[])?;
    block(out, PACKET, &body)
}

/// `frame` as a packet: the identifier with its flags, big endian, the length, the flags of CAN FD, two bytes of zero and
/// the data. A remote frame states its length and has no data.
fn socket_can(frame: &Frame<'_>) -> Vec<u8> {
    let flags = frame.flags;
    let set = |yes: bool, bit: u32| if yes { bit } else { 0 };
    let id = frame.id | set(flags.extended, ID_EXTENDED) | set(flags.remote, ID_REMOTE);
    let set = |yes: bool, bit: u8| if yes { bit } else { 0 };
    let fd = set(flags.fd, FD_FRAME) | set(flags.rate_switch, FD_RATE_SWITCH) | set(flags.error_state, FD_ERROR_STATE);
    let mut packet = Vec::with_capacity(8 + frame.data.len());
    packet.extend(id.to_be_bytes());
    packet.extend([frame.len, fd, 0, 0]);
    packet.extend(frame.data);
    packet
}

/// Adds a block of `kind`: its length stands before and behind `body`, which is whole words.
fn block(out: &mut Vec<u8>, kind: u32, body: &[u8]) -> Result<()> {
    let len = u32::try_from(body.len() + BLOCK_FRAME_BYTES).map_err(failed)?;
    out.extend(kind.to_le_bytes());
    out.extend(len.to_le_bytes());
    out.extend(body);
    out.extend(len.to_le_bytes());
    Ok(())
}

/// Adds the option `code`.
fn option(out: &mut Vec<u8>, code: u16, value: &[u8]) -> Result<()> {
    let len = u16::try_from(value.len()).map_err(failed)?;
    out.extend(code.to_le_bytes());
    out.extend(len.to_le_bytes());
    padded(out, value);
    Ok(())
}

/// Adds `bytes`, then zeros up to a whole word.
fn padded(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend(bytes);
    out.extend(core::iter::repeat_n(0, bytes.len().next_multiple_of(4) - bytes.len()));
}

/// A capture being written, a packet per frame.
struct Packets {
    times: Times,
    out: OutFile,
    /// The packets of a block, kept for their room.
    bytes: Vec<u8>,
}

impl Packets {
    /// Writes the blocks made and starts the next.
    fn write(&mut self) -> Result<()> {
        self.out.write_all(&self.bytes).map_err(failed)?;
        self.bytes.clear();
        Ok(())
    }
}

impl Writer for Packets {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        let block = can_frames(block)?;
        for frame in frames(&block) {
            let frame = frame?;
            let time = past_zero(self.times.rounded(frame.tick)?)?;
            packet(&mut self.bytes, &frame, time)?;
        }
        self.write()
    }

    fn end(&mut self) -> Result<End> {
        Ok(End::Done { losses: Vec::new() })
    }
}
