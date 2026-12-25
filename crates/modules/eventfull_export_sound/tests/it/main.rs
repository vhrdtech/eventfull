//! Sound files, read back by another implementation.
//!
//! `UPDATE_SNAPSHOTS=1` writes the golden files from what the export gives.

use std::io::Cursor;
use std::path::Path;

use eventfull_export_module::Module;
use eventfull_export_module::api::{DataOwned, Ratio, ScalarOwned, Scale, ShapeOwned, Stored, ValuesOwned};
use eventfull_export_module::settings::OriginSettings;
use eventfull_export_sound::{Flac, Wav};
use eventfull_export_testkit::{Recorded, channel, check, check_module, clip, fact, golden, order, samples, with, written};
use eventfull_symphonia::SoundFile;
use flac_codec as _;

fn module() -> Module {
    Module::new("tech.vhrd.sound", "Sound", "1.0.0", "MIT").format(Wav).format(Flac)
}

fn export(format: &str, source: Recorded) -> Vec<u8> {
    let module = module();
    written(&module, &order(&module, format, "Tone"), source)
}

fn open(bytes: Vec<u8>, extension: &str) -> SoundFile {
    SoundFile::open(Box::new(Cursor::new(bytes)), Some(extension)).expect("a file another implementation opens")
}

/// Every sample of `file` as a `T`.
fn read<T: eventfull_symphonia::FileSample>(mut file: SoundFile) -> Vec<T> {
    let (mut all, mut block) = (Vec::new(), Vec::new());
    while file.next_block::<T>(&mut block).expect("a block").is_some() {
        all.extend_from_slice(&block);
    }
    all
}

/// The samples of an integer `clip` at the full scale of 32 bits, its gap as silence.
fn integers(clip: &Recorded) -> Vec<i32> {
    let mut all = Vec::new();
    for block in clip.blocks.clone() {
        let DataOwned::Samples { missing, values } = block else {
            panic!("samples")
        };
        all.extend(std::iter::repeat_n(0, missing as usize * 2));
        match values {
            ValuesOwned::U8(v) => all.extend(v.iter().map(|s| (i32::from(*s) - 128) << 24)),
            ValuesOwned::I8(v) => all.extend(v.iter().map(|s| i32::from(*s) << 24)),
            ValuesOwned::I16(v) => all.extend(v.iter().map(|s| i32::from(*s) << 16)),
            // 24-bit samples travel in an i32
            ValuesOwned::I32(v) => {
                let shift = if matches!(shape_of(clip), Stored::I24) { 8 } else { 0 };
                all.extend(v.iter().map(|s| s << shift));
            }
            other => panic!("not integers: {other:?}"),
        }
    }
    all
}

fn shape_of(clip: &Recorded) -> Stored {
    let ShapeOwned::Samples { stored, .. } = clip.track.shape else {
        panic!("samples")
    };
    stored
}

/// The content of the chunk `id` of a WAV file.
fn chunk<'a>(file: &'a [u8], id: &[u8; 4]) -> &'a [u8] {
    let mut rest = file.get(12..).expect("a RIFF header");
    loop {
        let (head, tail) = rest.split_first_chunk::<8>().expect("the chunk");
        let [a, b, c, d, len @ ..] = *head;
        let len = u32::from_le_bytes(len) as usize;
        if [a, b, c, d] == *id {
            return tail.get(..len).expect("the whole chunk");
        }
        rest = tail.get(len + len % 2..).expect("the next chunk");
    }
}

#[test]
fn keeps_the_contract() {
    check_module(&module());
}

#[test]
fn golden_files() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    golden(folder.join("small.wav"), &export("wav", clip(Stored::I16)));
    golden(folder.join("small.flac"), &export("flac", clip(Stored::I16)));
}

#[test]
fn integers_come_back_from_wav_and_flac() {
    for (format, stored) in [
        ("wav", Stored::U8),
        ("wav", Stored::I16),
        ("wav", Stored::I24),
        ("wav", Stored::I32),
        ("flac", Stored::I8),
        ("flac", Stored::I16),
        ("flac", Stored::I24),
    ] {
        let file = open(export(format, clip(stored)), format);
        assert_eq!(file.info().rate.get(), 48_000, "{format} {stored:?}");
        assert_eq!(file.info().channels.get(), 2, "{format} {stored:?}");
        assert_eq!(read::<i32>(file), integers(&clip(stored)), "{format} {stored:?}");
    }
}

