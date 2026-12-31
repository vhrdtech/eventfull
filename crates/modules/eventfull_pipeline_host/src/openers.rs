//! What an app opens for a source, after the person agreed to it.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};

use eventfull_module_api::{GroupValueOwned, SettingsGroupOwned};
use eventfull_module_host::GroupModel;
use eventfull_pipeline::Opens;
use eventfull_pipeline_api::{OPENED_BYTES_MAX, OpenedOwned, OpenedPartOwned, PipelineInfoOwned, PlanOwned, RequestOwned};
use ww_self::{FieldsValueOwned, ValueOwned};

use crate::HostError;

/// A part of the app that opens something a module cannot open itself, such as a network card or a USB bus.
pub trait Opener: Send + Sync + 'static {
    /// Its id, which a module asks for in its permissions: `org.example.capture`.
    fn id(&self) -> &str;

    /// Begins to open `values`, which the person set, with `options` of the module. It returns at once: the stream says when
    /// it is open, or why not, as asking for a password may take long.
    ///
    /// `options` come from the module, so nothing of them is trusted: they are read as a type of the opener's own, never
    /// passed on as a command line. They widen nothing: what is opened is `values` alone.
    fn open(&self, values: &[String], options: &[u8]) -> Box<dyn OpenedStream>;
}

/// Something that an [Opener] opens, or is about to.
///
/// Dropping it ends all of it at once, a helper with rights and a question to the person included. So does the end of the
/// app: a helper ends by itself once nobody reads it any more.
pub trait OpenedStream: Send {
    /// What happened: [OpenedOwned::Open], then bytes and losses, last [OpenedOwned::End], after which it is not asked again.
    /// It is asked only when the module has room for the answer; what is lost meanwhile is counted and told.
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<OpenedOwned>;

    /// Ends it, also while it opens. What was read by now still comes, then the end.
    fn stop(&mut self);
}

/// One thing that is opened for a source, as the person is asked about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToOpen {
    /// The id of the opener.
    pub opener: String,
    /// The settings group and the field that say what is opened.
    pub setting: (String, String),
    /// The values of the setting: `eth0`.
    pub values: Vec<String>,
}

/// The openers of the app, and what the person agreed to for one job.
#[derive(Clone, Default)]
pub struct Openers {
    openers: Vec<Arc<dyn Opener>>,
    groups: Vec<SettingsGroupOwned>,
    agreed: Vec<ToOpen>,
}

impl fmt::Debug for Openers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ids: Vec<&str> = self.openers.iter().map(|opener| opener.id()).collect();
        f.debug_struct("Openers")
            .field("openers", &ids)
            .field("agreed", &self.agreed)
            .finish_non_exhaustive()
    }
}

/// Why nothing is opened. No program was asked to open anything.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum OpenRefused {
    /// The app has no opener of this id.
    NoOpener(String),
    /// The person did not grant it to the module.
    NotGranted(String),
    /// The setting names nothing, or nothing that can be opened.
    Setting {
        /// The settings group.
        group: String,
        /// The field.
        field: String,
    },
    /// The person agreed to something else than would be opened now.
    NotAgreed,
}

impl fmt::Display for OpenRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoOpener(id) => write!(f, "this app cannot open what the module asks for ({id})"),
            Self::NotGranted(id) => write!(f, "the module is not allowed to ask for it ({id})"),
            Self::Setting { group, field } => write!(f, "the setting {field} of {group} does not say what to open"),
            Self::NotAgreed => f.write_str("it would open something else than was agreed to"),
        }
    }
}

impl std::error::Error for OpenRefused {}

impl Openers {
    /// `openers` of the app, for a module with these settings `groups`, as its shape has them. Nothing is agreed to yet.
    pub fn new(openers: Vec<Arc<dyn Opener>>, groups: Vec<SettingsGroupOwned>) -> Self {
        Self { openers, groups, agreed: Vec::new() }
    }

    /// The same once the person agreed to `agreed` for this start, which the app showed with [to_open](Self::to_open) and
    /// what each opener lets the module see.
    #[must_use]
    pub fn agreed(self, agreed: Vec<ToOpen>) -> Self {
        Self { agreed, ..self }
    }

    /// What a job of the source `info` with these settings opens. Nothing is opened.
    ///
    /// # Errors
    ///
    /// The app lacks an opener, or a setting names nothing.
    pub fn to_open(&self, info: &PipelineInfoOwned, settings: &[GroupValueOwned]) -> Result<Vec<ToOpen>, OpenRefused> {
        let Some(source) = &info.source else { return Ok(Vec::new()) };
        let of = |opens: &eventfull_pipeline_api::OpensOwned| {
            if self.opener(&opens.opener).is_none() {
                return Err(OpenRefused::NoOpener(opens.opener.clone()));
            }
            let values = self.values(settings, (&opens.group, &opens.field));
            let values = values.filter(|values| !values.is_empty() && values.iter().all(|value| !value.is_empty()));
            let values = values.ok_or_else(|| OpenRefused::Setting { group: opens.group.clone(), field: opens.field.clone() })?;
            Ok(ToOpen {
                opener: opens.opener.clone(),
                setting: (opens.group.clone(), opens.field.clone()),
                values,
            })
        };
        source.opens.iter().map(of).collect()
    }

    fn opener(&self, id: &str) -> Option<&Arc<dyn Opener>> {
        self.openers.iter().find(|opener| opener.id() == id)
    }

