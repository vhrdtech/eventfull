//! The renewal of the sound while it plays (TL-104): the source is opened anew where the device is, and its sound takes
//! over from the sound the feed still holds, in the same generation of the feed.
//!
//! A sample's number in the generation stays its place on the media clock through a renewal: the new sound's first sample is
//! the next one the device takes, and what the device passes before the new sound is ready is dropped from it. So the
//! clock, the device's [Heard](crate::Heard) and the end of the sound know nothing of a renewal.

use std::collections::VecDeque;

/// What [Player::renew_sound](crate::Player::renew_sound) did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renewed {
    /// The sound heard plays on until the new one is ready, which then takes over.
    Crossing,
    /// Play runs but no sound did, or play stands for bytes of another PC: the sound starts at the playhead, as after a seek.
    Anew,
    /// No sound plays: paused, backward, muted, without sound or its device. The next play reads the source anew.
    Idle,
}

/// Where a renewal of the sound under way stands ([Player::renewal](crate::Player::renewal)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenewalState {
    /// The old sound plays while the new one is read.
    Waiting,
    /// The old sound is played out and the new one is not ready: silence, and the playhead goes on. The new sound comes in
    /// at its place once it is ready.
    Late,
}

/// What the sound reader reads: an order's generation, and the renewal of its sound, 0 for the order itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reading {
    pub(crate) generation: u64,
    pub(crate) renewal: u64,
}

/// The renewals of one generation's sound, and the new sound until it takes over.
#[derive(Debug, Default)]
pub(crate) struct Renewals {
    /// The renewal asked last.
    asked: u64,
    /// The renewal whose sound the feed gives the device.
    playing: u64,
    /// The renewal being read, until it takes over.
    coming: Option<Coming>,
    /// Its sound, from the next sample the device takes; empty while the reader is behind the device.
    pub(crate) values: VecDeque<f32>,
}

#[derive(Debug, Clone, Copy)]
struct Coming {
    renewal: u64,
    /// Samples the device had taken when its reader began.
    begun: u64,
    /// The number of the sample its reader gives next.
    next: u64,
}

impl Renewals {
    /// A new generation: no renewal asked.
    pub(crate) fn reset(&mut self) {
        self.asked = 0;
        self.playing = 0;
        self.coming = None;
        self.values.clear();
    }

    pub(crate) fn ask(&mut self, renewal: u64) {
        self.asked = renewal;
    }

    /// Whether a renewal is asked whose sound has not taken over.
    pub(crate) fn under_way(&self) -> bool {
        self.playing < self.asked
    }

    /// Begins to read `renewal`, `taken` samples taken by the device.
    pub(crate) fn begin(&mut self, renewal: u64, taken: u64) {
        self.values.clear();
        self.coming = Some(Coming { renewal, begun: taken, next: taken });
    }

    pub(crate) fn is_coming(&self, renewal: u64) -> bool {
        self.coming.is_some_and(|c| c.renewal == renewal)
    }

    /// Whether the feed plays the sound of `renewal` and no later one is asked.
    pub(crate) fn is_current(&self, renewal: u64) -> bool {
        self.playing == renewal && !self.under_way()
    }

    /// Whether a renewal is being read and has had less than `room` samples of play to get ready.
    ///
    /// Such a one takes over before a later one is read, so sound renewed again and again is still heard. One that takes
    /// longer, a source slower than real time, makes way.
    pub(crate) fn in_time(&self, taken: u64, room: u64) -> bool {
        self.coming.is_some_and(|c| taken.saturating_sub(c.begun) <= room)
    }

    /// Whether the reader goes on with `renewal`.
    pub(crate) fn serves(&self, renewal: u64, taken: u64, room: u64) -> bool {
        renewal == self.asked || (self.is_coming(renewal) && self.in_time(taken, room))
    }

    /// Drops what the device passed of the new sound, `taken` samples taken.
    pub(crate) fn pass(&mut self, taken: u64, channels: usize) {
        let Some(c) = self.coming else { return };
        let held = self.values.len() / channels;
        let front = c.next.saturating_sub(held as u64);
        let passed = usize::try_from(taken.saturating_sub(front)).unwrap_or(usize::MAX).min(held);
        self.values.drain(..passed * channels);
    }

