//! A container written from streams' parameters and their packets as they are: a stream copy, nothing decoded.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use eventfull_time::Tick;
use ffmpeg_next::ffi::{AVCodecID, AVPacketSideDataType, av_codec_get_id, av_codec_get_tag2};
use ffmpeg_next::{Packet, Rational, codec, encoder, format};

use super::Muxed;
use crate::error::{FfmpegError, PacketsError, ff};
use crate::held::add_side_data;
use crate::index::REORDER_FRAMES_MAX;
use crate::packet_source::{HeldPacket, Next, PacketSource};
use crate::params::{MediaParams, StreamParams};
use crate::params_in::codec_id;
use crate::source::{Clock, NS_PER_S, STREAMS_MAX, WAIT_SLICE, to_packet};

/// Where the file of a [`PacketMux::copy`] starts its timestamps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CopyStart {
    /// The copy's start ([`CopyOptions::from`], else tick 0 of the media clock) is the file's 0. Packets before it,
    /// from the keyframe on, come before 0: MP4's edit list hides them, so the file plays from the tick asked for;
    /// MPEG-TS, which has no time before 0, starts at the keyframe.
    #[default]
    Zero,
    /// As the packets give them.
    Kept,
}

/// Which streams of a [`PacketSource`] a copy writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CopyStreams {
    /// The video and sound streams; timed metadata and other data are left out, as most containers take none.
    #[default]
    Media,
    /// Every stream; the container must take each one's codec.
    All,
}

/// What [`PacketMux::copy`] reads and how it writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CopyOptions {
    /// Where the copy starts on the media clock: the source seeks there, to the keyframe at or before it. `None`
    /// reads on from where the source is, its start for a source just opened.
    pub from: Option<Tick>,
    /// Where it ends on the media clock: each stream keeps its packets shown before it and those they are decoded
    /// from, and ends where a packet is decoded at or after it. `None` copies to the source's end, waiting while it
    /// grows.
    pub to: Option<Tick>,
    /// Which streams.
    pub streams: CopyStreams,
    /// Where the file's timestamps start.
    pub start: CopyStart,
}

/// What a copy wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Copied {
    /// Packets written.
    pub packets: u64,
    /// Their bytes.
    pub bytes: u64,
    /// The earliest presentation time of a packet written, on the media clock.
    pub start: Option<Tick>,
    /// The latest end of a packet written (its presentation time and duration), on the media clock.
    pub end: Option<Tick>,
}

/// Packets of a stream a copy holds past its end, in case a packet shown before the end is decoded from them: at
/// most the decoder's reorder depth.
const HELD_PAST_END_MAX: usize = REORDER_FRAMES_MAX;

/// A file written from streams' parameters and their packets, copied as they are: nothing is decoded or encoded.
///
/// The container is named by the path's extension: `mp4`, `ts`, `mkv`. Each packet's bytes go to FFmpeg's muxer by
/// reference, never copied on the way: a [`HeldPacket`]'s [`PacketBytes`](crate::PacketBytes) is read where it lies
/// and its owner dropped once the muxer wrote it. The muxer converts a bitstream where a container needs another
/// form (H.264 in Annex B into MP4, AAC in ADTS out of it), as FFmpeg does in a stream copy.
///
/// Packets come in decode order. Each stream's decode timestamps go forward, and no packet is shown before it is
/// decoded: a packet that breaks either is refused with [`PacketsError::Timestamps`], naming it. A change of a
/// stream's parameters ([`params`](Self::params)) is taken where the container carries a codec's setup in its
/// packets (MPEG-TS), and refused ([`PacketsError::Changed`]) where the header holds the one setup (MP4).
pub struct PacketMux {
    muxed: Muxed,
    /// By the source's stream index.
    streams: Vec<Option<MuxStream>>,
    /// The container keeps each codec's setup in its header.
    global: bool,
    /// The time of the streams' timestamps (× time base, ns) that is the file's 0.
    // spirit-level: allow(C0033) exact_units stores no i128, and pts × time base in nanoseconds needs 128 bits
    zero_ns: i128,
    /// Packets taken, the next one's number.
    packets: u64,
    bytes: u64,
    finished: bool,
}

