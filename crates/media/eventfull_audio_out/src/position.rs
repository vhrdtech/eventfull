//! The device's play position: what each callback wrote and when the device says it plays it, smoothed into the
//! feed's sound heard by a given time.
//!
//! Times are seconds since the device opened. A callback writes a buffer of frames: the feed's sound first, silence
//! after it. Its timestamps say when the buffer's first frame is heard. The frames heard by a time follow a line
//! through those measurements, nudged by each one and reset where one is far off, never going back.
//!
//! This record is the only source of the sound heard: a buffer counts once the callback booked it here, under the
//! same lock the player reads it by, so the player never sees sound taken from the feed but not booked.

use std::collections::VecDeque;
use std::time::Duration;

use eventfull_player::{Heard, Taken};
use eventfull_time::FloatSecs;

/// Share of a measurement's error the line takes: a period's jitter moves the position by a sixteenth of it.
const GAIN: f64 = 1.0 / 16.0;

/// A measurement further off the line than this restarts the line on it.
pub(crate) const RESET: FloatSecs = FloatSecs::of(0.1);

/// Buffers remembered while the device has not played them; the oldest go first.
pub(crate) const SEGMENTS_MAX: usize = 4096;

/// The time without a callback after which a started device counts as lost.
pub const STALL_MAX: Duration = Duration::from_secs(2);

/// One callback's buffer: its first frame, its length and the sound at its start.
#[derive(Debug, Clone, Copy)]
struct Segment {
    frame: u64,
    frames: u64,
    /// The feed's generation it was taken in.
    generation: u64,
    /// Sound samples of its generation written before this buffer.
    sound_from: u64,
    /// Sound samples at the buffer's start; silence after them.
    sound: u64,
}

/// A line of frames heard over time: `frame` heard at `at`, the device's rate after it.
#[derive(Debug, Clone, Copy)]
struct Line {
    frame: f64,
    at: FloatSecs,
}

/// The play position of one stream.
#[derive(Debug)]
pub(crate) struct Position {
    rate: f64,
    /// Frames written, sound and silence.
    written: u64,
    /// The feed's generation written last.
    generation: u64,
    /// Sound samples of that generation written.
    sound: u64,
    segments: VecDeque<Segment>,
    line: Option<Line>,
    /// Frames heard by the latest time asked: the position never goes back.
    heard_max: f64,
    /// The last callback, or the start: the stall watch counts from it. `None` while stopped.
    active: Option<FloatSecs>,
    /// Frames the latest callback wrote.
    frames_last: Option<u64>,
}

impl Position {
    /// A stream at `rate` samples a second that has written nothing.
    pub(crate) fn new(rate: u32) -> Self {
        Self {
            rate: f64::from(rate),
            written: 0,
            generation: 0,
            sound: 0,
            segments: VecDeque::new(),
            line: None,
            heard_max: 0.0,
            active: None,
            frames_last: None,
        }
    }

    /// Frames the latest callback wrote; none before the first.
    pub(crate) fn frames_last(&self) -> Option<u64> {
        self.frames_last
    }

    /// The stream started at `now`: the stall watch runs from here.
    pub(crate) fn started(&mut self, now: FloatSecs) {
        self.active = Some(now);
    }

    /// The stream stopped: no stall is reported until it starts again.
    pub(crate) fn stopped(&mut self) {
        self.active = None;
    }

    /// A callback at `now` wrote `frames` frames, the first of them the sound `taken`, heard from `now + delay` on.
    pub(crate) fn wrote(&mut self, now: FloatSecs, delay: FloatSecs, frames: u64, taken: Taken) {
        let sound = taken.samples as u64;
        debug_assert!(sound <= frames, "the sound written fits the buffer");
        if taken.generation != self.generation {
            self.generation = taken.generation;
            self.sound = 0;
        }
        let at = now + FloatSecs::of(delay.get().max(0.0));
        let measured = self.written as f64;
        self.line = Some(match self.line {
            Some(line) => {
                let predicted = line.frame + (at - line.at).get() * self.rate;
                let error = measured - predicted;
                if error.abs() > RESET.get() * self.rate {
                    Line { frame: measured, at }
                } else {
                    Line { frame: predicted + error * GAIN, at }
                }
            }
            None => Line { frame: measured, at },
        });
        if self.segments.len() == SEGMENTS_MAX {
            self.segments.pop_front();
        }
        self.segments.push_back(Segment {
            frame: self.written,
            frames,
            generation: self.generation,
            sound_from: self.sound,
            sound,
        });
        self.written += frames;
        self.sound += sound;
        self.frames_last = Some(frames);
        if self.active.is_some() {
            self.active = Some(now);
        }
    }

