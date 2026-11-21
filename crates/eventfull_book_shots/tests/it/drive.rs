use eventfull_book_shots::drive::{frame_labels, mode_labels};

use crate::tapes;

#[test]
fn eventfull_reads_the_drive_hour() {
    let hour = &tapes().hour;
    let mode = hour.reader.event_reads(hour.mode).expect("mode reads");
    assert_eq!(mode.extent().map(|(a, _)| a), Some(0), "the mode is put from boot");
    let can0 = hour.reader.event_reads(hour.can0).expect("can0 reads");
    assert_eq!(can0.len(), 3_600_000, "a frame a ms for an hour");
}

#[test]
fn labels_name_frames_and_modes() {
    assert_eq!(frame_labels(&[0x81, 0, 0, 0, 0x10, 0x23]), ["081 emergency", "081"]);
    assert_eq!(frame_labels(&[1, 2]), Vec::<String>::new());
    assert_eq!(mode_labels(b"run, 31 A limit"), ["run, 31 A limit", "run"]);
    assert_eq!(mode_labels(b"fault"), ["fault"]);
}