/// One stream of a [`PacketMux`].
struct MuxStream {
    /// Its index in the file.
    out: usize,
    params: StreamParams,
    /// The file's 0 in the stream's time base: taken off every timestamp.
    zero: i64,
    /// The file's time base of the stream.
    otb: Rational,
    /// Its decode timestamps must rise; else they may stay.
    strict: bool,
    /// The decode timestamp of its last packet: the source's and the file's.
    last: Option<(i64, i64)>,
    /// New setup bytes the next packet carries to the muxer.
    extradata: Option<Vec<u8>>,
}

impl PacketMux {
    /// A file at `path` holding `streams`, each by its `index`; the header is written now.
    ///
    /// `zero_ns` is the time, ns of the streams' timestamps × their time base, that becomes the file's 0: 0 keeps
    /// the timestamps. Where that leaves a timestamp below 0 and the container has no time before 0 (MPEG-TS),
    /// FFmpeg moves every stream later by the same amount.
    // spirit-level: allow(C0033) exact_units stores no i128, and pts × time base in nanoseconds needs 128 bits
    pub fn create(path: &Path, streams: &[StreamParams], zero_ns: i128) -> Result<Self, FfmpegError> {
        let (mut muxed, global) = Muxed::create(path)?;
        let nonstrict = muxed.output.format().flags().contains(format::Flags::TS_NONSTRICT);
        let mut slots: Vec<Option<MuxStream>> = Vec::new();
        for params in streams {
            if params.index >= STREAMS_MAX {
                return Err(PacketsError::UnknownStream { stream: params.index }.into());
            }
            if slots.len() <= params.index {
                slots.resize_with(params.index + 1, || None);
            }
            // resized to hold the index: only a stream given twice finds its slot taken
            let Some(slot) = slots.get_mut(params.index).filter(|s| s.is_none()) else {
                return Err(FfmpegError::BadOption { what: "streams" });
            };
            let id = codec_id(&params.codec).ok_or_else(|| PacketsError::UnknownCodec { name: params.codec.clone() })?;
            let codec_tag = container_tag(&muxed.output, id, params.codec_tag);
            let parameters = StreamParams { codec_tag, ..params.clone() }.to_parameters()?;
            let mut out = muxed.output.add_stream(encoder::find(codec::Id::None)).map_err(ff("add a stream"))?;
            out.set_parameters(parameters);
            out.set_time_base(Rational::from(params.time_base));
            *slot = Some(MuxStream {
                out: out.index(),
                params: params.clone(),
                zero: in_time_base(zero_ns, params)?,
                otb: Rational::new(1, 1),
                strict: !nonstrict && !matches!(params.media, MediaParams::Other),
                last: None,
                extradata: None,
            });
        }
        muxed.header()?;
        for s in slots.iter_mut().flatten() {
            s.otb = muxed.output.stream(s.out).map_or(Rational::from(s.params.time_base), |o| o.time_base());
        }
        Ok(Self {
            muxed,
            streams: slots,
            global,
            zero_ns,
            packets: 0,
            bytes: 0,
            finished: false,
        })
    }

    /// Whether the file holds the source's stream `index`.
    pub fn holds(&self, index: usize) -> bool {
        self.streams.get(index).is_some_and(Option::is_some)
    }

    /// Stream `params.index`'s parameters from its next packet on.
    ///
    /// The same setup changes nothing. Another codec is refused; another setup (bytes, picture, sound) is refused
    /// where the container keeps one in its header, and else goes on with the next packet. A new time base is taken
    /// for the packets that follow.
    pub fn params(&mut self, params: &StreamParams) -> Result<(), FfmpegError> {
        let (global, packet, zero_ns) = (self.global, self.packets, self.zero_ns);
        let s = self.stream(params.index)?;
        let changed = || PacketsError::Changed { stream: params.index, packet };
        if params.codec != s.params.codec || params.kind != s.params.kind {
            return Err(changed().into());
        }
        let same = params.extradata == s.params.extradata
            && params.media == s.params.media
            && params.profile == s.params.profile
            && params.level == s.params.level;
        if global && !same {
            return Err(changed().into());
        }
        if params.extradata != s.params.extradata {
            s.extradata = Some(params.extradata.clone());
        }
        s.zero = in_time_base(zero_ns, params)?;
        s.params = params.clone();
        Ok(())
    }

