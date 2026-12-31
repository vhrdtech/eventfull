//! Where a packet track's frames go in its frame index: the placement of frames in presentation order as packets come
//! in decode order, and the probe that tells whether a read of the index may start at a keyframe.
//!
//! The placement holds each packet's frame by its presentation tick until no later packet can show before it: a
//! packet decoded after the frame's tick ends the wait, and past [REORDER_FRAMES_MAX] frames held the earliest is
//! final. A final frame that does not show after the last one placed is late and left out. A second frame at a tick
//! held already takes the first one's place.

use std::collections::BTreeMap;

use eventfull_time::Ticks;

/// Frames held back for their presentation order: past this many, the earliest is taken as final. H.264 and HEVC
/// reorder at most 16 frames.
pub const REORDER_FRAMES_MAX: usize = 32;

/// The duration of a frame whose packet gives none: a thirtieth of a second.
pub(crate) const DEFAULT_PERIOD: Ticks = Ticks(1_000_000_000 / 30);

/// Packets a probe takes at most to tell whether a read may start at its keyframe; past them it may not. A decoder
/// holds back at most [REORDER_FRAMES_MAX] frames, so a read that agrees at all agrees well within this.
pub(crate) const PROBE_PACKETS_MAX: u32 = 1024;

/// A packet's frame as the placement takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameIn {
    /// Its presentation tick.
    pub start: i64,
    pub keyframe: bool,
    /// How long it shows: the packet's duration, else [DEFAULT_PERIOD].
    pub duration: Ticks,
}

/// A frame placed in the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Placed {
    pub start: i64,
    pub keyframe: bool,
    pub duration: Ticks,
    /// Its place in the index, counted by the placement.
    pub ordinal: u64,
}

impl Placed {
    /// The frame, its ordinal aside: what two placements must agree on.
    fn frame(&self) -> (i64, bool, Ticks) {
        (self.start, self.keyframe, self.duration)
    }
}

/// A frame held until its place is final.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    keyframe: bool,
    duration: Ticks,
}

/// The media clock's ticks of a packet's `duration` in time base `num / den`; [DEFAULT_PERIOD] where it gives none.
pub(crate) fn frame_duration(duration: i64, num: i64, den: i64) -> Ticks {
    if duration <= 0 || den <= 0 {
        return DEFAULT_PERIOD;
    }
    let ns = i128::from(duration) * i128::from(num) * 1_000_000_000 / i128::from(den);
    Ticks(i64::try_from(ns).unwrap_or(i64::MAX))
}

/// The placement of a track's frames, packet by packet in decode order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Placement {
    held: BTreeMap<i64, Held>,
    /// The start of the last frame placed
    last: Option<i64>,
    /// Frames placed: the next one's ordinal
    placed: u64,
    /// Frames left out as late
    late: u64,
    /// A frame's tick and the ordinal it takes when placed, and the frames after it on from there: a replay that takes
    /// up another placement's count
    anchor: Option<(i64, u64)>,
}

impl Placement {
    /// The packet decoded at `decode` with its frame, where it has one; each frame it makes final goes to `out`.
    pub(crate) fn packet(&mut self, decode: i64, frame: Option<FrameIn>, out: &mut impl FnMut(Placed)) {
        // no later packet decodes before this one, and none starts before it decodes
        self.release(|start| start < decode, out);
        let Some(f) = frame else { return };
        self.held.insert(f.start, Held { keyframe: f.keyframe, duration: f.duration });
        while self.held.len() > REORDER_FRAMES_MAX {
            let first = *self.held.keys().next().expect("more frames held than the limit");
            self.release(|start| start <= first, out);
        }
    }

    /// The track ends: every frame held is final.
    pub(crate) fn finish(&mut self, out: &mut impl FnMut(Placed)) {
        self.release(|_| true, out);
    }

    /// Moves the held frames whose start `final_` takes as final into the index, in order.
    fn release(&mut self, final_: impl Fn(i64) -> bool, out: &mut impl FnMut(Placed)) {
        while let Some(entry) = self.held.first_entry() {
            if !final_(*entry.key()) {
                break;
            }
            let (start, held) = entry.remove_entry();
            if self.last.is_some_and(|l| start <= l) {
                self.late += 1;
                continue;
            }
            self.last = Some(start);
            if let Some((_, ordinal)) = self.anchor.take_if(|(at, _)| *at == start) {
                self.placed = ordinal;
            }
            out(Placed {
                start,
                keyframe: held.keyframe,
                duration: held.duration.max(Ticks(0)),
                ordinal: self.placed,
            });
            self.placed += 1;
        }
    }

    /// Give the frame at `at`, once placed, ordinal `ordinal`, and count on from there: a replay from a keyframe takes
    /// up the count of the placement that gave the keyframe's frame that ordinal.
    pub(crate) fn anchor(&mut self, at: i64, ordinal: u64) {
        self.anchor = Some((at, ordinal));
    }

    /// Whether `other` holds the same frames and placed its last at the same tick: from here on, both place the same
    /// frames from the same packets.
    fn agrees(&self, other: &Self) -> bool {
        self.last == other.last && self.held == other.held
    }
}

/// The first frame from a probe's tick on that the placement it follows placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum First {
    /// None yet.
    Unseen,
    /// The keyframe's, at this ordinal.
    Key(u64),
    /// Another: the keyframe's frame is late.
    Other,
}

