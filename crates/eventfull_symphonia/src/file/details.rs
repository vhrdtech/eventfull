//! What a sound file says of itself beyond its sound: its container, codec, bits a sample and tags.

use symphonia::core::codecs::audio::AudioCodecParameters;
use symphonia::core::formats::FormatReader;
use symphonia::core::meta::{RawValue, StandardTag, Tag};

/// Most tags [FileDetails] keeps of a file; the rest are left out.
pub const TAGS_MAX: usize = 64;

/// Most bytes of a tag's name or value [FileDetails] keeps; a longer one is cut at a character's boundary.
pub const TAG_BYTES_MAX: usize = 1024;

/// What a sound file says of itself beyond its rate, channels and length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDetails {
    /// The container by symphonia's short name: `wave`, `flac`.
    pub container: &'static str,
    /// The codec by symphonia's short name: `pcm_s24le`, `flac`.
    pub codec: &'static str,
    /// Bits a sample as the file stores it; None where it does not say.
    pub bits: Option<u32>,
    /// Its tags, name and value, in the file's order: a tag symphonia knows by a plain name (`title`, `date`,
    /// `encoder`), any other by its key in the file. Binary values are left out; at most [TAGS_MAX], each part at most
    /// [TAG_BYTES_MAX] bytes.
    pub tags: Vec<(String, String)>,
}

impl FileDetails {
    /// The details of the audio track `track` of `format`, its codec `codec` and its parameters `params`: the tags
    /// `read` before the probe, then those of the newest revision of the file's metadata, the file's and the track's
    /// own, each name and value once.
    pub(super) fn of(
        format: &mut dyn FormatReader,
        (track, codec): (u64, &'static str),
        params: &AudioCodecParameters,
        read: Vec<(String, String)>,
    ) -> Self {
        let container = format.format_info().short_name;
        let mut tags = read;
        if let Some(revision) = format.metadata().skip_to_latest() {
            let own = revision.per_track.iter().filter(|t| t.track_id == track).flat_map(|t| &t.metadata.tags);
            for tag in revision.media.tags.iter().chain(own).filter_map(named) {
                if !tags.contains(&tag) {
                    tags.push(tag);
                }
            }
        }
        tags.truncate(TAGS_MAX);
        Self {
            container,
            codec,
            bits: params.bits_per_sample.or(params.bits_per_coded_sample),
            tags,
        }
    }
}

/// `tag` by name and value, each cut to [TAG_BYTES_MAX]; None for a binary value.
fn named(tag: &Tag) -> Option<(String, String)> {
    let value = match &tag.raw.value {
        RawValue::Binary(_) => return None,
        v => v.to_string(),
    };
    let name = tag.std.as_ref().and_then(plain).map_or_else(|| tag.raw.key.clone(), str::to_owned);
    Some((cut(name), cut(value)))
}

/// The plain name of a standard tag a person looks for in a sound file; None for the others.
fn plain(tag: &StandardTag) -> Option<&'static str> {
    Some(match tag {
        StandardTag::TrackTitle(_) => "title",
        StandardTag::Artist(_) => "artist",
        StandardTag::Album(_) => "album",
        StandardTag::Comment(_) => "comment",
        StandardTag::Description(_) => "description",
        StandardTag::RecordingDate(_) | StandardTag::ReleaseDate(_) => "date",
        StandardTag::RecordingTime(_) => "time",
        StandardTag::RecordingLocation(_) => "location",
        StandardTag::Encoder(_) => "encoder",
        StandardTag::EncodedBy(_) => "encoded by",
        StandardTag::Engineer(_) => "engineer",
        StandardTag::Copyright(_) => "copyright",
        StandardTag::Genre(_) => "genre",
        StandardTag::Keywords(_) => "keywords",
        StandardTag::Subject(_) => "subject",
        _ => return None,
    })
}

/// `s` cut to at most [TAG_BYTES_MAX] bytes, at a character's boundary.
pub(super) fn cut(mut s: String) -> String {
    if s.len() > TAG_BYTES_MAX {
        let end = (0..=TAG_BYTES_MAX).rev().find(|&at| s.is_char_boundary(at)).unwrap_or(0);
        s.truncate(end);
    }
    s
}
