//! The dimming around the pointed marks, kept calm (TL-206): a lane dims at once while its content stands, never while
//! that moves, and stays dimmed while the pointer goes from mark to mark.
//!
//! - It dims once the same items stayed under the pointer, and the lane's content stood on screen, for
//!   [Motion::dim_settle](crate::theme::Motion::dim_settle), none by default.
//! - Dimmed, it moves the light at once to each mark the pointer reaches. Off the marks it keeps the last one lit for
//!   [Motion::dim_hold](crate::theme::Motion::dim_hold), or until another lane dims.
//! - Content that moves takes the dimming off and keeps it off until it stood for
//!   [Motion::still](crate::theme::Motion::still), or for [Motion::dim_live](crate::theme::Motion::dim_live) after a step
//!   of a live edge.
//! - A held button or a dragged file counts as content that moves: nothing dims, till [Motion::still](crate::theme::Motion::still)
//!   after the release or the drop.
//! - Every change eases over [Motion::dim_ease](crate::theme::Motion::dim_ease), at once by default.
//!
//! No clock of its own: a frame passes the time since any fixed start, and gets how long until the next change.

use core::time::Duration;

use egui::Rect;
use eventfull_view::events::Focus;
use eventfull_view::smoothstep;

use crate::surface::Spotlight;
use crate::theme::Motion;

/// How the lanes' content moved on screen since the last frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Moved {
    /// It stood.
    Not,
    /// A person or the host moved the window: a pan, a zoom, a glide.
    Window,
    /// It may have stood, but a button is held or a file dragged over it.
    InHand,
    /// Follow moved it to a live edge or a playhead, which moves it again soon.
    Live,
}

/// What every lane's dimming takes of a frame.
#[derive(Debug, Clone, Copy)]
pub(super) struct Pace {
    /// The time since any fixed start.
    pub(super) now: Duration,
    /// How the content moved.
    pub(super) moved: Moved,
    /// Whether lanes dim at all; off, only the movement is followed.
    pub(super) dims: bool,
}

/// The marks under the pointer in lane `lane`.
#[derive(Debug, Clone, Copy)]
pub(super) struct Pick<K> {
    pub(super) lane: K,
    /// What of the lane it lights.
    pub(super) focus: Focus,
    /// The part of a wide group at the pointer, in points along: it moves with the pointer, whose mark stays the same.
    pub(super) torch: Option<(f64, f64)>,
    /// Where the lane's body lies on screen.
    pub(super) body: Rect,
}

impl<K: Copy> Pick<K> {
    /// What the pointer rests on: it stays the same while a group's newest items join it.
    fn subject(&self) -> (K, u64, bool) {
        let f = &self.focus;
        (self.lane, f.from, f.to.saturating_sub(f.from) > 1)
    }
}

/// A lane's dimming, in or on its way.
#[derive(Debug)]
struct Dimmed<K> {
    lane: K,
    /// What it lights: the last marks pointed at.
    focus: Focus,
    /// The part of it at the pointer.
    torch: Option<(f64, f64)>,
    /// Whether it dims or goes back.
    on: bool,
    /// When the pointer left its marks; none on one.
    left: Option<Duration>,
    /// The strength its last change started from, and when.
    from: (f32, Duration),
    /// Its strength in this frame.
    strength: f32,
}

impl<K> Dimmed<K> {
    /// Turns it on or off at `now`, easing from where it is.
    fn turn(&mut self, on: bool, now: Duration) {
        if self.on != on {
            self.on = on;
            self.from = (self.strength, now);
        }
    }

    /// The strength it eases to.
    fn target(&self) -> f32 {
        if self.on { 1.0 } else { 0.0 }
    }

    /// Eases its strength on to `now`; a change takes `ease`.
    fn ease(&mut self, now: Duration, ease: Duration) {
        let gone = now.saturating_sub(self.from.1);
        self.strength = if gone >= ease {
            self.target()
        } else {
            #[expect(clippy::cast_possible_truncation, reason = "a share between 0 and 1")]
            let part = smoothstep(gone.as_secs_f64() / ease.as_secs_f64()) as f32;
            self.from.0 + (self.target() - self.from.0) * part
        };
    }

    /// Whether its strength still changes.
    fn easing(&self) -> bool {
        self.strength.to_bits() != self.target().to_bits()
    }
}

/// Which lanes are dimmed around their pointed marks, and how strongly.
#[derive(Debug)]
pub(super) struct Calm<K> {
    /// The dimmed lanes: one the pointer left may still ease out while the next comes in.
    lanes: Vec<Dimmed<K>>,
    /// What the pointer is on, since when, and where its lane's body lay.
    rest: Option<((K, u64, bool), Duration, Rect)>,
    /// The content counts as moving until then.
    moving_until: Duration,
    /// Whether it does in this frame.
    moving: bool,
}

