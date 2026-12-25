//! The log of candump, which canplayer replays.
//!
//! Written from the text forms that `lib.h` of linux-can/can-utils describes and `candump -L` writes: a line per frame,
//! `(SECONDS.MICROS) BUS ID#DATA DIRECTION`, the direction as `candump -L -x` adds it: `T` for a frame the recording device
//! sent, `R` for one it received. The format has no comments: a reader takes every line for a frame.
//!
//! A frame without data is a line that ends at its `#`. A stretch nobody recorded has no lines and cannot be told from a
//! quiet bus, which the check says.
//!
//! What the formats of this crate share is here too: the times and the frames of a request.

use std::collections::BTreeSet;
use std::io::Write as _;

use eventfull_export_module::api::{
    BlockOwned, CanFlags, CanFramesOwned, Clock, DataOwned, ExportErrorOwned, FilePlanOwned, FormatInfoOwned, LossKind, LossOwned, Place,
    Preview, RequestOwned, ShapeKind, ShapeOwned, Takes, TrackOwned, VerdictOwned,
};
use eventfull_export_module::{End, Files, Format, OutFile, Result, Writer, bad_block, failed, losses, too_large, unfit};

/// Nanoseconds a second.
const NS_PER_S: i128 = 1_000_000_000;
/// Nanoseconds a microsecond, the finest time of the text logs.
pub(crate) const NS_PER_US: i128 = 1000;
/// Microseconds a second.
pub(crate) const US_PER_S: u64 = 1_000_000;
/// The longest name of a Linux interface: `IFNAMSIZ` without its zero.
const NAME_CHARS_MAX: usize = 15;
/// The longest data of a classic frame.
const CLASSIC_BYTES_MAX: u8 = 8;
/// The lengths a CAN FD frame can have, each at its length code (ISO 11898-1).
const FD_LENGTHS: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 48, 64];
/// Bits of the digit behind `##`, `CANFD_BRS` and `CANFD_ESI` of Linux.
const RATE_SWITCH: u8 = 1;
const ERROR_STATE: u8 = 2;

/// The log of candump.
#[derive(Debug, Clone, Copy, Default)]
pub struct Candump;

impl Format for Candump {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "candump".to_owned(),
            label: "candump log".to_owned(),
            about: "Text, a line per frame. canplayer replays it on Linux, and python-can opens it.".to_owned(),
            extensions: vec!["log".to_owned()],
            media_type: "text/plain".to_owned(),
            takes: vec![Takes { shape: ShapeKind::CanFrames, tracks_max: 1 }],
            preview: Preview::Text,
            settings: Vec::new(),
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
        if !times.are_whole(NS_PER_US) {
            losses.push(losses::time_steps(place, "1 µs"));
        }
        if !request.facts.is_empty() || !track.facts.is_empty() {
            losses.push(losses::not_held(place, "where the data is from and what was not recorded"));
        }
        losses.extend(renamed(buses, &interfaces(buses)));
        Ok(VerdictOwned { losses, files: vec![only_file("log")], about: Vec::new() })
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        let (track, buses) = track(&request)?;
        Ok(Box::new(Lines {
            times: Times::from_1970(&track.clock)?,
            names: interfaces(buses),
            out: files.file(0),
            text: Vec::new(),
        }))
    }
}

/// The names of Linux interfaces for `buses`: each one of its own, of characters an interface can have.
fn interfaces(buses: &[String]) -> Vec<String> {
    let mut taken = BTreeSet::new();
    let name = |(n, bus): (usize, &String)| {
        let name = free(interface(bus, n), &taken);
        taken.insert(name.clone());
        name
    };
    buses.iter().enumerate().map(name).collect()
}

/// The name of the `n`-th bus, `bus`, as an interface can have it.
fn interface(bus: &str, n: usize) -> String {
    let allowed = |c: char| if c.is_ascii_graphic() && !matches!(c, '/' | ':') { c } else { '_' };
    let name: String = bus.chars().map(allowed).take(NAME_CHARS_MAX).collect();
    if matches!(&*name, "" | "." | "..") {
        format!("can{n}")
    } else {
        name
    }
}

