//! The pipelines of a module nobody vouches for.

use eventfull_feed_api::{BUNDLES_BYTES_MAX, BUNDLES_MAX, Bundle};
use eventfull_module_api::{LABEL_MAX, PermissionKind, Shape, is_id};
use eventfull_table_api::entry::{self, Entry, EntryPart, ensure, is_entry_id};
use eventfull_table_api::{EntriesError, is_text};
use shrink_wrap::prelude::*;
use ww_tape::TypeRef;

use crate::{
    CONTRACT, FIELD_MAX, Gives, InputPort, OPENS_MAX, OutputPort, PORTS_MAX, PipelineInfo, Pipelines, SamplesTaken, TAKES_MAX,
    TRACKS_IN_MAX, Takes,
};

impl<'i> Pipelines<'i> {
    /// The pipelines a module's checked shape names, checked too. Every settings group they name is in the shape.
    ///
    /// # Errors
    ///
    /// The module serves no pipelines, or the first thing that is wrong with them.
    pub fn of(shape: &Shape<'i>) -> Result<Self, EntriesError> {
        let pipelines = Self::read(entry::about(shape, &CONTRACT)?)?;
        for (at, pipeline) in pipelines.pipelines.iter().enumerate() {
            let pipeline = pipeline?;
            pipeline.entry().check_groups(at, shape)?;
            for opens in pipeline.source.iter().flat_map(|source| source.opens.iter()) {
                let opener = opens?.opener;
                let mut asked = shape.needs.permissions.iter();
                let asks = asked.any(|one| one.is_ok_and(|one| one.kind == PermissionKind::Opener(opener)));
                ensure(asks, at, EntryPart::Source)?;
            }
        }
        Ok(pipelines)
    }

    /// The pipelines in `bytes`, checked: every entry decodes, counts and lengths are within the limits, names have their
    /// forms, texts are safe to show, and the type of each output has its definition. A bundle is not opened here.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with them.
    pub fn read(bytes: &'i [u8]) -> Result<Self, EntriesError> {
        entry::check_size(bytes, 1)?;
        let pipelines = Pipelines::from_ww_bytes(bytes)?;
        entry::check_size(bytes, pipelines.pipelines.len())?;
        pipelines.check_bundles()?;
        for (at, pipeline) in pipelines.pipelines.iter().enumerate() {
            let pipeline = pipeline?;
            pipeline.check(at, &pipelines)?;
            for earlier in pipelines.pipelines.iter().take(at) {
                if earlier?.id == pipeline.id {
                    return Err(EntriesError::Twice { at });
                }
            }
        }
        Ok(pipelines)
    }

    fn check_bundles(&self) -> Result<(), EntriesError> {
        let too_much = || EntriesError::Malformed(shrink_wrap::Error::LenTooLong);
        if self.bundles.len() > BUNDLES_MAX {
            return Err(too_much());
        }
        let mut bytes = 0_usize;
        for bundle in self.bundles.iter() {
            bytes = bytes.saturating_add(bundle?.bytes.len());
        }
        if bytes > BUNDLES_BYTES_MAX { Err(too_much()) } else { Ok(()) }
    }

    /// Whether the bundle that `ty` names is among [bundles](Self::bundles).
    fn defines(&self, ty: &TypeRef<'_>) -> bool {
        let same = |bundle: Bundle<'_>| bundle.hash.iter().eq(ty.bundle.iter());
        self.bundles.iter().any(|bundle| bundle.is_ok_and(same))
    }
}

impl<'i> PipelineInfo<'i> {
    const fn entry(&self) -> Entry<'_, 'i> {
        Entry {
            id: self.id,
            label: self.label,
            about: self.about,
            settings: &self.settings,
        }
    }

    fn check(&self, at: usize, all: &Pipelines<'_>) -> Result<(), EntriesError> {
        self.entry().check(at)?;
        ensure(is_text(self.menu, LABEL_MAX), at, EntryPart::Menu)?;
        ensure(self.inputs.len() <= PORTS_MAX, at, EntryPart::Inputs)?;
        let mut tracks = 0_usize;
        for (n, input) in self.inputs.iter().enumerate() {
            let input = input?;
            tracks = tracks.saturating_add(usize::from(input.tracks_max));
            let new = !self.inputs.iter().take(n).any(|i| i.is_ok_and(|i| i.name == input.name));
            ensure(new && input.is_right()?, at, EntryPart::Inputs)?;
        }
        ensure(tracks <= TRACKS_IN_MAX, at, EntryPart::Inputs)?;
        ensure((1..=PORTS_MAX).contains(&self.outputs.len()), at, EntryPart::Outputs)?;
        for (n, output) in self.outputs.iter().enumerate() {
            let output = output?;
            let new = !self.outputs.iter().take(n).any(|o| o.is_ok_and(|o| o.name == output.name));
            ensure(new && output.is_right(all), at, EntryPart::Outputs)?;
        }
        if let Some(source) = &self.source {
            ensure(self.inputs.is_empty(), at, EntryPart::Inputs)?;
            ensure(source.opens.len() <= OPENS_MAX, at, EntryPart::Source)?;
            for (n, opens) in source.opens.iter().enumerate() {
                let opens = opens?;
                let new = !source.opens.iter().take(n).any(|o| o == Ok(opens.clone()));
                let named = is_id(opens.opener) && self.settings.iter().any(|group| group == Ok(opens.group));
                ensure(new && named && is_text(opens.field, FIELD_MAX), at, EntryPart::Source)?;
            }
        }
        Ok(())
    }
}

impl InputPort<'_> {
    fn is_right(&self) -> Result<bool, EntriesError> {
        let mut right = is_entry_id(self.name)
            && is_text(self.label, LABEL_MAX)
            && self.tracks_max > 0
            && self.tracks_min <= self.tracks_max
            && (1..=TAKES_MAX).contains(&self.takes.len());
        for takes in self.takes.iter() {
            right = right
                && match takes? {
                    Takes::Events(ty) => is_type(&ty),
                    Takes::AnyEvents | Takes::Signals => true,
                    Takes::Samples(samples) => samples.is_right()?,
                    Takes::Unknown(_) => false,
                };
        }
        Ok(right)
    }
}

impl SamplesTaken<'_> {
    fn is_right(&self) -> Result<bool, EntriesError> {
        for element in self.elements.iter() {
            element?;
        }
        Ok(self.elements.len() <= TAKES_MAX
            && (1..=self.channels_max).contains(&self.channels_min)
            && self.unit.as_ref().is_none_or(is_type))
    }
}

impl OutputPort<'_> {
    fn is_right(&self, all: &Pipelines<'_>) -> bool {
        let gives = match &self.gives {
            Gives::Events(ty) => is_type(ty) && all.defines(ty),
            Gives::Samples | Gives::Signals => true,
            Gives::Unknown(_) => false,
        };
        let shown = self.look.as_ref().is_none_or(|look| look.check().is_ok());
        is_entry_id(self.name) && is_text(self.label, LABEL_MAX) && (self.on || self.optional) && gives && shown
    }
}

/// The bytes of a crate's name or a type's path.
const TYPE_NAME_MAX: usize = 255;

/// Whether `ty` names a type.
fn is_type(ty: &TypeRef<'_>) -> bool {
    is_text(ty.krate.crate_id, TYPE_NAME_MAX) && is_text(ty.path, TYPE_NAME_MAX)
}
