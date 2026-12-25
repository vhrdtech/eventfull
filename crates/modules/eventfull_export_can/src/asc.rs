//! Vector's text log, ASC.
//!
//! Vector's description of the format is not public. This follows the reader and the writer of python-can
//! (`can/io/asc.py`): a head with the date, a comment line per bus and fact, then a line per frame.
//!
//! A frame without data is a line that ends after its length 0. A stretch nobody recorded has no lines: only a fact of the
//! track, in the comments, tells it from a quiet bus.
//!
//! The file is ASCII. Programs read it in the encoding of their PC, and python-can stops at a byte that encoding does not
//! have, so another character is written as its code, `\u{e9}`.

use std::io::Write as _;

use eventfull_export_module::api::{
    BlockOwned, FactOwned, FormatInfoOwned, LossKind, LossOwned, Place, Preview, RequestOwned, ShapeKind, Takes, TrackOwned, VerdictOwned,
};
use eventfull_export_module::module_api::misleads;
use eventfull_export_module::settings::{DecimalSign, Group as _, OriginSettings, TimeForm, ValueSettings, read};
use eventfull_export_module::text::{NOT_RECORDED, Wording};
use eventfull_export_module::{Cell, End, Files, Format, OutFile, Result, Writer, failed, losses, unfit};
use eventfull_time::civil_from_days;
use exact_units::origins::UnixMillis;

use crate::candump::{
    Frame, NS_PER_US, Times, US_PER_S, can_frames, facts_left_out, frames, length_code, only_file, past_zero, renamed, track,
};

/// Nanoseconds a millisecond, the finest time of the head.
const NS_PER_MS: i128 = 1_000_000;
/// Milliseconds a day.
const MS_PER_DAY: i128 = 86_400_000;
/// The last year the head can name: it has four digits.
const YEAR_MAX: i128 = 9999;
/// The days from the one 1970 began with, a Thursday. The format has English names in every language of the PC.
const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
/// Bits of the flags of a CANFD line.
const FD_FRAME: u32 = 1 << 12;
const FD_RATE_SWITCH: u32 = 1 << 13;
const FD_ERROR_STATE: u32 = 1 << 14;

/// Vector's text log.
#[derive(Debug, Clone, Copy, Default)]
pub struct Asc;

impl Format for Asc {
    fn info(&self) -> FormatInfoOwned {
        FormatInfoOwned {
            id: "asc".to_owned(),
            label: "Vector ASC".to_owned(),
            about: "Text, a line per frame, with numbered channels. CANalyzer, CANoe, SavvyCAN and python-can open it.".to_owned(),
            extensions: vec!["asc".to_owned()],
            media_type: "text/plain".to_owned(),
            takes: vec![Takes { shape: ShapeKind::CanFrames, tracks_max: 1 }],
            preview: Preview::Text,
            settings: vec![OriginSettings::ID.to_owned()],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned> {
        let (track, buses) = track(request)?;
        let with_facts = read::<OriginSettings>(request)?.facts;
        let head = Head::of(track)?;
        let place = Place::Track(0);
        let told = |kind, text: &str| LossOwned { place, kind, text: text.to_owned() };
        let date = if track.clock.wall_zero.is_some() {
            told(
                LossKind::NotHeld,
                "The format has no place for the time zone. The date is written in UTC, and programs read it as local time.",
            )
        } else {
            told(
                LossKind::Filled,
                "The format asks for a date, and the clock has none. It is written as 1 January 1970.",
            )
        };
        let mut losses = vec![date];
        if !head.times.are_whole(NS_PER_US) {
            losses.push(losses::time_steps(place, "1 µs"));
        }
        if !with_facts {
            losses.extend(facts_left_out(request, track));
        } else if facts(request, track).iter().any(|fact| !fact.is_ascii()) {
            losses.push(told(
                LossKind::NotHeld,
                "Characters beyond ASCII in the facts are written as their codes, such as \\u{e9}.",
            ));
        }
        losses.extend(renamed(buses, &shown(buses)));
        Ok(VerdictOwned { losses, files: vec![only_file("asc")], about: Vec::new() })
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        let (track, buses) = track(&request)?;
        let head = Head::of(track)?;
        let mut lines = Lines {
            times: head.times,
            zero: head.zero,
            out: files.file(0),
            text: Vec::new(),
            any_fd: false,
        };
        let text = &mut lines.text;
        write!(text, "date {}\nbase hex  timestamps absolute\ninternal events logged\n", head.date).map_err(failed)?;
        for (n, bus) in shown(buses).iter().enumerate() {
            writeln!(text, "// Channel {}: {bus}", n + 1).map_err(failed)?;
        }
        if read::<OriginSettings>(&request)?.facts {
            for fact in facts(&request, track) {
                writeln!(text, "// {}", ascii(&fact)).map_err(failed)?;
            }
        }
        write!(text, "Begin Triggerblock {}\n 0.000000 Start of measurement\n", head.date).map_err(failed)?;
        lines.write()?;
        Ok(Box::new(lines))
    }
}

/// The names of `buses` as a line can show them.
fn shown(buses: &[String]) -> Vec<String> {
    buses.iter().map(|bus| ascii(&on_a_line(bus))).collect()
}

/// `text` with the code of each character that ASCII does not have in its place.
fn ascii(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            out.extend(c.escape_unicode());
        }
    }
    out
}

