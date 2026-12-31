//! A driver that answers from a written list, for tests: what a real one would, its silly answers too. No device is
//! opened.
//!
//! A list has one answer a line, the first line that fits a call being its answer:
//!
//! ```text
//! # comment
//! VIDIOC_ENUM_FMT @0=1 -> @8=1 @12="Motion-JPEG" @44=MJPG
//! VIDIOC_ENUM_FMT -> error 22
//! frame @8=6 @12=0x12000 @32=1000 @56=7 : ff d8 01 02 ff d9
//! quiet 1500
//! ```
//!
//! `@8=1` is the 32-bit number 1 at byte 8 of the call's structure, `@44=MJPG` the four characters of a code,
//! `@12="..."` a text and `@40=5q` a 64-bit number. Before the arrow they are what the call must hold, after it what the
//! driver writes over it; places are the kernel's, as `linux/videodev2.h` lays its structures out on 64-bit PCs. The
//! other lines play in their order once the camera streams. A `frame` is its `struct v4l2_buffer` and, after
//! the colon, its buffer's bytes; `event` is a `struct v4l2_event`; `quiet` is that many milliseconds without one;
//! `strange` names a buffer that is not there; `fail` and `keep` are the code of taking or giving back a buffer.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::Duration;

use eventfull_v4l2_sys::{Call, Ready};
use exact_units::Nanos;

use crate::driver::{Calls, Errno, Frames, Took};

/// Bytes of a `struct v4l2_buffer`.
const BUFFER_BYTES: usize = 88;

/// One field of a structure: where it is and its bytes.
type Field = (usize, Vec<u8>);

struct Answer {
    call: Call,
    asked: Vec<Field>,
    given: Result<Vec<Field>, Errno>,
}

/// What a wait on a written driver finds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// A frame: its `struct v4l2_buffer` and its buffer.
    Frame(Vec<u8>, Vec<u8>),
    /// A `struct v4l2_event` waits.
    Event,
    /// Nothing for this long.
    Quiet(Duration),
    /// The driver names a buffer it does not have.
    Strange(u32),
    /// Taking a frame fails.
    Error(Errno),
    /// Giving the buffer of the frame back fails.
    Keep(Errno),
}

/// A driver that answers from a written list.
pub struct Recorded {
    answers: Vec<Answer>,
    steps: VecDeque<Step>,
    events: RefCell<VecDeque<Vec<Field>>>,
    asked: RefCell<Vec<(Call, Vec<u8>)>>,
    now: u64,
}

impl Recorded {
    /// The time a written driver starts at.
    pub const START: Nanos<u64> = Nanos::new(1_000_000_000_000);

    /// Reads the list `text`.
    ///
    /// # Panics
    ///
    /// On a line that is none of the above: the list is part of a test.
    pub fn read(text: &str) -> Self {
        let mut read = Self {
            answers: Vec::new(),
            steps: VecDeque::new(),
            events: RefCell::default(),
            asked: RefCell::default(),
            now: Self::START.get(),
        };
        for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
            read.line(line).unwrap_or_else(|| panic!("a line that is no answer: {line}"));
        }
        read
    }

    fn line(&mut self, line: &str) -> Option<()> {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "frame" => {
                let (reply, data) = rest.split_once(':')?;
                let mut buffer = vec![0; BUFFER_BYTES];
                write(&mut buffer, &fields(reply)?);
                let data = data.split_whitespace().map(|byte| u8::from_str_radix(byte, 16).ok());
                self.steps.push_back(Step::Frame(buffer, data.collect::<Option<_>>()?));
            }
            "event" => {
                self.events.borrow_mut().push_back(fields(rest)?);
                self.steps.push_back(Step::Event);
            }
            "quiet" => self.steps.push_back(Step::Quiet(Duration::from_millis(number(rest)?))),
            "strange" => self.steps.push_back(Step::Strange(u32::try_from(number(rest)?).ok()?)),
            "fail" => self.steps.push_back(Step::Error(Errno(i32::try_from(number(rest)?).ok()?))),
            "keep" => self.steps.push_back(Step::Keep(Errno(i32::try_from(number(rest)?).ok()?))),
            name => {
                let call = Call::ALL.into_iter().find(|call| call.name() == name)?;
                let (asked, given) = rest.split_once("->")?;
                let given = match given.trim().strip_prefix("error ") {
                    Some(code) => Err(Errno(i32::try_from(number(code)?).ok()?)),
                    None => Ok(fields(given)?),
                };
                self.answers.push(Answer { call, asked: fields(asked)?, given });
            }
        }
        Some(())
    }

    /// Every call made so far, with what it held.
    pub fn asked(&self) -> Vec<(Call, Vec<u8>)> {
        self.asked.borrow().clone()
    }
}

