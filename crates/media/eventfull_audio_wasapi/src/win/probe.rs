//! A probe: the device asked format by format in exclusive mode, and what the endpoint offers besides.

use eventfull_audio_in::Container;
use eventfull_audio_in::{
    ClockOwned, DeclaredRange, EffectOwned, EffectsOwned, Format, Periods, ProbeOwned, RefusalOwned, SampleKind, quirks,
};
use exact_units::{Count, Fixed, Nanos};
use wasapi::{AudioClient, DataRange, Device, SampleType, ShareMode, WaveFormat, make_channelmasks};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Apo::{
    PKEY_CompositeFX_EndpointEffectClsid, PKEY_CompositeFX_ModeEffectClsid, PKEY_CompositeFX_StreamEffectClsid,
    PKEY_FX_EndpointEffectClsid, PKEY_FX_ModeEffectClsid, PKEY_FX_StreamEffectClsid,
};
use windows::Win32::Media::Audio::PKEY_AudioEndpoint_Disable_SysFx;

use super::com::{Properties, refused};
use super::device::{self, Described};
use super::fx;
use super::session;
use super::state;
use super::volume;
use crate::BACKEND;
use crate::candidates::candidates;
use crate::channels::channel_names;

/// Nanoseconds in one of WASAPI's reference time units.
const NANOS_PER_HNS: u64 = 100;

/// The effect slots read, with their keys.
const EFFECT_SLOTS: [(&str, PROPERTYKEY); 6] = [
    ("stream effect", PKEY_FX_StreamEffectClsid),
    ("mode effect", PKEY_FX_ModeEffectClsid),
    ("endpoint effect", PKEY_FX_EndpointEffectClsid),
    ("composite stream effect", PKEY_CompositeFX_StreamEffectClsid),
    ("composite mode effect", PKEY_CompositeFX_ModeEffectClsid),
    ("composite endpoint effect", PKEY_CompositeFX_EndpointEffectClsid),
];

/// The wave format WASAPI takes for `format`, with its mask.
pub(crate) fn wave(format: &Format) -> WaveFormat {
    let kind = match format.kind {
        SampleKind::Float => SampleType::Float,
        SampleKind::Int | SampleKind::Unknown(_) => SampleType::Int,
    };
    WaveFormat::new(
        usize::from(format.container.get()),
        usize::from(format.valid.get()),
        kind,
        format.rate.get() as usize,
        usize::from(format.channels.get()),
        Some(format.mask.bits),
    )
}

/// The format a wave format describes, when it describes one in the contract's terms.
pub(crate) fn format(wave: &WaveFormat) -> Option<Format> {
    let channels = wave.get_nchannels();
    let container = Container::try_new(u8::try_from(wave.get_bitspersample()).ok()?).ok()?;
    let valid = u8::try_from(wave.get_validbitspersample()).ok()?;
    let format = match wave.get_subformat().ok()? {
        SampleType::Float => Format::float(wave.get_samplespersec(), channels, container),
        SampleType::Int => Format::int(wave.get_samplespersec(), channels, container, valid),
    };
    let format = format.with_mask(wave.get_dwchannelmask());
    format.check().ok().map(|()| format)
}

/// Whether the device takes `format` in exclusive mode exactly as asked.
pub(crate) fn accepts(client: &AudioClient, format: &Format) -> bool {
    matches!(client.is_supported(&wave(format), ShareMode::Exclusive), Ok(None))
}

/// The formats among the candidates the device takes, each with the first mask it took, and the queries asked.
fn accepted(client: &AudioClient, declared: &[DeclaredRange]) -> (Vec<Format>, u32) {
    let mut formats = Vec::new();
    let mut asked = 0u32;
    for candidate in candidates(declared) {
        let channels = usize::from(candidate.channels.get());
        for mask in make_channelmasks(channels) {
            let format = candidate.with_mask(mask);
            asked = asked.saturating_add(1);
            if accepts(client, &format) {
                formats.push(format);
                break;
            }
        }
    }
    formats.sort_unstable();
    (formats, asked)
}

