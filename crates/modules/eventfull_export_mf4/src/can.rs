//! CAN frames as bus events, by the associated standard for bus logging of ASAM MDF 4.1: `CAN_DataFrame` and
//! `CAN_RemoteFrame` with their parts.

use eventfull_export_module::api::{CanFramesOwned, DataOwned, LossKind, LossOwned, Place};
use eventfull_export_module::{Result, bad_block, too_large};

use crate::blocks::Blocks;
use crate::group::{About, Channel, Form, Group, width};
use crate::plan::{Draft, Exact};

/// The most bytes of data in a record of short frames, and in one of long frames.
const SHORT_BYTES_MAX: usize = 8;
const LONG_BYTES_MAX: usize = 64;

/// CAN frames being written.
pub(crate) struct Can {
    /// The start of the track in ticks.
    start: i64,
    exact: Exact,
    short: Group,
    long: Group,
    remote: Group,
}

/// A frame as its block has it.
struct Frame<'a> {
    at: i64,
    bus: u16,
    id: u32,
    flags: eventfull_export_module::api::CanFlags,
    len: u8,
    data: &'a [u8],
}

impl Can {
    pub(crate) fn plan(draft: &mut Draft<'_>, buses: &[String]) -> Self {
        let track = Place::Track(draft.n);
        let time = Channel::time(draft.ticks(track));
        let text = "A frame has the number of its bus. The names of the buses stand in the description of BusChannel.";
        draft.lose(track, LossKind::NotHeld, text);
        let text = "Frames of more than 8 bytes and remote frames stand in groups of their own. \
                    The order of frames of the same tick in two groups is not kept.";
        draft.lose(track, LossKind::NotHeld, text);
        let names: Vec<_> = buses.iter().enumerate().map(|(n, name)| format!("{}: {name}", n + 1)).collect();
        let names = names.join("\n");
        let comment = core::mem::take(&mut draft.comment);
        let group = |event: &str, data: Option<usize>| {
            Group::new(About {
                name: draft.track.name.clone(),
                comment: comment.clone(),
                channels: vec![time.clone(), frame(event, &names, data)],
                timed: true,
                marked: false,
                bus: true,
            })
        };
        Self {
            start: draft.track.clock.start,
            exact: draft.exact_ticks(),
            short: group("CAN_DataFrame", Some(SHORT_BYTES_MAX)),
            long: group("CAN_DataFrame", Some(LONG_BYTES_MAX)),
            remote: group("CAN_RemoteFrame", None),
        }
    }

    /// The groups that have frames, or the first one.
    pub(crate) fn groups(&self) -> Vec<&Group> {
        let held: Vec<_> = [&self.short, &self.long, &self.remote].into_iter().filter(|group| group.count() > 0).collect();
        if held.is_empty() { vec![&self.short] } else { held }
    }

    pub(crate) fn take(&mut self, data: &DataOwned, blocks: &mut Blocks) -> Result<()> {
        let DataOwned::CanFrames(frames) = data else {
            return Err(bad_block("The block holds no CAN frames."));
        };
        for n in 0..frames.ticks.len() {
            let frame = Frame::of(frames, n).ok_or_else(|| bad_block("The lists of the frames have different lengths."))?;
            self.write(&frame, blocks)?;
        }
        Ok(())
    }

    /// Ends the frames: none follows. What only they could show goes to `told`.
    pub(crate) fn close(&mut self, blocks: &mut Blocks, told: &mut Vec<LossOwned>) -> Result<()> {
        told.extend(self.exact.loss());
        [&mut self.short, &mut self.long, &mut self.remote]
            .into_iter()
            .try_for_each(|group| group.close(blocks))
    }

    fn write(&mut self, frame: &Frame<'_>, blocks: &mut Blocks) -> Result<()> {
        let Frame { at, bus, id, flags, len, data } = frame;
        let at = at
            .checked_sub(self.start)
            .ok_or_else(|| too_large("A frame lies more than 2^63 ticks from the start. Export a shorter span."))?;
        self.exact.see(at);
        let (group, room) = match data.len() {
            _ if flags.remote => (&mut self.remote, 0),
            0..=SHORT_BYTES_MAX => (&mut self.short, SHORT_BYTES_MAX),
            _ => (&mut self.long, LONG_BYTES_MAX),
        };
        let free = room
            .checked_sub(data.len())
            .ok_or_else(|| bad_block("A frame has more data than its kind can have."))?;
        group.put(&at.to_le_bytes());
        // buses count from 1
        let bus = bus.checked_add(1).ok_or_else(|| bad_block("A frame has a bus the track does not have."))?;
        group.put(&bus.to_le_bytes());
        group.put(&id.to_le_bytes());
        group.put(&[u8::from(flags.extended), length_code(*len), *len, u8::from(flags.sent)]);
        if !flags.remote {
            group.put(&[flags.fd, flags.rate_switch, flags.error_state].map(u8::from));
            group.put(data);
            group.zeros(free);
        }
        group.end(blocks)
    }
}

impl<'a> Frame<'a> {
    fn of(frames: &'a CanFramesOwned, n: usize) -> Option<Self> {
        let start = n.checked_sub(1).map_or(Some(0), |before| frames.ends.get(before).copied())?;
        Some(Self {
            at: *frames.ticks.get(n)?,
            bus: *frames.buses.get(n)?,
            id: *frames.ids.get(n)?,
            flags: *frames.flags.get(n)?,
            len: *frames.lens.get(n)?,
            data: frames.bytes.get(start as usize..*frames.ends.get(n)? as usize)?,
        })
    }
}

/// The channel `event` with its parts, in the order [Can::write] puts them; `data` for so many bytes of data.
fn frame(event: &str, buses: &str, data: Option<usize>) -> Channel {
    let part = |name: &str, form, description: &str| Channel {
        description: description.to_owned(),
        ..Channel::new(format!("{event}.{name}"), form)
    };
    let mut parts = vec![
        part("BusChannel", Form::Unsigned(2), buses),
        part("ID", Form::Unsigned(4), "The identifier, without the bit for an extended one."),
        part("IDE", Form::Unsigned(1), "1: the identifier has 29 bits."),
        part("DLC", Form::Unsigned(1), "The code of the length."),
        part("DataLength", Form::Unsigned(1), "The length in bytes."),
        part("Dir", Form::Unsigned(1), "0: received, 1: sent."),
    ];
    if let Some(bytes) = data {
        parts.extend([
            part("EDL", Form::Unsigned(1), "1: a CAN FD frame."),
            part("BRS", Form::Unsigned(1), "1: the data has a higher bit rate."),
            part("ESI", Form::Unsigned(1), "1: the sender is error passive."),
            part("DataBytes", Form::Fixed(bytes as u32), "The data, with zeros behind its length."),
        ]);
    }
    let bytes = Form::Fixed(width(&parts));
    Channel { parts, ..Channel::new(event, bytes) }
}

/// The code of a length, ISO 11898-1, the table of data length codes: the smallest that holds it.
const fn length_code(len: u8) -> u8 {
    match len {
        0..=8 => len,
        9..=12 => 9,
        13..=16 => 10,
        17..=20 => 11,
        21..=24 => 12,
        25..=32 => 13,
        33..=48 => 14,
        _ => 15,
    }
}