    /// Frames heard by `now`: on the line, within what was written, never less than before.
    fn heard_frames(&mut self, now: FloatSecs) -> u64 {
        let Some(line) = self.line else { return 0 };
        let on_line = line.frame + (now - line.at).get() * self.rate;
        self.heard_max = on_line.clamp(self.heard_max, self.written as f64);
        self.heard_max.round() as u64
    }

    /// The sound heard by `now`: of the generation of the buffer playing then, never less than before within it.
    pub(crate) fn heard(&mut self, now: FloatSecs) -> Heard {
        let h = self.heard_frames(now);
        while self.segments.len() > 1 && self.segments.front().is_some_and(|s| s.frame + s.frames <= h) {
            self.segments.pop_front();
        }
        match self.segments.front() {
            Some(s) => Heard {
                generation: s.generation,
                samples: s.sound_from + h.saturating_sub(s.frame).min(s.sound),
            },
            None => Heard::default(),
        }
    }

    /// The time from `now` until the next frame written is heard, on the line; zero before the first callback and
    /// once the device played all it was given.
    pub(crate) fn latency(&self, now: FloatSecs) -> FloatSecs {
        let Some(line) = self.line else { return FloatSecs::of(0.0) };
        let heard = line.at.get() + (self.written as f64 - line.frame) / self.rate;
        FloatSecs::of((heard - now.get()).max(0.0))
    }

