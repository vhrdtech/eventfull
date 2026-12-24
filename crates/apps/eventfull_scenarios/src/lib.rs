//! eventfull's scenarios: each a story told in timed steps, registered with `eventfull_scenario`.
//!
//! - `project-layers`: a rerun put over part of a run as a result layer, undone, redone, and read
//!   back by a second open of the file.
//! - `crash-recovery`: a project file cut at seeded random bytes, as a crash leaves it, and each
//!   cut opened: what comes back.
//! - `review-comments`: two people review a CAN and video recording: hundreds of threads, edits, undo, a rerun
//!   under them, a reload from disk, export and CSV import.
//!
//! Linking this crate registers them; `eventfull_scenario::entries` lists them.

mod crash_recovery;
mod project_layers;
mod review_comments;

/// The value at quantile `q` (0 to 1) of `sorted`, nearest rank; None when it is empty.
fn quantile(sorted: &[f64], q: f64) -> Option<f64> {
    let last = sorted.len().checked_sub(1)?;
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a rank within the slice")]
    let at = ((last as f64) * q.clamp(0.0, 1.0)).round() as usize;
    sorted.get(at).copied()
}

#[cfg(test)]
mod tests {
    #[test]
    fn quantiles_take_the_nearest_rank() {
        let v = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert_eq!(super::quantile(&v, 0.0), Some(1.0));
        assert_eq!(super::quantile(&v, 0.5), Some(3.0));
        assert_eq!(super::quantile(&v, 1.0), Some(5.0));
        assert_eq!(super::quantile(&[], 0.5), None);
    }
}
