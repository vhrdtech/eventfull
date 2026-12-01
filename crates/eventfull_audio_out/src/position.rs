//! The device's play position: what each callback wrote and when the device says it plays it, smoothed into the
//! samples of sound heard by a given time.
//!
//! Times are seconds since the device opened. A callback writes a buffer of frames: the feed's sound first, silence
//! after it. Its timestamps say when the buffer's first frame is heard. The frames heard by a time follow a line
//! through those measurements, nudged by each one and reset where one is far off, never going back.

use std::collections::VecDeque;

/// Share of a measurement's error the line takes: a period's jitter moves the position by a sixteenth of it.
const GAIN: f64 = 1.0 / 16.0;

/// A measurement further off the line than this restarts the line on it, in seconds.
pub(crate) const RESET_S: f64 = 0.1;

/// Buffers remembered while the device has not played them; the oldest go first.
pub(crate) const SEGMENTS_MAX: usize = 4096;

/// Seconds without a callback after which a started device counts as lost.
pub const STALL_MAX_S: f64 = 2.0;

/// One callback's buffer: its first frame, its length and the sound at its start.
#[derive(Debug, Clone, Copy)]
struct Segment {
    frame: u64,
    frames: u64,
    /// Sound samples written before this buffer.
    sound_from: u64,
    /// Sound samples at the buffer's start; silence after them.
    sound: u64,
}

/// A line of frames heard over time: `frame` heard at `at_s`, the device's rate after it.
#[derive(Debug, Clone, Copy)]
struct Line {
    frame: f64,
    at_s: f64,
}

/// The play position of one stream.
#[derive(Debug)]
pub(crate) struct Position {
    rate: f64,
    /// Frames written, sound and silence.
    written: u64,
    /// Sound samples written.
    sound: u64,
    segments: VecDeque<Segment>,
    line: Option<Line>,
    /// Frames heard by the latest time asked: the position never goes back.
    heard_max: f64,
    /// The last callback, or the start: the stall watch counts from it. `None` while stopped.
    active_s: Option<f64>,
}

impl Position {
    /// A stream at `rate` samples a second that has written nothing.
    pub(crate) fn new(rate: u32) -> Self {
        Self {
            rate: f64::from(rate),
            written: 0,
            sound: 0,
            segments: VecDeque::new(),
            line: None,
            heard_max: 0.0,
            active_s: None,
        }
    }

    /// The stream started at `now_s`: the stall watch runs from here.
    pub(crate) fn started(&mut self, now_s: f64) {
        self.active_s = Some(now_s);
    }

    /// The stream stopped: no stall is reported until it starts again.
    pub(crate) fn stopped(&mut self) {
        self.active_s = None;
    }

    /// A callback at `now_s` wrote `frames` frames, the first `sound` of them sound, heard from `now_s + delay_s` on.
    pub(crate) fn wrote(&mut self, now_s: f64, delay_s: f64, frames: u64, sound: u64) {
        debug_assert!(sound <= frames, "the sound written fits the buffer");
        let at_s = now_s + delay_s.max(0.0);
        let measured = self.written as f64;
        self.line = Some(match self.line {
            Some(line) => {
                let predicted = line.frame + (at_s - line.at_s) * self.rate;
                let error = measured - predicted;
                if error.abs() > RESET_S * self.rate {
                    Line { frame: measured, at_s }
                } else {
                    Line { frame: predicted + error * GAIN, at_s }
                }
            }
            None => Line { frame: measured, at_s },
        });
        if self.segments.len() == SEGMENTS_MAX {
            self.segments.pop_front();
        }
        self.segments.push_back(Segment { frame: self.written, frames, sound_from: self.sound, sound });
        self.written += frames;
        self.sound += sound;
        if self.active_s.is_some() {
            self.active_s = Some(now_s);
        }
    }

    /// Frames heard by `now_s`: on the line, within what was written, never less than before.
    fn heard_frames(&mut self, now_s: f64) -> u64 {
        let Some(line) = self.line else { return 0 };
        let on_line = line.frame + (now_s - line.at_s) * self.rate;
        self.heard_max = on_line.clamp(self.heard_max, self.written as f64);
        self.heard_max.round() as u64
    }

