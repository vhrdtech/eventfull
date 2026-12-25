//! Finding bands, against scipy and with a shoulder.

use eventfull_curve::{BANDS_MAX, Curve, FindSettings, find_bands};

use crate::made::{even, lorentz, near, normal, two_bands};
use crate::reference::PEAKS;

#[test]
fn tops_agree_with_scipy() {
    let (x, y, _) = two_bands();
    let settings = FindSettings::new(11).unwrap().prominence(20.0).unwrap();
    let found = find_bands(&Curve::new(&x, &y).unwrap(), &settings).unwrap();
    assert_eq!(found.bands.len(), 2);
    for (band, reference) in found.bands.iter().zip(PEAKS.as_chunks::<3>().0) {
        near(band.centre, reference[0], 1e-12);
        near(band.height, reference[1], 1e-9);
        near(band.width, reference[2], 1e-9);
    }
}

#[test]
fn a_shoulder_is_found_only_when_asked_for() {
    let x = even(0.0, 1.0, 400);
    let y: Vec<f64> = x
        .iter()
        .zip(normal(400, 2))
        .map(|(x, n)| lorentz(*x, 100.0, 200.0, 30.0) + lorentz(*x, 45.0, 172.0, 24.0) + 0.2 * n)
        .collect();
    let curve = Curve::new(&x, &y).unwrap();
    let settings = FindSettings::new(15).unwrap().prominence(5.0).unwrap();
    assert_eq!(find_bands(&curve, &settings).unwrap().bands.len(), 1);
    let found = find_bands(&curve, &settings.shoulders(true)).unwrap();
    let shoulders: Vec<_> = found.bands.iter().filter(|band| band.shoulder).collect();
    assert_eq!(shoulders.len(), 1, "{found:?}");
    near(shoulders[0].centre, 172.0, 5.0);
    assert!(shoulders[0].height > 10.0 && shoulders[0].height < 90.0, "{found:?}");
}

#[test]
fn noise_has_no_bands_and_the_least_prominent_are_left_out() {
    let x = even(0.0, 1.0, 2000);
    let y = normal(2000, 4);
    assert_eq!(
        find_bands(&Curve::new(&x, &y).unwrap(), &FindSettings::new(9).unwrap().threshold(8.0).unwrap())
            .unwrap()
            .bands,
        []
    );

    let y: Vec<f64> = x
        .iter()
        .zip(y)
        .map(|(x, n)| 0.1 * n + (1..=5).map(|i| lorentz(*x, 10.0 * f64::from(i), 300.0 * f64::from(i), 20.0)).sum::<f64>())
        .collect();
    let settings = FindSettings::new(9).unwrap().prominence(2.0).unwrap();
    let found = find_bands(&Curve::new(&x, &y).unwrap(), &settings.bands_max(2).unwrap()).unwrap();
    assert_eq!(found.bands.iter().map(|band| libm::round(band.centre / 300.0)).collect::<Vec<_>>(), [4.0, 5.0]);
    assert_eq!(found.left_out, 3);
    let wide = settings.widths(100.0, 200.0).unwrap();
    assert_eq!(find_bands(&Curve::new(&x, &y).unwrap(), &wide).unwrap().bands, []);
}

#[test]
fn settings_out_of_range_are_refused() {
    assert!(FindSettings::new(3).is_err());
    assert!(FindSettings::new(9).unwrap().widths(5.0, 5.0).is_err());
    assert!(FindSettings::new(9).unwrap().bands_max(BANDS_MAX + 1).is_err());
    assert!(find_bands(&Curve::new(&[1.0], &[1.0]).unwrap(), &FindSettings::new(9).unwrap()).is_err());
}
