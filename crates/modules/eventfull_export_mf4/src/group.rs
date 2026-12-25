//! A group of channels and its records, ASAM MDF 4.1, the chapters on the DG, CG, CN, CC, SI, DT and SD block.
//!
//! Records are cut into blocks by their number, never by how the data came, so the same track gives the same file.

use eventfull_export_module::{Result, too_large};

use crate::blocks::{Blocks, DataList};

/// The most bytes of one block of records.
const RECORDS_BYTES_MAX: usize = 1 << 20;
/// The most bytes of texts and byte strings of a group that wait to be written. Past it the longest stream is written.
const STREAMS_BYTES_MAX: usize = 16 << 20;
/// Flags of a channel group whose every record is a bus event.
const BUS_EVENTS: u16 = 0b110;
/// Flag of a channel that is part of a bus event.
const BUS_EVENT: u32 = 1 << 10;
/// Flag of a channel with an invalidation bit.
const HAS_MARK: u32 = 1 << 1;
/// Bytes in the record that name the place of a value beside it.
const REFERENCE_BYTES: u32 = 8;

/// How a value stands in the record, with its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Form {
    Unsigned(u32),
    Signed(u32),
    Float(u32),
    /// So many bytes in the record itself.
    Fixed(u32),
    /// Text in UTF-8, beside the records.
    Text,
    /// Bytes beside the records.
    Bytes,
}

impl Form {
    /// Bytes in the record.
    pub(crate) const fn width(self) -> u32 {
        match self {
            Self::Unsigned(n) | Self::Signed(n) | Self::Float(n) | Self::Fixed(n) => n,
            Self::Text | Self::Bytes => REFERENCE_BYTES,
        }
    }

    /// Whether the values stand beside the records.
    pub(crate) const fn is_beside(self) -> bool {
        matches!(self, Self::Text | Self::Bytes)
    }

    /// The number of the type.
    const fn code(self) -> u8 {
        match self {
            Self::Unsigned(_) => 0,
            Self::Signed(_) => 2,
            Self::Float(_) => 4,
            Self::Text => 7,
            Self::Fixed(_) | Self::Bytes => 10,
        }
    }
}

/// The value of a stored number `n`: `offset + factor * n`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Linear {
    pub(crate) offset: f64,
    pub(crate) factor: f64,
}

/// A channel as its block describes it.
#[derive(Debug, Clone)]
pub(crate) struct Channel {
    pub(crate) name: String,
    pub(crate) unit: String,
    pub(crate) description: String,
    pub(crate) form: Form,
    pub(crate) scale: Option<Linear>,
    /// The channels its bytes are made of.
    pub(crate) parts: Vec<Self>,
}

impl Channel {
    pub(crate) fn new(name: impl Into<String>, form: Form) -> Self {
        Self {
            name: name.into(),
            unit: String::new(),
            description: String::new(),
            form,
            scale: None,
            parts: Vec::new(),
        }
    }

    /// The time of each record, in seconds.
    pub(crate) fn time(scale: Linear) -> Self {
        Self {
            unit: "s".to_owned(),
            scale: Some(scale),
            ..Self::new("Time", Form::Signed(8))
        }
    }
}

/// Bytes of `channels` in a record.
pub(crate) fn width(channels: &[Channel]) -> u32 {
    channels.iter().map(|channel| channel.form.width()).sum()
}

/// What a group is but for its records.
#[derive(Debug)]
pub(crate) struct About {
    pub(crate) name: String,
    /// In XML, or empty.
    pub(crate) comment: String,
    pub(crate) channels: Vec<Channel>,
    /// Whether the first channel is the time axis.
    pub(crate) timed: bool,
    /// Whether each channel has an invalidation bit: that of its number.
    pub(crate) marked: bool,
    /// Whether the records are frames of a CAN bus.
    pub(crate) bus: bool,
}

/// A group of channels with its records.
#[derive(Debug)]
pub(crate) struct Group {
    pub(crate) about: About,
    /// Bytes of a record without its invalidation bits.
    width: usize,
    /// The invalidation bits of the record being made.
    marks: Vec<u8>,
    /// Records that wait, the last one perhaps in part.
    rows: Vec<u8>,
    count: u64,
    data: DataList,
    streams: Vec<Stream>,
    /// Bytes that wait in all streams.
    waiting: usize,
}

