//! What a search of the lanes of every kind found so far (TL-387).
//!
//! For the page and the pictures of a lane's filter: a few items of each events track, two stretches of each sampled
//! one, all judged up to [JUDGED].

use eventfull_core::TrackId;
use eventfull_matches::{ItemMatchesBuilder, JudgeError, Matches, SpanMatchesBuilder};
use eventfull_time::{Tick, TickSpan};
use ww_tape::{TrackDefOwned, TrackKindOwned, TrackRepeat};

use crate::store::{Extras, SampleStore};
use crate::{HOST, SampleError};

/// Where the search stands: what starts after it is not judged yet.
pub const JUDGED: Tick = Tick(1_500_000_000);
/// The stretches of the sampled tracks that match.
pub const STRETCHES: [(Tick, Tick); 2] = [(Tick(200_000_000), Tick(350_000_000)), (Tick(900_000_000), Tick(904_000_000))];
/// About how many items of an events track match.
const MATCHES: u64 = 7;

impl SampleStore {
    /// [Self::with_every_kind] and the CAN frames of [Self::with_packets], those first in [Self::more].
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_every_kind_and_packets(seed: u64) -> Result<Self, SampleError> {
        let extras = Extras {
            media_clock: true,
            device_clock: true,
            spectrogram: true,
            kinds: true,
            packets: true,
            ..Extras::default()
        };
        Self::build(seed, extras, None)
    }

    /// What the search found on each track of [Self::run] that counts the host's clock.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn matched(&self) -> Result<Vec<(TrackId, Matches)>, SampleError> {
        let described = self.store.described(self.run)?;
        let mut out = Vec::new();
        for track in self.tracks.iter().chain(&self.more).copied() {
            let def = described.track_by_id(track);
            let clock = def.and_then(|d| described.clocks.get(&d.clock.get()));
            let Some(def) = def.filter(|_| clock.is_some_and(|c| c.key() == HOST)) else {
                continue;
            };
            out.push((track, self.search(track, def)?));
        }
        Ok(out)
    }

    /// What it found on `track`, defined by `def`.
    fn search(&self, track: TrackId, def: &TrackDefOwned) -> Result<Matches, SampleError> {
        let judged = |r: Result<(), JudgeError>| r.expect("a piece in order and under every limit");
        if !matches!(def.kind, TrackKindOwned::Events(_)) {
            let span = |(a, b): (Tick, Tick)| TickSpan::new(a, b).expect("in order");
            let mut b = SpanMatchesBuilder::new();
            judged(b.judge(span((Tick(0), JUDGED)), STRETCHES.map(span)));
            return Ok(b.snapshot().into());
        }
        let reader = self.store.read_run(self.run)?;
        let reads = reader.chain_of(track).event_reads(track)?;
        let end = reads.lower_bound(JUDGED.0)?;
        let step = (end / MATCHES).max(2);
        let matches = (0..end).filter(|o| o % step == 1);
        let mut b = ItemMatchesBuilder::new();
        judged(if def.repeat == TrackRepeat::STATE {
            b.judge_states(0..end, (matches, []), |o| reads.start(o).ok().flatten().map(Tick))
        } else {
            b.judge(0..end, matches)
        });
        Ok(b.snapshot().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every track on the host's clock has a result, those with a stream file of their own too.
    #[test]
    fn every_track_on_the_hosts_clock_is_searched() {
        let sample = SampleStore::with_every_kind_and_packets(17).expect("sample store");
        let found: Vec<TrackId> = sample.matched().expect("the store reads").into_iter().map(|(t, _)| t).collect();
        for track in sample.tracks.iter().chain(&sample.more) {
            assert!(found.contains(track), "{track:?} is not among {found:?}");
        }
    }
}
