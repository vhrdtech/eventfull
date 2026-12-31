//! What a module says about itself.

use std::sync::OnceLock;

use eventfull_module_api::{
    Contract, EntryOwned, GrantedOwned, Module, NeedsOwned, PermissionKindOwned, ReportOwned, ServedOwned, SettingsGroupOwned, ShapeOwned,
};
use shrink_wrap::Error as WireError;
use shrink_wrap::prelude::*;
use wire_weaver::CallContext;
use wire_weaver::call::{Error, ErrorKind, ItemStream};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::Group;
use crate::group::describe;

/// What a module says about itself beside what its contract asks, and what the person granted it.
#[derive(Debug)]
pub struct About {
    shape: ShapeOwned,
    /// Settings groups of its own.
    groups: Vec<Result<SettingsGroupOwned, WireError>>,
    /// What the host said the person granted, once.
    granted: OnceLock<GrantedOwned>,
}

impl About {
    /// A module without settings. `id` is unique, as a reverse domain: `tech.vhrd.mf4`. `licence` is an SPDX expression.
    pub fn new(id: &str, label: &str, version: &str, licence: &str) -> Self {
        Self {
            shape: ShapeOwned {
                module: id.to_owned(),
                label: label.to_owned(),
                version: version.to_owned(),
                licence: licence.to_owned(),
                serves: Vec::new(),
                groups: Vec::new(),
                needs: NeedsOwned::default(),
                entries: Vec::new(),
            },
            groups: Vec::new(),
            granted: OnceLock::new(),
        }
    }

    /// With the settings group `G`.
    #[must_use]
    pub fn group<G: Group>(mut self) -> Self {
        self.groups.push(describe::<G>());
        self
    }

    /// With what it needs from the PC.
    #[must_use]
    pub fn needs(mut self, needs: NeedsOwned) -> Self {
        self.shape.needs = needs;
        self
    }

    /// With `entry` in the menus of the app. Its id must be unique in the module.
    #[must_use]
    pub fn entry(mut self, entry: EntryOwned) -> Self {
        self.shape.entries.push(entry);
        self
    }

    /// What the person granted of what it needs. Nothing before the host said it.
    pub fn granted(&self) -> &[PermissionKindOwned] {
        self.granted.get().map_or(&[], |granted| &granted.permissions)
    }

    /// The shape of the module that serves `contract` and says `entries` there: its formats, its steps. A group that
    /// `named` has and the module does not comes from `shared`.
    ///
    /// # Errors
    ///
    /// Entries or defaults that cannot be written as bytes, such as a list that is too long.
    pub fn shape<'a>(
        &self,
        contract: &Contract,
        entries: &impl SerializeShrinkWrapOwned,
        named: impl IntoIterator<Item = &'a String>,
        shared: impl Fn(&str) -> Option<Result<SettingsGroupOwned, WireError>>,
    ) -> Result<ShapeOwned, WireError> {
        let mut groups = self.groups.iter().cloned().collect::<Result<Vec<_>, _>>()?;
        for id in named {
            if !groups.iter().any(|group| group.id == *id)
                && let Some(group) = shared(id)
            {
                groups.push(group?);
            }
        }
        let served = ServedOwned {
            contract: FullVersionOwned { crate_id: contract.id.to_owned(), version: contract_version() },
            wire: contract.wire,
            about: entries.to_ww_bytes_owned()?,
        };
        Ok(ShapeOwned { serves: vec![served], groups, ..self.shape.clone() })
    }
}

/// The version of the contract's crate, which is that of this one: they are released together. It is only shown.
fn contract_version() -> VersionOwned {
    let part = |text: &str| text.parse().unwrap_or_default();
    VersionOwned::new(
        part(env!("CARGO_PKG_VERSION_MAJOR")),
        part(env!("CARGO_PKG_VERSION_MINOR")),
        part(env!("CARGO_PKG_VERSION_PATCH")),
    )
}

/// A module of any contract, as its kit has it.
pub trait Describes: Send + Sync {
    /// What it says about itself beside its contract.
    fn about(&self) -> &About;

    /// All it says about itself.
    ///
    /// # Errors
    ///
    /// As [About::shape].
    fn shape(&self) -> Result<ShapeOwned, WireError>;
}

/// The module level of a contract, answered for the module in it. Its calls are short, so it never reports.
#[derive(Debug)]
pub struct Level<'a, M>(pub &'a M);

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl<M: Describes> Module for Level<'_, M> {
    async fn shape(&self, _: &CallContext) -> Result<ShapeOwned, Error> {
        let shape = self.0.shape();
        shape.map_err(|e| Error::new(ErrorKind::Internal, format!("the shape cannot be written: {e:?}")))
    }

    async fn granted(&self, _: &CallContext, granted: GrantedOwned) -> Result<(), Error> {
        let told = self.0.about().granted.set(granted);
        told.map_err(|_twice| Error::denied("the permissions were told before"))
    }

    /// No report: a job is many short calls, each with its own answer on how far it is.
    async fn progress(&self, _: &CallContext) -> Result<ItemStream<ReportOwned>, Error> {
        Ok(Box::pin(futures_lite::stream::pending()))
    }

    async fn settled(&self, _: &CallContext) -> Result<(), Error> {
        Ok(())
    }
}