#[test]
fn floats_come_back_from_wav_bit_for_bit() {
    for stored in [Stored::F32, Stored::F64] {
        let file = export("wav", clip(stored));
        let mut want = Vec::new();
        for block in clip(stored).blocks {
            let DataOwned::Samples { missing, values } = block else {
                panic!("samples")
            };
            let width = if matches!(stored, Stored::F32) { 4 } else { 8 };
            want.resize(want.len() + missing as usize * 2 * width, 0);
            match values {
                ValuesOwned::F32(v) => want.extend(v.iter().flat_map(|s| s.to_le_bytes())),
                ValuesOwned::F64(v) => want.extend(v.iter().flat_map(|s| s.to_le_bytes())),
                other => panic!("not floats: {other:?}"),
            }
        }
        assert_eq!(chunk(&file, b"data"), want, "{stored:?}");
        // symphonia reads no f64 as such, so it is only asked to open that file and count its samples
        let read = read::<f32>(open(file, "wav"));
        assert_eq!(read.len(), 2 * (3 + 5 + 2), "{stored:?}");
        if matches!(stored, Stored::F32) {
            let bytes: Vec<u8> = read.iter().flat_map(|s| s.to_le_bytes()).collect();
            assert_eq!(bytes, want);
        }
    }
}

#[test]
fn the_date_and_tags_come_back() {
    for format in ["wav", "flac"] {
        let file = open(export(format, clip(Stored::I16)), format);
        let tags = &file.details().tags;
        let tag = |name: &str| tags.iter().find(|(n, _)| n == name).map(|(_, value)| value.trim_end_matches('\0'));
        assert_eq!(tag("title"), Some("Tone"), "{format}: {tags:?}");
        assert_eq!(tag("artist"), Some("Znahar"), "{format}: {tags:?}");
        assert_eq!(tag("date"), Some("2025-11-15T09:46:40Z"), "{format}: {tags:?}");
    }
    let file = open(export("wav", clip(Stored::I16)), "wav");
    let bext = file.details().tags.iter().find(|(name, _)| name == "origination");
    assert_eq!(bext.map(|(_, value)| value.as_str()), Some("2025-11-15 09:46:40"));
}

#[test]
fn the_gap_is_told_and_facts_can_be_left_out() {
    let module = module();
    let verdict = check(&module, &order(&module, "wav", "Tone"), clip(Stored::I16)).expect("a track WAV takes");
    assert!(verdict.losses.iter().any(|loss| loss.text.starts_with("5 frames")), "{:?}", verdict.losses);
    let bare = with(order(&module, "wav", "Tone"), &OriginSettings { facts: false });
    let file = open(written(&module, &bare, clip(Stored::I16)), "wav");
    assert!(!file.details().tags.iter().any(|(name, _)| name == "artist"));
}

#[test]
fn flac_refuses_floats_and_32_bits_and_names_wav() {
    let module = module();
    // the 32-bit clip holds -2^31, whose residual FLAC does not allow
    for stored in [Stored::F32, Stored::I32] {
        let refused = check(&module, &order(&module, "flac", "Tone"), clip(stored)).expect_err("not in FLAC");
        assert!(format!("{refused:?}").contains("WAV"), "{stored:?}: {refused:?}");
    }
}

/// Why `format` does not take `source`.
fn refusal(format: &str, source: Recorded) -> String {
    let module = module();
    format!("{:?}", check(&module, &order(&module, format, "Tone"), source).expect_err("refused"))
}

#[test]
fn other_types_rates_and_channel_counts_are_refused() {
    for stored in [Stored::I8, Stored::U16, Stored::U32, Stored::I64, Stored::U64] {
        let why = refusal("wav", clip(stored));
        assert!(why.contains("WAV has no"), "{stored:?}: {why}");
    }
    let mut source = clip(Stored::I16);
    let ShapeOwned::Samples { rate, .. } = &mut source.track.shape else {
        panic!("samples")
    };
    *rate = Ratio { num: 30_000, den: 1001 };
    let why = refusal("wav", source);
    assert!(why.contains("whole rate"), "{why}");
    let nine = samples(vec![channel("A", "V"); 9], Stored::I16, 48_000, vec![(0, ValuesOwned::I16(vec![0; 9]))]);
    let why = refusal("flac", nine);
    assert!(why.contains("at most 8 channels"), "{why}");
}

