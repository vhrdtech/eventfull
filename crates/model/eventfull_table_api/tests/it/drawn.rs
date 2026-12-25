//! Drawn settings against the axis they are used on.

use eventfull_table_api::{Breach, DRAWN_MAX, DrawnBand, DrawnBandsOwned, DrawnPlacesOwned, DrawnRegionsOwned, Region, What};

const NM: &str = "nm";

fn regions(regions: Vec<Region>) -> DrawnRegionsOwned {
    DrawnRegionsOwned { unit: NM.to_owned(), regions }
}

#[test]
fn a_drawing_is_only_right_for_its_unit() {
    let drawn = regions(vec![Region { from: 1.0, to: 2.0 }]);
    assert_eq!(drawn.check(NM), Ok(()));
    assert_eq!(drawn.check("1/cm"), Err(Breach::Unfit(What::Unit)));
    assert_eq!(regions(vec![]).check("1/cm"), Ok(()), "nothing drawn fits every axis");
    assert_eq!(
        DrawnPlacesOwned { unit: NM.to_owned(), places: vec![1.0] }.check("um"),
        Err(Breach::Unfit(What::Unit))
    );
}

#[test]
fn numbers_of_a_drawing_are_right() {
    let mark = Err(Breach::Number(What::Mark));
    assert_eq!(regions(vec![Region { from: 2.0, to: 1.0 }]).check(NM), mark);
    assert_eq!(regions(vec![Region { from: f64::NAN, to: 1.0 }]).check(NM), mark);
    assert_eq!(DrawnPlacesOwned { unit: NM.to_owned(), places: vec![f64::INFINITY] }.check(NM), mark);
    let band = |width, height| {
        DrawnBandsOwned {
            unit: NM.to_owned(),
            bands: vec![DrawnBand { place: 1.0, width, height }],
        }
        .check(NM)
    };
    assert_eq!(band(1.0, None), Ok(()));
    assert_eq!(band(0.0, None), Err(Breach::Number(What::Band)));
    assert_eq!(band(1.0, Some(f64::NAN)), Err(Breach::Number(What::Band)));
    let (has, max) = (DRAWN_MAX as u64 + 1, DRAWN_MAX as u64);
    let many = regions(vec![Region { from: 1.0, to: 2.0 }; DRAWN_MAX + 1]);
    assert_eq!(many.check(NM), Err(Breach::TooMany { what: What::Mark, has, max }));
}

#[test]
fn a_region_holds_both_its_ends() {
    let drawn = regions(vec![Region { from: 1.0, to: 2.0 }, Region { from: 5.0, to: 5.0 }]);
    let held: Vec<bool> = [0.9, 1.0, 2.0, 2.1, 5.0, f64::NAN].into_iter().map(|place| drawn.hold(place)).collect();
    assert_eq!(held, [false, true, true, false, true, false]);
}
