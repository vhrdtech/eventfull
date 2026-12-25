//! Tests of the book shots: the drive's tapes read, the shots rendered alike twice and as committed.

mod drive;
mod shots;

use std::sync::{Arc, OnceLock};

use eventfull_book_shots::drive::Tapes;

/// The recordings, made once for every test of the binary.
fn tapes() -> &'static Arc<Tapes> {
    static TAPES: OnceLock<Arc<Tapes>> = OnceLock::new();
    TAPES.get_or_init(|| Arc::new(Tapes::record().expect("the recordings")))
}
