//! Messages as bytes: limits on every length and count, and values written and read back.

use eventfull_pulse::message::{ENTRIES_MAX, SILENCE_DB, VOLUME_NORM, gain_db, list};
use eventfull_pulse::tag::{CHANNELS_MAX, PROPERTIES_MAX, RATE_MAX, Reader, Spec, Writer};
use eventfull_pulse::{DATA_BYTES_MAX, Error, HEADER_BYTES, Header, MESSAGE_BYTES_MAX};
use exact_units::{Micros, Secs};

fn header(words: [u32; 5]) -> Result<Header, Error> {
    let mut bytes = [0; HEADER_BYTES];
    for (to, word) in bytes.chunks_mut(4).zip(words) {
        to.copy_from_slice(&word.to_be_bytes());
    }
    Header::read(&bytes)
}

#[test]
fn a_header_is_held_to_the_limits() {
    let control = u32::MAX;
    let most = u32::try_from(MESSAGE_BYTES_MAX).expect("fits");
    let most_data = u32::try_from(DATA_BYTES_MAX).expect("fits");
    assert_eq!(
        header([most, control, 0, 0, 0]).expect("the longest"),
        Header { length: MESSAGE_BYTES_MAX, channel: None }
    );
    assert_eq!(
        header([most_data, 3, 0, 0, 0]).expect("the longest"),
        Header { length: DATA_BYTES_MAX, channel: Some(3) }
    );
    for hostile in [
        [most + 1, control, 0, 0, 0],
        [u32::MAX, control, 0, 0, 0],
        [most_data + 1, 3, 0, 0, 0],
    ] {
        assert!(matches!(header(hostile), Err(Error::Malformed { .. })), "{hostile:?}");
    }
    for shared_memory in [0x8000_0000, 0x4000_0000, 0x2000_0000] {
        assert!(
            matches!(header([4, control, 0, 0, shared_memory]), Err(Error::Malformed { .. })),
            "{shared_memory:#x}"
        );
    }
}

#[test]
fn values_read_back_as_written() {
    let spec = Spec { format: 5, channels: 2, rate: 48_000 };
    let mut to = Writer::default();
    to.u32(7)
        .index(None)
        .u8(3)
        .s64(-5)
        .usec(Micros::new(9))
        .time(Secs::new(1), Micros::new(2))
        .bool(true)
        .bool(false);
    to.string(Some("a source")).string(None).arbitrary(&[1, 2]).spec(spec).map(&[1, 2]);
    to.volumes(&[4, 5]).volume(6).properties([("key", "value")]).plain_format();
    let bytes = to.into_bytes();
    let mut from = Reader::new(&bytes);
    let ok = "as written";
    assert_eq!((from.u32().expect(ok), from.index().expect(ok), from.u8().expect(ok)), (7, None, 3));
    assert_eq!(
        (from.s64().expect(ok), from.usec().expect(ok), from.time().expect(ok)),
        (-5, Micros::new(9), (Secs::new(1), Micros::new(2)))
    );
    assert_eq!((from.bool().expect(ok), from.bool().expect(ok)), (true, false));
    assert_eq!((from.string().expect(ok).as_deref(), from.string().expect(ok)), (Some("a source"), None));
    assert_eq!(
        (from.arbitrary().expect(ok), from.spec().expect(ok), from.map().expect(ok)),
        (&[1, 2][..], spec, vec![1, 2])
    );
    assert_eq!((from.volumes().expect(ok), from.volume().expect(ok)), (vec![4, 5], 6));
    assert_eq!(from.properties().expect(ok).get("key"), Some("value"));
    from.format().expect(ok);
    assert!(from.is_empty());
}

#[test]
fn hostile_lengths_and_counts_are_refused() {
    let refused = |bytes: &[u8], read: fn(&mut Reader<'_>) -> bool| assert!(read(&mut Reader::new(bytes)), "{bytes:?}");
    // Four gigabytes announced, two bytes there.
    refused(&[b'x', 255, 255, 255, 255, 1, 2], |from| from.arbitrary().is_err());
    refused(&[b'm', CHANNELS_MAX + 1], |from| from.map().is_err());
    refused(&[b'v', 255], |from| from.volumes().is_err());
    refused(&[b'v', 2, 0, 0, 0, 1], |from| from.volumes().is_err());
    refused(b"tno end", |from| from.string().is_err());
    refused(&[], |from| from.u32().is_err());
    for spec in [(0, 48_000), (CHANNELS_MAX + 1, 48_000), (2, 0), (2, RATE_MAX + 1)] {
        let mut to = Writer::default();
        to.spec(Spec { format: 5, channels: spec.0, rate: spec.1 });
        assert!(Reader::new(&to.into_bytes()).spec().is_err(), "{spec:?}");
    }
    let mut to = Writer::default();
    to.properties((0..=PROPERTIES_MAX).map(|_| ("k", "v")));
    assert!(Reader::new(&to.into_bytes()).properties().is_err());
}

#[test]
fn a_list_longer_than_any_is_refused() {
    let mut to = Writer::default();
    for _ in 0..ENTRIES_MAX {
        to.u8(1);
    }
    let whole = to.clone().into_bytes();
    assert_eq!(list(&mut Reader::new(&whole), |from| from.u8()).expect("the longest").len(), ENTRIES_MAX);
    to.u8(1);
    let long = to.into_bytes();
    assert!(list(&mut Reader::new(&long), |from| from.u8()).is_err());
}

#[test]
fn a_volume_is_a_gain_on_the_servers_cubic_scale() {
    assert!(gain_db(VOLUME_NORM).abs() < 1e-6);
    assert!((gain_db(VOLUME_NORM / 2) + 18.06).abs() < 0.01);
    assert!((gain_db(0) - SILENCE_DB).abs() < 1e-6);
    assert!(gain_db(u32::MAX).is_finite());
}
