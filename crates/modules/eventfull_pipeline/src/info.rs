//! What a pipeline says about itself.

use eventfull_core::TrackHints;
use eventfull_feed_api::BundleOwned;
use eventfull_look::LookOwned;
use eventfull_pipeline_api::{
    GivesOwned, InputPortOwned, OpensOwned, OutputPortOwned, PipelineInfoOwned, SamplesTakenOwned, SourceInfoOwned, TakesOwned,
};
use ww_tape::samples::Scalar;
use ww_tape::{ElementDesc, TypeRefOwned};

use crate::{Item, ItemType};

/// What a pipeline says about itself: its name, the tracks it takes and the tracks it gives. The first input is
/// `Port(0)`, and so is the first output.
#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    pub(crate) info: PipelineInfoOwned,
    pub(crate) bundles: Vec<BundleOwned>,
}

impl Info {
    /// A pipeline without inputs and outputs. `id` is unique in the module: lower-case letters, digits, `-` and `_`.
    pub fn new(id: &str, label: &str, about: &str) -> Self {
        Self {
            info: PipelineInfoOwned {
                id: id.to_owned(),
                label: label.to_owned(),
                about: about.to_owned(),
                menu: "Other".to_owned(),
                settings: Vec::new(),
                inputs: Vec::new(),
                outputs: Vec::new(),
                ports_by_settings: false,
                source: None,
            },
            bundles: Vec::new(),
        }
    }

    /// In the group `menu` of the menu: `Decoders`.
    #[must_use]
    pub fn menu(mut self, menu: &str) -> Self {
        menu.clone_into(&mut self.info.menu);
        self
    }

    /// With an input that takes one track of `T`.
    #[must_use]
    pub fn takes<T: Item>(self, name: &str, label: &str) -> Self {
        self.input(name, label, vec![TakesOwned::Events(T::ty().reference())])
    }

    /// With an input that takes one track of items of any type.
    #[must_use]
    pub fn takes_any(self, name: &str, label: &str) -> Self {
        self.input(name, label, vec![TakesOwned::AnyEvents])
    }

    /// With an input that takes one track of samples: [iq], [samples_of].
    #[must_use]
    pub fn takes_samples(self, name: &str, label: &str, samples: SamplesTakenOwned) -> Self {
        self.input(name, label, vec![TakesOwned::Samples(samples)])
    }

    /// With an input that takes one bank of digital signals. [Planning::only](crate::Planning::only) picks some of them.
    #[must_use]
    pub fn takes_signals(self, name: &str, label: &str) -> Self {
        self.input(name, label, vec![TakesOwned::Signals])
    }

    /// With an input that takes one track of any of `takes`.
    #[must_use]
    pub fn input(mut self, name: &str, label: &str, takes: Vec<TakesOwned>) -> Self {
        self.info.inputs.push(InputPortOwned {
            name: name.to_owned(),
            label: label.to_owned(),
            takes,
            tracks_min: 1,
            tracks_max: 1,
        });
        self
    }

    /// The input named last takes `min` to `max` tracks.
    #[must_use]
    pub fn tracks(mut self, min: u16, max: u16) -> Self {
        if let Some(input) = self.info.inputs.last_mut() {
            (input.tracks_min, input.tracks_max) = (min, max);
        }
        self
    }

    /// A [source](crate::Source): it takes nothing in.
    #[must_use]
    pub fn source(mut self) -> Self {
        self.info.source.get_or_insert_with(|| SourceInfoOwned { opens: Vec::new() });
        self
    }

    /// A source for which the app opens what the person set in `field` of the settings group `group`. `opener` is the id of
    /// the app's part that opens it; the module asks for it as a permission too, in [Module::needs](crate::Module::needs).
    #[must_use]
    pub fn opens(self, opener: &str, group: &str, field: &str) -> Self {
        let mut info = self.source();
        if let Some(source) = &mut info.info.source {
            source.opens.push(OpensOwned {
                opener: opener.to_owned(),
                group: group.to_owned(),
                field: field.to_owned(),
            });
        }
        info
    }

