//! The settings' refusals and the window's ticks on clocks of other rates.

use eventfull_rate::{FilterError, FilterOwned, SettingsError, SettingsOwned, Windows};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Nanos, Ratio64};

fn on(ticks_per_second: u64, window: u64, step: u64) -> Result<Windows, SettingsError> {
    Windows::new(Nanos::new(window), Nanos::new(step), Ratio64::int(ticks_per_second).expect("positive"))
}

fn filter(field: &str, above: Option<f64>, below: Option<f64>) -> FilterOwned {
    FilterOwned { field: field.into(), above, below }
}

#[test]
fn the_window_and_step_are_whole_ticks_of_the_clock() {
    let w = on(48_000, 1_000_000_000, 250_000_000).expect("a second in steps of a quarter");
    assert_eq!((w.window(), w.step()), (48_000, 12_000));
    assert_eq!(on(48_000, 1_000, 1_000), Err(SettingsError::Ticks), "a microsecond is no whole tick at 48 kHz");
    assert_eq!(on(1_000_000_000, 0, 1), Err(SettingsError::Zero));
    assert_eq!(on(1_000_000_000, 1 << 17, 1), Err(SettingsError::Buckets), "2^17 buckets of 1 ns");
    assert!(on(1_000_000_000, 1 << 17, 1 << 10).is_ok(), "2^7 buckets of 1024 ns");
}

#[test]
fn settings_out_of_range_are_refused() {
    let every = SettingsOwned::every(Nanos::new(10), Nanos::new(10));
    assert_eq!(every.check(), Ok(()));
    let zero = SettingsOwned { step: Nanos::new(0), ..every.clone() };
    assert_eq!(zero.check(), Err(SettingsError::Zero));
    let empty = SettingsOwned { span: TickSpan::new(Tick(5), Tick(5)), ..every.clone() };
    assert_eq!(empty.check(), Err(SettingsError::Span));
    for (f, e) in [
        (filter("peak", None, None), SettingsError::Filter(FilterError::Bounds)),
        (filter("peak", Some(0.5), Some(0.5)), SettingsError::Filter(FilterError::Bounds)),
        (filter("peak", Some(f64::NAN), None), SettingsError::Filter(FilterError::Bounds)),
        (filter("", Some(0.5), None), SettingsError::Filter(FilterError::Path)),
        (filter("a..b", Some(0.5), None), SettingsError::Filter(FilterError::Path)),
    ] {
        let s = SettingsOwned { filter: Some(f.clone()), ..every.clone() };
        assert_eq!(s.check(), Err(e), "{f:?}");
    }
}

#[test]
fn a_filter_passes_strictly_inside_its_bounds() {
    let f = filter("peak", Some(0.1), Some(0.5));
    assert_eq!([0.1, 0.2, 0.5].map(|v| f.passes(v)), [false, true, false]);
    assert_eq!(filter("a.b", None, Some(1.0)).path().collect::<Vec<_>>(), ["a", "b"]);
}