impl<K> Default for Calm<K> {
    fn default() -> Self {
        Self {
            lanes: Vec::new(),
            rest: None,
            moving_until: Duration::ZERO,
            moving: false,
        }
    }
}

impl<K: Copy + PartialEq> Calm<K> {
    /// Takes in a frame with `pick` under the pointer; the time until the next change, zero while one eases and none
    /// while nothing is due.
    pub(super) fn frame(&mut self, pace: Pace, pick: Option<Pick<K>>, motion: &Motion) -> Option<Duration> {
        let now = pace.now;
        self.take_movement(pace, pick.as_ref(), motion);
        self.rest = pick.map(|p| match self.rest {
            Some((subject, since, _)) if subject == p.subject() => (subject, since, p.body),
            _ => (p.subject(), now, p.body),
        });
        if !pace.dims {
            self.lanes.clear();
            return None;
        }
        // when the pick may dim its lane
        let due = self.rest.map(|(_, since, _)| (since + motion.dim_settle).max(self.moving_until));
        let ready = pick.filter(|_| due.is_some_and(|d| d <= now));
        for d in &mut self.lanes {
            let here = pick.filter(|p| p.lane == d.lane);
            if self.moving {
                d.turn(false, now);
            } else if let Some(p) = here.filter(|_| d.on).or(ready.filter(|p| p.lane == d.lane)) {
                (d.focus, d.torch) = (p.focus, p.torch);
                d.left = None;
                d.turn(true, now);
            } else if d.on {
                let left = *d.left.get_or_insert(now);
                if ready.is_some() || now.saturating_sub(left) >= motion.dim_hold {
                    d.turn(false, now);
                }
            }
        }
        if let Some(p) = ready
            && !self.lanes.iter().any(|d| d.lane == p.lane)
        {
            self.lanes.push(Dimmed {
                lane: p.lane,
                focus: p.focus,
                torch: p.torch,
                on: true,
                left: None,
                from: (0.0, now),
                strength: 0.0,
            });
        }
        for d in &mut self.lanes {
            d.ease(now, motion.dim_ease);
        }
        self.lanes.retain(|d| d.on || d.easing());
        let pending = due.filter(|_| pick.is_some_and(|p| !self.lanes.iter().any(|d| d.on && d.lane == p.lane)));
        let ends = self.lanes.iter().filter_map(|d| {
            if d.easing() {
                Some(now)
            } else {
                d.left.map(|l| l + motion.dim_hold)
            }
        });
        ends.chain(pending).min().map(|t| t.saturating_sub(now))
    }

    /// Notes how the content moved, the pointed lane's body on screen included.
    fn take_movement(&mut self, pace: Pace, pick: Option<&Pick<K>>, motion: &Motion) {
        let shifted = match (self.rest, pick) {
            (Some(((lane, ..), _, body)), Some(p)) => lane == p.lane && body != p.body,
            _ => false,
        };
        let quiet = match pace.moved {
            Moved::Live => Some(motion.dim_live),
            Moved::Window | Moved::InHand => Some(motion.still),
            Moved::Not => shifted.then_some(motion.still),
        };
        if let Some(quiet) = quiet {
            self.moving_until = self.moving_until.max(pace.now + quiet);
        }
        self.moving = quiet.is_some() || pace.now < self.moving_until;
    }

    /// Whether the content moves, or stood for too short a time to count as still.
    pub(super) fn moving(&self) -> bool {
        self.moving
    }

