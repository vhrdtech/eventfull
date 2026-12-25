//! A stream watched as it runs: its levels, counters and clock fit at each second, as the source measures them; a gain or
//! mute tried midway, and the endpoint's gain and mute put back as they were at the end.

use std::time::Duration;

use eventfull_audio_in::{
    AudioInput, CaptureStream, Captured, ClockReadingOwned, EventOwned, Format, Gain, LiveOwned, Metering, Mode, Period, RefusalOwned,
    StateOwned,
};
use exact_units::units::Frame;
use exact_units::{Count, Index};

use crate::record::RecordError;

/// How long one wait for the stream lasts.
const WAIT: Duration = Duration::from_millis(50);

/// How long a running stream may deliver nothing before the watch gives up.
const IDLE_MAX: Duration = Duration::from_secs(5);

/// How long the stream may take to end after it is stopped.
const DRAIN_MAX: Duration = Duration::from_secs(5);

/// The tolerance within which a gain read back counts as the one set, in dB: the device rounds to its steps.
const GAIN_SLACK_DB: f32 = 0.01;

/// What to watch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Watch<'a> {
    /// The endpoint.
    pub id: &'a str,
    /// The format, exactly as the device is to deliver it.
    pub format: Format,
    /// Whether the stream has the device alone. A shared one runs at the system's own format, whatever `format` is.
    pub mode: Mode,
    /// The device period.
    pub period: Period,
    /// Frames to watch.
    pub frames: Count<Frame, u64>,
    /// Frames between two lines.
    pub every: Count<Frame, u64>,
    /// The master gain to set halfway; put back at the end.
    pub try_gain: Option<Gain>,
    /// Whether to mute halfway; unmuted again at the end.
    pub try_mute: bool,
}

/// A change made to the device, and how it went.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// The device position it was made at; `None` at the end, after the stream.
    pub at: Option<Index<Frame, u64>>,
    /// What was set.
    pub what: String,
    /// The device's refusal, when it refused.
    pub refused: Option<RefusalOwned>,
}

/// What a watch saw and did.
#[derive(Debug, Clone, PartialEq)]
pub struct Watched {
    /// Levels, counters and the clock fit at the end.
    pub live: Option<LiveOwned>,
    /// The clock fit with its history.
    pub clock: Option<ClockReadingOwned>,
    /// The endpoint's state before anything was changed.
    pub before: StateOwned,
    /// Its state once everything was put back.
    pub after: StateOwned,
    /// The changes tried and put back, in order.
    pub changes: Vec<Change>,
}

impl Watched {
    /// Whether the endpoint's gain and mute stand as they were before the watch.
    pub fn restored(&self) -> bool {
        let gains = |state: &StateOwned| {
            state.volume.as_ref().map(|volume| {
                core::iter::once(volume.master)
                    .chain(volume.channels.iter().copied())
                    .map(Gain::get)
                    .collect::<Vec<_>>()
            })
        };
        let same = match (gains(&self.before), gains(&self.after)) {
            (Some(before), Some(after)) => {
                before.len() == after.len() && before.iter().zip(&after).all(|(b, a)| (b - a).abs() <= GAIN_SLACK_DB)
            }
            (before, after) => before == after,
        };
        same && self.before.mute == self.after.mute
    }
}

/// Puts the endpoint's master and channel gains and its mute back as `before` has them, noting each change.
fn put_back<I: AudioInput>(input: &I, id: &str, before: &StateOwned, changes: &mut Vec<Change>) {
    let mut note = |what: String, result: Result<(), RefusalOwned>| changes.push(Change { at: None, what, refused: result.err() });
    if let Some(volume) = &before.volume {
        note(format!("master gain back to {} dB", volume.master.get()), input.set_gain(id, volume.master, None));
        for (channel, gain) in (0u16..).zip(&volume.channels) {
            let index = Index::new(channel);
            note(format!("ch{} gain back to {} dB", channel + 1, gain.get()), input.set_gain(id, *gain, Some(index)));
        }
    }
    if let Some(mute) = before.mute {
        note(format!("mute back to {}", if mute { "on" } else { "off" }), input.set_mute(id, mute));
    }
}

/// Watches endpoint `id` for `watch.frames` frames and puts its gain and mute back.
///
/// It calls `line` with the levels, counters and clock fit every `watch.every` frames. Halfway it tries the gain and mute asked; at the end, after the stream, it puts the endpoint's
/// gain and mute back as they were, even when the watch failed.
///
/// # Errors
///
/// [RecordError::Refused] when the state cannot be read or the stream does not open or start, or
/// [RecordError::NothingCame].
pub fn watch<I: AudioInput>(input: &I, watch: &Watch<'_>, mut line: impl FnMut(&LiveOwned)) -> Result<Watched, RecordError> {
    let before = input.state(watch.id)?;
    let metering = Metering::new();
    let mut changes = Vec::new();
    let ran = run(input, watch, &metering, &mut changes, &mut line);
    if watch.try_gain.is_some() || watch.try_mute {
        put_back(input, watch.id, &before, &mut changes);
    }
    ran?;
    let after = input.state(watch.id)?;
    Ok(Watched {
        live: metering.live(),
        clock: metering.clock(),
        before,
        after,
        changes,
    })
}

fn run<I: AudioInput>(
    input: &I,
    watch: &Watch<'_>,
    metering: &Metering,
    changes: &mut Vec<Change>,
    line: &mut impl FnMut(&LiveOwned),
) -> Result<(), RecordError> {
    let stream = match watch.mode {
        Mode::Shared => input.open_shared(watch.id, watch.period)?,
        Mode::Exclusive | Mode::Unknown(_) => input.open(watch.id, watch.format, watch.period)?,
    };
    let mut stream = metering.wrap(stream);
    stream.start()?;
    let halfway = watch.frames.get() / 2;
    let every = watch.every.get().max(1);
    let mut next_line = every;
    let mut tried = false;
    let mut idle = Duration::ZERO;
    let mut frames = 0;
    while frames < watch.frames.get() {
        match stream.next(WAIT)? {
            Some(Captured::Block(block)) => {
                idle = Duration::ZERO;
                frames += u64::from(block.frames.get());
            }
            Some(Captured::Event(EventOwned::Stopped { .. })) => return Ok(()),
            Some(Captured::Event(_)) => {}
            None => {
                idle += WAIT;
                if idle >= IDLE_MAX {
                    return Err(RecordError::NothingCame { waited: idle });
                }
            }
        }
        if frames >= next_line {
            next_line = next_line.saturating_add(every);
            if let Some(live) = metering.live() {
                line(&live);
            }
        }
        if !tried && frames >= halfway {
            tried = true;
            let at = Some(Index::new(frames));
            if let Some(gain) = watch.try_gain {
                let refused = input.set_gain(watch.id, gain, None).err();
                changes.push(Change { at, what: format!("master gain to {} dB", gain.get()), refused });
            }
            if watch.try_mute {
                let refused = input.set_mute(watch.id, true).err();
                changes.push(Change { at, what: "mute on".to_owned(), refused });
            }
        }
    }
    stream.stop()?;
    let mut waited = Duration::ZERO;
    while waited < DRAIN_MAX {
        match stream.next(WAIT)? {
            Some(Captured::Event(EventOwned::Stopped { .. })) => break,
            Some(_) => {}
            None => waited += WAIT,
        }
    }
    Ok(())
}