#[test]
fn a_wide_or_many_channel_file_is_extensible() {
    let tag = |source: Recorded| {
        let file = export("wav", source);
        chunk(&file, b"fmt ").get(..2).map(<[u8]>::to_vec)
    };
    let three = samples(vec![channel("A", "V"); 3], Stored::I16, 48_000, vec![(0, ValuesOwned::I16(vec![0; 3]))]);
    assert_eq!(tag(clip(Stored::I16)), Some(vec![1, 0]));
    assert_eq!(tag(clip(Stored::I24)), Some(vec![0xFE, 0xFF]));
    assert_eq!(tag(three), Some(vec![0xFE, 0xFF]));
}

#[test]
fn the_scale_is_in_the_comment() {
    for format in ["wav", "flac"] {
        let mut source = clip(Stored::I16);
        let ShapeOwned::Samples { channels, .. } = &mut source.track.shape else {
            panic!("samples")
        };
        for channel in channels {
            channel.scale = Some(Scale { factor_num: 1, factor_den: 32_768, offset_num: 0, offset_den: 1 });
        }
        let file = export(format, source);
        let want = b"value = sample * 1/32768 + 0/1";
        assert!(file.windows(want.len()).any(|w| w == want), "{format}");
    }
}

#[test]
fn an_empty_fact_is_an_empty_tag() {
    for (format, want) in [("wav", &b"IART\x01\0\0\0\0\0"[..]), ("flac", &b"ARTIST="[..])] {
        let mut source = clip(Stored::I16);
        source.track.facts = vec![fact("Artist", ScalarOwned::Text(String::new()), "")];
        let file = export(format, source);
        assert!(file.windows(want.len()).any(|w| w == want), "{format}");
    }
}

#[test]
fn the_time_reference_counts_a_first_frame_that_is_no_whole_nanosecond() {
    let mut source = clip(Stored::I16);
    let ShapeOwned::Samples { first, .. } = &mut source.track.shape else {
        panic!("samples")
    };
    // 1/48000 s is 20833.3 ns
    *first = 1;
    let file = export("wav", source);
    let at = 256 + 32 + 32 + 10 + 8;
    let reference = chunk(&file, b"bext").get(at..at + 8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes);
    // 09:46:40 after midnight, and one frame
    assert_eq!(reference, Some(35_200 * 48_000 + 1));
}

#[test]
fn bext_is_ascii_and_the_list_keeps_the_title() {
    let module = module();
    let file = written(&module, &order(&module, "wav", "Tön 1"), clip(Stored::I16));
    assert_eq!(chunk(&file, b"bext").get(..6), Some(&b"T?n 1\0"[..]));
    let title = "Tön 1".as_bytes();
    assert!(chunk(&file, b"LIST").windows(title.len()).any(|w| w == title));
}

#[test]
fn what_the_file_will_be_is_said_before_and_true() {
    let said = |format: &str, stored| {
        let module = module();
        let verdict = check(&module, &order(&module, format, "Tone"), clip(stored)).expect("a format that takes it");
        verdict.about.into_iter().map(|fact| (fact.name, fact.value)).collect::<Vec<_>>()
    };
    for stored in [Stored::U8, Stored::I24, Stored::F64] {
        let size = said("wav", stored).into_iter().find(|(name, _)| name == "Size").expect("a size").1;
        assert_eq!(size, ScalarOwned::Int(export("wav", clip(stored)).len() as i128), "{stored:?}");
    }
    let flac = said("flac", Stored::I16);
    let length = ("Length".to_owned(), ScalarOwned::Ratio { num: 10, den: 48_000 });
    assert!(flac.contains(&length), "{flac:?}");
    assert!(flac.contains(&("Bits".to_owned(), ScalarOwned::Int(16))), "{flac:?}");
}
