//! A still or a folder of stills as a [VideoRead].

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_picture::{FrameShape, HwDecode, Picture, Step, VideoFrame, VideoInfo, VideoRead};
use eventfull_time::{Tick, TickSpan, Ticks};

use crate::shape::shaped;
use crate::{ImageError, decode_picture};

/// Stills kept decoded, the latest used last.
const KEPT_MAX: usize = 8;

/// Why a still or a folder was refused.
#[derive(Debug)]
pub enum StillsError {
    /// A file or folder could not be read.
    Io {
        /// Which.
        path: PathBuf,
        /// Why.
        source: std::io::Error,
    },
    /// A file is not a still [decode_picture] takes.
    Still {
        /// Which, or empty for bytes in memory.
        path: PathBuf,
        /// Why.
        source: ImageError,
    },
    /// The folder holds no PNG or JPEG.
    Empty(PathBuf),
    /// `hold` is not positive.
    Hold(Ticks),
    /// Scaling or converting to the shape asked failed.
    Shape(ImageError),
}

impl core::fmt::Display for StillsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Still { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Empty(p) => write!(f, "{}: no PNG or JPEG in it", p.display()),
            Self::Hold(t) => write!(f, "a still held {} ticks: it must be positive", t.0),
            Self::Shape(e) => write!(f, "the frame's shape: {e}"),
        }
    }
}

impl core::error::Error for StillsError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Still { source, .. } | Self::Shape(source) => Some(source),
            _ => None,
        }
    }
}

/// Where a still comes from.
#[derive(Debug)]
enum Source {
    File(PathBuf),
    Held(Arc<Picture>),
}

/// A still or a folder of stills as a video: each is one frame, shown for `hold` ticks, one after another from tick 0.
///
/// A folder's PNG and JPEG files (by extension, any case) are taken in file name order, other files skipped. A
/// still is decoded when a read first needs it and a few stay decoded, so reading on or seeking back does not decode
/// again and the same still is the same `Arc`. The stream's size is the first still's; a later one of another size
/// is handed as it is in [FrameShape::Planes], scaled in [FrameShape::Scaled]. Every frame is a keyframe.
///
/// [FrameShape::Planes] gives a still as it was decoded: gray, RGB or RGBA. [FrameShape::Scaled] scales (bilinear)
/// and converts to any [eventfull_picture::PixelFormat]; YUV outputs are BT.709, limited range.
#[derive(Debug)]
pub struct Stills {
    sources: Vec<Source>,
    hold: Ticks,
    info: VideoInfo,
    /// (index, picture) of stills decoded, the latest used last.
    kept: Vec<(usize, Arc<Picture>)>,
    /// The last scaled picture: its still and shape, so a repeated slot hands the same `Arc`.
    scaled: Option<(usize, FrameShape, Arc<Picture>)>,
}

