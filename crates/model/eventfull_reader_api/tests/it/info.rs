//! What a module says of its readers, checked.

use eventfull_module_api::Shape;
use eventfull_reader_api::{EXTENSIONS_MAX, HEAD_BYTES_MAX, ReaderInfoOwned, Readers, ReadersOwned, SIGNATURE_BYTES_MAX, SignatureOwned};
use eventfull_table_api::{ENTRIES_MAX, EntriesError, EntryPart};
use futures_lite::future::block_on;
use shrink_wrap::prelude::*;
use wire_weaver::CallContext;

use crate::module::{Module, info};

fn bytes(readers: Vec<ReaderInfoOwned>) -> Vec<u8> {
    ReadersOwned { readers }.to_ww_bytes_owned().expect("encodes")
}

fn refused(change: impl FnOnce(&mut ReaderInfoOwned)) -> EntriesError {
    let mut changed = ReaderInfoOwned { id: "second".to_owned(), ..info() };
    change(&mut changed);
    Readers::read(&bytes(vec![info(), changed])).expect_err("refused")
}

#[test]
fn a_shape_gives_its_readers() {
    let shape = block_on(eventfull_module_api::Module::shape(&Module::default(), &CallContext::local())).expect("a shape");
    let bytes = shape.to_ww_bytes_owned().expect("encodes");
    let readers = Readers::of(&Shape::read(&bytes).expect("a shape an app accepts")).expect("readers an app accepts");
    let reader = readers.readers.iter().next().expect("one").expect("decodes");
    assert_eq!(reader.id, "made");
    assert!(reader.knows(b"MADE and more"));
    assert!(!reader.knows(b"MAD"));
    assert!(!reader.knows(b" MADE"));
}

#[test]
fn every_part_is_checked() {
    let part = |part| EntriesError::Entry { at: 1, part };
    assert_eq!(refused(|r| r.id = "made".to_owned()), EntriesError::Twice { at: 1 });
    assert_eq!(refused(|r| r.id = "2nd".to_owned()), part(EntryPart::Id));
    assert_eq!(refused(|r| r.about.clear()), part(EntryPart::About));
    for wrong in [".made", "Made", "a..b", "", "../made", &"x".repeat(33)] {
        assert_eq!(refused(|r| r.extensions = vec![wrong.to_owned()]), part(EntryPart::Extensions), "{wrong}");
    }
    assert_eq!(refused(|r| r.extensions = vec!["a".to_owned(); EXTENSIONS_MAX + 1]), part(EntryPart::Extensions));
    let signature = |at, len| vec![SignatureOwned { at, bytes: vec![1; len] }];
    assert_eq!(refused(|r| r.signatures = signature(0, 0)), part(EntryPart::Signatures));
    assert_eq!(refused(|r| r.signatures = signature(0, SIGNATURE_BYTES_MAX + 1)), part(EntryPart::Signatures));
    let last = u32::try_from(HEAD_BYTES_MAX).expect("small");
    assert_eq!(refused(|r| r.signatures = signature(last, 1)), part(EntryPart::Signatures));
}

#[test]
fn a_reader_needs_no_extension_and_no_signature() {
    let plain = ReaderInfoOwned {
        extensions: vec!["tar.gz".to_owned()],
        signatures: Vec::new(),
        ..info()
    };
    assert!(Readers::read(&bytes(vec![plain])).is_ok());
    let none = ReaderInfoOwned { extensions: Vec::new(), ..info() };
    assert!(Readers::read(&bytes(vec![none])).is_ok());
}

#[test]
fn the_number_of_readers_is_bounded() {
    let many = (0..=ENTRIES_MAX).map(|n| ReaderInfoOwned { id: format!("r{n}"), ..info() }).collect();
    assert_eq!(Readers::read(&bytes(many)), Err(EntriesError::Number { len: ENTRIES_MAX + 1 }));
}

#[test]
fn broken_bytes_never_panic() {
    let good = bytes(vec![info()]);
    for len in 0..good.len() {
        assert!(Readers::read(&good[..len]).is_err(), "cut at {len}");
    }
    for at in 0..good.len() * 8 {
        let mut flipped = good.clone();
        flipped[at / 8] ^= 1 << (at % 8);
        if let Ok(readers) = Readers::read(&flipped) {
            assert!(readers.readers.iter().all(|reader| reader.is_ok()), "what was read decodes");
        }
    }
}
