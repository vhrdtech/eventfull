//! What a series operation keeps: the operation, the span of the input, the result's instance and label.

use eventfull_time::TickSpan;
use shrink_wrap::prelude::*;

use crate::Op;

/// The settings of one result: a rerun with other settings is another run.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Settings<'i> {
    /// What the result's samples are made of.
    pub op: Op,
    /// The stretch of the inputs read, on their clock: samples outside it are left out. None: all of them.
    pub span: Option<TickSpan>,
    /// Which of several results of one operation over one input this is: 0 the first, any other number a series of
    /// its own beside it ([derived_dimensions](eventfull_store::describe::derived_dimensions)).
    pub instance: u32,
    /// The result track's label, its lane's title: "left". None: the input's label and the operation's name.
    pub label: Option<&'i str>,
}

/// Why settings are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsError {
    /// The operation is one of a newer version.
    Op,
    /// The span is empty.
    Span,
    /// The label is empty or more than [LABEL_LEN_MAX](eventfull_follow::LABEL_LEN_MAX) bytes.
    Label,
}

impl core::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Op => f.write_str("an operation of a newer version"),
            Self::Span => f.write_str("the span is empty"),
            Self::Label => f.write_str("the label: empty or more than 64 bytes"),
        }
    }
}

impl std::error::Error for SettingsError {}

impl SettingsOwned {
    /// `op` over the whole input.
    pub fn of(op: Op) -> Self {
        Self { op, span: None, instance: 0, label: None }
    }

    /// Channel `channel`, from 0, of the whole input.
    pub fn channel(channel: u32) -> Self {
        Self::of(Op::Channel(channel))
    }

    /// Refused when a field is out of its range.
    pub fn check(&self) -> Result<(), SettingsError> {
        if matches!(self.op, Op::Unknown(_)) {
            return Err(SettingsError::Op);
        }
        if self.span.is_some_and(|s| s.start() >= s.end()) {
            return Err(SettingsError::Span);
        }
        if self.label.as_deref().is_some_and(|l| !eventfull_follow::label_in_range(l)) {
            return Err(SettingsError::Label);
        }
        Ok(())
    }
}
