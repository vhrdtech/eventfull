//! A capture device's gain and mute: the card's own mixer controls, read and set in dB.
//!
//! The control of device `N` is the card's `Capture` element of index `N`; else the only element with a capture
//! volume. Several candidates and none of them `Capture`: no gain stage, and the probe names the candidates. The
//! capture switch is the mute, inverted: switched off is muted.

use alsa::Round;
use alsa::mixer::{MilliBel, Mixer, Selem, SelemChannelId, SelemId};
use eventfull_audio_in::{Controls, Gain, RefusalOwned, VolumeOwned, VolumeRange};
use exact_units::units::Channel;
use exact_units::{Count, Fixed, Index};

use super::card::refused;

/// The element a card names its capture gain by.
const CAPTURE: &str = "Capture";

/// The channels a simple mixer element may have, in ALSA's order.
const CHANNELS: [SelemChannelId; 9] = [
    SelemChannelId::FrontLeft,
    SelemChannelId::FrontRight,
    SelemChannelId::RearLeft,
    SelemChannelId::RearRight,
    SelemChannelId::FrontCenter,
    SelemChannelId::Woofer,
    SelemChannelId::SideLeft,
    SelemChannelId::SideRight,
    SelemChannelId::RearCenter,
];

/// Most elements looked at on one card.
const ELEMENTS_MAX: usize = 1024;

/// Millibels in a decibel.
const MILLIBELS_PER_DB: f32 = 100.0;

/// The mixer of card `card`.
fn mixer(card: u32) -> alsa::Result<Mixer> {
    Mixer::new(&format!("hw:{card}"), false)
}

/// The element of device `device`, or the names of the candidates none of which is it.
fn choose(mixer: &Mixer, device: u32) -> Result<SelemId, Vec<String>> {
    let id = SelemId::new(CAPTURE, device);
    if mixer.find_selem(&id).is_some_and(|s| s.has_capture_volume() || s.has_capture_switch()) {
        return Ok(id);
    }
    let candidates: Vec<SelemId> = mixer
        .iter()
        .take(ELEMENTS_MAX)
        .filter_map(Selem::new)
        .filter(Selem::has_capture_volume)
        .map(|s| s.get_id())
        .collect();
    match candidates.as_slice() {
        [only] => Ok(SelemId::new(only.get_name().unwrap_or(CAPTURE), only.get_index())),
        _ => Err(candidates
            .iter()
            .map(|id| format!("'{}',{}", id.get_name().unwrap_or("?"), id.get_index()))
            .collect()),
    }
}

/// The capture channels of `selem`: one for a mono element.
fn channels(selem: &Selem<'_>) -> Vec<SelemChannelId> {
    if selem.is_capture_mono() {
        return vec![SelemChannelId::mono()];
    }
    CHANNELS.into_iter().filter(|&c| selem.has_capture_channel(c)).collect()
}

fn gain(millibel: MilliBel) -> Option<Gain> {
    #[expect(clippy::cast_precision_loss, reason = "a control's millibels lie within a few thousand")]
    let millibels = millibel.0 as f32;
    Fixed::try_new(millibels / MILLIBELS_PER_DB).ok()
}

/// The gain stage of `selem`, when it has one with a dB scale.
fn range(selem: &Selem<'_>) -> Option<VolumeRange> {
    if !selem.has_capture_volume() {
        return None;
    }
    let (raw_min, raw_max) = selem.get_capture_volume_range();
    let (db_min, db_max) = selem.get_capture_db_range();
    if raw_max <= raw_min || db_max.0 <= db_min.0 {
        return None;
    }
    let (min, max) = (gain(db_min)?, gain(db_max)?);
    #[expect(clippy::cast_precision_loss, reason = "a control's raw range lies within a few thousand steps")]
    let steps = (raw_max - raw_min) as f32;
    Some(VolumeRange {
        min,
        max,
        step: Fixed::try_new((max.get() - min.get()) / steps).ok()?,
        channels: Count::new(u16::try_from(channels(selem).len()).unwrap_or(u16::MAX)),
        hardware: true,
    })
}

/// The device's gain stage and mute, and why there is none when several controls could be it.
pub(crate) fn controls(card: u32, device: u32) -> (Controls, Vec<String>) {
    let none = Controls { volume: None, mute: false };
    let Ok(mixer) = mixer(card) else {
        return (none, Vec::new());
    };
    match choose(&mixer, device) {
        Ok(id) => {
            let Some(selem) = mixer.find_selem(&id) else {
                return (none, Vec::new());
            };
            let volume = range(&selem);
            let left_out = if selem.has_capture_volume() && volume.is_none() {
                vec![format!(
                    "gain: the capture control '{}' has no dB scale",
                    id.get_name().unwrap_or(CAPTURE)
                )]
            } else {
                Vec::new()
            };
            (Controls { volume, mute: selem.has_capture_switch() }, left_out)
        }
        Err(candidates) if candidates.is_empty() => (none, Vec::new()),
        Err(candidates) => {
            let line = format!(
                "gain and mute: the card has no '{CAPTURE}',{device} control, and several capture volumes could be the device's: {}",
                candidates.join(", ")
            );
            (none, vec![line])
        }
    }
}