    /// What `lane` lights and how strongly it dims the rest; none while it draws all its marks alike.
    pub(super) fn spotlight(&self, lane: K) -> Option<Spotlight> {
        let d = self.lanes.iter().find(|d| d.lane == lane && d.strength > 0.0)?;
        Some(Spotlight { on: d.focus, torch: d.torch, strength: d.strength })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 60 Hz frame.
    const FRAME: Duration = Duration::from_micros(16_667);
    /// The rule with every wait and the easing in it.
    const MOTION: Motion = Motion {
        dim_settle: Duration::from_millis(200),
        dim_hold: Duration::from_millis(400),
        dim_ease: Duration::from_millis(150),
        ..Motion::DEFAULT
    };

    /// A calm driven frame by frame, with every strength its lane 0 was drawn at.
    struct Run {
        calm: Calm<u8>,
        now: Duration,
        motion: Motion,
        strengths: Vec<f32>,
        wake: Option<Duration>,
    }

    impl Run {
        fn new(motion: Motion) -> Self {
            Self {
                calm: Calm::default(),
                now: Duration::from_secs(5),
                motion,
                strengths: Vec::new(),
                wake: None,
            }
        }

        fn frame(&mut self, moved: Moved, pick: Option<Pick<u8>>) {
            self.now += FRAME;
            self.wake = self.calm.frame(Pace { now: self.now, moved, dims: true }, pick, &self.motion);
            self.strengths.push(self.strength(0));
        }

        /// Frames with the content still for `time` and one more.
        fn rest(&mut self, time: Duration, pick: Option<Pick<u8>>) {
            for _ in 0..=time.as_micros() / FRAME.as_micros() + 1 {
                self.frame(Moved::Not, pick);
            }
        }

        fn strength(&self, lane: u8) -> f32 {
            self.calm.spotlight(lane).map_or(0.0, |s| s.strength)
        }

        fn lit(&self) -> Option<u64> {
            self.calm.spotlight(0).map(|s| s.on.from)
        }
    }

    #[expect(clippy::unnecessary_wraps, reason = "as a frame takes it: a pick or none")]
    fn on(lane: u8, item: u64) -> Option<Pick<u8>> {
        Some(Pick {
            lane,
            focus: Focus::beam(&(item..item + 1)),
            torch: None,
            body: Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 20.0)),
        })
    }

    #[test]
    fn it_dims_once_the_pointer_rested_and_stays() {
        let mut r = Run::new(MOTION);
        r.frame(Moved::Not, on(0, 3));
        assert_eq!(r.wake, Some(MOTION.dim_settle), "one frame asked for, at the end of the settle time");
        let start = r.now;
        while r.now + FRAME < start + MOTION.dim_settle {
            r.frame(Moved::Not, on(0, 3));
            assert_eq!(r.strength(0), 0.0, "not before the settle time");
        }
        r.rest(MOTION.dim_ease, on(0, 3));
        assert_eq!(r.strength(0), 1.0, "dimmed after settle and ease");
        assert!(r.strengths.is_sorted(), "it only rises: {:?}", r.strengths);
        assert!(r.strengths.iter().any(|s| *s > 0.0 && *s < 1.0), "it eases: {:?}", r.strengths);
        assert_eq!(r.wake, None, "at rest nothing is due");
    }

    #[test]
    fn going_from_mark_to_mark_moves_the_light_alone() {
        let mut r = Run::new(MOTION);
        r.rest(MOTION.dim_settle + MOTION.dim_ease, on(0, 0));
        for item in 1..20 {
            // the gap between two marks
            r.frame(Moved::Not, None);
            assert_eq!((r.strength(0), r.lit()), (1.0, Some(item - 1)), "the last mark stays lit in the gap");
            r.frame(Moved::Not, on(0, item));
            assert_eq!((r.strength(0), r.lit()), (1.0, Some(item)), "the light moves at once");
        }
        r.frame(Moved::Not, None);
        assert_eq!(r.wake, Some(MOTION.dim_hold), "one frame asked for, at the end of the hold");
        r.rest(MOTION.dim_hold.saturating_sub(FRAME * 3), None);
        assert_eq!(r.strength(0), 1.0, "held");
        r.rest(FRAME * 3 + MOTION.dim_ease, None);
        assert_eq!((r.strength(0), r.wake), (0.0, None), "gone, nothing due");
    }

    /// Along one wide group the torch follows the pointer at once, and a pointer that moves on it still dims (TL-55).
    #[test]
    fn the_torch_follows_the_pointer_and_never_blinks() {
        let mut r = Run::new(MOTION);
        let wide = |along: f64| {
            on(0, 1).map(|p| Pick {
                focus: Focus::beam(&(0..900)),
                torch: Some((along, along + 24.0)),
                ..p
            })
        };
        for k in 0..60 {
            r.frame(Moved::Not, wide(f64::from(k)));
        }
        assert_eq!(r.strength(0), 1.0, "dimmed under a moving pointer");
        assert!(r.strengths.is_sorted(), "it only rises: {:?}", r.strengths);
        assert_eq!(r.calm.spotlight(0).and_then(|s| s.torch), Some((59.0, 83.0)), "at the pointer in each frame");
        r.frame(Moved::Not, None);
        assert_eq!(r.calm.spotlight(0).and_then(|s| s.torch), Some((59.0, 83.0)), "held where it was in a gap");
    }

    #[test]
    fn marks_passing_under_the_pointer_never_dim() {
        let mut r = Run::new(MOTION);
        for k in 0..180 {
            r.frame(Moved::Live, if k % 5 < 3 { on(0, k / 5) } else { None });
        }
        assert!(r.strengths.iter().all(|s| *s == 0.0), "{:?}", r.strengths);
        assert!(r.calm.moving(), "the content moves");
    }

    #[test]
    fn a_live_edge_stepping_once_a_second_never_dims() {
        let mut r = Run::new(MOTION);
        for k in 0..600 {
            r.frame(if k % 60 == 0 { Moved::Live } else { Moved::Not }, on(0, 1));
        }
        assert!(r.strengths.iter().all(|s| *s == 0.0), "off between the steps too");
        r.rest(MOTION.dim_live + MOTION.dim_ease, on(0, 1));
        assert_eq!(r.strength(0), 1.0, "dimmed once the edge stands");
    }

    #[test]
    fn a_pan_or_a_scroll_takes_it_off() {
        let mut r = Run::new(MOTION);
        r.rest(MOTION.dim_settle + MOTION.dim_ease, on(0, 1));
        r.frame(Moved::Window, on(0, 1));
        assert_eq!(r.wake, Some(Duration::ZERO), "a frame at once while it eases");
        r.rest(MOTION.dim_ease, on(0, 1));
        assert_eq!(r.strength(0), 0.0, "off after the pan");
        r.rest(MOTION.still + MOTION.dim_ease, on(0, 1));
        assert_eq!(r.strength(0), 1.0, "back once it stood");
        let scrolled = on(0, 1).map(|p| Pick { body: p.body.translate(egui::vec2(0.0, 5.0)), ..p });
        r.frame(Moved::Not, scrolled);
        r.rest(MOTION.dim_ease, scrolled);
        assert_eq!(r.strength(0), 0.0, "off after the lanes scrolled");
    }

    #[test]
    fn the_lane_left_eases_out_while_the_next_settles() {
        let mut r = Run::new(MOTION);
        r.rest(MOTION.dim_settle + MOTION.dim_ease, on(0, 1));
        r.frame(Moved::Not, on(1, 7));
        assert_eq!((r.strength(0), r.strength(1)), (1.0, 0.0), "the lane left is held");
        r.rest(MOTION.dim_settle + MOTION.dim_ease, on(1, 7));
        assert_eq!((r.strength(0), r.strength(1)), (0.0, 1.0), "the next lane is dimmed");
    }

    /// By default the light is there in the pointer's first frame, goes along and over a gap at once, and from lane to
    /// lane; it is gone 0.1 s after the last mark.
    #[test]
    fn by_default_it_lights_in_the_first_frame() {
        let mut r = Run::new(Motion::DEFAULT);
        r.frame(Moved::Not, on(0, 3));
        assert_eq!((r.strength(0), r.lit(), r.wake), (1.0, Some(3), None), "in full in the first frame");
        for item in 4..20 {
            r.frame(Moved::Not, None);
            r.frame(Moved::Not, on(0, item));
            assert_eq!(r.lit(), Some(item), "at once");
        }
        assert!(r.strengths.iter().all(|s| *s == 1.0), "no gap flashes: {:?}", r.strengths);
        r.frame(Moved::Not, on(1, 7));
        assert_eq!((r.strength(0), r.strength(1)), (0.0, 1.0), "only the lane under the pointer");
        r.rest(Duration::from_millis(100), None);
        assert_eq!((r.strength(1), r.wake), (0.0, None), "gone, nothing due");
    }

    /// Without a wait the guard for moving content still holds: neither marks sliding by nor each step of a wheel blink.
    #[test]
    fn by_default_moving_content_never_blinks() {
        let mut r = Run::new(Motion::DEFAULT);
        for k in 0..180 {
            // a wheel's steps, 6 frames apart, then a live edge stepping once a second
            let moved = match k {
                0..60 if k % 6 == 0 => Moved::Window,
                60.. if k % 60 == 0 => Moved::Live,
                _ => Moved::Not,
            };
            r.frame(moved, if k % 5 < 3 { on(0, k / 5) } else { None });
        }
        assert!(r.strengths.iter().all(|s| *s == 0.0), "{:?}", r.strengths);
    }

    #[test]
    fn switched_off_it_dims_nothing_and_still_tells_movement() {
        let mut r = Run::new(Motion::DEFAULT);
        r.frame(Moved::Not, on(0, 1));
        r.now += FRAME;
        let off = Pace { now: r.now, moved: Moved::Live, dims: false };
        assert_eq!(r.calm.frame(off, on(0, 1), &r.motion), None, "nothing due");
        assert_eq!((r.strength(0), r.calm.moving()), (0.0, true));
    }

    #[test]
    fn without_motion_it_steps_by_the_same_rule() {
        let still = Motion { dim_ease: Duration::ZERO, ..MOTION };
        let mut r = Run::new(still);
        r.rest(still.dim_settle, on(0, 1));
        r.rest(still.dim_hold, None);
        assert!(r.strengths.iter().all(|s| *s == 0.0 || *s == 1.0), "no easing: {:?}", r.strengths);
        r.strengths.dedup();
        let changes = r.strengths.len() - 1;
        assert_eq!(changes, 2, "on once, off once");
    }
}