    /// The texts of a field: one text, or a list of them.
    fn values(&self, settings: &[GroupValueOwned], (group, field): (&str, &str)) -> Option<Vec<String>> {
        let model = GroupModel::read(self.groups.iter().find(|of| of.id == group)?).ok()?;
        let value = &settings.iter().find(|of| of.group == group)?.value;
        let value = ValueOwned::des_shrink_wrap_dyn(value, model.ty(), model.bundle()).ok()?;
        let ValueOwned::Struct { fields: FieldsValueOwned::Named(fields), .. } = value else {
            return None;
        };
        let text = |value: ValueOwned| match value {
            ValueOwned::String(text) => Some(text),
            _ => None,
        };
        match fields.into_iter().find(|(name, _)| name == field)?.1 {
            ValueOwned::Vec(values) => values.into_iter().map(text).collect(),
            value => text(value).map(|value| vec![value]),
        }
    }

    /// What is opened for the job of `request`, checked and not opened yet.
    ///
    /// # Errors
    ///
    /// What [to_open](Self::to_open) refuses, a module that `may_open` it not, or anything else than was agreed to.
    pub(crate) fn check(
        &self,
        info: &PipelineInfoOwned,
        request: &RequestOwned,
        may_open: impl Fn(&str) -> bool,
    ) -> Result<Vec<ToOpen>, HostError> {
        let to_open = self.to_open(info, &request.settings).map_err(HostError::Open)?;
        if let Some(not) = to_open.iter().find(|one| !may_open(&one.opener)) {
            return Err(HostError::Open(OpenRefused::NotGranted(not.opener.clone())));
        }
        if to_open != self.agreed {
            return Err(HostError::Open(OpenRefused::NotAgreed));
        }
        Ok(to_open)
    }

    /// Opens `to_open` with the options of `plan`.
    pub(crate) fn open(&self, to_open: Vec<ToOpen>, plan: &PlanOwned) -> Opening {
        let options = |at: usize| {
            let of = plan.options.iter().find(|options| usize::from(options.opens) == at);
            of.map(|options| options.options.as_slice()).unwrap_or_default()
        };
        let mut shown = Vec::new();
        let parts = to_open.into_iter().enumerate().map(|(at, what)| {
            let stream = self.opener(&what.opener).map(|opener| opener.open(&what.values, options(at)));
            let state = if stream.is_some() {
                OpenState::Opens
            } else {
                OpenState::Over(None)
            };
            shown.push(OpenView { what, state });
            stream
        });
        let parts = parts.collect();
        Opening { parts, shown: Shown(Arc::new(Mutex::new(shown))), next: 0 }
    }
}

/// How something is that was opened for a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenView {
    /// What it is.
    pub what: ToOpen,
    /// How it is.
    pub state: OpenState,
}

/// Whether something is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenState {
    /// It is about to open, or waits for the person.
    Opens,
    /// It is open, and what it reads goes to the module.
    Open,
    /// It is over, and why where it did not end as it was asked to.
    Over(Option<String>),
}

/// How all of it is, for the view of the job.
#[derive(Clone)]
pub(crate) struct Shown(Arc<Mutex<Vec<OpenView>>>);

impl Shown {
    pub(crate) fn view(&self) -> Vec<OpenView> {
        self.lock().clone()
    }

    fn set(&self, at: usize, state: OpenState) {
        if let Some(view) = self.lock().get_mut(at) {
            view.state = state;
        }
    }

    /// Nothing panics while it is held.
    fn lock(&self) -> MutexGuard<'_, Vec<OpenView>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// All that is open for one job. Dropped, it ends all of it.
pub(crate) struct Opening {
    /// None once it is over
    parts: Vec<Option<Box<dyn OpenedStream>>>,
    shown: Shown,
    /// Which one is asked first, so that none keeps the others waiting
    next: usize,
}

impl Opening {
    pub(crate) fn shown(&self) -> Shown {
        self.shown.clone()
    }

    pub(crate) fn is_over(&self) -> bool {
        self.parts.iter().all(Option::is_none)
    }
}

impl Opens for Opening {
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<OpenedPartOwned>> {
        let count = self.parts.len();
        for at in (self.next..count).chain(0..self.next.min(count)) {
            let Some(part) = self.parts.get_mut(at) else { continue };
            let Some(stream) = part else { continue };
            let Poll::Ready(news) = stream.poll_next(cx) else { continue };
            // the contract has no empty bytes, and the module no way to tell more than this at once
            let news = match news {
                OpenedOwned::Bytes(bytes) if bytes.is_empty() || bytes.len() > OPENED_BYTES_MAX => {
                    OpenedOwned::End { error: Some("The app read it wrongly.".to_owned()) }
                }
                news => news,
            };
            match &news {
                OpenedOwned::Open => self.shown.set(at, OpenState::Open),
                OpenedOwned::End { error } => {
                    self.shown.set(at, OpenState::Over(error.clone()));
                    *part = None;
                }
                _ => {}
            }
            self.next = at.saturating_add(1);
            let opens = u16::try_from(at).unwrap_or(u16::MAX);
            return Poll::Ready(Some(OpenedPartOwned { opens, news }));
        }
        if self.is_over() { Poll::Ready(None) } else { Poll::Pending }
    }

    fn stop(&mut self) {
        self.parts.iter_mut().flatten().for_each(|stream| stream.stop());
    }
}
