//! Bytes of nobody knows whom.

use eventfull_marks_api::{DownOwned, UpOwned, limits};
use shrink_wrap::prelude::*;

use crate::samples;

/// Numbers that only depend on the seed.
fn next(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
    *seed >> 33
}

/// Every message cut short at each byte, and with bytes changed, is read or refused; none panics.
#[test]
fn broken_messages_are_refused_without_a_panic() {
    let up = samples::up().into_iter().map(|m| m.to_ww_bytes_owned().expect("encodes"));
    let down = samples::down().into_iter().map(|m| m.to_ww_bytes_owned().expect("encodes"));
    let mut seed = 1;
    let mut refused = 0_u32;
    for whole in up.chain(down) {
        let mut all: Vec<Vec<u8>> = (0..whole.len()).map(|to| whole[..to].to_vec()).collect();
        all.extend((0..300).map(|_| {
            let mut changed = whole.clone();
            for _ in 0..=next(&mut seed) % 3 {
                let at = usize::try_from(next(&mut seed)).expect("31 bits") % changed.len();
                changed[at] = next(&mut seed).to_le_bytes()[0];
            }
            changed
        }));
        for bytes in all {
            refused += u32::from(UpOwned::read(&bytes).is_err()) + u32::from(DownOwned::read(&bytes).is_err());
        }
    }
    assert!(refused > 1_000, "only {refused} were refused");
}

#[test]
fn a_message_past_its_size_is_not_even_read() {
    let max = usize::try_from(limits::MESSAGE_MAX.get()).expect("fits");
    let bytes = vec![0; max + 1];
    let what = |e: eventfull_marks_api::Bad| e.to_string();
    let due = format!("message: {}, at most {max} are taken", max + 1);
    assert_eq!(UpOwned::read(&bytes).map_err(what), Err(due.clone()));
    assert_eq!(DownOwned::read(&bytes).map_err(what), Err(due));
}
