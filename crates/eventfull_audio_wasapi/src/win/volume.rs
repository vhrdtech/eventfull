//! The endpoint's gain stage and mute: its range, its gains now, and a callback that reports changes as events.

use eventfull_audio_in::ring::EventSender;
use eventfull_audio_in::{Controls, EventOwned, Gain, VolumeOwned, VolumeRange};
use exact_units::{Count, Fixed};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl};
use windows::Win32::Media::Audio::{AUDIO_VOLUME_NOTIFICATION_DATA, ENDPOINT_HARDWARE_SUPPORT_VOLUME, IMMDevice};
use windows::Win32::System::Com::CLSCTX_ALL;
use windows_core::implement;

/// Channels whose gain is read; past it a card's gains are not listed.
const LEVELS_MAX: u32 = 256;

/// The endpoint's volume interface.
pub(crate) fn endpoint_volume(device: &IMMDevice) -> windows_core::Result<IAudioEndpointVolume> {
    // SAFETY: a COM call on a live interface; no activation parameters.
    unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }
}

fn db(gain: f32) -> Option<Gain> {
    Gain::try_new(gain).ok()
}

/// The gain stage and mute the endpoint offers.
pub(crate) fn controls(volume: &IAudioEndpointVolume) -> Controls {
    let (mut min, mut max, mut step) = (0.0f32, 0.0f32, 0.0f32);
    // SAFETY: three valid out pointers to locals.
    let range = unsafe { volume.GetVolumeRange(&raw mut min, &raw mut max, &raw mut step) };
    // SAFETY: a COM call on a live interface.
    let channels = unsafe { volume.GetChannelCount() }.unwrap_or(0);
    // SAFETY: a COM call on a live interface.
    let hardware = unsafe { volume.QueryHardwareSupport() }.unwrap_or(0) & ENDPOINT_HARDWARE_SUPPORT_VOLUME != 0;
    let range = range.ok().and_then(|()| {
        Some(VolumeRange {
            min: db(min)?,
            max: db(max)?,
            step: db(step)?,
            channels: Count::new(u16::try_from(channels).unwrap_or(u16::MAX)),
            hardware,
        })
    });
    Controls { volume: range, mute: true }
}

/// The gains now, in dB against unity and as the system's slider shows them.
pub(crate) fn gains(volume: &IAudioEndpointVolume) -> Option<VolumeOwned> {
    // SAFETY: a COM call on a live interface.
    let master = db(unsafe { volume.GetMasterVolumeLevel() }.ok()?)?;
    // SAFETY: a COM call on a live interface.
    let scalar = Fixed::try_new(unsafe { volume.GetMasterVolumeLevelScalar() }.ok()?).ok()?;
    // SAFETY: a COM call on a live interface.
    let count = unsafe { volume.GetChannelCount() }.ok()?.min(LEVELS_MAX);
    // SAFETY: a COM call on a live interface, with a channel below its count.
    let channels = (0..count)
        .map(|channel| db(unsafe { volume.GetChannelVolumeLevel(channel) }.ok()?))
        .collect::<Option<Vec<_>>>()?;
    Some(VolumeOwned { master, scalar, channels })
}

/// Whether the endpoint is muted now.
pub(crate) fn muted(volume: &IAudioEndpointVolume) -> Option<bool> {
    // SAFETY: a COM call on a live interface.
    unsafe { volume.GetMute() }.ok().map(|muted| muted.as_bool())
}

/// Sets the endpoint's gain to `gain` dB: on `channel` (from 0) alone, or the master gain for `None`.
pub(crate) fn set_gain(volume: &IAudioEndpointVolume, gain: Gain, channel: Option<u32>) -> windows_core::Result<()> {
    match channel {
        // SAFETY: a COM call on a live interface; no event context.
        None => unsafe { volume.SetMasterVolumeLevel(gain.get(), core::ptr::null()) },
        // SAFETY: a COM call on a live interface with a channel the caller checked against its count; no event context.
        Some(channel) => unsafe { volume.SetChannelVolumeLevel(channel, gain.get(), core::ptr::null()) },
    }
}

/// Mutes or unmutes the endpoint.
pub(crate) fn set_mute(volume: &IAudioEndpointVolume, mute: bool) -> windows_core::Result<()> {
    // SAFETY: a COM call on a live interface; no event context.
    unsafe { volume.SetMute(mute, core::ptr::null()) }
}

/// Reports each change of the endpoint's gains or mute as [EventOwned::StateChanged].
///
/// It reads the gains in decibels through an interface of its own, so it holds no reference to the one it is
/// registered on.
#[implement(IAudioEndpointVolumeCallback)]
pub(crate) struct Watch {
    volume: IAudioEndpointVolume,
    events: EventSender,
}

impl Watch {
    /// A watch reading through `volume` and sending into `events`, as the callback to register.
    pub(crate) fn callback(volume: IAudioEndpointVolume, events: EventSender) -> IAudioEndpointVolumeCallback {
        Self { volume, events }.into()
    }
}

impl IAudioEndpointVolumeCallback_Impl for Watch_Impl {
    fn OnNotify(&self, notify: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows_core::Result<()> {
        // SAFETY: Windows passes a notification valid for the call, or null.
        let muted = unsafe { notify.as_ref() }.map(|data| data.bMuted.as_bool());
        if let (Some(volume), Some(mute)) = (gains(&self.volume), muted.or_else(|| self::muted(&self.volume))) {
            self.events.send(EventOwned::StateChanged { volume, mute });
        }
        Ok(())
    }
}