/// `name`, with a number behind it where it is `taken`.
fn free(name: String, taken: &BTreeSet<String>) -> String {
    if !taken.contains(&name) {
        return name;
    }
    let numbered = |n: usize| {
        let end = format!("_{n}");
        let kept: String = name.chars().take(NAME_CHARS_MAX.saturating_sub(end.len())).collect();
        kept + &end
    };
    // one more number than there are names: one of them is free
    (2..=taken.len() + 2).map(numbered).find(|name| !taken.contains(name)).expect("a free number")
}

/// A log being written, a line per frame.
struct Lines {
    times: Times,
    /// The interface of each bus.
    names: Vec<String>,
    out: OutFile,
    /// The lines of a block, kept for their room.
    text: Vec<u8>,
}

impl Lines {
    fn line(&mut self, frame: &Frame<'_>) -> Result<()> {
        let micros = past_zero(self.times.cut(frame.tick)?.div_euclid(NS_PER_US))?;
        let name = self
            .names
            .get(usize::from(frame.bus))
            .ok_or_else(|| bad_block("A frame of a bus the request does not have."))?;
        let text = &mut self.text;
        write!(text, "({:010}.{:06}) {name} ", micros / US_PER_S, micros % US_PER_S).map_err(failed)?;
        if frame.flags.extended {
            write!(text, "{:08X}#", frame.id).map_err(failed)?;
        } else {
            write!(text, "{:03X}#", frame.id).map_err(failed)?;
        }
        if frame.flags.remote {
            write!(text, "R{}", frame.len).map_err(failed)?;
        } else if frame.flags.fd {
            let rate = if frame.flags.rate_switch { RATE_SWITCH } else { 0 };
            let state = if frame.flags.error_state { ERROR_STATE } else { 0 };
            write!(text, "#{:X}", rate | state).map_err(failed)?;
        }
        for byte in frame.data {
            write!(text, "{byte:02X}").map_err(failed)?;
        }
        text.extend(if frame.flags.sent { b" T\n" } else { b" R\n" });
        Ok(())
    }
}

impl Writer for Lines {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        let block = can_frames(block)?;
        for frame in frames(&block) {
            self.line(&frame?)?;
        }
        self.out.write_all(&self.text).map_err(failed)?;
        self.text.clear();
        Ok(())
    }

    fn end(&mut self) -> Result<End> {
        Ok(End::Done { losses: Vec::new() })
    }
}

/// The only track of `request` and the names of its buses.
pub(crate) fn track(request: &RequestOwned) -> Result<(&TrackOwned, &[String])> {
    let Some(track) = request.tracks.first() else {
        return Err(unfit(Place::Export, "There are no CAN frames to write."));
    };
    let ShapeOwned::CanFrames { buses, .. } = &track.shape else {
        return Err(unfit(Place::Track(0), "The track holds no CAN frames. Export it as a table, such as CSV."));
    };
    Ok((track, buses))
}

/// The file every format of this crate writes, with its own `extension`.
pub(crate) fn only_file(extension: &str) -> FilePlanOwned {
    FilePlanOwned { suffix: String::new(), extension: extension.to_owned() }
}

/// What is told of each of `buses` whose name in the file, in `written`, is another.
pub(crate) fn renamed(buses: &[String], written: &[String]) -> impl Iterator<Item = LossOwned> {
    let changed = (0_u16..).zip(buses.iter().zip(written)).filter(|(_, (bus, written))| bus != written);
    changed.map(|(part, _)| losses::names_changed(Place::Part { track: 0, part }))
}