/// The device's gain per channel and its mute now; `None` for what it has no control of.
pub(crate) fn levels(card: u32, device: u32) -> (Option<VolumeOwned>, Option<bool>) {
    let Ok(mixer) = mixer(card) else { return (None, None) };
    let Ok(id) = choose(&mixer, device) else { return (None, None) };
    let Some(selem) = mixer.find_selem(&id) else { return (None, None) };
    let channels = channels(&selem);
    let volume = range(&selem).and_then(|_| {
        let gains: Vec<Gain> = channels.iter().map(|&c| selem.get_capture_vol_db(c).ok().and_then(gain)).collect::<Option<_>>()?;
        let raws: Vec<i64> = channels.iter().map(|&c| selem.get_capture_volume(c).ok()).collect::<Option<_>>()?;
        let master = gains.iter().copied().max_by(|a, b| a.get().total_cmp(&b.get()))?;
        let (raw_min, raw_max) = selem.get_capture_volume_range();
        let raw = raws.iter().copied().max()?;
        #[expect(clippy::cast_precision_loss, reason = "a control's raw range lies within a few thousand steps")]
        let scalar = (raw - raw_min) as f32 / (raw_max - raw_min) as f32;
        Some(VolumeOwned { master, scalar: Fixed::try_new(scalar).ok()?, channels: gains })
    });
    let mute = selem
        .has_capture_switch()
        .then(|| channels.iter().all(|&c| selem.get_capture_switch(c).is_ok_and(|on| on == 0)));
    (volume, mute)
}

/// The control of device `device` on `mixer`, or the refusal saying it has none.
fn control(mixer: &Mixer, device: u32) -> Result<Selem<'_>, RefusalOwned> {
    let unsupported = || RefusalOwned::Unsupported {
        what: "the card has no capture control of its own for the device".to_owned(),
    };
    let id = choose(mixer, device).map_err(|_candidates| unsupported())?;
    mixer.find_selem(&id).ok_or_else(unsupported)
}

/// The raw value nearest to `gain` among the control's steps.
fn nearest(selem: &Selem<'_>, gain: Gain) -> Result<i64, RefusalOwned> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a gain within the control's range is a few thousand millibels"
    )]
    let millibels = MilliBel((gain.get() * MILLIBELS_PER_DB).round() as i64);
    let below = selem.ask_capture_db_vol(millibels, Round::Floor).map_err(|e| refused(&e))?;
    let above = selem.ask_capture_db_vol(millibels, Round::Ceil).map_err(|e| refused(&e))?;
    let distance = |raw: i64| selem.ask_capture_vol_db(raw).map_or(i64::MAX, |db| (db.0 - millibels.0).abs());
    Ok(if distance(above) < distance(below) { above } else { below })
}

/// Sets the device's gain on `channel`, or on every channel for `None`, to the step nearest `gain`.
pub(crate) fn set_gain(card: u32, device: u32, gain: Gain, channel: Option<Index<Channel, u16>>) -> Result<(), RefusalOwned> {
    let mixer = mixer(card).map_err(|e| refused(&e))?;
    let selem = control(&mixer, device)?;
    let range = range(&selem).ok_or_else(|| RefusalOwned::Unsupported { what: "the capture control has no gain in dB".to_owned() })?;
    range.check(gain, channel)?;
    let raw = nearest(&selem, gain)?;
    let channels = channels(&selem);
    let chosen: Vec<SelemChannelId> = match channel {
        Some(channel) => channels.get(usize::from(channel.get())).copied().into_iter().collect(),
        None => channels,
    };
    for c in chosen {
        selem.set_capture_volume(c, raw).map_err(|e| refused(&e))?;
    }
    Ok(())
}

/// Mutes or unmutes the device by its capture switch.
pub(crate) fn set_mute(card: u32, device: u32, mute: bool) -> Result<(), RefusalOwned> {
    let mixer = mixer(card).map_err(|e| refused(&e))?;
    let selem = control(&mixer, device)?;
    if !selem.has_capture_switch() {
        return Err(RefusalOwned::Unsupported { what: "the capture control has no switch".to_owned() });
    }
    selem.set_capture_switch_all(i32::from(!mute)).map_err(|e| refused(&e))
}