/// `text` with a space for each character that would end the line or make it read as another.
pub(crate) fn on_a_line(text: &str) -> String {
    text.chars().map(|c| if misleads(c) { ' ' } else { c }).collect()
}

/// The facts of the whole export, then those of `track`, each as a line.
pub(crate) fn facts(request: &RequestOwned, track: &TrackOwned) -> Vec<String> {
    let values = ValueSettings { time: TimeForm::Absolute, ..ValueSettings::default() };
    let (whole, own) = (Wording::of_export(), Wording::new(track.clock, values, DecimalSign::Point));
    let of_whole = request.facts.iter().map(|fact| worded(fact, &whole));
    of_whole.chain(track.facts.iter().map(|fact| worded(fact, &own))).collect()
}

/// `fact` as `NAME: VALUE UNIT`.
fn worded(fact: &FactOwned, words: &Wording) -> String {
    let value = words.text(Cell::from(&fact.value)).unwrap_or_else(|| NOT_RECORDED.to_owned());
    let unit = words.fact_unit(fact);
    let gap = if unit.is_empty() { "" } else { " " };
    on_a_line(&format!("{}: {value}{gap}{unit}", fact.name))
}

/// The time the frames of a log count from.
struct Head {
    times: Times,
    /// Nanoseconds to the date of the head. It has only milliseconds: the frames count from what it says, so that the
    /// two together are exact.
    zero: i128,
    date: String,
}

impl Head {
    fn of(track: &TrackOwned) -> Result<Self> {
        let times = Times::from_1970(&track.clock)?;
        let start = times.cut(track.clock.start)?.div_euclid(NS_PER_MS);
        let Some(date) = i64::try_from(start).ok().and_then(|start| date(UnixMillis::from_raw(start))) else {
            let reason = "The recording starts after the year 9999, which the format cannot write. Export it as a table, such as CSV.";
            return Err(unfit(Place::Track(0), reason));
        };
        Ok(Self { times, zero: start * NS_PER_MS, date })
    }
}

/// `at` as a UTC date, `Thu Dec 24 10:00:00.250 2026`; none after the year 9999.
fn date(at: UnixMillis<i64>) -> Option<String> {
    let ms = i128::from(at.raw());
    let (days, of_day) = (ms.div_euclid(MS_PER_DAY), ms.rem_euclid(MS_PER_DAY));
    let (y, m, d) = civil_from_days(days);
    let day = DAYS.get(usize::try_from(days.rem_euclid(7)).ok()?)?;
    let month = MONTHS.get(usize::try_from(m - 1).ok()?)?;
    let s = of_day / 1000;
    let time = format!("{:02}:{:02}:{:02}.{:03}", s / 3600, s / 60 % 60, s % 60, of_day % 1000);
    (y <= YEAR_MAX).then(|| format!("{day} {month} {d:02} {time} {y:04}"))
}

/// A log being written, a line per frame.
struct Lines {
    times: Times,
    /// Nanoseconds the times of the frames count from.
    zero: i128,
    out: OutFile,
    /// The lines of a block, kept for their room.
    text: Vec<u8>,
    /// Whether a frame so far was one of CAN FD.
    any_fd: bool,
}

