//! Threads as JSON, through wire_weaver's JSON codec: types of this module described by the crate's source bundle.

use eventfull_core::{ActorId, Anchor, AnchorOwned, ClockKey, Comment, CommentOwned, EntryRef, Tick, TickSpan};
use eventfull_store::{AnchorState, Post};
use eventfull_view::comments::ShownThread;
use eventfull_view::decode::Decoders;
use shrink_wrap::prelude::*;
use ww_self::{TypeOwned, ValueOwned};

use crate::{Export, ExportError};

// SOURCE_BUNDLE, the bundle of this module's types made from the source, with its ApiHash
ww_api::source_bundle!();

/// The threads of an export.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct ThreadsDoc<'i> {
    /// The clock `on_view` spans count.
    pub clock: ClockKey,
    pub clock_label: &'i str,
    pub threads: RefVec<'i, ThreadDoc<'i>>,
}

/// One thread.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct ThreadDoc<'i> {
    pub resolved: bool,
    pub anchors: RefVec<'i, AnchorDoc<'i>>,
    /// The root first.
    pub comments: RefVec<'i, CommentDoc<'i>>,
}

/// One anchor of a thread, resolved.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct AnchorDoc<'i> {
    pub anchor: Anchor<'i>,
    /// Where it lies on the export's clock; none without a map or a place.
    pub on_view: Option<TickSpan>,
    /// Whether what it names is shown: `exact`, `older_result`, `gone`, `no_map` or `unknown`.
    pub state: &'i str,
}

/// One comment of a thread.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct CommentDoc<'i> {
    /// Its user item's id.
    pub id: EntryRef,
    /// The actor who put it.
    pub actor: ActorId,
    /// Who wrote it: the credit of an imported comment, else the actor's name.
    pub author: Option<&'i str>,
    /// When it was posted, in ns since the Unix epoch.
    pub wall_ns: Tick,
    /// When it was last edited.
    pub edited_ns: Option<Tick>,
    pub comment: Comment<'i>,
}

/// The threads of `export` as JSON: a [ThreadsDoc] through wire_weaver's JSON codec.
///
/// # Errors
///
/// [ExportError::OtherClock] for a clock that is not the view's; [ExportError::Encode] and [ExportError::Json] where
/// the codec refuses the threads.
///
/// # Panics
///
/// Never: the types it writes are described by the bundle made from the same source.
pub fn json(export: &Export<'_>) -> Result<String, ExportError> {
    export.check()?;
    let doc = ThreadsDocOwned {
        clock: export.clock.key(),
        clock_label: export.clock.label().to_owned(),
        threads: export.view.threads().iter().map(thread).collect(),
    };
    let bytes = doc.to_ww_bytes_owned()?;
    let bundle = Decoders::decode_bundle(SOURCE_BUNDLE).expect("the bundle made from this crate's source reads");
    let krate = bundle.crate_version(bundle.root.crate_idx.0).expect("a bundle holds its root crate");
    let idx = ww_self::inline::find_type(&bundle, krate, "ThreadsDoc").expect("the bundle describes the types of this module");
    let ty = TypeOwned::OutOfLine { type_idx: UNib32(idx) };
    let value = ValueOwned::des_shrink_wrap_dyn(&bytes, &ty, &bundle).expect("a ThreadsDoc reads as the type the same source describes");
    let mut out = format!("{:#}", ww_json::to_json(&value, &ty, &bundle)?);
    out.push('\n');
    Ok(out)
}

fn thread(shown: &ShownThread) -> ThreadDocOwned {
    let thread = shown.thread();
    let anchors = thread.anchors.iter().zip(&shown.thread.resolved).zip(&shown.on_view);
    ThreadDocOwned {
        resolved: thread.is_resolved(),
        anchors: anchors.map(|((a, r), on_view)| anchor(a, &r.state, *on_view)).collect(),
        comments: thread.posts().map(comment).collect(),
    }
}

fn anchor(anchor: &AnchorOwned, state: &AnchorState, on_view: Option<TickSpan>) -> AnchorDocOwned {
    let state = match state {
        AnchorState::Exact => "exact",
        AnchorState::OlderResult { .. } => "older_result",
        AnchorState::Gone(_) => "gone",
        AnchorState::NoMap => "no_map",
        AnchorState::Unknown => "unknown",
    };
    AnchorDocOwned { anchor: anchor.clone(), on_view, state: state.to_owned() }
}

fn comment(post: &Post) -> CommentDocOwned {
    CommentDocOwned {
        id: post.id,
        actor: post.author.id,
        author: post.byline().map(str::to_owned),
        wall_ns: post.wall,
        edited_ns: post.edited.as_ref().map(|e| e.wall),
        comment: post.comment.clone(),
    }
}