    /// Sound samples heard by `now_s`.
    fn heard_sound(&mut self, now_s: f64) -> u64 {
        let h = self.heard_frames(now_s);
        while self.segments.len() > 1 && self.segments.front().is_some_and(|s| s.frame + s.frames <= h) {
            self.segments.pop_front();
        }
        match self.segments.front() {
            Some(s) if h >= s.frame => s.sound_from + (h - s.frame).min(s.sound),
            Some(s) => s.sound_from,
            None => 0,
        }
    }

    /// Sound samples written but not heard by `now_s`: the device's latency in the feed's samples.
    pub(crate) fn latency(&mut self, now_s: f64) -> u64 {
        self.sound - self.heard_sound(now_s)
    }

    /// Whether a started stream went [STALL_MAX_S] without a callback by `now_s`.
    pub(crate) fn stalled(&self, now_s: f64) -> bool {
        self.active_s.is_some_and(|t| now_s - t > STALL_MAX_S)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const PERIOD: u64 = 480;
    const PERIOD_S: f64 = 0.01;

    /// A device that asks for a period every 10 ms with `buffered` periods ahead, `jitter` seconds off at random.
    fn run(position: &mut Position, from: u32, periods: u32, buffered: f64, jitter: impl Fn(u32) -> f64) {
        for k in from..from + periods {
            let now = f64::from(k) * PERIOD_S + jitter(k);
            position.wrote(now, buffered * PERIOD_S, PERIOD, PERIOD);
        }
    }

    #[test]
    fn nothing_written_has_no_latency() {
        let mut p = Position::new(RATE);
        assert_eq!(p.latency(1.0), 0);
    }

    #[test]
    fn the_latency_is_what_the_device_buffered() {
        let mut p = Position::new(RATE);
        run(&mut p, 0, 100, 3.0, |_| 0.0);
        // the last callback at 0.99 s: its buffer heard from 1.02 s, 3 periods and itself ahead of 0.99 s
        assert_eq!(p.latency(0.99), 4 * PERIOD);
        assert_eq!(p.latency(1.0), 4 * PERIOD - 480);
    }

    #[test]
    fn heard_never_passes_what_was_written() {
        let mut p = Position::new(RATE);
        run(&mut p, 0, 10, 2.0, |_| 0.0);
        assert_eq!(p.latency(10.0), 0, "all heard, nothing more");
    }

    #[test]
    fn jitter_moves_the_position_by_little_and_never_back() {
        let mut p = Position::new(RATE);
        run(&mut p, 0, 100, 2.0, |_| 0.0);
        let mut last_heard = p.sound - p.latency(0.995);
        for k in 100..400 {
            let jitter = if k % 2 == 0 { 0.004 } else { -0.004 };
            p.wrote(f64::from(k) * PERIOD_S + jitter, 2.0 * PERIOD_S, PERIOD, PERIOD);
            let now = f64::from(k) * PERIOD_S + 0.005;
            let heard = p.sound - p.latency(now);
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
        assert_eq!(p.latency(1.22), PERIOD, "the late buffer is not heard yet at its own start");
    }

    #[test]
    fn silence_after_the_sound_is_not_counted() {
        let mut p = Position::new(RATE);
        p.wrote(0.0, 0.0, PERIOD, 100);
        p.wrote(PERIOD_S, 0.0, PERIOD, 0);
        p.wrote(2.0 * PERIOD_S, 0.0, PERIOD, PERIOD);
        assert_eq!(p.latency(0.0), 100 + PERIOD);
        assert_eq!(p.latency(0.5 * PERIOD_S), PERIOD, "the 100 samples heard, the rest of the first buffer silence");
        assert_eq!(p.latency(1.5 * PERIOD_S), PERIOD, "the silent buffer changes nothing");
        assert_eq!(p.latency(2.5 * PERIOD_S), PERIOD / 2);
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
        assert!(!p.stalled(100.0), "not started");
        p.started(1.0);
        assert!(!p.stalled(1.0 + STALL_MAX_S));
        assert!(p.stalled(1.0 + STALL_MAX_S + 0.01));
        p.wrote(5.0, 0.0, PERIOD, PERIOD);
        assert!(!p.stalled(6.0), "a callback resets the watch");
        p.stopped();
        assert!(!p.stalled(100.0), "a stopped stream never stalls");
    }
}