/// `7`, `0x1f`.
fn number(text: &str) -> Option<u64> {
    let text = text.trim();
    text.strip_prefix("0x").map_or_else(|| text.parse().ok(), |hex| u64::from_str_radix(hex, 16).ok())
}

/// `@8=1 @12="Motion-JPEG" @44=MJPG @40=5q`; a text holds no `@`.
fn fields(text: &str) -> Option<Vec<Field>> {
    text.split('@').map(str::trim).filter(|field| !field.is_empty()).map(field).collect()
}

fn field(text: &str) -> Option<Field> {
    let (at, value) = text.split_once('=')?;
    let bytes = if let Some(quoted) = value.strip_prefix('"') {
        quoted.strip_suffix('"')?.as_bytes().to_vec()
    } else if let Some(long) = value.strip_suffix('q') {
        let long = long.strip_prefix('-').map_or_else(|| number(long), |less| number(less).map(u64::wrapping_neg));
        long?.to_ne_bytes().to_vec()
    } else if let Some(less) = value.strip_prefix('-') {
        i32::try_from(number(less)?).ok()?.wrapping_neg().to_ne_bytes().to_vec()
    } else if let Some(value) = number(value) {
        u32::try_from(value).ok()?.to_ne_bytes().to_vec()
    } else {
        <[u8; 4]>::try_from(value.as_bytes()).ok()?.to_vec()
    };
    Some((at.parse().ok()?, bytes))
}

/// Writes `fields` over `bytes`.
fn write(bytes: &mut [u8], fields: &[Field]) {
    for (at, field) in fields {
        bytes
            .get_mut(*at..at + field.len())
            .expect("a written field lies in its structure")
            .copy_from_slice(field);
    }
}

impl Calls for Recorded {
    fn call(&self, call: Call, bytes: &mut [u8]) -> Result<(), Errno> {
        self.asked.borrow_mut().push((call, bytes.to_vec()));
        if call == Call::NextEvent {
            let event = self.events.borrow_mut().pop_front().ok_or(Errno::NOENT)?;
            write(bytes, &event);
            return Ok(());
        }
        let fits = |(at, field): &Field| bytes.get(*at..at + field.len()) == Some(field.as_slice());
        let answer = self.answers.iter().find(|answer| answer.call == call && answer.asked.iter().all(fits));
        // a call no line answers is one the driver does not have
        write(bytes, answer.map_or(Err(Errno::NOTTY), |answer| answer.given.as_deref().map_err(|errno| *errno))?);
        Ok(())
    }
}

/// A written driver's waits take no time: its clock is moved instead. After its last step it is asked to stop.
impl Frames for Recorded {
    fn wait(&mut self, wait: Duration) -> Result<Ready, Errno> {
        let ready = Ready::default();
        Ok(match self.steps.front_mut() {
            None => Ready { woken: true, ..ready },
            Some(Step::Event) => {
                self.steps.pop_front();
                Ready { event: true, ..ready }
            }
            Some(Step::Quiet(left)) => {
                let waited = wait.min(*left);
                *left -= waited;
                if left.is_zero() {
                    self.steps.pop_front();
                }
                self.now += u64::try_from(waited.as_nanos()).unwrap_or(0);
                ready
            }
            Some(Step::Error(_)) => Ready { error: true, ..ready },
            Some(Step::Frame(..) | Step::Strange(_) | Step::Keep(_)) => {
                self.now += 1_000_000;
                Ready { frame: true, ..ready }
            }
        })
    }

    fn take(&mut self, seen: &mut dyn FnMut(&[u8], &[u8])) -> Result<Took, Errno> {
        match self.steps.pop_front() {
            Some(Step::Frame(reply, data)) => {
                seen(&reply, &data);
                Ok(Took::Frame)
            }
            Some(Step::Strange(index)) => Ok(Took::Strange(index)),
            Some(Step::Error(errno)) => Err(errno),
            Some(Step::Keep(errno)) => Ok(Took::Kept(errno)),
            other => {
                self.steps.extend(other);
                Ok(Took::Nothing)
            }
        }
    }

    fn now(&self) -> Nanos<u64> {
        Nanos::new(self.now)
    }
}