    /// Whether a started stream went [STALL_MAX] without a callback by `now`.
    pub(crate) fn stalled(&self, now: FloatSecs) -> bool {
        self.active.is_some_and(|t| (now - t).get() > STALL_MAX.as_secs_f64())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const PERIOD: u64 = 480;
    const PERIOD_S: f64 = 0.01;

    /// A buffer of `samples` samples of sound of generation 1.
    fn sound(samples: u64) -> Taken {
        Taken { generation: 1, samples: usize::try_from(samples).expect("small") }
    }

    /// Sound samples of the generation written last that are not heard by `now_s`.
    fn latency(p: &mut Position, now_s: f64) -> u64 {
        let h = p.heard(FloatSecs::of(now_s));
        assert_eq!(h.generation, p.generation, "the generation written last is the one heard");
        p.sound - h.samples
    }

    /// A device that asks for a period every 10 ms with `buffered` periods ahead, `jitter` seconds off at random.
    fn run(position: &mut Position, from: u32, periods: u32, buffered: f64, jitter: impl Fn(u32) -> f64) {
        for k in from..from + periods {
            let now = f64::from(k) * PERIOD_S + jitter(k);
            position.wrote(FloatSecs::of(now), FloatSecs::of(buffered * PERIOD_S), PERIOD, sound(PERIOD));
        }
    }

    #[test]
    fn nothing_written_is_nothing_heard() {
        let mut p = Position::new(RATE);
        assert_eq!(p.heard(FloatSecs::of(1.0)), Heard::default());
    }

    #[test]
    fn a_new_generation_is_heard_from_its_first_buffer_played() {
        let mut p = Position::new(RATE);
        run(&mut p, 0, 10, 2.0, |_| 0.0);
        // a seek: generation 2's sound follows the 3 periods of generation 1 still buffered
        let next = Taken { generation: 2, samples: usize::try_from(PERIOD).expect("small") };
        p.wrote(FloatSecs::of(0.1), FloatSecs::of(2.0 * PERIOD_S), PERIOD, next);
        p.wrote(FloatSecs::of(0.11), FloatSecs::of(2.0 * PERIOD_S), PERIOD, next);
        let before = p.heard(FloatSecs::of(0.115));
        assert_eq!(before.generation, 1, "generation 1 still plays");
        assert_eq!(
            p.heard(FloatSecs::of(0.125)),
            Heard { generation: 2, samples: PERIOD / 2 },
            "then generation 2 from its start"
        );
    }

    #[test]
    fn the_latency_is_what_the_device_buffered() {
        let mut p = Position::new(RATE);
        run(&mut p, 0, 100, 3.0, |_| 0.0);
        // the last callback at 0.99 s: its buffer heard from 1.02 s, 3 periods and itself ahead of 0.99 s
        assert_eq!(latency(&mut p, 0.99), 4 * PERIOD);
        assert_eq!(latency(&mut p, 1.0), 4 * PERIOD - 480);
    }

    #[test]
    fn the_latency_is_the_time_until_the_next_frame_written_is_heard() {
        let mut p = Position::new(RATE);
        assert_eq!(p.latency(FloatSecs::of(0.0)).get(), 0.0, "nothing written");
        run(&mut p, 0, 100, 3.0, |_| 0.0);
        // the last callback at 0.99 s wrote frames heard from 1.02 s to 1.03 s: the next frame is heard at 1.03 s
        assert!((p.latency(FloatSecs::of(0.99)).get() - 0.04).abs() < 1e-9, "four periods ahead");
        assert!((p.latency(FloatSecs::of(0.995)).get() - 0.035).abs() < 1e-9);
        assert_eq!(p.latency(FloatSecs::of(2.0)).get(), 0.0, "all heard");
    }

    #[test]
    fn heard_never_passes_what_was_written() {
        let mut p = Position::new(RATE);
        run(&mut p, 0, 10, 2.0, |_| 0.0);
        assert_eq!(latency(&mut p, 10.0), 0, "all heard, nothing more");
    }

    #[test]
    fn jitter_moves_the_position_by_little_and_never_back() {
        let mut p = Position::new(RATE);
        run(&mut p, 0, 100, 2.0, |_| 0.0);
        let mut last_heard = p.sound - latency(&mut p, 0.995);
        for k in 100..400 {
            let jitter = if k % 2 == 0 { 0.004 } else { -0.004 };
            p.wrote(
                FloatSecs::of(f64::from(k) * PERIOD_S + jitter),
                FloatSecs::of(2.0 * PERIOD_S),
                PERIOD,
                sound(PERIOD),
            );
            let now = f64::from(k) * PERIOD_S + 0.005;
            let heard = p.sound - latency(&mut p, now);
            assert!(heard >= last_heard, "the position never goes back");
            let ideal = (now - 0.02) * f64::from(RATE);
            assert!((heard as f64 - ideal).abs() < 0.002 * f64::from(RATE), "within 2 ms of the ideal at {now}");
            last_heard = heard;
        }
    }

    #[test]
    fn a_jump_restarts_the_line() {
        let mut p = Position::new(RATE);
        run(&mut p, 0, 100, 2.0, |_| 0.0);
        // the device lost 200 ms: the next buffer plays 200 ms later than the line says
        run(&mut p, 100, 1, 2.0, |_| 0.2);
        assert_eq!(latency(&mut p, 1.22), PERIOD, "the late buffer is not heard yet at its own start");
    }

    #[test]
    fn silence_after_the_sound_is_not_counted() {
        let mut p = Position::new(RATE);
        p.wrote(FloatSecs::of(0.0), FloatSecs::of(0.0), PERIOD, sound(100));
        p.wrote(FloatSecs::of(PERIOD_S), FloatSecs::of(0.0), PERIOD, sound(0));
        p.wrote(FloatSecs::of(2.0 * PERIOD_S), FloatSecs::of(0.0), PERIOD, sound(PERIOD));
        assert_eq!(latency(&mut p, 0.0), 100 + PERIOD);
        assert_eq!(
            latency(&mut p, 0.5 * PERIOD_S),
            PERIOD,
            "the 100 samples heard, the rest of the first buffer silence"
        );
        assert_eq!(latency(&mut p, 1.5 * PERIOD_S), PERIOD, "the silent buffer changes nothing");
        assert_eq!(latency(&mut p, 2.5 * PERIOD_S), PERIOD / 2);
    }

    #[test]
    fn segments_stay_bounded() {
        let mut p = Position::new(RATE);
        run(&mut p, 0, 10_000, 1e6, |_| 0.0);
        assert_eq!(p.segments.len(), SEGMENTS_MAX);
    }

    #[test]
    fn a_started_device_without_callbacks_stalls() {
        let mut p = Position::new(RATE);
        assert!(!p.stalled(FloatSecs::of(100.0)), "not started");
        p.started(FloatSecs::of(1.0));
        assert!(!p.stalled(FloatSecs::of(1.0 + STALL_MAX.as_secs_f64())));
        assert!(p.stalled(FloatSecs::of(1.0 + STALL_MAX.as_secs_f64() + 0.01)));
        p.wrote(FloatSecs::of(5.0), FloatSecs::of(0.0), PERIOD, sound(PERIOD));
        assert!(!p.stalled(FloatSecs::of(6.0)), "a callback resets the watch");
        p.stopped();
        assert!(!p.stalled(FloatSecs::of(100.0)), "a stopped stream never stalls");
    }
}