impl Lines {
    fn line(&mut self, frame: &Frame<'_>) -> Result<()> {
        let micros = past_zero((self.times.cut(frame.tick)? - self.zero).div_euclid(NS_PER_US))?;
        write!(self.text, " {}.{:06} ", micros / US_PER_S, micros % US_PER_S).map_err(failed)?;
        if frame.flags.fd { self.fd(frame) } else { self.classic(frame) }
    }

    /// `CHANNEL  ID DIRECTION d LENGTH DATA`, with `r` and no data for a remote frame.
    fn classic(&mut self, frame: &Frame<'_>) -> Result<()> {
        let (channel, id, direction) = (channel(frame), id(frame), direction(frame));
        let kind = if frame.flags.remote { 'r' } else { 'd' };
        write!(self.text, "{channel}  {id:<15} {direction:<4} {kind} {:x}", frame.len).map_err(failed)?;
        self.data(frame.data)?;
        self.text.push(b'\n');
        Ok(())
    }

    /// `CANFD CHANNEL DIRECTION ID NAME BRS ESI CODE LENGTH DATA DURATION BITS FLAGS CRC` and four bit timings. The
    /// name stays empty; what was not recorded is 0.
    fn fd(&mut self, frame: &Frame<'_>) -> Result<()> {
        let (channel, id, direction) = (channel(frame), id(frame), direction(frame));
        let (rate, state) = (frame.flags.rate_switch, frame.flags.error_state);
        let (code, len) = (length_code(frame.len)?, frame.len);
        self.any_fd = true;
        write!(self.text, "CANFD {channel:>3} {direction:<4} {id:>8}  {:>32} ", "").map_err(failed)?;
        write!(self.text, "{} {} {code:x} {len:>2}", u8::from(rate), u8::from(state)).map_err(failed)?;
        self.data(frame.data)?;
        let mut flags = FD_FRAME;
        if rate {
            flags |= FD_RATE_SWITCH;
        }
        if state {
            flags |= FD_ERROR_STATE;
        }
        write!(self.text, " {0:>8} {0:>4} {flags:>8X}", 0).map_err(failed)?;
        writeln!(self.text, " {0:>8} {0:>8} {0:>8} {0:>8} {0:>8}", 0).map_err(failed)
    }

    fn data(&mut self, data: &[u8]) -> Result<()> {
        for byte in data {
            write!(self.text, " {byte:02X}").map_err(failed)?;
        }
        Ok(())
    }

    /// Writes the lines made and starts the next.
    fn write(&mut self) -> Result<()> {
        self.out.write_all(&self.text).map_err(failed)?;
        self.text.clear();
        Ok(())
    }
}

/// The number of the bus of `frame`: the format counts them from 1.
fn channel(frame: &Frame<'_>) -> u32 {
    u32::from(frame.bus) + 1
}

/// The identifier of `frame`, with an `x` behind an extended one.
fn id(frame: &Frame<'_>) -> String {
    format!("{:X}{}", frame.id, if frame.flags.extended { "x" } else { "" })
}

fn direction(frame: &Frame<'_>) -> &'static str {
    if frame.flags.sent { "Tx" } else { "Rx" }
}

impl Writer for Lines {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        let block = can_frames(block)?;
        for frame in frames(&block) {
            self.line(&frame?)?;
        }
        self.write()
    }

    fn end(&mut self) -> Result<End> {
        self.out.write_all(b"End TriggerBlock\n").map_err(failed)?;
        let filled = "the checksum, the bit timing, the duration and the bits of a CAN FD frame";
        let losses = self.any_fd.then(|| losses::asked_as_zero(Place::Track(0), filled));
        Ok(End::Done { losses: losses.into_iter().collect() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(ms: i64) -> Option<String> {
        super::date(UnixMillis::from_raw(ms))
    }

    #[test]
    fn a_date_has_english_names_and_milliseconds() {
        assert_eq!(date(0).as_deref(), Some("Thu Jan 01 00:00:00.000 1970"));
        assert_eq!(date(1_763_200_001_250).as_deref(), Some("Sat Nov 15 09:46:41.250 2025"));
        assert_eq!(date(951_782_400_000).as_deref(), Some("Tue Feb 29 00:00:00.000 2000"));
        assert_eq!(date(253_402_300_799_999).as_deref(), Some("Fri Dec 31 23:59:59.999 9999"));
        assert_eq!(date(253_402_300_800_000), None);
    }
}