/// What is told where the settings leave the facts of `request` and its `track` out: also what was not recorded is then
/// nowhere in the file.
pub(crate) fn facts_left_out(request: &RequestOwned, track: &TrackOwned) -> Option<LossOwned> {
    let any = !request.facts.is_empty() || !track.facts.is_empty();
    any.then(|| LossOwned {
        place: Place::Track(0),
        kind: LossKind::NotHeld,
        text: "Where the data is from and what was not recorded is left out, as set.".to_owned(),
    })
}

/// The ticks of a clock as nanoseconds from the Unix epoch, or from the start where the clock has no date.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Times {
    /// Ticks a second, as a fraction.
    num: i128,
    den: i128,
    /// The tick the times count from.
    from: i128,
    /// Nanoseconds from zero to that tick.
    offset: i128,
}

impl Times {
    /// The times of `clock`, which starts in 1970 or later where it has a date.
    pub(crate) fn from_1970(clock: &Clock) -> Result<Self> {
        let (from, offset) = match clock.wall_zero {
            Some(zero) => (0, i128::from(zero)),
            None => (i128::from(clock.start), 0),
        };
        let times = Self {
            num: i128::from(clock.ticks_per_second.num),
            den: i128::from(clock.ticks_per_second.den),
            from,
            offset,
        };
        if matches!(times.cut(clock.start), Ok(0..)) {
            return Ok(times);
        }
        let reason = "The recording starts at a date the format cannot write. Export it as a table, such as CSV.";
        Err(unfit(Place::Track(0), reason))
    }

    /// Whether every time is a whole number of steps of `step` nanoseconds.
    pub(crate) fn are_whole(&self, step: i128) -> bool {
        (self.den * NS_PER_S) % (self.num * step) == 0 && self.offset % step == 0
    }

    /// The time of `tick` in nanoseconds, what is finer cut off.
    pub(crate) fn cut(&self, tick: i64) -> Result<i128> {
        self.nanoseconds(tick, 0)
    }

    /// The time of `tick`, rounded to the nanosecond.
    pub(crate) fn rounded(&self, tick: i64) -> Result<i128> {
        self.nanoseconds(tick, self.num)
    }

    /// The time of `tick` in whole nanoseconds. `more` is added before the rest is cut, in parts of which a nanosecond has
    /// `num * 2`: `num` of them are half a nanosecond.
    fn nanoseconds(&self, tick: i64, more: i128) -> Result<i128> {
        let scaled = (i128::from(tick) - self.from).checked_mul(self.den).ok_or_else(too_late)?;
        // the rest is below num, which has 64 bits: no step on it overflows
        let (seconds, rest) = (scaled.div_euclid(self.num), scaled.rem_euclid(self.num));
        let part = (rest * NS_PER_S * 2 + more) / (self.num * 2);
        let whole = seconds.checked_mul(NS_PER_S).ok_or_else(too_late)?;
        whole.checked_add(part + self.offset).ok_or_else(too_late)
    }
}

fn too_late() -> ExportErrorOwned {
    too_large("A frame is too far from the start for the times of the format. Export a shorter span.")
}

/// `time` as the formats write it: none of them has a negative one.
pub(crate) fn past_zero(time: i128) -> Result<u64> {
    if time < 0 {
        let reason = "A frame lies before the start, or before 1970, which the format cannot write. Export it as a table, such as CSV.";
        return Err(too_large(reason));
    }
    u64::try_from(time).ok().ok_or_else(too_late)
}

/// A frame of a block.
pub(crate) struct Frame<'a> {
    pub(crate) tick: i64,
    pub(crate) bus: u16,
    pub(crate) id: u32,
    pub(crate) flags: CanFlags,
    /// The length it states; a remote frame has no data for it.
    pub(crate) len: u8,
    pub(crate) data: &'a [u8],
}

/// The frames `block` holds.
pub(crate) fn can_frames(block: BlockOwned) -> Result<CanFramesOwned> {
    match block.data {
        DataOwned::CanFrames(frames) => Ok(frames),
        _ => Err(bad_block("Not a block of CAN frames.")),
    }
}