    /// Write `packet`, its bytes read where they lie.
    pub fn packet(&mut self, packet: HeldPacket) -> Result<(), FfmpegError> {
        self.write(to_packet(packet)?)
    }

    /// Write `packet`, of the source's stream `packet.stream()` with timestamps in that stream's time base.
    pub(crate) fn write(&mut self, mut packet: Packet) -> Result<(), FfmpegError> {
        let number = self.packets;
        let index = packet.stream();
        let s = self.stream(index)?;
        let (pts, dts) = (packet.pts(), packet.dts());
        let refused = |previous| PacketsError::Timestamps { stream: index, packet: number, pts, dts, previous };
        if s.zero != 0 {
            let shift = |t: Option<i64>| t.map(|t| t.checked_sub(s.zero).ok_or(refused(None))).transpose();
            packet.set_pts(shift(pts)?);
            packet.set_dts(shift(dts)?);
        }
        packet.rescale_ts(Rational::from(s.params.time_base), s.otb);
        let out_dts = packet.dts();
        let shown_early = matches!((packet.pts(), out_dts), (Some(p), Some(d)) if p < d);
        let back = match (out_dts, s.last) {
            (Some(d), Some((_, last))) => d < last || (s.strict && d == last),
            _ => false,
        };
        if shown_early || back {
            return Err(refused(s.last.map(|(source, _)| source)).into());
        }
        if let Some(extradata) = s.extradata.take() {
            add_side_data(&mut packet, AVPacketSideDataType::AV_PKT_DATA_NEW_EXTRADATA as u32, &extradata)?;
        }
        if let (Some(source), Some(file)) = (dts, out_dts) {
            s.last = Some((source, file));
        }
        packet.set_stream(s.out);
        packet.set_position(-1);
        let size = packet.size() as u64;
        packet.write_interleaved(&mut self.muxed.output).map_err(ff("write the file"))?;
        self.packets += 1;
        self.bytes += size;
        Ok(())
    }

    /// Write what the muxer holds and close the file; once.
    pub fn finish(&mut self) -> Result<(), FfmpegError> {
        if std::mem::replace(&mut self.finished, true) {
            return Ok(());
        }
        self.muxed.trailer()
    }

    fn stream(&mut self, index: usize) -> Result<&mut MuxStream, FfmpegError> {
        self.streams
            .get_mut(index)
            .and_then(Option::as_mut)
            .ok_or_else(|| PacketsError::UnknownStream { stream: index }.into())
    }

    /// Copy `source`'s packets into a file at `path`, as `options` say, and finish it.
    ///
    /// The header holds each stream's parameters as they are at the copy's start: those the source gives before its
    /// first packet. The copy starts at the keyframe at or before [`from`](CopyOptions::from), so a span from the
    /// middle of a recording decodes from its first packet. A source still being written is followed: where it has
    /// no packet yet, the copy waits until it grows, ends, or passes [`to`](CopyOptions::to). `cancel` stops it
    /// between two packets with [`FfmpegError::Cancelled`], the file left unfinished.
    pub fn copy(source: &mut dyn PacketSource, path: &Path, options: &CopyOptions, cancel: &AtomicBool) -> Result<Copied, FfmpegError> {
        if let Some(from) = options.from {
            source.seek(from).map_err(PacketsError::Source)?;
        }
        let zero_ns = match options.start {
            CopyStart::Kept => 0,
            CopyStart::Zero => source.origin_ns() + i128::from(options.from.map_or(0, |t| t.0)),
        };
        let mut copy = Copying::new(source, options);
        let first = copy.start(cancel)?;
        let streams: Vec<StreamParams> = copy.streams.iter().map(|s| s.params.clone()).collect();
        let mut mux = Self::create(path, &streams, zero_ns)?;
        if let Some(first) = first {
            copy.take(&mut mux, first)?;
            while let Some(next) = copy.next(cancel)? {
                match next {
                    Next::Packet(packet) => copy.take(&mut mux, packet)?,
                    Next::Params(params) => copy.params(&mut mux, &params)?,
                    Next::Pending | Next::End => break,
                }
            }
        }
        mux.finish()?;
        Ok(Copied {
            packets: mux.packets,
            bytes: mux.bytes,
            start: copy.start,
            end: copy.end,
        })
    }
}

