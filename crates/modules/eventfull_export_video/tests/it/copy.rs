//! The copy to send.

use std::io::Cursor;

use eventfull_export_video::{Movie, Sounds, copy_with_mix};

use crate::scene::{at, film};

#[test]
fn a_copy_has_the_same_pictures_and_starts_with_its_index() {
    let (_, bytes) = film(3, Sounds::Both);
    let mut copy = Cursor::new(Vec::new());
    let size = copy_with_mix(&mut Cursor::new(&bytes), &mut copy).expect("copied");
    let copy = copy.into_inner();
    assert_eq!(size, copy.len() as u64);
    assert!(copy.len() < bytes.len(), "two sound tracks are gone");
    let place = |name: &[u8]| copy.windows(4).position(|part| part == name);
    assert!(place(b"moov") < place(b"mdat"), "a player can start before it has the whole copy");
    let mut before = Movie::open(Cursor::new(bytes)).expect("opens");
    let mut after = Movie::open(Cursor::new(copy)).expect("opens");
    for number in [0, 45, 89] {
        assert_eq!(before.frame(at(number)).expect("read"), after.frame(at(number)).expect("read"), "frame {number}");
    }
}
