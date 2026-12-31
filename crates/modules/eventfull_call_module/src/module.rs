//! Calls served as the contract.

use core::fmt;
use std::sync::Arc;

use eventfull_call_api::{
    CONTRACT, CallDoneOwned, CallFaultOwned, CallInfoOwned, CallModule, CalledOwned, Calls as CallList, CallsError, CallsOwned,
};
use eventfull_module_api::{
    EntryOwned, GrantedOwned, Module as ModuleLevel, NeedsOwned, PermissionKindOwned, ReportOwned, Shape, ShapeError, ShapeOwned,
};
use eventfull_module_kit::{About, Describes, Group, Work};
use eventfull_table_api::check_settings;
use shrink_wrap::prelude::*;
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error, ItemStream};

use crate::desk::Calls;
use crate::{Answer, Desk};

/// The function of a call.
type Function = Box<dyn Fn(CalledOwned, Desk) -> Work<Answer> + Send + Sync>;

/// The calls of a module, served as the contract.
///
/// An app calls it as it is. The function of a call runs inside the call, so it ends where it waits when the call is dropped.
pub struct Module {
    about: About,
    functions: Vec<(CallInfoOwned, Function)>,
    calls: Arc<Calls>,
}

impl fmt::Debug for Module {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Module").field("about", &self.about).finish_non_exhaustive()
    }
}

impl Module {
    /// A module without calls. `id` is unique, as a reverse domain: `org.example.counters`. `licence` is an SPDX expression.
    pub fn new(id: &str, label: &str, version: &str, licence: &str) -> Self {
        Self {
            about: About::new(id, label, version, licence),
            functions: Vec::new(),
            calls: Arc::default(),
        }
    }

    /// The module with the call `info`, done by `function`. Its name must be unique in the module, and the menu entries that run it
    /// name it.
    ///
    /// `function` is an `async fn` that takes a [CalledOwned] and a [Desk]. All calls of the module share one thread: it computes for
    /// a tenth of a second at most between two of its waits, and [Desk::report] is one.
    #[must_use]
    pub fn call<F, W>(mut self, info: CallInfoOwned, function: F) -> Self
    where
        F: Fn(CalledOwned, Desk) -> W + Send + Sync + 'static,
        W: Future<Output = Answer> + Send + 'static,
    {
        self.functions.push((info, Box::new(move |called, desk| Box::pin(function(called, desk)))));
        self
    }

    /// The module with a settings group. Each group a call names must be here.
    #[must_use]
    pub fn group<G: Group>(mut self) -> Self {
        self.about = self.about.group::<G>();
        self
    }

    /// The module with what it needs from the PC.
    #[must_use]
    pub fn needs(mut self, needs: NeedsOwned) -> Self {
        self.about = self.about.needs(needs);
        self
    }

    /// The module with `entry` in the menus of the app. Its id must be unique in the module.
    #[must_use]
    pub fn entry(mut self, entry: EntryOwned) -> Self {
        self.about = self.about.entry(entry);
        self
    }

    /// What the person granted of what it needs. Nothing before the host said it.
    pub fn granted(&self) -> &[PermissionKindOwned] {
        self.about.granted()
    }

    /// What its calls are.
    pub fn calls(&self) -> CallsOwned {
        CallsOwned {
            calls: self.functions.iter().map(|(info, _)| info.clone()).collect(),
        }
    }

    /// What the module says about itself, its calls, menu entries and settings groups included, checked as an app does.
    ///
    /// # Errors
    ///
    /// What an app would refuse, such as a menu entry that runs a call without a function.
    pub fn shape(&self) -> Result<ShapeOwned, ModuleFault> {
        let shape = Describes::shape(self)?;
        let bytes = shape.to_ww_bytes_owned()?;
        CallList::of(&Shape::read(&bytes)?)?;
        Ok(shape)
    }

    /// Whether `called` can be given to a function, and which. Nothing is done yet.
    fn function(&self, called: &CalledOwned) -> Result<&Function, CallFaultOwned> {
        let mut functions = self.functions.iter();
        let (info, function) = functions.find(|(info, _)| info.name == called.name).ok_or(CallFaultOwned::NoCall)?;
        let unfit = |why: String| CallFaultOwned::Unfit { why };
        called.check().map_err(|fault| unfit(fault.to_string()))?;
        check_settings(&called.settings, &info.settings).map_err(|breach| unfit(format!("the settings of the call: {breach}")))?;
        Ok(function)
    }
}

impl Describes for Module {
    fn about(&self) -> &About {
        &self.about
    }

    fn shape(&self) -> Result<ShapeOwned, shrink_wrap::Error> {
        self.about.shape(&CONTRACT, &self.calls(), [], |_| None)
    }
}

impl CallModule for Module {
    type Module<'a> = Level<'a>;

    fn module(&self) -> Level<'_> {
        Level(self)
    }

    async fn call(&self, _: &CallContext, called: CalledOwned) -> Result<CallDoneOwned, CallError<CallFaultOwned>> {
        let function = self.function(&called).map_err(|fault| CallError::Api(fault.cleaned()))?;
        let (_running, desk) = self.calls.begin();
        // dropped before `_running`, so the module is settled only when the function is gone
        let answer = function(called, desk).await;
        // cleaned here too: the module's own tests see what a person will
        answer.map(CallDoneOwned::cleaned).map_err(|fault| CallError::Api(fault.cleaned()))
    }
}

/// The module level of a [Module]: with the reports of its calls.
#[derive(Debug)]
pub struct Level<'a>(&'a Module);

impl ModuleLevel for Level<'_> {
    async fn shape(&self, cx: &CallContext) -> Result<ShapeOwned, Error> {
        eventfull_module_kit::Level(self.0).shape(cx).await
    }

    async fn granted(&self, cx: &CallContext, granted: GrantedOwned) -> Result<(), Error> {
        eventfull_module_kit::Level(self.0).granted(cx, granted).await
    }

    #[expect(clippy::unused_async_trait_impl, reason = "the contract is async; this answers at once")]
    async fn progress(&self, _: &CallContext) -> Result<ItemStream<ReportOwned>, Error> {
        Ok(self.0.calls.reports())
    }

    async fn settled(&self, _: &CallContext) -> Result<(), Error> {
        self.0.calls.settled().await;
        Ok(())
    }
}

/// Why no app would take a module: a fault of its author.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ModuleFault {
    /// Its calls or the defaults of its settings can't be written as bytes.
    Unwritten(shrink_wrap::Error),
    /// What it says about itself breaks a rule.
    Shape(ShapeError),
    /// Its calls break a rule, or a menu entry runs one that is not there.
    Calls(CallsError),
}

impl fmt::Display for ModuleFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unwritten(cause) => write!(f, "what the module says about itself can't be written: {cause:?}"),
            Self::Shape(cause) => cause.fmt(f),
            Self::Calls(cause) => cause.fmt(f),
        }
    }
}

// the text of each cause is in this one's already
impl std::error::Error for ModuleFault {}

impl From<shrink_wrap::Error> for ModuleFault {
    fn from(cause: shrink_wrap::Error) -> Self {
        Self::Unwritten(cause)
    }
}

impl From<ShapeError> for ModuleFault {
    fn from(cause: ShapeError) -> Self {
        Self::Shape(cause)
    }
}

impl From<CallsError> for ModuleFault {
    fn from(cause: CallsError) -> Self {
        Self::Calls(cause)
    }
}
