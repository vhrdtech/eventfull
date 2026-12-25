//! A probe: the device opened, not started, and asked format by format what the hardware takes.

use std::time::Duration;

use alsa::ValueOr;
use alsa::pcm::{Access, HwParams, PCM};
use eventfull_audio_in::{ClockOwned, DeclaredRange, Format, Mode, Periods, ProbeOwned, Rate, RefusalOwned, StateOwned, quirks, users};
use exact_units::{Count, Fixed, Nanos};

use super::capture::{open_pcm, reserve_card};
use super::card::{self, Found, refused};
use super::formats::{CARRIED, Carried, LEFT_OUT, format, msbits};
use super::input::Settings;
use super::reserve::Reservation;
use super::shared::Served;
use super::{mixer, shared, state};
use crate::{BACKEND_MMAP, BACKEND_READ};

/// The rates asked, within the card's range: the common ones from 8 kHz to 768 kHz.
const RATES: [u32; 15] = [
    8_000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000, 705_600, 768_000,
];

/// Most channel counts asked of one rate; past it only the card's largest is asked.
const CHANNEL_COUNTS_MAX: u32 = 64;

/// The period a stream runs at unless asked: ALSA has no default of its own.
pub(crate) const PERIOD_DEFAULT: Nanos<u64> = Nanos::new(10_000_000);

/// How the backend reads the card: mmap where the card offers it, else a copy through `snd_pcm_readi`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reading {
    /// Interleaved frames read in place from the mapped buffer.
    Mmap,
    /// Interleaved frames copied out by `snd_pcm_readi`.
    Read,
}

impl Reading {
    /// ALSA's access for it.
    pub(crate) fn access(self) -> Access {
        match self {
            Self::Mmap => Access::MMapInterleaved,
            Self::Read => Access::RWInterleaved,
        }
    }

    /// The backend's name with this access.
    pub(crate) fn backend(self) -> &'static str {
        match self {
            Self::Mmap => BACKEND_MMAP,
            Self::Read => BACKEND_READ,
        }
    }
}

/// How the card is read, from what `space` still allows; `None` for a card that offers non-interleaved access only.
pub(crate) fn reading(space: &HwParams<'_>) -> Option<Reading> {
    [Reading::Mmap, Reading::Read]
        .into_iter()
        .find(|reading| space.test_access(reading.access()).is_ok())
}

/// What the card takes with its access chosen, resampling off; the device is opened, not started.
pub(crate) fn space(pcm: &PCM) -> Result<(HwParams<'_>, Option<Reading>), RefusalOwned> {
    let space = HwParams::any(pcm).map_err(|e| refused(&e))?;
    space.set_rate_resample(false).map_err(|e| refused(&e))?;
    let reading = reading(&space);
    if let Some(reading) = reading {
        space.set_access(reading.access()).map_err(|e| refused(&e))?;
    }
    Ok((space, reading))
}

/// The card's valid bits for `carried`, which ALSA tells only of a committed setup; the container's when it does not
/// tell.
fn valid_bits(pcm: &PCM, space: &HwParams<'_>, carried: &Carried) -> Option<u8> {
    let setup = space.clone();
    setup.set_format(carried.alsa).ok()?;
    pcm.hw_params(&setup).ok()?;
    committed_valid_bits(pcm, carried).ok()
}

/// The valid bits of `pcm`'s committed setup, carried as `carried`: the container's when ALSA does not tell.
pub(crate) fn committed_valid_bits(pcm: &PCM, carried: &Carried) -> alsa::Result<u8> {
    let mut out = alsa::Output::buffer_open()?;
    pcm.dump_hw_setup(&mut out)?;
    let told = out.buffer_string(|bytes| std::str::from_utf8(bytes).ok().and_then(msbits));
    Ok(told.unwrap_or(carried.container.get()))
}