impl Stills {
    /// A file, or a folder's stills, each shown for `hold`.
    ///
    /// # Errors
    ///
    /// A path that cannot be read, a first still that does not decode, no still in a folder, or a `hold` of 0 or less.
    pub fn open(path: impl AsRef<Path>, hold: Ticks) -> Result<Self, StillsError> {
        let path = path.as_ref();
        let meta = std::fs::metadata(path).map_err(|source| StillsError::Io { path: path.to_owned(), source })?;
        let files = if meta.is_dir() {
            let mut files = Vec::new();
            for entry in std::fs::read_dir(path).map_err(|source| StillsError::Io { path: path.to_owned(), source })? {
                let p = entry.map_err(|source| StillsError::Io { path: path.to_owned(), source })?.path();
                let ext = p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
                if p.is_file() && matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg")) {
                    files.push(p);
                }
            }
            files.sort();
            if files.is_empty() {
                return Err(StillsError::Empty(path.to_owned()));
            }
            files
        } else {
            vec![path.to_owned()]
        };
        Self::new(files.into_iter().map(Source::File).collect(), hold)
    }

    /// Decoded pictures, each shown for `hold`: a track's stills, or the bytes of a PNG or a JPEG through
    /// [decode_picture].
    ///
    /// # Errors
    ///
    /// No pictures, or a `hold` of 0 or less.
    pub fn from_pictures(pictures: Vec<Arc<Picture>>, hold: Ticks) -> Result<Self, StillsError> {
        Self::new(pictures.into_iter().map(Source::Held).collect(), hold)
    }

    fn new(sources: Vec<Source>, hold: Ticks) -> Result<Self, StillsError> {
        if hold.0 <= 0 {
            return Err(StillsError::Hold(hold));
        }
        if sources.is_empty() {
            return Err(StillsError::Empty(PathBuf::new()));
        }
        let mut s = Self {
            info: VideoInfo {
                width: 1,
                height: 1,
                frame_rate: None,
                length: None,
                decode: HwDecode::Software,
            },
            sources,
            hold,
            kept: Vec::new(),
            scaled: None,
        };
        let pic = s.still(0)?;
        let n = i64::try_from(s.sources.len()).unwrap_or(i64::MAX);
        s.info = VideoInfo {
            width: pic.width(),
            height: pic.height(),
            frame_rate: None,
            length: hold.0.checked_mul(n).map(Ticks),
            decode: HwDecode::Software,
        };
        Ok(s)
    }

    /// Stills in the video.
    pub fn len(&self) -> usize {
        self.sources.len()
    }

    /// Never: a video has a still at least.
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    /// Still `i`, decoded now or kept from before.
    fn still(&mut self, i: usize) -> Result<Arc<Picture>, StillsError> {
        if let Some(k) = self.kept.iter().position(|(j, _)| *j == i) {
            let kept = self.kept.remove(k);
            let pic = Arc::clone(&kept.1);
            self.kept.push(kept);
            return Ok(pic);
        }
        let source = self.sources.get(i).ok_or_else(|| StillsError::Empty(PathBuf::new()))?;
        let pic = match source {
            Source::Held(p) => Arc::clone(p),
            Source::File(path) => {
                let bytes = std::fs::read(path).map_err(|source| StillsError::Io { path: path.clone(), source })?;
                let p = decode_picture(&bytes).map_err(|source| StillsError::Still { path: path.clone(), source })?;
                Arc::new(p)
            }
        };
        if self.kept.len() >= KEPT_MAX {
            self.kept.remove(0);
        }
        self.kept.push((i, Arc::clone(&pic)));
        Ok(pic)
    }

    /// The frame of still `i` read for `at`, in `shape`.
    fn frame(&mut self, i: usize, at: Tick, shape: FrameShape) -> Result<VideoFrame, StillsError> {
        let pic = self.still(i)?;
        let picture = match shape {
            FrameShape::Planes => pic,
            FrameShape::Scaled { width, height, format } => match &self.scaled {
                Some((j, s, p)) if *j == i && *s == shape => Arc::clone(p),
                _ => {
                    let p = shaped_arc(&pic, width, height, format)?;
                    self.scaled = Some((i, shape, Arc::clone(&p)));
                    p
                }
            },
        };
        let start = Tick(self.hold.0.saturating_mul(i64::try_from(i).unwrap_or(i64::MAX)));
        Ok(VideoFrame { start, at: at.max(start), keyframe: true, picture })
    }

    /// The still on screen at `t`.
    fn index_at(&self, t: Tick) -> Option<usize> {
        let i = usize::try_from(t.0.div_euclid(self.hold.0)).ok()?;
        (t.0 >= 0 && i < self.sources.len()).then_some(i)
    }
}

fn shaped_arc(
    pic: &Arc<Picture>,
    width: NonZeroU32,
    height: NonZeroU32,
    format: eventfull_picture::PixelFormat,
) -> Result<Arc<Picture>, StillsError> {
    if pic.width() == width.get() && pic.height() == height.get() && pic.format() == format {
        return Ok(Arc::clone(pic));
    }
    shaped(pic, width.get(), height.get(), format).map(Arc::new).map_err(StillsError::Shape)
}

impl VideoRead for Stills {
    type Error = StillsError;
    type Frames<'r> = std::vec::IntoIter<Result<VideoFrame, StillsError>>;

    fn info(&self) -> &VideoInfo {
        &self.info
    }

    fn frames(&mut self, span: TickSpan, shape: FrameShape, step: Step) -> Result<Self::Frames<'_>, StillsError> {
        let mut out: Vec<Result<VideoFrame, StillsError>> = Vec::new();
        match step {
            Step::Every => {
                let mut t = span.start();
                while let Some(i) = self.index_at(t) {
                    out.push(self.frame(i, t, shape));
                    let next = Tick(self.hold.0.saturating_mul(i64::try_from(i + 1).unwrap_or(i64::MAX)));
                    if span.is_instant() || next >= span.end() {
                        break;
                    }
                    t = next;
                }
            }
            Step::Rate(rate) => {
                for n in 0.. {
                    let Some(t) = rate.slot(span.start(), n) else { break };
                    if n > 0 && t >= span.end() {
                        break;
                    }
                    if let Some(i) = self.index_at(t) {
                        out.push(self.frame(i, t, shape));
                    }
                    if span.is_instant() {
                        break;
                    }
                }
            }
        }
        Ok(out.into_iter())
    }
}
