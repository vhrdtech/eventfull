//! What a window asks about a project, and how it is answered: here or on another PC.
//!
//! An [Ask] is about one version of the project, which each [Page] of its answer names. An answer has a [Stamp]: asked
//! again with it, what did not change is answered [Part::Same].
//!
//! Over a link, the asks go in [Up] and the pages come in [Down]. Both sides number their messages and say how many
//! they have taken.
//!
//! The numbers of lanes (bins, columns, cells) are another contract with a wire version of its own: [Hello] names each.
#![cfg_attr(not(feature = "std"), no_std)]

mod ask;
#[cfg(feature = "std")]
mod check;
pub mod limits;
mod message;
mod page;

pub use ask::{
    Ask, BundleName, ClockRanges, ClocksAsk, ClocksOf, ItemsAsk, LaneKey, Lanes, Ranges, RunsAsk, RunsOf, TracksAsk, TypesAsk, UserAsk,
};
#[cfg(feature = "std")]
pub use ask::{
    AskOwned, BundleNameOwned, ClockRangesOwned, ClocksAskOwned, ClocksOfOwned, ItemsAskOwned, LanesOwned, RangesOwned, RunsAskOwned,
    RunsOfOwned, TracksAskOwned, TypesAskOwned, UserAskOwned,
};
#[cfg(feature = "std")]
pub use check::{Bad, What};
pub use message::{
    AskId, Bye, CallAsk, CallEnd, CallId, Called, Contract, Down, DownBody, Hello, May, Moved, NewAsk, News, QuestionAsk, QuestionEnd,
    QuestionId, QuestionPart, RunMoved, Up, UpBody, ViewId, Want,
};
#[cfg(feature = "std")]
pub use message::{
    CallAskOwned, CallEndOwned, CalledOwned, ContractOwned, DownBodyOwned, DownOwned, HelloOwned, MovedOwned, NewAskOwned, NewsOwned,
    QuestionAskOwned, QuestionPartOwned, RunMovedOwned, UpBodyOwned, UpOwned, WantOwned,
};
pub use page::{
    At, BundleHeld, BundleRow, ClocksPart, DropKind, Dropped, HoleKind, HoleRow, ItemRow, LaneEnd, LanePart, MapFrom, MapRow, Missing,
    OriginRow, Page, PageEnd, Part, ProjectFacts, RecordHeld, Refusal, RunRow, RunShows, RunStage, SessionId, Stamp, TrackRow, UserHeld,
    UserPart, UserRow,
};
#[cfg(feature = "std")]
pub use page::{
    BundleHeldOwned, BundleRowOwned, ClocksPartOwned, ItemRowOwned, LanePartOwned, MapFromOwned, MapRowOwned, OriginRowOwned, PageOwned,
    PartOwned, RecordHeldOwned, RunRowOwned, TrackRowOwned, UserHeldOwned, UserPartOwned, UserRowOwned,
};

/// The wire version of the contract, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

/// The name of the contract in a [Hello].
pub const NAME: &str = env!("CARGO_PKG_NAME");

/// The contract as its source says, made when the crate compiles.
mod source {
    ww_api::source_bundle!();
}

/// The hash of the contract's definition: two programs on the open line 0 talk only when they have the same one.
pub const API_HASH: [u8; 8] = source::SOURCE_API_HASH;
