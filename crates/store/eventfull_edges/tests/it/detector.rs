//! The detector's arithmetic: where a crossing lies, what counts as one, and what breaks the signal off.

use eventfull_edges::{Crossing, Detector, Direction};

fn found(mut detector: Detector, values: &[f32]) -> Vec<(u64, f64, bool)> {
    detector.push(values.iter().copied());
    detector.found().map(|Crossing { sample, part, rising }| (sample, part, rising)).collect()
}

#[test]
fn a_crossing_lies_on_the_line_between_two_samples() {
    let values = [0.0, 1.0, 1.0, -3.0];
    assert_eq!(
        found(Detector::at_level(0.25, 0.0, Direction::Both), &values),
        [(0, 0.25, true), (2, 0.1875, false)]
    );
    assert_eq!(found(Detector::at_level(0.25, 0.0, Direction::Rising), &values), [(0, 0.25, true)]);
    assert_eq!(found(Detector::at_level(0.25, 0.0, Direction::Falling), &values), [(2, 0.1875, false)]);
}

#[test]
fn a_value_at_the_level_is_over_it() {
    let level = Detector::at_level(0.5, 0.0, Direction::Both);
    assert_eq!(found(level.clone(), &[0.0, 0.5, 0.5, 0.0]), [(0, 1.0, true), (2, 0.0, false)]);
    assert_eq!(found(level, &[0.5, 0.5, 0.5]), []);
}

#[test]
fn noise_on_a_slope_makes_one_edge_at_its_last_crossing() {
    // over the level, back under it, over it for good
    let values = [-1.0, -0.1, 0.1, -0.1, 0.1, 1.0];
    let edges = found(Detector::at_level(0.0, 0.5, Direction::Both), &values);
    assert_eq!(edges.len(), 1, "{edges:?}");
    assert_eq!((edges[0].0, edges[0].2), (3, true));
    assert!((edges[0].1 - 0.5).abs() < 1e-6);
    assert_eq!(found(Detector::at_level(0.0, 0.0, Direction::Both), &values).len(), 3, "each without a band");
    // a swing that never leaves the band is none
    assert_eq!(found(Detector::at_level(0.0, 0.5, Direction::Both), &[-1.0, 0.4, -1.0]), []);
}

#[test]
fn no_edge_is_guessed_across_a_break() {
    let level = Detector::at_level(0.0, 0.0, Direction::Both);
    assert_eq!(found(level.clone(), &[-1.0, f32::NAN, 1.0, -1.0]), [(2, 0.5, false)]);
    let mut detector = level;
    detector.push([-1.0].into_iter());
    detector.restart(10);
    detector.push([1.0, -1.0].into_iter());
    assert_eq!(detector.found().map(|c| c.sample).collect::<Vec<_>>(), [10]);
}

#[test]
fn a_bit_changes_at_the_sample_that_differs() {
    let bits = [1.0, 1.0, 0.0, 0.0, 1.0];
    assert_eq!(found(Detector::of_bits(Direction::Both), &bits), [(2, 0.0, false), (4, 0.0, true)]);
    assert_eq!(found(Detector::of_bits(Direction::Rising), &bits), [(4, 0.0, true)]);
}