/// The channel counts asked of each rate.
fn channel_counts(min: u32, max: u32) -> Vec<u16> {
    let mut counts: Vec<u32> = (min..=max).take(CHANNEL_COUNTS_MAX as usize).collect();
    if counts.last() != Some(&max) {
        counts.push(max);
    }
    counts.into_iter().filter_map(|count| u16::try_from(count).ok()).collect()
}

/// Every format among the carried ones the card takes, the ranges it declares for them, and the queries asked.
fn accepted(pcm: &PCM, space: &HwParams<'_>) -> (Vec<Format>, Vec<DeclaredRange>, u32) {
    let mut formats = Vec::new();
    let mut declared = Vec::new();
    let mut asked = 0u32;
    for carried in &CARRIED {
        asked = asked.saturating_add(1);
        if space.test_format(carried.alsa).is_err() {
            continue;
        }
        let Some(valid) = valid_bits(pcm, space, carried) else { continue };
        let of_format = space.clone();
        if of_format.set_format(carried.alsa).is_err() {
            continue;
        }
        let (Ok(rate_min), Ok(rate_max), Ok(channels_min), Ok(channels_max)) = (
            of_format.get_rate_min(),
            of_format.get_rate_max(),
            of_format.get_channels_min(),
            of_format.get_channels_max(),
        ) else {
            continue;
        };
        declared.push(DeclaredRange {
            channels_max: Count::new(u16::try_from(channels_max).unwrap_or(u16::MAX)),
            bits_min: Count::new(valid),
            bits_max: Count::new(valid),
            rate_min: Fixed::new(rate_min),
            rate_max: Fixed::new(rate_max),
            kind: Some(carried.kind),
        });
        let counts = channel_counts(channels_min, channels_max);
        for rate in RATES.into_iter().filter(|rate| (rate_min..=rate_max).contains(rate)) {
            let of_rate = of_format.clone();
            asked = asked.saturating_add(1);
            if of_rate.set_rate(rate, ValueOr::Nearest).is_err() {
                continue;
            }
            for &channels in &counts {
                asked = asked.saturating_add(1);
                if of_rate.test_channels(u32::from(channels)).is_ok()
                    && let Some(format) = format(carried, Rate::new(rate), channels, valid)
                {
                    formats.push(format);
                }
            }
        }
    }
    formats.sort_unstable();
    (formats, declared, asked)
}

/// The shortest period the card takes, and the default: 10 ms within the card's range.
pub(crate) fn periods(space: &HwParams<'_>) -> Periods {
    // ALSA tells period times in microseconds.
    let micros = |time: alsa::Result<u32>| {
        time.ok()
            .map(|t| u64::try_from(Duration::from_micros(u64::from(t)).as_nanos()).expect("u32 microseconds fit u64 nanoseconds"))
    };
    let min = micros(space.get_period_time_min()).unwrap_or(0);
    let max = micros(space.get_period_time_max()).unwrap_or(u64::MAX).max(min);
    Periods {
        default: Nanos::new(PERIOD_DEFAULT.get().clamp(min, max)),
        min: Nanos::new(min),
    }
}