    /// Takes the next of `values` into the new sound, `room_values` at most in it, without the samples the device passed
    /// already: the rest.
    pub(crate) fn add<'v>(&mut self, values: &'v [f32], taken: u64, (channels, room_values): (usize, usize)) -> &'v [f32] {
        let Some(c) = &mut self.coming else { return values };
        let given = values.len() / channels;
        let passed = usize::try_from(taken.saturating_sub(c.next)).unwrap_or(usize::MAX).min(given);
        let (_, values) = values.split_at(passed * channels);
        let n = room_values.saturating_sub(self.values.len()).min(values.len());
        let (now, rest) = values.split_at(n);
        self.values.extend(now);
        c.next += (passed + n / channels) as u64;
        rest
    }

    /// The renewal read is ready: its sound plays from now. The number of the sample its reader gives next; none where none
    /// is read.
    pub(crate) fn take_over(&mut self) -> Option<u64> {
        let c = self.coming.take()?;
        self.playing = c.renewal;
        Some(c.next)
    }

    /// The renewal read failed: the sound that plays stays, and stands for it.
    pub(crate) fn give_up(&mut self) {
        self.take_over();
        self.values.clear();
    }
}

/// Fades from `old` to `new` in `new`, both from the same sample on, over `fade` samples or all of `new` if it is shorter.
///
/// The two weights add up to 1, so no value passes the louder of the two and sound that did not change stays as it is.
/// Where `old` ends within the fade, its last sample dies away in its place, `last` where it holds none; no `last` leaves
/// `new` as it is.
pub(crate) fn cross(old: &VecDeque<f32>, last: &[f32], new: &mut VecDeque<f32>, (channels, fade): (usize, usize)) {
    let samples = fade.min(new.len() / channels);
    let old_last = old.len().checked_sub(channels);
    for (i, v) in new.iter_mut().take(samples * channels).enumerate() {
        let (sample, channel) = (i / channels, i % channels);
        let end = || old_last.map_or_else(|| last.get(channel), |from| old.get(from + channel));
        if let Some(was) = old.get(i).or_else(end) {
            let up = (sample + 1) as f32 / (samples + 1) as f32;
            *v = was + (*v - was) * up;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::{NonZeroU16, NonZeroU32};

    use eventfull_sound::SoundShape;

    use super::*;
    use crate::audio::{Fades, Gate, SoundFeed};

    const OLD: Reading = Reading { generation: 1, renewal: 0 };
    const NEW: Reading = Reading { generation: 1, renewal: 1 };
    const NEWER: Reading = Reading { generation: 1, renewal: 2 };

    /// A mono feed of 100 samples with fades of 4, playing generation 1 up to `edge`: a renewal is ready with 54 samples.
    fn feed(edge: Option<u64>) -> SoundFeed {
        let shape = SoundShape {
            rate: NonZeroU32::new(1000).expect("not 0"),
            channels: NonZeroU16::new(1).expect("not 0"),
        };
        let feed = SoundFeed::new(shape, 100, Fades { hole: 4, renew: 4 });
        feed.restart(1, true, Gate::Open, edge);
        feed
    }

    /// What the device gets of `n` samples, and how many of them count as sound.
    fn take(feed: &SoundFeed, n: usize) -> (Vec<f32>, usize) {
        let mut out = vec![9.0; n];
        let taken = feed.fill(&mut out);
        assert_eq!(taken.generation, 1);
        (out, taken.samples)
    }

    /// Samples whose value is their number over 1024.
    fn numbered(range: std::ops::Range<u16>) -> Vec<f32> {
        range.map(|k| f32::from(k) / 1024.0).collect()
    }

    fn assert_near(got: &[f32], want: &[f32]) {
        assert_eq!(got.len(), want.len());
        for (k, (g, w)) in got.iter().zip(want).enumerate() {
            assert!((g - w).abs() < 1e-6, "sample {k} is {g}, not {w}");
        }
    }

    #[test]
    fn the_new_sound_fades_in_as_the_old_fades_out() {
        let feed = feed(None);
        assert!(feed.push(OLD, &[0.5; 60]));
        take(&feed, 10);
        assert!(feed.renew(1, 1), "the old source is not wanted any more");
        assert_eq!(feed.begin(NEW), 10, "from the next sample taken");
        assert!(!feed.push(OLD, &[0.5]), "the old source gives no more");
        assert!(feed.push(NEW, &[1.0; 53]));
        assert_eq!(feed.renewal(1), Some(RenewalState::Waiting), "one short of its fade and half the feed");
        assert_near(&take(&feed, 2).0, &[0.5, 0.5]);
        assert!(feed.push(NEW, &[1.0; 20]));
        assert_eq!(feed.renewal(1), None);
        assert_near(&take(&feed, 6).0, &[0.6, 0.7, 0.8, 0.9, 1.0, 1.0]);
        let p = feed.position();
        assert_eq!((p.taken, p.added), (18, 10 + 73), "each sample keeps its number");
    }

    #[test]
    fn what_a_late_sound_missed_is_dropped_as_the_device_goes_on() {
        let feed = feed(None);
        assert!(feed.push(OLD, &[0.5; 10]));
        take(&feed, 5);
        feed.renew(1, 1);
        assert_eq!(feed.begin(NEW), 5);
        assert!(feed.push(NEW, &numbered(5..45)));
        let (out, counted) = take(&feed, 20);
        let (dying, silent) = out.split_at(9);
        assert_near(dying, &[0.5, 0.5, 0.5, 0.5, 0.5, 0.375, 0.25, 0.125, 0.0]);
        assert_eq!(silent, [0.0; 11], "then silence");
        assert_eq!(counted, 20, "silence stands for the sound missing");
        assert_eq!(feed.renewal(1), Some(RenewalState::Late));
        // the device passes all the new source gave, twice what the feed may hold
        take(&feed, 175);
        let p = feed.position();
        assert_eq!((p.taken, p.added, p.ended), (200, 200, false), "the count goes on, the sound is not over");
        assert!(feed.push(NEW, &numbered(45..195)), "stale samples take no room");
        assert_eq!(feed.renewal(1), Some(RenewalState::Late));
        assert!(feed.push(NEW, &numbered(195..260)));
        assert_eq!(feed.renewal(1), None);
        assert_eq!(feed.position().added, 260);
        let (out, counted) = take(&feed, 10);
        assert_eq!(counted, 10);
        let (rising, whole) = out.split_at(4);
        assert_eq!(rising.first(), Some(&0.0), "it comes back from silence");
        assert_near(whole, &numbered(204..210));
    }

    #[test]
    fn silence_counts_neither_past_the_edge_nor_before_the_first_sample() {
        let feed = feed(Some(30));
        feed.renew(1, 1);
        assert_eq!(take(&feed, 10).1, 0, "nothing of the generation played yet");
        assert_eq!(feed.begin(NEW), 0);
        assert!(feed.push(NEW, &[0.5; 20]));
        feed.wait_at_edge(NEW);
        assert_eq!(take(&feed, 20).1, 20);
        feed.renew(1, 2);
        assert_eq!(feed.begin(NEWER), 20);
        assert_eq!(take(&feed, 40).1, 10, "play stands at the edge");
        assert_eq!(feed.position().taken, 30);
        feed.edge_moved(Some(35));
        assert_eq!(take(&feed, 40).1, 5, "and goes on as it moves");
    }

    #[test]
    fn a_renewal_before_the_first_sample_taken_has_no_crossfade() {
        let feed = feed(None);
        assert!(feed.push(OLD, &[0.5; 60]));
        feed.renew(1, 1);
        assert_eq!(feed.begin(NEW), 0);
        assert!(feed.push(NEW, &[1.0; 54]));
        assert_eq!(take(&feed, 6), (vec![1.0; 6], 6));
        assert_eq!(feed.position().added, 54, "the old sound is gone");
    }

    #[test]
    fn old_sound_shorter_than_the_fade_dies_away_in_it() {
        for left in 0..4 {
            let feed = feed(None);
            assert!(feed.push(OLD, &vec![0.5; 5 + left]));
            take(&feed, 5);
            feed.renew(1, 1);
            feed.begin(NEW);
            assert!(feed.push(NEW, &[1.0; 54]));
            assert_near(&take(&feed, 5).0, &[0.6, 0.7, 0.8, 0.9, 1.0]);
        }
    }

    #[test]
    fn a_new_sound_that_is_over_lets_the_old_one_fade_out() {
        let feed = feed(None);
        assert!(feed.push(OLD, &[0.5; 60]));
        take(&feed, 5);
        feed.renew(1, 1);
        feed.begin(NEW);
        feed.end(NEW);
        let (out, counted) = take(&feed, 6);
        assert_near(&out, &[0.4, 0.3, 0.2, 0.1, 0.0, 0.0]);
        assert_eq!(counted, 4);
        assert!(feed.position().ended);
    }

    #[test]
    fn sound_that_did_not_change_stays_bit_for_bit() {
        let feed = feed(None);
        assert!(feed.push(OLD, &numbered(0..90)));
        take(&feed, 10);
        feed.renew(1, 1);
        feed.begin(NEW);
        assert!(feed.push(NEW, &numbered(10..80)));
        assert_eq!(take(&feed, 70).0, numbered(10..80));
    }

    #[test]
    fn a_hole_and_a_crossfade_never_pass_full_level() {
        let feed = feed(Some(20));
        feed.set_smooths(true);
        assert!(feed.push(OLD, &[1.0; 20]));
        feed.wait_at_edge(OLD);
        let mut played = take(&feed, 23).0;
        // the hole's fade still runs as the edge moves and the sound is renewed
        feed.edge_moved(Some(200));
        feed.renew(1, 1);
        assert_eq!(feed.begin(NEW), 20);
        assert!(feed.push(NEW, &[1.0; 60]));
        played.extend(take(&feed, 3).0);
        feed.renew(1, 2);
        assert_eq!(feed.begin(NEWER), 23);
        assert!(feed.push(NEWER, &[1.0; 60]));
        played.extend(take(&feed, 20).0);
        for (k, v) in played.iter().enumerate() {
            assert!((0.0..=1.0).contains(v), "sample {k} is {v}");
        }
        for (k, (v, next)) in played.iter().zip(played.iter().skip(1)).enumerate() {
            assert!((next - v).abs() < 0.26, "a step of {} at {k}", next - v);
        }
        assert_eq!(played.last(), Some(&1.0));
    }

    #[test]
    fn a_later_renewal_waits_for_one_in_time_and_replaces_one_that_takes_too_long() {
        let feed = feed(None);
        assert!(feed.push(OLD, &[0.5; 10]));
        take(&feed, 5);
        feed.renew(1, 1);
        feed.begin(NEW);
        assert!(!feed.renew(1, 2), "the first is read on");
        take(&feed, 100);
        assert!(feed.push(NEW, &[1.0; 10]), "it had no more than the feed may hold");
        take(&feed, 1);
        assert!(!feed.push(NEW, &[1.0; 10]), "it took too long");
        assert_eq!(feed.begin(NEWER), 106);
        assert!(feed.push(NEWER, &[0.25; 54]));
        assert_eq!(feed.renewal(1), None);
        assert_eq!(take(&feed, 5).0.last(), Some(&0.25));
    }

    #[test]
    fn a_failed_renewal_leaves_the_old_sound_which_dies_away() {
        let feed = feed(None);
        assert!(feed.push(OLD, &[0.5; 10]));
        take(&feed, 5);
        feed.renew(1, 1);
        feed.begin(NEW);
        assert!(feed.push(NEW, &[1.0; 10]));
        feed.fail(NEW);
        assert_eq!(feed.renewal(1), None);
        let (out, counted) = take(&feed, 7);
        assert_near(&out, &[0.5, 0.5, 0.5, 0.5, 0.5, 0.375, 0.25]);
        assert_eq!(counted, 5, "the sound is over, no silence stands for it");
        assert!(feed.position().ended);
        // the player goes over to the wall clock and orders no sound
        feed.restart(2, false, Gate::Open, None);
        let mut out = [9.0; 3];
        feed.fill(&mut out);
        assert_near(&out, &[0.125, 0.0, 0.0]);
    }
}
