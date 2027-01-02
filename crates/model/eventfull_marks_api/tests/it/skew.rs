//! Two releases of one wire line: this one passes over what a later one adds.

use eventfull_marks_api::{UpBodyOwned, UpOwned};
use shrink_wrap::prelude::*;

/// What a later release may send: a field more at the end, and a kind of message more.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
struct LaterUp {
    number: u64,
    taken: u64,
    body: LaterBody,
    #[default = 0]
    more: u32,
}

#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq), ww_repr = unib32)]
enum LaterBody {
    Taken,
    Hello,
    Want,
    Question,
    Stop,
    Call,
    Later(u64),
}

#[test]
fn what_a_later_release_adds_is_passed_over() {
    let later = |body| LaterUp { number: 4, taken: 3, body, more: 77 }.to_ww_bytes_owned().expect("encodes");
    let taken = UpOwned::read(&later(LaterBody::Taken)).expect("reads");
    assert_eq!(taken, UpOwned { number: 4, taken: 3, body: UpBodyOwned::Taken });
    let unknown = UpOwned::read(&later(LaterBody::Later(1))).expect("reads");
    assert!(matches!(unknown.body, UpBodyOwned::Unknown(_)), "{unknown:?}");
    assert_eq!((unknown.number, unknown.taken), (4, 3));
}
