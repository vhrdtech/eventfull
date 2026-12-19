//! An endpoint picked by id or name, and a format picked from those the device takes.

use std::fmt;

use eventfull_audio_in::{EndpointOwned, Format, Presence, SampleKind};

/// What a caller asks of a format; each field left out takes the best the device offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FormatAsk {
    /// Frames a second.
    pub rate: Option<u32>, // spirit-level: allow(C0033) a command-line value, turned into the format's Rate
    /// Channels.
    pub channels: Option<u16>,
    /// Valid bits and container bits.
    pub bits: Option<(u8, u8)>,
    /// Float rather than integer samples.
    pub float: Option<bool>,
}

/// Why no endpoint or format could be picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChooseError {
    /// No endpoint has the id or a name containing the text.
    NoEndpoint {
        /// What was asked.
        asked: String,
    },
    /// Several endpoints' names contain the text.
    SeveralEndpoints {
        /// What was asked.
        asked: String,
        /// Their ids and names.
        found: Vec<(String, String)>,
    },
    /// No endpoint was named and none is the default.
    NoDefault,
    /// The device takes no format matching the ask.
    NoFormat {
        /// What was asked.
        asked: FormatAsk,
        /// What the device takes.
        accepted: Vec<Format>,
    },
}

impl fmt::Display for ChooseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoEndpoint { asked } => write!(f, "no capture endpoint has the id or a name containing {asked:?}"),
            Self::SeveralEndpoints { asked, found } => {
                write!(f, "{} capture endpoints match {asked:?}; name one by its id:", found.len())?;
                found.iter().try_for_each(|(id, name)| write!(f, "\n  {id}  {name}"))
            }
            Self::NoDefault => write!(f, "no capture endpoint is the default; name one with --endpoint"),
            Self::NoFormat { asked, accepted } => {
                write!(f, "the device takes no format with {}; it takes:", describe(asked))?;
                accepted.iter().try_for_each(|format| write!(f, "\n  {format}"))
            }
        }
    }
}

impl std::error::Error for ChooseError {}

fn describe(ask: &FormatAsk) -> String {
    let mut parts = Vec::new();
    if let Some(rate) = ask.rate {
        parts.push(format!("{rate} Hz"));
    }
    if let Some(channels) = ask.channels {
        parts.push(format!("{channels} ch"));
    }
    if let Some((valid, container)) = ask.bits {
        parts.push(format!("{valid}/{container} bits"));
    }
    if let Some(float) = ask.float {
        parts.push(if float { "float" } else { "int" }.to_owned());
    }
    if parts.is_empty() { "anything".to_owned() } else { parts.join(" ") }
}

/// The endpoint whose id is `asked`, else the one whose name or device name contains it (any case); the default
/// endpoint when `asked` is `None`. A present endpoint wins over others that match.
///
/// # Errors
///
/// [ChooseError] naming what matched.
pub fn choose_endpoint(endpoints: &[EndpointOwned], asked: Option<&str>) -> Result<EndpointOwned, ChooseError> {
    let Some(asked) = asked else {
        return endpoints.iter().find(|e| e.default).cloned().ok_or(ChooseError::NoDefault);
    };
    if let Some(e) = endpoints.iter().find(|e| e.id == asked) {
        return Ok(e.clone());
    }
    let lower = asked.to_lowercase();
    let mut found: Vec<&EndpointOwned> = endpoints
        .iter()
        .filter(|e| e.name.to_lowercase().contains(&lower) || e.device.to_lowercase().contains(&lower))
        .collect();
    if found.len() > 1 && found.iter().any(|e| e.presence == Presence::Active) {
        found.retain(|e| e.presence == Presence::Active);
    }
    match found.as_slice() {
        [] => Err(ChooseError::NoEndpoint { asked: asked.to_owned() }),
        [one] => Ok((*one).clone()),
        several => Err(ChooseError::SeveralEndpoints {
            asked: asked.to_owned(),
            found: several.iter().map(|e| (e.id.clone(), e.name.clone())).collect(),
        }),
    }
}

/// The format among `accepted` that matches `ask`: of those, the most channels, integer before float, the most
/// valid bits, the widest container.
///
/// # Errors
///
/// [ChooseError::NoFormat] naming every accepted format.
pub fn choose_format(accepted: &[Format], ask: FormatAsk) -> Result<Format, ChooseError> {
    accepted
        .iter()
        .filter(|f| ask.rate.is_none_or(|rate| f.rate.get() == rate))
        .filter(|f| ask.channels.is_none_or(|channels| f.channels.get() == channels))
        .filter(|f| ask.bits.is_none_or(|(valid, container)| f.valid.get() == valid && f.container.get() == container))
        .filter(|f| ask.float.is_none_or(|float| (f.kind == SampleKind::Float) == float))
        .max_by_key(|f| (f.channels.get(), f.kind == SampleKind::Int, f.valid.get(), f.container.get()))
        .copied()
        .ok_or_else(|| ChooseError::NoFormat { asked: ask, accepted: accepted.to_vec() })
}

#[cfg(test)]
mod tests {
    use eventfull_audio_in::{FakeEndpoint, UMC202HD_ID};

    use super::*;

    fn endpoints() -> Vec<EndpointOwned> {
        let umc = FakeEndpoint::umc202hd().endpoint;
        let mut gone = umc.clone();
        gone.id = "old".to_owned();
        gone.presence = Presence::NotPresent;
        gone.default = false;
        let mut mic = umc.clone();
        mic.id = "mic".to_owned();
        mic.name = "Microphone (Realtek)".to_owned();
        mic.device = "Realtek Audio".to_owned();
        mic.default = false;
        vec![gone, umc, mic]
    }

    #[test]
    fn endpoints_are_found_by_id_name_or_default() {
        let all = endpoints();
        assert_eq!(choose_endpoint(&all, None).expect("the default").id, UMC202HD_ID);
        assert_eq!(choose_endpoint(&all, Some("mic")).expect("by id").id, "mic");
        assert_eq!(choose_endpoint(&all, Some("umc")).expect("the present one").id, UMC202HD_ID);
        assert_eq!(choose_endpoint(&all, Some("Line")).expect("the present one").id, UMC202HD_ID);
        assert!(matches!(choose_endpoint(&all, Some("nothing")), Err(ChooseError::NoEndpoint { .. })));
        assert!(matches!(choose_endpoint(&all, Some("(")), Err(ChooseError::SeveralEndpoints { found, .. }) if found.len() == 2));
    }

    #[test]
    fn the_best_matching_format_is_chosen() {
        let accepted = [
            Format::int(96_000, 2, 16, 16),
            Format::int(96_000, 2, 32, 24),
            Format::float(96_000, 2, 32),
            Format::int(48_000, 2, 32, 24),
        ];
        let at = |rate| FormatAsk { rate: Some(rate), ..FormatAsk::default() };
        assert_eq!(choose_format(&accepted, at(96_000)), Ok(Format::int(96_000, 2, 32, 24)));
        let float = FormatAsk { float: Some(true), ..at(96_000) };
        assert_eq!(choose_format(&accepted, float), Ok(Format::float(96_000, 2, 32)));
        let refused = choose_format(&accepted, at(44_100)).expect_err("no 44.1 kHz");
        assert!(refused.to_string().contains("44100 Hz; it takes:\n  96000 Hz 2 ch int 16/16"), "{refused}");
    }
}