/// The values of one channel that stand beside the records, each behind its length.
#[derive(Debug, Default)]
struct Stream {
    bytes: Vec<u8>,
    /// Bytes ever added.
    len: u64,
    data: DataList,
}

impl Group {
    pub(crate) fn new(about: About) -> Self {
        let marks = if about.marked { about.channels.len().div_ceil(8) } else { 0 };
        let beside = about.channels.iter().filter(|channel| channel.form.is_beside()).count();
        Self {
            width: width(&about.channels) as usize,
            about,
            marks: vec![0; marks],
            rows: Vec::new(),
            count: 0,
            data: DataList::default(),
            streams: (0..beside).map(|_| Stream::default()).collect(),
            waiting: 0,
        }
    }

    /// Records written.
    pub(crate) fn count(&self) -> u64 {
        self.count
    }

    /// Adds the next bytes of the record.
    pub(crate) fn put(&mut self, bytes: &[u8]) {
        self.rows.extend_from_slice(bytes);
    }

    /// Adds `count` zeros to the record.
    pub(crate) fn zeros(&mut self, count: usize) {
        self.rows.resize(self.rows.len() + count, 0);
    }

    /// Marks the value of channel `n` in this record as not valid.
    pub(crate) fn mark(&mut self, n: usize) {
        let byte = self.marks.get_mut(n / 8).expect("a channel of a marked group has its bit");
        *byte |= 1 << (n % 8);
    }

    /// Adds a value that stands beside the records, in stream `n`, and names its place in the record. Every record needs
    /// one, also an empty one: readers go from each to the next.
    pub(crate) fn beside(&mut self, n: usize, value: &[u8]) -> Result<()> {
        let len = u32::try_from(value.len()).map_err(|e| too_large(format!("A value has 4 GiB or more ({e}).")))?;
        let stream = self.streams.get_mut(n).expect("a stream of the group");
        self.rows.extend_from_slice(&stream.len.to_le_bytes());
        stream.bytes.extend_from_slice(&len.to_le_bytes());
        stream.bytes.extend_from_slice(value);
        let added = 4 + value.len();
        stream.len += added as u64;
        self.waiting += added;
        Ok(())
    }

    /// Ends the record.
    pub(crate) fn end(&mut self, blocks: &mut Blocks) -> Result<()> {
        self.rows.extend_from_slice(&self.marks);
        self.marks.fill(0);
        self.count += 1;
        let size = self.width + self.marks.len();
        debug_assert!(self.rows.len().is_multiple_of(size), "a record has a value of each channel");
        if self.rows.len() + size > RECORDS_BYTES_MAX {
            self.write_rows(blocks)?;
        }
        while self.waiting > STREAMS_BYTES_MAX {
            let Some(longest) = self.streams.iter_mut().max_by_key(|stream| stream.bytes.len()) else {
                break;
            };
            self.waiting -= longest.write(blocks)?;
        }
        Ok(())
    }

    fn write_rows(&mut self, blocks: &mut Blocks) -> Result<()> {
        if !self.rows.is_empty() {
            blocks.data(*b"##DT", &mut self.data, &self.rows)?;
            self.rows.clear();
        }
        Ok(())
    }

    /// Writes what waits and lets its memory go. No record follows.
    pub(crate) fn close(&mut self, blocks: &mut Blocks) -> Result<()> {
        self.write_rows(blocks)?;
        self.rows = Vec::new();
        for stream in &mut self.streams {
            stream.write(blocks)?;
            stream.bytes = Vec::new();
        }
        self.waiting = 0;
        Ok(())
    }

    /// Writes the blocks that describe the group, before the data group at `next`. The address of its own data group.
    pub(crate) fn describe(&self, blocks: &mut Blocks, next: u64) -> Result<u64> {
        let About { name, comment, channels, bus, .. } = &self.about;
        let streams = self.streams.iter().map(|stream| blocks.list(&stream.data)).collect::<Result<Vec<_>>>()?;
        let first = self.chain(blocks, channels, streams)?;
        let source = if *bus { source(blocks)? } else { 0 };
        let links = [0, first, blocks.text(name)?, source, 0, blocks.comment(comment)?];
        let mut data = Vec::with_capacity(32);
        data.extend(0_u64.to_le_bytes());
        data.extend(self.count.to_le_bytes());
        // the flags, and what stands between the names of a channel and its part
        let (flags, separator) = if *bus { (BUS_EVENTS, u16::from(b'.')) } else { (0, 0) };
        data.extend(flags.to_le_bytes());
        data.extend(separator.to_le_bytes());
        data.extend([0; 4]);
        data.extend((self.width as u32).to_le_bytes());
        data.extend((self.marks.len() as u32).to_le_bytes());
        let group = blocks.block(*b"##CG", &links, &data)?;
        let records = blocks.list(&self.data)?;
        // a record has no id in front: the group is the only one of its data
        blocks.block(*b"##DG", &[next, group, records, 0], &[0; 8])
    }