    /// With an output of items `T`, shown by `look`.
    #[must_use]
    pub fn gives<T: Item>(self, name: &str, label: &str, look: LookOwned) -> Self {
        let ty = T::ty();
        self.defined(&ty).output(name, label, GivesOwned::Events(ty.reference()), Some(look))
    }

    /// With an output of items of a type that `bundle` defines, for a pipeline that is made while the app runs.
    #[must_use]
    pub fn gives_type(mut self, name: &str, label: &str, ty: TypeRefOwned, bundle: Vec<u8>, look: Option<LookOwned>) -> Self {
        self.add_bundle(BundleOwned { hash: ty.bundle.clone(), bytes: bundle });
        self.output(name, label, GivesOwned::Events(ty), look)
    }

    /// With an output of samples. [Pipeline::plan](crate::Pipeline::plan) says their type and rate.
    #[must_use]
    pub fn gives_samples(self, name: &str, label: &str) -> Self {
        self.output(name, label, GivesOwned::Samples, None)
    }

    /// With an output that is a bank of digital signals. [Planning::bank](crate::Planning::bank) says which.
    #[must_use]
    pub fn gives_signals(self, name: &str, label: &str) -> Self {
        self.output(name, label, GivesOwned::Signals, None)
    }

    /// The settings groups `ids`, for a pipeline that is made while the app runs. One with a type has the group of its
    /// settings.
    #[must_use]
    pub fn settings(mut self, ids: &[&str]) -> Self {
        self.info.settings = ids.iter().map(|id| (*id).to_owned()).collect();
        self
    }

    /// Its settings decide what goes in and comes out, as [Make::describe](crate::Make::describe) says.
    #[must_use]
    pub fn ports_by_settings(mut self) -> Self {
        self.info.ports_by_settings = true;
        self
    }

    /// The output named last can be off, and is `on` where nobody said so.
    #[must_use]
    pub fn optional(mut self, on: bool) -> Self {
        if let Some(output) = self.info.outputs.last_mut() {
            (output.optional, output.on) = (true, on);
        }
        self
    }

    /// Where the lane of the output named last goes.
    #[must_use]
    pub fn hints(mut self, hints: TrackHints) -> Self {
        if let Some(output) = self.info.outputs.last_mut() {
            output.hints = hints;
        }
        self
    }

    fn output(mut self, name: &str, label: &str, gives: GivesOwned, look: Option<LookOwned>) -> Self {
        self.info.outputs.push(OutputPortOwned {
            name: name.to_owned(),
            label: label.to_owned(),
            gives,
            optional: false,
            on: true,
            hints: TrackHints::default(),
            look,
        });
        self
    }

    fn defined(mut self, ty: &ItemType) -> Self {
        self.add_bundle(BundleOwned { hash: ty.hash.to_vec(), bytes: ty.bundle.to_vec() });
        self
    }

    fn add_bundle(&mut self, bundle: BundleOwned) {
        if self.bundles.iter().all(|held| held.hash != bundle.hash) {
            self.bundles.push(bundle);
        }
    }
}

/// Samples of complex numbers, one channel, I first: of 8, 16 or 32 bits or `f32`.
pub fn iq() -> SamplesTakenOwned {
    let scalars = [Scalar::I8, Scalar::I16, Scalar::I32, Scalar::F32];
    samples_of(scalars.map(|scalar| ElementDesc::of_scalar(scalar, 2)).to_vec(), 1)
}

/// Samples of one of `elements`, of any where there is none, with at most `channels_max` channels.
pub fn samples_of(elements: Vec<ElementDesc>, channels_max: u32) -> SamplesTakenOwned {
    SamplesTakenOwned { elements, channels_min: 1, channels_max, unit: None }
}
