//! Tests only: small contracts, served by the modules of `eventfull_module_trial`, honest and hostile: [Trial], and
//! [FeedTrial] with a block feed.

use core::time::Duration;

use eventfull_module_api::Contract;
use exact_units::{Bytes, Millis};
use ww_api::prelude::*;
use ww_si::Quantity;
use ww_si::units::Second;

/// How a host treats the modules of this contract.
///
/// An honest module ends at once, and the time it may take is long enough for a busy PC. A test that has a module killed for staying sets a shorter one with [Contract::with_exit_max].
pub const CONTRACT: Contract = Contract::new("eventfull_module_trial_api", VERSION, Duration::from_millis(500))
    .with_exit_max(Duration::from_secs(10))
    .with_credit(Bytes::new(64 << 10));

/// How a host treats the modules of [FeedTrial]: as [CONTRACT] says, with the credit of a feed.
pub const FEED_CONTRACT: Contract = CONTRACT.with_credit(eventfull_feed_api::INPUT_CREDIT);

/// The wire version of the types, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

/// The types and docs of this crate as bytes.
pub mod bundle {
    ww_api::source_bundle!();
}

/// The model of [TrialSettings] as bytes, for a settings group.
pub const SETTINGS_MODEL: &[u8] = ww_api::type_bundle!(crate::TrialSettings);

/// The settings of the trial module, each kind of field once.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
pub struct TrialSettings<'i> {
    /// What stands between two values.
    pub separator: &'i str,
    /// Digits after the point. `None`: as many as the value has.
    pub digits: Option<u8>,
    /// Whether the first line names the columns.
    pub header: bool,
    /// How the lines end.
    pub ending: Ending,
    /// The time between two lines, with its unit.
    pub pause: Quantity<Second>,
}

/// How a line ends.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq), ww_repr = u4)]
pub enum Ending {
    /// A line feed.
    Lf,
    /// A carriage return and a line feed.
    CrLf,
}

/// What the trial contract offers.
#[ww_api_root]
pub trait Trial {
    ww_impl!(module: eventfull_module_api::ModuleApi);

    /// Gives `value` back.
    #[effect(read)]
    fn ping(value: u32) -> u32;

    /// Does what `order` says, in the words of the module. An honest module knows none and gives `false`.
    #[effect(edit)]
    fn act(order: &'i str) -> bool;

    /// Gives `len` bytes.
    #[effect(read)]
    fn fill(len: u32) -> RefVec<'i, u8>;

    /// A long call: waits `pause` and reports, `steps` times. Gives the reports it made.
    #[effect(read)]
    fn work(steps: u16, pause: Millis<u32>) -> u16;

    /// Takes bytes under the credit of the contract.
    #[credit]
    #[effect(edit)]
    sink!(take: [u8]);

    /// What `take` had so far.
    #[effect(read)]
    fn taken() -> Taken;
}

/// A contract that is a block feed, with a call to make beside it.
#[ww_api_root]
pub trait FeedTrial {
    ww_impl!(module: eventfull_module_api::ModuleApi);
    ww_impl!(feed: eventfull_feed_api::FeedApi);

    /// Gives `value` back.
    #[effect(read)]
    fn ping(value: u32) -> u32;
}

/// What the sink had so far.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, Default, PartialEq, Eq))]
pub struct Taken {
    /// Its bytes.
    pub bytes: u64,
    /// The sum of their values.
    pub sum: u64,
}

/// The contracts as async traits.
mod local {
    wire_weaver::ww_codegen!(crate::Trial, local_trait = "Trialled",);
}

mod local_feed {
    wire_weaver::ww_codegen!(crate::FeedTrial, local_trait = "FeedTrialled",);
}

pub use local::*;
pub use local_feed::*;