    /// Writes the channels of the group, the last one first. The address of the first.
    fn chain(&self, blocks: &mut Blocks, channels: &[Channel], mut streams: Vec<u64>) -> Result<u64> {
        let mut end = width(channels);
        let mut next = 0;
        for (n, channel) in channels.iter().enumerate().rev() {
            end -= channel.form.width();
            let master = self.about.timed && n == 0;
            let place = Place {
                next,
                at: end,
                data: if channel.form.is_beside() {
                    streams.pop().unwrap_or_default()
                } else {
                    0
                },
                master,
                mark: (self.about.marked && !master).then_some(n as u32),
                bus: self.about.bus && !master,
            };
            next = describe(blocks, channel, place)?;
        }
        Ok(next)
    }
}

impl Stream {
    /// Writes what waits; how many bytes.
    fn write(&mut self, blocks: &mut Blocks) -> Result<usize> {
        let len = self.bytes.len();
        if len != 0 {
            blocks.data(*b"##SD", &mut self.data, &self.bytes)?;
            self.bytes.clear();
        }
        Ok(len)
    }
}

/// Where a channel stands in its group.
#[derive(Debug, Clone, Copy)]
struct Place {
    /// The address of the next channel.
    next: u64,
    /// Its first byte in the record.
    at: u32,
    /// The address of its values beside the records.
    data: u64,
    master: bool,
    /// Its invalidation bit.
    mark: Option<u32>,
    bus: bool,
}

/// Writes the block of `channel` and what it links to.
fn describe(blocks: &mut Blocks, channel: &Channel, place: Place) -> Result<u64> {
    let mut end = place.at + width(&channel.parts);
    let mut part = 0;
    for channel in channel.parts.iter().rev() {
        end -= channel.form.width();
        part = describe(blocks, channel, Place { next: part, at: end, data: 0, ..place })?;
    }
    let scale = channel.scale.map_or(Ok(0), |scale| linear(blocks, scale))?;
    let links = [
        place.next,
        part,
        blocks.text(&channel.name)?,
        0,
        scale,
        place.data,
        blocks.text(&channel.unit)?,
        blocks.text(&channel.description)?,
    ];
    let kind = match channel.form {
        _ if place.master => 2,
        form if form.is_beside() => 1,
        _ => 0,
    };
    let flag = |has: bool, flag: u32| if has { flag } else { 0 };
    let flags = flag(place.mark.is_some(), HAS_MARK) | flag(place.bus, BUS_EVENT);
    // the second byte says that the axis is a time
    let mut data = vec![kind, u8::from(place.master), channel.form.code(), 0];
    data.extend(place.at.to_le_bytes());
    data.extend((channel.form.width() * 8).to_le_bytes());
    data.extend(flags.to_le_bytes());
    data.extend(place.mark.unwrap_or(0).to_le_bytes());
    // no precision, no attachments, no ranges
    data.extend([0; 4 + 6 * 8]);
    blocks.block(*b"##CN", &links, &data)
}

fn linear(blocks: &mut Blocks, Linear { offset, factor }: Linear) -> Result<u64> {
    // the type, no precision, no flags, no links, two numbers, and no range
    let mut data = vec![1, 0, 0, 0, 0, 0, 2, 0];
    data.extend([0; 16]);
    data.extend(offset.to_le_bytes());
    data.extend(factor.to_le_bytes());
    blocks.block(*b"##CC", &[0; 4], &data)
}

/// Writes that the records come from a CAN bus.
fn source(blocks: &mut Blocks) -> Result<u64> {
    let name = blocks.text("CAN")?;
    blocks.block(*b"##SI", &[name, 0, 0], &[2, 2, 0, 0, 0, 0, 0, 0])
}
