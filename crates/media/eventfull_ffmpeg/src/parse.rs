//! FFmpeg's codec parser over whole packets: what kind of picture each packet holds, and the size it gives.
//!
//! ffmpeg-next has no interface to FFmpeg's parsers. The demuxer runs its own, but keeps what it finds; this one is
//! told the packets are whole frames (`PARSER_FLAG_COMPLETE_FRAMES`), so it only reads their headers and copies
//! nothing.

use std::ptr::NonNull;

use ffmpeg_next::codec;
use ffmpeg_next::ffi::{AVCodecParserContext, PARSER_FLAG_COMPLETE_FRAMES, av_parser_close, av_parser_init, av_parser_parse2};

/// What the parser read from one packet's headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Parsed {
    /// FFmpeg's picture type: 0 none, 1 I, 2 P, 3 B, then S, SI, SP, BI.
    pub(crate) picture: i32,
    /// The picture's width, 0 where the parser gave none.
    pub(crate) width: i32,
    /// The picture's height, 0 where the parser gave none.
    pub(crate) height: i32,
    /// The pixel format, FFmpeg's number; negative where the parser gave none.
    pub(crate) format: i32,
}

/// A parser of one stream's codec, with the codec context it reads the stream's setup from.
pub(crate) struct Parser {
    parser: NonNull<AVCodecParserContext>,
    context: codec::context::Context,
}

// SAFETY: the parser and its context are used only through `&mut self`, from one thread at a time; FFmpeg's parsers
// keep no state tied to the thread that made them.
unsafe impl Send for Parser {}

impl Parser {
    /// A parser for the codec of `params`; `None` where FFmpeg has none for it.
    pub(crate) fn new(params: &codec::Parameters) -> Option<Self> {
        let context = codec::context::Context::from_parameters(params.clone()).ok()?;
        // SAFETY: av_parser_init takes any codec id and answers null where it has no parser.
        let parser = NonNull::new(unsafe { av_parser_init(params.id().into()) })?;
        // SAFETY: `parser` was just made and is not shared; `flags` is a plain field FFmpeg reads at each parse.
        unsafe { (*parser.as_ptr()).flags |= PARSER_FLAG_COMPLETE_FRAMES };
        Some(Self { parser, context })
    }

    /// Read the headers of `data`, one whole frame; `None` for an empty or oversized packet.
    pub(crate) fn parse(&mut self, data: &[u8]) -> Option<Parsed> {
        let size = i32::try_from(data.len()).ok().filter(|n| *n > 0)?;
        let (mut out, mut out_size) = (std::ptr::null_mut(), 0);
        let none = ffmpeg_next::ffi::AV_NOPTS_VALUE;
        // SAFETY: the parser and the context belong to this value; `data` is valid for `size` bytes and only read. Told
        // the packets are whole frames, the parser points `out` into `data` or at nothing, and keeps no pointer to it.
        unsafe {
            av_parser_parse2(
                self.parser.as_ptr(),
                self.context.as_mut_ptr(),
                &raw mut out,
                &raw mut out_size,
                data.as_ptr(),
                size,
                none,
                none,
                -1,
            );
        }
        // SAFETY: the parser is valid; these are plain fields the call above set.
        let p = unsafe { &*self.parser.as_ptr() };
        Some(Parsed {
            picture: p.pict_type,
            width: p.width,
            height: p.height,
            format: p.format,
        })
    }
}

impl Drop for Parser {
    fn drop(&mut self) {
        // SAFETY: the parser was made by av_parser_init and is closed once, here.
        unsafe { av_parser_close(self.parser.as_ptr()) };
    }
}
