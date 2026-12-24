//! The tags of a WAV file's `LIST` `INFO` and Broadcast WAV `bext` chunks, read from its chunks before and after its
//! data: symphonia 0.6 drops the first and never reads the second.

use std::io::{Read, Seek, SeekFrom};

use super::details::{TAGS_MAX, cut};

/// Most chunks looked through for tags.
const CHUNKS_MAX: u32 = 64;
/// Most bytes of a `LIST` `INFO` chunk read.
const INFO_BYTES_MAX: u32 = 64 * 1024;
/// Bytes of a `bext` chunk's text fields read: description, originator, its reference, origination date and time.
const BEXT_TEXT_LEN: usize = 256 + 32 + 32 + 10 + 8;

/// The tags of the WAV in `source`, name and value, in the file's order; empty for a source that is no WAV. Leaves
/// `source` at its start.
///
/// # Errors
///
/// The error of seeking `source` back to its start.
pub(super) fn tags<S: Read + Seek + ?Sized>(source: &mut S) -> std::io::Result<Vec<(String, String)>> {
    let mut tags = Vec::new();
    walk(source, &mut tags);
    source.seek(SeekFrom::Start(0))?;
    tags.truncate(TAGS_MAX);
    Ok(tags)
}

/// Adds the tags of the chunks of the WAV in `source` to `tags`; stops at the first chunk that does not read.
fn walk<S: Read + Seek + ?Sized>(source: &mut S, tags: &mut Vec<(String, String)>) -> Option<()> {
    let mut head = [0u8; 12];
    source.read_exact(&mut head).ok()?;
    if !(head.starts_with(b"RIFF") || head.starts_with(b"RF64")) || head.get(8..) != Some(b"WAVE".as_slice()) {
        return None;
    }
    for _ in 0..CHUNKS_MAX {
        let mut chunk = [0u8; 8];
        source.read_exact(&mut chunk).ok()?;
        let len = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        let at = source.stream_position().ok()?;
        match &chunk[..4] {
            b"LIST" => info(source, len, tags),
            b"bext" => bext(source, len, tags),
            _ => None,
        };
        // a chunk is padded to an even length
        let next = at.checked_add(u64::from(len))?.checked_add(u64::from(len & 1))?;
        source.seek(SeekFrom::Start(next)).ok()?;
    }
    Some(())
}

/// Adds the tags of the `LIST` chunk of `len` bytes at the position of `source`, when it is an `INFO` list.
fn info<S: Read + Seek + ?Sized>(source: &mut S, len: u32, tags: &mut Vec<(String, String)>) -> Option<()> {
    let mut form = [0u8; 4];
    source.read_exact(&mut form).ok()?;
    if &form != b"INFO" {
        return None;
    }
    let mut body = Vec::new();
    source.take(u64::from(len.saturating_sub(4).min(INFO_BYTES_MAX))).read_to_end(&mut body).ok()?;
    let mut rest = body.as_slice();
    while let (Some(id), Some(&[a, b, c, d])) = (rest.get(..4), rest.get(4..8)) {
        let size = usize::try_from(u32::from_le_bytes([a, b, c, d])).ok()?;
        let end = size.checked_add(8)?;
        let text = rest.get(8..end)?;
        let value = String::from_utf8_lossy(text).trim_end_matches('\0').trim().to_owned();
        if !value.is_empty() {
            tags.push((info_name(id), cut(value)));
        }
        rest = rest.get(end.checked_add(size & 1)?..).unwrap_or_default();
    }
    Some(())
}

/// The plain name of an `INFO` field a person looks for; its id for the others.
fn info_name(id: &[u8]) -> String {
    let plain = match id {
        b"INAM" => "title",
        b"IART" => "artist",
        b"IPRD" => "album",
        b"ICMT" => "comment",
        b"ISBJ" => "subject",
        b"ICRD" => "date",
        b"ISFT" => "encoder",
        b"ITCH" => "encoded by",
        b"IENG" => "engineer",
        b"ICOP" => "copyright",
        b"IGNR" => "genre",
        b"IKEY" => "keywords",
        _ => return String::from_utf8_lossy(id).into_owned(),
    };
    plain.to_owned()
}

/// Adds the text fields of the `bext` chunk of `len` bytes at the position of `source`: its description, originator
/// (the device or program that recorded it), originator's reference and origination date and time.
fn bext<S: Read + Seek + ?Sized>(source: &mut S, len: u32, tags: &mut Vec<(String, String)>) -> Option<()> {
    let mut text = [0u8; BEXT_TEXT_LEN];
    if usize::try_from(len).ok()? < BEXT_TEXT_LEN {
        return None;
    }
    source.read_exact(&mut text).ok()?;
    let field = |from: usize, to: usize| {
        let bytes = text.get(from..to).unwrap_or_default();
        String::from_utf8_lossy(bytes).trim_end_matches('\0').trim().to_owned()
    };
    let origination = format!("{} {}", field(320, 330), field(330, 338));
    let fields = [
        ("description", field(0, 256)),
        ("originator", field(256, 288)),
        ("originator reference", field(288, 320)),
        ("origination", origination.trim().to_owned()),
    ];
    tags.extend(fields.into_iter().filter(|(_, v)| !v.is_empty()).map(|(n, v)| (n.to_owned(), cut(v))));
    Some(())
}
