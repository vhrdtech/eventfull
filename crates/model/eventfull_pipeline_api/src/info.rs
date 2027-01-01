//! What a module says about its pipelines.

use eventfull_core::TrackHints;
use eventfull_feed_api::Bundle;
#[cfg(feature = "std")]
use eventfull_feed_api::BundleOwned;
use eventfull_look::Look;
#[cfg(feature = "std")]
use eventfull_look::LookOwned;
use shrink_wrap::prelude::*;
#[cfg(feature = "std")]
use ww_tape::TypeRefOwned;
use ww_tape::{ElementDesc, TypeRef};

/// The pipelines of a module, as its shape carries them. [Pipelines::of] reads and checks them.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Pipelines<'i> {
    /// Each pipeline once, 1 to [ENTRIES_MAX](eventfull_table_api::ENTRIES_MAX).
    pub pipelines: RefVec<'i, PipelineInfo<'i>>,
    /// The definitions of the types that the outputs name, so an app shows the fields of an item it does not know.
    pub bundles: RefVec<'i, Bundle<'i>>,
}

/// One pipeline: what an app shows of it, which tracks it takes and what it gives.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct PipelineInfo<'i> {
    /// Its id, unique in the module: `uart`.
    pub id: &'i str,
    /// Its name in a menu.
    pub label: &'i str,
    /// What it does and when it misleads, as a sentence or two.
    pub about: &'i str,
    /// The group of the menu it is in: `Decoders`. Pipelines of several modules with the same text are together.
    pub menu: &'i str,
    /// The ids of the settings groups it reads. The shape describes them.
    pub settings: RefVec<'i, &'i str>,
    /// The tracks it takes. A pipeline that makes tracks of nothing, such as a simulation, has none.
    pub inputs: RefVec<'i, InputPort<'i>>,
    /// The tracks it gives, 1 and up.
    pub outputs: RefVec<'i, OutputPort<'i>>,
    /// Whether the settings decide the inputs and outputs. Those here are then for the settings it starts with, and
    /// `describe` says them for others.
    pub ports_by_settings: bool,
    /// Set for a live source: it has no inputs, and its items come as they happen, until it is stopped. None for a pipeline
    /// that works on tracks, and for one that makes tracks of nothing, such as a simulation.
    pub source: Option<SourceInfo<'i>>,
}

/// A live source.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct SourceInfo<'i> {
    /// What the app opens for it, 0 to [OPENS_MAX](crate::OPENS_MAX). A source without any makes its items itself.
    pub opens: RefVec<'i, Opens<'i>>,
}

/// Something that the app opens for a source and hands over as bytes.
///
/// What is opened is the value of a setting, so the person picks it and the app shows it at the start. The app reads the
/// value itself: a source that may see one network card cannot ask for another.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Opens<'i> {
    /// The id of the app's opener. The module's shape asks for the permission
    /// [Opener](eventfull_module_api::PermissionKind::Opener) of the same id.
    pub opener: &'i str,
    /// The settings group with the value, one of the pipeline's.
    pub group: &'i str,
    /// The field of it with the value: a text, or a list of texts.
    pub field: &'i str,
}

/// An input of a pipeline.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct InputPort<'i> {
    /// Its name, unique among the inputs: `iq`.
    pub name: &'i str,
    /// Its name in the dialog that picks the tracks.
    pub label: &'i str,
    /// The kinds of track it takes, any one of them.
    pub takes: RefVec<'i, Takes<'i>>,
    /// The fewest tracks: 0 where the pipeline works without.
    pub tracks_min: u16,
    /// The most tracks.
    pub tracks_max: u16,
}

/// A kind of track that an input takes.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Takes<'i> {
    /// Items of this type, on its wire line. The bundle the reference names is not compared.
    Events(TypeRef<'i>),
    /// Items of any type.
    AnyEvents,
    /// Samples of a series without axes beside time.
    Samples(SamplesTaken<'i>),
    /// A bank of digital signals, whatever signals it has.
    Signals,
}

/// The samples an input takes.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct SamplesTaken<'i> {
    /// The elements, any one of them. None: any element. A complex number is an element of two parts, I first.
    pub elements: RefVec<'i, ElementDesc>,
    /// The fewest channels, 1 and up.
    pub channels_min: u32,
    /// The most channels.
    pub channels_max: u32,
    /// The unit of a value, compared by crate and path. None: any, also none.
    pub unit: Option<TypeRef<'i>>,
}

/// An output of a pipeline.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct OutputPort<'i> {
    /// Its name, unique among the outputs: `bytes`. The key of its track is made of it.
    pub name: &'i str,
    /// Its name for a person.
    pub label: &'i str,
    /// What it gives.
    pub gives: Gives<'i>,
    /// Whether it can be off.
    pub optional: bool,
    /// Whether it is on where nobody said so. An output that is not optional is on.
    pub on: bool,
    /// Where its lane goes and how it starts.
    pub hints: TrackHints,
    /// How its items are shown; none shows them field by field.
    pub look: Option<Look<'i>>,
}

/// What an output gives.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Gives<'i> {
    /// Items of this type.
    Events(TypeRef<'i>),
    /// Samples. Their element, unit and rate follow from the input and the settings, so the plan says them.
    Samples,
    /// A bank of digital signals. The plan says which.
    Signals,
}