/// The frames of `block`, or what is wrong with one. The kit has compared the lists and the lengths of the data.
pub(crate) fn frames(block: &CanFramesOwned) -> impl Iterator<Item = Result<Frame<'_>>> {
    let heads = block.ticks.iter().zip(&block.buses).zip(&block.ids);
    let rows = heads.zip(block.flags.iter().zip(&block.lens).zip(&block.ends));
    let mut start = 0;
    rows.map(move |(((tick, bus), id), ((flags, len), end))| {
        let end = usize::try_from(*end).map_err(failed)?;
        let data = block.bytes.get(start..end).ok_or_else(|| bad_block("A frame with data the block does not have."))?;
        start = end;
        let frame = Frame { tick: *tick, bus: *bus, id: *id, flags: *flags, len: *len, data };
        possible(&frame)?;
        Ok(frame)
    })
}

/// Refuses a frame that no CAN bus can carry: a log would hold it as another one.
fn possible(frame: &Frame<'_>) -> Result<()> {
    let Frame { flags, len, .. } = frame;
    if !flags.fd && *len > CLASSIC_BYTES_MAX {
        return Err(bad_block("A classic frame of more than 8 bytes."));
    }
    if !flags.fd && (flags.rate_switch || flags.error_state) {
        return Err(bad_block("A classic frame with a flag of CAN FD."));
    }
    if flags.fd && flags.remote {
        return Err(bad_block("A remote frame of CAN FD, which has none."));
    }
    length_code(*len).map(|_| ())
}

/// The length code of a frame of `len` bytes.
pub(crate) fn length_code(len: u8) -> Result<u8> {
    let code = (0_u8..).zip(FD_LENGTHS).find(|(_, held)| *held == len);
    code.map(|(code, _)| code).ok_or_else(|| bad_block("A frame of a length CAN FD does not have."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eventfull_export_module::api::Ratio;

    fn names(buses: &[&str]) -> Vec<String> {
        interfaces(&buses.iter().map(|bus| (*bus).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn an_interface_has_a_short_name_of_its_own() {
        assert_eq!(
            names(&["can0", "Body CAN", "Body_CAN", "", ".."]),
            ["can0", "Body_CAN", "Body_CAN_2", "can3", "can4"]
        );
        assert_eq!(names(&["a very long bus name", "a very long bus 2"]), ["a_very_long_bus", "a_very_long_b_2"]);
        assert_eq!(names(&["Motör/1:2"]), ["Mot_r_1_2"]);
    }

    #[test]
    fn times_are_exact_and_cut_or_rounded_at_the_end() {
        let clock = |num, den, start, wall_zero| Clock { ticks_per_second: Ratio { num, den }, start, wall_zero };
        let thirds = Times::from_1970(&clock(3, 1, 10, None)).expect("a clock without a date");
        assert_eq!(thirds.cut(12).ok(), Some(666_666_666));
        assert_eq!(thirds.rounded(12).ok(), Some(666_666_667));
        assert_eq!(thirds.cut(9).ok(), Some(-333_333_334), "cut goes to the earlier time on both sides of zero");
        assert!(!thirds.are_whole(1));
        let dated = Times::from_1970(&clock(1_000_000, 1, 0, Some(1_500))).expect("a clock with a date");
        assert_eq!(dated.cut(2).ok(), Some(3_500));
        assert!(dated.are_whole(1) && !dated.are_whole(NS_PER_US));
    }

    #[test]
    fn a_time_the_format_cannot_hold_is_an_error() {
        let slow = Clock {
            ticks_per_second: Ratio { num: 1, den: u64::MAX },
            start: i64::MIN,
            wall_zero: None,
        };
        let times = Times::from_1970(&slow).expect("the start is zero");
        assert!(times.cut(i64::MAX).is_err());
        assert!(past_zero(-1).is_err() && past_zero(i128::from(u64::MAX) + 1).is_err());
        assert!(Times::from_1970(&Clock { wall_zero: Some(-1), start: 0, ..slow }).is_err(), "before 1970");
    }
}