/// `ns`, of a stream's timestamps × its time base, in that time base, to the nearest.
// spirit-level: allow(C0033) exact_units stores no i128, and pts × time base in nanoseconds needs 128 bits
fn in_time_base(ns: i128, params: &StreamParams) -> Result<i64, FfmpegError> {
    let (num, den) = (i128::from(params.time_base.num), i128::from(params.time_base.den));
    if num <= 0 || den <= 0 {
        return Err(FfmpegError::BadOption { what: "time base" });
    }
    let unit = num * NS_PER_S;
    let t = (ns * den + unit / 2).div_euclid(unit);
    i64::try_from(t).map_err(|_past| FfmpegError::Range { at: i64::try_from(ns).unwrap_or(i64::MAX) })
}

/// A stream a copy writes, as it reads.
struct Picked {
    params: StreamParams,
    /// It passed the copy's end: its packets from here on are left out.
    passed: bool,
    /// Its packets shown at or after the copy's end, held until one shown before it shows they are needed.
    held: Vec<HeldPacket>,
}

/// A copy of a packet source while it reads.
struct Copying<'a> {
    source: &'a mut dyn PacketSource,
    options: &'a CopyOptions,
    clock: Clock,
    /// The streams the file holds, with their parameters as of the copy's start.
    streams: Vec<Picked>,
    /// Indices of the streams the source gave parameters for, those left out among them.
    known: Vec<usize>,
    start: Option<Tick>,
    end: Option<Tick>,
}

impl<'a> Copying<'a> {
    fn new(source: &'a mut dyn PacketSource, options: &'a CopyOptions) -> Self {
        let clock = Clock { start: source.origin_ns() };
        let mut copy = Self {
            streams: Vec::new(),
            known: Vec::new(),
            clock,
            options,
            start: None,
            end: None,
            source,
        };
        for params in copy.source.streams().to_vec() {
            copy.known(params);
        }
        copy
    }

    /// Whether the file holds a stream of `params`.
    fn wanted(&self, params: &StreamParams) -> bool {
        match self.options.streams {
            CopyStreams::All => true,
            CopyStreams::Media => !matches!(params.media, MediaParams::Other),
        }
    }

    /// Note `params` before the header: a stream's parameters as they are at the start.
    fn known(&mut self, params: StreamParams) {
        if !self.known.contains(&params.index) {
            self.known.push(params.index);
        }
        if !self.wanted(&params) {
            return;
        }
        match self.streams.iter_mut().find(|s| s.params.index == params.index) {
            Some(s) => s.params = params,
            None => self.streams.push(Picked { params, passed: false, held: Vec::new() }),
        }
    }

    /// Read up to the first packet, taking each stream's parameters given before it: none where the copy is empty.
    fn start(&mut self, cancel: &AtomicBool) -> Result<Option<HeldPacket>, FfmpegError> {
        loop {
            match self.next(cancel)? {
                Some(Next::Packet(packet)) => return Ok(Some(packet)),
                Some(Next::Params(params)) => self.known(params),
                Some(Next::Pending | Next::End) | None => return Ok(None),
            }
        }
    }