/// What a probe found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Not yet told.
    Open,
    /// A read may start at the keyframe; its frame is at this ordinal of the placement the probe follows.
    Clean(u64),
    /// A read may not start there.
    Unclean,
}

/// Whether a read of the index may start at a keyframe: a placement started afresh at its packet, beside the one
/// that has placed every packet before it, until the two agree. The keyframe is clean where both placed the same
/// frames from its tick on by then: from there they place the same frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Probe {
    /// The keyframe's tick
    at: i64,
    fresh: Placement,
    /// Frames from `at` on, as each placed them, not yet matched
    theirs: Vec<Placed>,
    mine: Vec<Placed>,
    /// The first frame from `at` on that the placement followed placed
    first: First,
    packets: u32,
}

impl Probe {
    /// A probe of the keyframe that shows at `at`, before its packet.
    pub(crate) fn new(at: i64) -> Self {
        Self {
            at,
            fresh: Placement::default(),
            theirs: Vec::new(),
            mine: Vec::new(),
            first: First::Unseen,
            packets: 0,
        }
    }

    /// The packet `decode`, `frame` that `followed` has just placed, giving `placed`: what the probe tells after it.
    pub(crate) fn packet(&mut self, decode: i64, frame: Option<FrameIn>, followed: &Placement, placed: &[Placed]) -> Verdict {
        let at = self.at;
        for p in placed.iter().filter(|p| p.start >= at) {
            if self.first == First::Unseen {
                self.first = if p.start == at { First::Key(p.ordinal) } else { First::Other };
            }
            self.theirs.push(*p);
        }
        let mine = &mut self.mine;
        self.fresh.packet(decode, frame, &mut |p| {
            if p.start >= at {
                mine.push(p);
            }
        });
        let common = self.theirs.len().min(self.mine.len());
        let same = self.theirs.iter().zip(&self.mine).all(|(a, b)| a.frame() == b.frame());
        if !same {
            return Verdict::Unclean;
        }
        self.theirs.drain(..common);
        self.mine.drain(..common);
        self.packets += 1;
        if let First::Key(ordinal) = self.first
            && self.theirs.is_empty()
            && self.mine.is_empty()
            && self.fresh.agrees(followed)
        {
            return Verdict::Clean(ordinal);
        }
        if self.packets >= PROBE_PACKETS_MAX {
            return Verdict::Unclean;
        }
        Verdict::Open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(start: i64) -> Option<FrameIn> {
        // a packet's frame, as the placement takes it: there or not
        (start >= 0).then_some(FrameIn { start, keyframe: start % 30 == 0, duration: Ticks(10) })
    }

    fn place(p: &mut Placement, packets: &[(i64, Option<FrameIn>)]) -> Vec<i64> {
        let mut out = Vec::new();
        for (d, f) in packets {
            p.packet(*d, *f, &mut |x| out.push(x.start));
        }
        p.finish(&mut |x| out.push(x.start));
        out
    }

    #[test]
    fn reordered_frames_come_in_presentation_order() {
        let mut p = Placement::default();
        // an IDR picture, a P-frame and the two B-frames that show between them
        let got = place(&mut p, &[(0, frame(0)), (1, frame(30)), (2, frame(10)), (3, frame(20))]);
        assert_eq!(got, [0, 10, 20, 30]);
        assert_eq!(p.placed, 4);
    }

    #[test]
    fn a_late_frame_is_left_out() {
        let mut p = Placement::default();
        let got = place(&mut p, &[(0, frame(0)), (20, frame(20)), (30, frame(5)), (40, frame(40))]);
        assert_eq!(got, [0, 20, 40]);
        assert_eq!(p.late, 1);
    }

    #[test]
    fn a_probe_at_a_clean_keyframe_agrees() {
        let packets = [
            (0, frame(0)),
            (1, frame(20)),
            (2, frame(10)),
            (30, frame(30)),
            (31, frame(50)),
            (32, frame(40)),
            (60, frame(60)),
        ];
        let mut followed = Placement::default();
        let mut probe = None;
        let mut verdict = Verdict::Open;
        for (i, (d, f)) in packets.iter().enumerate() {
            let mut placed = Vec::new();
            followed.packet(*d, *f, &mut |x| placed.push(x));
            if i == 3 {
                probe = Some(Probe::new(30));
            }
            if let Some(p) = probe.as_mut()
                && verdict == Verdict::Open
            {
                verdict = p.packet(*d, *f, &followed, &placed);
            }
        }
        assert_eq!(verdict, Verdict::Clean(3));
    }

    #[test]
    fn a_frame_from_before_the_keyframe_that_shows_after_it_makes_it_unclean() {
        // frame 45 decodes before the keyframe at 30 and shows after it
        let packets = [
            (0, frame(0)),
            (1, frame(45)),
            (30, frame(30)),
            (31, frame(40)),
            (50, frame(50)),
            (60, frame(60)),
        ];
        let mut followed = Placement::default();
        let mut probe = None;
        let mut verdict = Verdict::Open;
        for (i, (d, f)) in packets.iter().enumerate() {
            let mut placed = Vec::new();
            followed.packet(*d, *f, &mut |x| placed.push(x));
            if i == 2 {
                probe = Some(Probe::new(30));
            }
            if let Some(p) = probe.as_mut()
                && verdict == Verdict::Open
            {
                verdict = p.packet(*d, *f, &followed, &placed);
            }
        }
        assert_eq!(verdict, Verdict::Unclean);
    }
}
