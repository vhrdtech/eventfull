//! Sample and frame positions at 48 kHz and 60000/1001 fps are exact, on their own clocks and on a 1 ns clock.

use eventfull_time::{
    At, Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Period, Rate, Refit, Rounding, SampleRate, SeriesTiming, Tick,
};
use exact_units::units::Second;
use exact_units::{Exact, Index, Magnitude};

const HOST: ClockKey = ClockKey(1);
const MEDIA: ClockKey = ClockKey(2);
const WALL: ClockKey = ClockKey(3);

fn clock(key: ClockKey, num: u64, den: u64) -> Clock {
    Clock::with_tick_resolution(key, ClockOrigin::Free, Rate::new(Magnitude::ratio(num, den)), "c".to_owned()).expect("valid clock")
}

#[test]
fn every_48_khz_sample_on_a_ns_clock_is_where_integer_maths_puts_it() {
    let host = clock(HOST, 1_000_000_000, 1);
    let period = Period::of_rate(&host, SampleRate::new(Magnitude::ratio(48_000, 1))).expect("fits");
    let s = SeriesTiming { start: Tick(-7), period };
    for i in 0..200_000_u64 {
        let ns = i128::from(i) * 1_000_000_000;
        let exact = (ns % 48_000 == 0).then(|| Tick(i64::try_from(ns / 48_000).expect("fits") - 7));
        assert_eq!(s.tick_of(Index::new(i)), exact, "sample {i}");
        let floor = Tick(i64::try_from(ns / 48_000).expect("fits") - 7);
        assert_eq!(s.tick_of_rounded(Index::new(i), Rounding::Floor), Some(floor));
        assert_eq!(s.index_at(floor, Rounding::Ceil).map(Index::get), Some(i), "round trip of sample {i}");
    }
    // one hour of samples ends on a whole second
    let hour = s.tick_of(Index::new(48_000 * 3_600)).expect("whole");
    assert_eq!(host.seconds(eventfull_time::Ticks(hour.0 + 7)), Some(Exact::<Second>::int(3_600)));
}

#[test]
fn frames_at_60000_1001_fps_are_exact_on_their_time_base_and_through_maps() {
    let media = clock(MEDIA, 60_000, 1);
    let fps = SampleRate::new(Magnitude::ratio(60_000, 1001));
    let on_media = Period::of_rate(&media, fps).expect("fits");
    assert_eq!(on_media.ticks_per_sample().parts(), (1001, 1));
    // the media time base on the host clock, its tick 0 at host tick 5000; host to wall by an offset
    let to_host = ClockMap::new(
        MEDIA,
        HOST,
        vec![
            MapSegment::new(Tick(0), None, Tick(5_000), eventfull_time::Ratio64::new(50_000, 3).expect("non-zero"), 0).expect("non-empty"),
        ],
    )
    .expect("valid");
    let to_wall = ClockMap::offset(HOST, WALL, Tick(0), Tick(1_700_000_000_000_000_000));
    let m = to_host.then(&to_wall, Refit::Refuse).expect("composes");
    let frames = SeriesTiming { start: Tick(0), period: on_media };
    for i in 0..100_000_u64 {
        let t = frames.tick_of(Index::new(i)).expect("whole ticks on the media clock");
        assert_eq!(t, Tick(i64::try_from(i * 1001).expect("fits")));
        let ns = i128::from(i) * 1001 * 1_000_000_000;
        let wall = m.convert(At::new(MEDIA, t), Rounding::Floor).expect("mapped");
        let expect = 1_700_000_000_000_000_000 + 5_000 + i64::try_from(ns.div_euclid(60_000)).expect("fits");
        assert_eq!((wall.at.tick, wall.error), (Tick(expect), 0), "frame {i}");
        if ns % 60_000 == 0 {
            assert_eq!(
                m.segments().first().and_then(|s| s.map_exact(t)),
                Some(Tick(expect)),
                "frame {i} lands on a whole ns"
            );
        }
    }
    assert_eq!(media.seconds(eventfull_time::Ticks(1001 * 60)), Some(Exact::<Second>::new(1001, 1000)));
}