/// The names of `channels` channels from the card's channel maps (`FL FR`); empty when the card gives none.
fn channel_names(pcm: &PCM, channels: u16) -> Vec<String> {
    pcm.query_chmaps()
        .map(|(_, map)| map.to_string())
        .map(|text| text.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
        .find(|names| names.len() == usize::from(channels))
        .unwrap_or_default()
}

/// What the card offers that the backend cannot carry as it is, one line each with why.
fn left_out(space: &HwParams<'_>, reading: Option<Reading>) -> Vec<String> {
    if reading.is_none() {
        return vec!["the card offers non-interleaved access only; the contract carries interleaved frames, and interleaving them would copy each sample apart".to_owned()];
    }
    LEFT_OUT
        .iter()
        .filter(|(alsa, _, _)| space.test_format(*alsa).is_ok())
        .map(|(_, name, why)| format!("format {name}: {why}"))
        .collect()
}

/// Opens `found` to ask it. A sound server that has the card open while nobody uses it is asked to let go meanwhile; a
/// card somebody uses is left alone.
fn open(settings: &Settings, found: &Found, served: Option<&Served>) -> Result<(PCM, Option<Reservation>), RefusalOwned> {
    match card::open(&settings.proc, found) {
        Err(RefusalOwned::Held { .. }) if served.is_some_and(|served| is_idle(settings, found, served)) => {
            let (reservation, took) = reserve_card(settings, found)?;
            Ok((open_pcm(settings, found, took)?, reservation))
        }
        opened => opened.map(|pcm| (pcm, None)),
    }
}

/// Whether no other program uses the card of `found`: none records it through the server, a filter of the server itself
/// among them, and none plays through it.
pub(crate) fn is_idle(settings: &Settings, found: &Found, served: &Served) -> bool {
    // A server keeps a card open a while after its last program left: its own session then tells nothing.
    let state = state::state(settings, &found.id.to_string()).map(|state| StateOwned { open: Some(Mode::Shared), ..state });
    !served.filters(found) && state.is_ok_and(|state| users(&state, std::process::id()).is_empty())
}

/// Every format the card takes and what it offers besides.
pub(crate) fn probe(settings: &Settings, id: &str) -> Result<ProbeOwned, RefusalOwned> {
    let proc = &settings.proc;
    let found = card::find(proc, id)?;
    // Read before the device is opened: a sound server lets go of it then.
    let served = shared::served(settings);
    let endpoint = card::describe(proc, &settings.sys, &found, served.as_ref());
    let (pcm, reservation) = open(settings, &found, served.as_ref())?;
    let (space, reading) = space(&pcm)?;
    let (formats, declared, asked) = if reading.is_some() {
        accepted(&pcm, &space)
    } else {
        (Vec::new(), Vec::new(), 0)
    };
    let mut left_out = left_out(&space, reading);
    let periods = periods(&space);
    let channel_names = formats.first().map(|f| channel_names(&pcm, f.channels.get())).unwrap_or_default();
    drop(space);
    drop(pcm);
    drop(reservation);
    let (controls, controls_left_out) = mixer::controls(found.card.index, found.device);
    left_out.extend(controls_left_out);
    let quirks = endpoint
        .usb
        .as_ref()
        .map(|usb| quirks(usb.id, endpoint.driver.as_ref().map(|d| d.version.as_str())))
        .unwrap_or_default();
    Ok(ProbeOwned {
        backend: reading.unwrap_or(Reading::Mmap).backend().to_owned(),
        formats,
        asked: Count::new(asked),
        declared,
        device_format: None,
        mix_format: endpoint.shared().map(|shared| shared.format),
        periods,
        channel_names,
        controls,
        effects: eventfull_audio_in::EffectsOwned { properties: Vec::new(), off: None },
        same_device: state::same_device(proc, &found),
        clock: ClockOwned::Unreadable {
            why: "ALSA has no common control for a card's clock source or lock state".to_owned(),
        },
        quirks,
        left_out,
        endpoint,
    })
}

/// The refusal of `asked`, naming every format the card takes and the card's other devices held at another rate.
pub(crate) fn format_refused(settings: &Settings, found: &Found, asked: Format) -> RefusalOwned {
    match probe(settings, &found.id.to_string()) {
        Ok(probe) => RefusalOwned::FormatRefused {
            asked,
            accepted: probe.formats,
            held: probe.same_device.into_iter().filter(|other| other.blocks(asked.rate)).collect(),
        },
        Err(refusal) => refusal,
    }
}

#[cfg(test)]
mod tests {
    use super::channel_counts;

    #[test]
    fn asks_every_channel_count_up_to_a_bound() {
        assert_eq!(channel_counts(2, 2), vec![2]);
        assert_eq!(channel_counts(1, 4), vec![1, 2, 3, 4]);
        let many = channel_counts(1, 200);
        assert_eq!(many.len(), 65);
        assert_eq!(many.last(), Some(&200));
    }
}
