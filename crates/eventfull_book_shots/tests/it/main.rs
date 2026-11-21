//! Tests of the book shots: the drive's tapes read, the shots rendered alike twice and as committed.

mod drive;
mod shots;

use std::sync::{Arc, OnceLock};

use eventfull_book_shots::drive::Hour;

/// The drive's hour, recorded once for every test of the binary.
fn hour() -> &'static Arc<Hour> {
    static HOUR: OnceLock<Arc<Hour>> = OnceLock::new();
    HOUR.get_or_init(|| Arc::new(Hour::record().expect("the drive's hour")))
}