    /// The source's next packet or change of parameters, waiting while it grows; `None` at its end, or where every
    /// stream of the file passed the copy's end.
    fn next(&mut self, cancel: &AtomicBool) -> Result<Option<Next>, FfmpegError> {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(FfmpegError::Cancelled);
            }
            if !self.streams.is_empty() && self.streams.iter().all(|s| s.passed) {
                return Ok(None);
            }
            match self.source.next().map_err(PacketsError::Source)? {
                Next::End => return Ok(None),
                Next::Pending => self.source.wait(WAIT_SLICE).map_err(PacketsError::Source)?,
                next => return Ok(Some(next)),
            }
        }
    }

    /// A change of parameters after the header: to the file where it holds the stream.
    fn params(&mut self, mux: &mut PacketMux, params: &StreamParams) -> Result<(), FfmpegError> {
        if mux.holds(params.index) {
            return mux.params(params);
        }
        if self.known.contains(&params.index) {
            return Ok(());
        }
        if self.wanted(params) {
            return Err(PacketsError::NewStream { stream: params.index }.into());
        }
        self.known.push(params.index);
        Ok(())
    }

    /// Write `packet` where its stream is in the file and has not passed the copy's end.
    ///
    /// A packet shown at or after the end is held; one shown before it writes those held first, since it may be
    /// decoded from them. A packet decoded at or after the end ends the stream: nothing after it is shown before the
    /// end, so what is held is left out.
    fn take(&mut self, mux: &mut PacketMux, packet: HeldPacket) -> Result<(), FfmpegError> {
        if !mux.holds(packet.stream) {
            return if self.known.contains(&packet.stream) {
                Ok(())
            } else {
                Err(PacketsError::UnknownStream { stream: packet.stream }.into())
            };
        }
        let tb = Rational::from(mux.stream(packet.stream)?.params.time_base);
        let clock = self.clock;
        let Some(picked) = self.streams.iter_mut().find(|s| s.params.index == packet.stream) else {
            return Err(PacketsError::UnknownStream { stream: packet.stream }.into());
        };
        if picked.passed {
            return Ok(());
        }
        let at = |t: Option<i64>| t.map(|t| clock.at(t, tb));
        if let Some(to) = self.options.to {
            if at(packet.dts.or(packet.pts)).is_some_and(|d| d >= to.0) || picked.held.len() >= HELD_PAST_END_MAX {
                picked.passed = true;
                picked.held.clear();
                return Ok(());
            }
            if at(packet.pts).is_some_and(|p| p >= to.0) {
                picked.held.push(packet);
                return Ok(());
            }
        }
        for held in core::mem::take(&mut picked.held) {
            self.write(mux, held, tb)?;
        }
        self.write(mux, packet, tb)
    }

    /// Write `packet`, its stream's timestamps in `tb`, and note its times.
    fn write(&mut self, mux: &mut PacketMux, packet: HeldPacket, tb: Rational) -> Result<(), FfmpegError> {
        if let Some(pts) = packet.pts {
            let start = Tick(self.clock.at(pts, tb));
            let end = Tick(self.clock.at(pts.saturating_add(packet.duration.max(0)), tb));
            self.start = Some(self.start.map_or(start, |s| s.min(start)));
            self.end = Some(self.end.map_or(end, |e| e.max(end)));
        }
        mux.packet(packet)
    }
}

/// The codec tag a stream copied into `output` keeps: its own where the container's tables take it or have no tag
/// for the codec, else 0 for the muxer to choose, as FFmpeg's own stream copy does. A tag of MPEG-TS's (a stream
/// type) means nothing in MP4.
#[expect(unsafe_code, reason = "ffmpeg-next reads no codec tag tables of a container format")]
fn container_tag(output: &format::context::Output, id: AVCodecID, tag: u32) -> u32 {
    let format = output.format();
    // SAFETY: the output format is FFmpeg's static record, only read; its `codec_tag` is null or a null-terminated list
    // of FFmpeg's static tables, which the two lookups only read.
    unsafe {
        let tables = (*format.as_ptr()).codec_tag;
        if tables.is_null() || av_codec_get_id(tables, tag) == id {
            return tag;
        }
        let mut own = 0;
        if av_codec_get_tag2(tables, id, &raw mut own) == 0 { tag } else { 0 }
    }
}
