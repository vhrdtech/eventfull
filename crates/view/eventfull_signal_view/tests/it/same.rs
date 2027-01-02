//! Signals on the view's own clock lay out to the very shapes they had before lanes knew other clocks (TL-394).

use std::fmt::Write as _;
use std::sync::Arc;

use eventfull_signal::SignalRead;
use eventfull_signal_testkit::Random;
use eventfull_signal_view::{ScopeStrip, StripView};

use crate::lane::random;
use crate::model::{axis, clock, lay_out, row, view};

/// FNV-1a over what is written into it.
struct Digest(u64);

impl std::fmt::Write for Digest {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        for b in s.bytes() {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        Ok(())
    }
}

/// The digest of every shape of 120 lanes and 30 strips, taken from the code before a row could have a route.
const BEFORE: u64 = 0xaf3f_1a7a_82f5_e32c;

#[test]
fn shapes_on_the_views_clock_stay_to_the_bit() {
    let mut r = Random::new(396);
    let mut digest = Digest(0xcbf2_9ce4_8422_2325);
    for width in [1, 4, 9] {
        let signals: Vec<_> = (0..4).map(|_| random(&mut r, width, 300)).collect();
        let mut rows: Vec<_> = signals.iter().cloned().map(row).collect();
        let end = signals[0].known_to().0;
        let strips: Vec<Arc<dyn SignalRead>> = signals.into_iter().map(|s| Arc::new(s) as Arc<dyn SignalRead>).collect();
        let mut strip = ScopeStrip::default();
        for i in 0..40 {
            let ticks = [40, 900, 30_000, end, 3 * end][r.below(5)];
            let from = r.below(end as usize) as i64 - ticks / 3;
            let axis = axis(from, ticks, 300.0 + r.below(900) as f64);
            let lane = lay_out(&mut rows, &axis);
            write!(digest, "{:?}{:?}{:?}", lane.pieces(), lane.marks(), lane.texts()).expect("written");
            if i % 4 == 0 {
                let clock = clock();
                let view = StripView { view: view(&axis, &clock), signals: strips.len(), reads_max: 10 };
                strip.lay_out(&view, 0, |i| strips.get(i).cloned());
                write!(digest, "{:?}", strip.runs()).expect("written");
            }
        }
    }
    assert_eq!(digest.0, BEFORE, "{:#x}", digest.0);
}
