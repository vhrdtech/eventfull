//! A device clock that drifts 50 ppm and restarts, lined up with the host clock by its maps.

use eventfull_time::{At, ClockKey, ClockMap, MapPath, MapSegment, Ratio64, Refit, Rounding, Tick, TickSpan};

const HOST: ClockKey = ClockKey(1);
/// The device's first boot and the boot after its restart: a restart is a new clock.
const BOOT1: ClockKey = ClockKey(0x10);
const BOOT2: ClockKey = ClockKey(0x11);

/// A 1 MHz device crystal 50 ppm fast against the 1 ns host clock: 1000.05 ns per device tick.
fn drift() -> Ratio64 {
    Ratio64::new(20_001, 20).expect("non-zero")
}

/// Device ticks of the first boot: 30 s of device time.
const BOOT1_TICKS: i64 = 30_000_000;
/// Host ticks of the first boot's tick 0 and of the second's.
const BOOT1_AT: i64 = 1_000_000_000;
const BOOT2_AT: i64 = 31_700_000_000;

fn maps(error: u64) -> (ClockMap, ClockMap) {
    let one = MapSegment::new(Tick(0), Some(Tick(BOOT1_TICKS)), Tick(BOOT1_AT), drift(), error).expect("non-empty");
    let two = MapSegment::new(Tick(0), None, Tick(BOOT2_AT), drift(), error).expect("non-empty");
    (
        ClockMap::new(BOOT1, HOST, vec![one]).expect("valid"),
        ClockMap::new(BOOT2, HOST, vec![two]).expect("valid"),
    )
}

/// The host tick of device tick `d` of a boot starting at host `at`, exactly, as a fraction over 20.
fn truth_x20(at: i64, d: i64) -> i128 {
    i128::from(at) * 20 + i128::from(d) * 20_001
}

#[test]
fn a_drifting_device_with_a_restart_lines_up_within_one_tick_of_the_map() {
    let (one, two) = maps(0);
    for (map, at, ticks) in [(&one, BOOT1_AT, BOOT1_TICKS), (&two, BOOT2_AT, 60_000_000)] {
        for d in (0..ticks).step_by(999_983).chain([ticks - 1]) {
            let host = map.convert(At::new(map.from(), Tick(d)), Rounding::NearestEven).expect("mapped");
            assert_eq!(host.at.clock, HOST);
            let off = (i128::from(host.at.tick.0) * 20 - truth_x20(at, d)).abs();
            assert!(off <= 20, "device tick {d}: host {:?}, {off}/20 ns off", host.at.tick);
            assert_eq!(host.error, 0);
        }
    }
    // the device tick after the first boot's last is unmapped on that clock, and the second boot starts later
    assert!(one.convert(At::new(BOOT1, Tick(BOOT1_TICKS)), Rounding::Floor).is_err());
    let last = one.convert(At::new(BOOT1, Tick(BOOT1_TICKS - 1)), Rounding::Ceil).expect("mapped");
    let first = two.convert(At::new(BOOT2, Tick(0)), Rounding::Floor).expect("mapped");
    assert!(last.at.tick < first.at.tick, "the restart keeps the order of the two boots");
}

#[test]
fn a_fitted_map_lines_up_within_its_error_bound() {
    // the crystal is really 50.000001 ppm fast: the fit is off by 1e-6 ns per tick, 30 ns over the first boot
    let truth = |d: i64| (i128::from(BOOT1_AT) * 1_000_000 + i128::from(d) * 1_000_050_001, 1_000_000_i128);
    let (one, _) = maps(30);
    for d in (0..BOOT1_TICKS).step_by(1_234_567).chain([BOOT1_TICKS - 1]) {
        let host = one.convert(At::new(BOOT1, Tick(d)), Rounding::NearestEven).expect("mapped");
        let (n, den) = truth(d);
        let off = (i128::from(host.at.tick.0) * den - n).abs();
        assert!(
            off <= (i128::from(host.error) + 1) * den,
            "device tick {d}: {off}/{den} ns off, bound {}",
            host.error
        );
    }
}

#[test]
fn a_host_range_finds_the_device_ticks_of_each_boot() {
    let (one, two) = maps(0);
    // 31 s to 32 s on the host: the end of the first boot, the gap, the start of the second
    let q = TickSpan::new(Tick(31_000_000_000), Tick(32_000_000_000)).expect("ordered");
    let back1 = one.inverse().expect("two-way").image(q);
    let back2 = two.inverse().expect("two-way").image(q);
    let h1 = back1.hull.expect("the first boot reaches into it");
    let h2 = back2.hull.expect("the second boot starts in it");
    assert_eq!(h1.end(), Tick(BOOT1_TICKS));
    assert_eq!(h2.start(), Tick(0));
    // the hull rounds outward: its ends lie within one device tick (1000.05 ns) of the query
    let device_tick = 1_001;
    for (map, hull) in [(&one, h1), (&two, h2)] {
        for d in [hull.start().0, hull.end().0 - 1] {
            let host = map.convert(At::new(map.from(), Tick(d)), Rounding::Floor).expect("mapped").at.tick;
            assert!(host.0 >= q.start().0 - device_tick, "device tick {d} at host {host:?}");
            assert!(host.0 < q.end().0 + device_tick, "device tick {d} at host {host:?}");
        }
    }
    assert!(!back1.unmapped.is_empty(), "host ticks after the first boot are not on its clock");
}

#[test]
fn the_second_boot_reaches_the_first_through_the_host_only_where_both_run() {
    let (one, two) = maps(0);
    let path = MapPath::compose(&two, &[one.inverse().expect("two-way")], Refit::Within(1)).expect("composes");
    assert_eq!(path.clocks(), &[BOOT2, HOST, BOOT1]);
    // the boots never ran at once: nothing of the second boot is on the first one's clock
    assert_eq!(path.map().segments(), &[], "no overlap");
}
