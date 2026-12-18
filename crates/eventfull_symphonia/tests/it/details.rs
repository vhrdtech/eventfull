//! What a sound file says of itself beyond its sound: container, codec, bits a sample and tags.

use eventfull_symphonia::SoundFile;

use crate::clip::{Pcm, flac, flac_tagged, info_list, pattern, wav, wav_tagged};

#[test]
fn a_tagged_24_bit_wav_tells_its_container_codec_bits_and_tags() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let tags = [("INAM", "Bench run 3"), ("ICRD", "2026-12-18"), ("ISFT", "Recorder 2.1")];
    let path = wav_tagged(dir.path(), "a.wav", (Pcm::I24, 48_000, 2), &pattern(2_000, 24), &tags);
    let file = SoundFile::open_path(&path).expect("open the WAV");
    let d = file.details();
    assert_eq!(d.container, "wave");
    assert_eq!(d.codec, "pcm_s24le");
    assert_eq!(d.bits, Some(24));
    let tag = |name: &str| d.tags.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    assert_eq!(tag("title"), Some("Bench run 3"), "{:?}", d.tags);
    assert_eq!(tag("date"), Some("2026-12-18"), "{:?}", d.tags);
    assert_eq!(tag("encoder"), Some("Recorder 2.1"), "{:?}", d.tags);
}

#[test]
fn a_tagged_flac_tells_its_vorbis_comments() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let comments = ["TITLE=Motor hum", "DATE=2026", "DEVICE=mic 2"];
    let path = flac_tagged(dir.path(), "a.flac", (16, 44_100, 1), &pattern(5_000, 16), &comments);
    let file = SoundFile::open_path(&path).expect("open the FLAC");
    let d = file.details();
    assert_eq!(d.container, "flac");
    assert_eq!(d.codec, "flac");
    assert_eq!(d.bits, Some(16));
    let tag = |name: &str| d.tags.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    assert_eq!(tag("title"), Some("Motor hum"), "{:?}", d.tags);
    assert_eq!(tag("date"), Some("2026"), "{:?}", d.tags);
    assert_eq!(tag("DEVICE"), Some("mic 2"), "a tag symphonia knows no name for keeps its own: {:?}", d.tags);
}

#[test]
fn an_untagged_file_has_no_tags() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let w = SoundFile::open_path(&wav(dir.path(), "a.wav", Pcm::I16, 8_000, 1, &pattern(100, 16))).expect("open the WAV");
    assert!(w.details().tags.is_empty(), "{:?}", w.details().tags);
    assert_eq!(w.details().codec, "pcm_s16le");
    let f = SoundFile::open_path(&flac(dir.path(), "a.flac", 16, 8_000, 1, &pattern(100, 16))).expect("open the FLAC");
    assert!(f.details().tags.is_empty(), "{:?}", f.details().tags);
}

/// The WAV at `path` with `chunk` appended after its data, its RIFF size grown to match.
fn append_chunk(path: &std::path::Path, chunk: &[u8]) {
    let mut bytes = std::fs::read(path).expect("read the WAV");
    bytes.extend_from_slice(chunk);
    let riff = u32::try_from(bytes.len() - 8).expect("a small file");
    bytes[4..8].copy_from_slice(&riff.to_le_bytes());
    std::fs::write(path, bytes).expect("write the WAV");
}

#[test]
fn a_wav_tells_the_info_tags_after_its_data_and_its_bext_originator() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let path = wav(dir.path(), "a.wav", Pcm::I16, 48_000, 1, &pattern(1_000, 16));
    append_chunk(&path, &info_list(&[("INAM", "Take 7"), ("IXYZ", "own field")]));
    let mut text = vec![0u8; 602];
    text[..11].copy_from_slice(b"Field notes");
    text[256..266].copy_from_slice(b"Zoom F3 #2");
    text[320..330].copy_from_slice(b"2026-12-18");
    text[330..338].copy_from_slice(b"09:30:00");
    let mut bext = b"bext".to_vec();
    bext.extend_from_slice(&u32::try_from(text.len()).expect("small").to_le_bytes());
    bext.extend_from_slice(&text);
    append_chunk(&path, &bext);
    let file = SoundFile::open_path(&path).expect("open the WAV");
    let tags = &file.details().tags;
    let tag = |name: &str| tags.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    assert_eq!(tag("title"), Some("Take 7"), "{tags:?}");
    assert_eq!(tag("IXYZ"), Some("own field"), "an INFO field without a plain name keeps its id: {tags:?}");
    assert_eq!(tag("description"), Some("Field notes"), "{tags:?}");
    assert_eq!(tag("originator"), Some("Zoom F3 #2"), "{tags:?}");
    assert_eq!(tag("origination"), Some("2026-12-18 09:30:00"), "{tags:?}");
    assert_eq!(tags.iter().filter(|(n, _)| n == "title").count(), 1, "each tag once: {tags:?}");
}