fn declared(device: &Device) -> Vec<DeclaredRange> {
    let ranges = device.get_data_ranges().unwrap_or_default();
    ranges.iter().filter_map(range).collect()
}

fn range(range: &DataRange) -> Option<DeclaredRange> {
    Some(DeclaredRange {
        channels_max: Count::new(u16::try_from(range.max_channels).ok()?),
        bits_min: Count::new(u8::try_from(range.min_bits_per_sample).ok()?),
        bits_max: Count::new(u8::try_from(range.max_bits_per_sample).ok()?),
        rate_min: Fixed::new(range.min_samplerate),
        rate_max: Fixed::new(range.max_samplerate),
        kind: range.sample_type().map(|kind| match kind {
            SampleType::Float => SampleKind::Float,
            SampleType::Int => SampleKind::Int,
        }),
    })
}

/// The device's default and shortest periods.
pub(crate) fn periods(client: &AudioClient) -> Result<Periods, RefusalOwned> {
    let (default, min) = client.get_device_period().map_err(|error| refused("GetDevicePeriod", &error))?;
    let nanos = |hns: i64| Nanos::new(u64::try_from(hns).unwrap_or(0).saturating_mul(NANOS_PER_HNS));
    Ok(Periods { default: nanos(default), min: nanos(min) })
}

/// The endpoint's FX properties from the registry, else the effect slots its own property store carries; whether
/// system effects are off from the property store.
fn effects(device: &Device, id: &str) -> EffectsOwned {
    let store = Properties::open(device.as_immdevice()).ok();
    let properties = fx::properties(id).unwrap_or_else(|| {
        store
            .iter()
            .flat_map(|store| {
                EFFECT_SLOTS
                    .iter()
                    .filter_map(|(slot, key)| Some(EffectOwned { property: (*slot).to_owned(), value: store.text(key)? }))
            })
            .collect()
    });
    let off = store.as_ref().and_then(|store| store.number(&PKEY_AudioEndpoint_Disable_SysFx)).map(|off| off != 0);
    EffectsOwned { properties, off }
}

/// Every format the device takes in exclusive mode and what the endpoint offers besides.
pub(crate) fn probe(id: &str) -> Result<ProbeOwned, RefusalOwned> {
    let device = device::find(id)?;
    let Described { endpoint, filter } = device::describe(&device, device::default_id().as_deref(), session::remote())?;
    let client = device.get_iaudioclient().map_err(|error| refused("Activate", &error))?;
    let declared = declared(&device);
    let (formats, asked) = accepted(&client, &declared);
    let channel_names = formats.first().map(|f| channel_names(f.mask.bits, f.channels.get())).unwrap_or_default();
    let controls = volume::endpoint_volume(device.as_immdevice())
        .map(|v| volume::controls(&v))
        .unwrap_or(eventfull_audio_in::Controls { volume: None, mute: false });
    let quirks = endpoint
        .usb
        .as_ref()
        .map(|usb| quirks(usb.id, endpoint.driver.as_ref().map(|d| d.version.as_str())))
        .unwrap_or_default();
    Ok(ProbeOwned {
        backend: BACKEND.to_owned(),
        formats,
        asked: Count::new(asked),
        declared,
        device_format: device.get_device_format().ok().as_ref().and_then(format),
        mix_format: client.get_mixformat().ok().as_ref().and_then(format),
        periods: periods(&client)?,
        channel_names,
        controls,
        effects: effects(&device, &endpoint.id),
        same_device: filter.as_deref().map(|filter| state::same_device(&endpoint.id, filter)).unwrap_or_default(),
        clock: ClockOwned::Unreadable { why: "WASAPI exposes no clock source or lock state".to_owned() },
        quirks,
        left_out: Vec::new(),
        endpoint,
    })
}

/// The refusal of `asked`, naming every format the device takes.
pub(crate) fn format_refused(id: &str, asked: Format) -> RefusalOwned {
    match probe(id) {
        Ok(probe) => RefusalOwned::FormatRefused {
            asked,
            accepted: probe.formats,
            held: probe.same_device.into_iter().filter(|other| other.blocks(asked.rate)).collect(),
        },
        Err(refusal) => refusal,
    }
}
