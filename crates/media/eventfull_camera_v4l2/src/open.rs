//! A camera asked what it offers, and set to a format: exactly the one asked, or a refusal.

use eventfull_camera_in::{Ask, FRAME_MAX, Format, FourCc, Interval, RefusalOwned, SIDE_MAX};
use eventfull_camera_in::{CameraOwned, ControlOwned, DriverOwned, OfferOwned, ProbeOwned};
use exact_units::{Bytes, Count};

use crate::BACKEND;
use crate::colour::colour;
use crate::controls::controls;
use crate::driver::{Calls, Errno};
use crate::notes::Notes;
use crate::offers::offers;
use crate::reply::{DeviceInfo, FIELD_NONE, FormatReply, interval};

/// `V4L2_CAP_VIDEO_CAPTURE`: gives frames in one plane.
const CAN_CAPTURE: u32 = 0x1;

/// `V4L2_CAP_STREAMING`: gives them in mapped buffers.
const CAN_STREAM: u32 = 0x0400_0000;

/// Asks what the device is, and refuses one that gives no frames in mapped buffers.
fn info(driver: &impl Calls) -> Result<DeviceInfo, RefusalOwned> {
    let info = DeviceInfo::ask(driver).map_err(|errno| match errno {
        Errno::NOTTY | Errno::INVAL => RefusalOwned::NotACamera { why: "it is no video device".to_owned() },
        errno => errno.refusal("VIDIOC_QUERYCAP"),
    })?;
    if info.can & CAN_CAPTURE == 0 {
        return Err(RefusalOwned::NotACamera { why: "it captures no pictures in one plane".to_owned() });
    }
    if info.can & CAN_STREAM == 0 {
        return Err(RefusalOwned::NotACamera { why: "it gives no frames in mapped buffers".to_owned() });
    }
    Ok(info)
}

/// `camera`, with what only the open device tells.
fn told(camera: CameraOwned, info: &DeviceInfo) -> CameraOwned {
    let driver = DriverOwned { name: info.driver.clone(), version: info.version() };
    let bus = if info.bus.is_empty() { camera.bus } else { info.bus.clone() };
    CameraOwned { driver: Some(driver), bus, ..camera }
}

/// Asks an open device what it offers.
///
/// # Errors
///
/// [RefusalOwned::NotACamera], or the driver's refusal.
pub fn probe(driver: &impl Calls, camera: CameraOwned) -> Result<ProbeOwned, RefusalOwned> {
    let info = info(driver)?;
    let mut notes = Notes::default();
    let offers = offers(driver, &mut notes)?;
    let controls = controls(driver, &mut notes)?;
    Ok(ProbeOwned {
        camera: told(camera, &info),
        backend: BACKEND.to_owned(),
        offers,
        controls,
        left_out: notes.take(),
    })
}

/// A device set to a format.
#[derive(Debug, Clone)]
pub struct Set {
    /// The format, as the driver set it.
    pub format: Format,
    /// The controls and their settings.
    pub controls: Vec<ControlOwned>,
}

/// Sets an open device to exactly `ask`.
///
/// # Errors
///
/// [RefusalOwned::FormatRefused] with what the driver would set, [RefusalOwned::Busy] while another program streams,
/// [RefusalOwned::BadReply] for a format that cannot be, or the driver's refusal.
pub fn set(driver: &impl Calls, ask: Ask) -> Result<Set, RefusalOwned> {
    info(driver)?;
    let mut notes = Notes::default();
    let offers = offers(driver, &mut notes)?;
    let refused = |nearest, offers| RefusalOwned::FormatRefused { asked: ask, nearest, offers };
    let reply = match FormatReply::set(driver, ask.pixels.code, [ask.width.get(), ask.height.get()]) {
        Ok(reply) => reply,
        Err(Errno::INVAL) => return Err(refused(None, offers)),
        Err(errno) => return Err(errno.refusal("VIDIOC_S_FMT")),
    };
    let asked = ask.interval.map(|asked| [asked.num(), asked.den()]);
    let interval = interval(driver, asked).map_err(|errno| errno.refusal("VIDIOC_S_PARM"))?;
    let format = checked(&reply, interval, &offers)?;
    if !ask.met_by(&format) {
        return Err(refused(Some(format), offers));
    }
    if reply.field > FIELD_NONE {
        return Err(RefusalOwned::Unsupported { what: "pictures of every other row (interlaced)".to_owned() });
    }
    Ok(Set { format, controls: controls(driver, &mut notes)? })
}

/// The format of `reply`, its numbers checked.
fn checked(reply: &FormatReply, interval: Option<[u32; 2]>, offers: &[OfferOwned]) -> Result<Format, RefusalOwned> {
    let bad = |what: String| Err(RefusalOwned::BadReply { call: "VIDIOC_S_FMT".to_owned(), what });
    let (width, height) = (reply.width, reply.height);
    let sides = 1..=SIDE_MAX.get();
    if !sides.contains(&width) || !sides.contains(&height) {
        return bad(format!("a picture of {width}x{height}"));
    }
    let pixels = FourCc { code: reply.pixels };
    let compressed = offers.iter().any(|offer| offer.pixels == pixels && offer.compressed) || pixels.is_jpeg();
    let height = Count::new(height);
    // a raw format not known here keeps its stride; how long its frames are cannot be told
    let stride = (!compressed && reply.stride > 0).then(|| Bytes::new(reply.stride));
    if let Some(stride) = stride {
        let whole = pixels.raw_bytes(stride, height);
        if stride.get() > FRAME_MAX.get() || whole.is_some_and(|whole| whole.get() > u64::from(FRAME_MAX.get())) {
            return bad(format!("rows of {} bytes", stride.get()));
        }
        if whole.is_some() && stride.get() < width {
            return bad(format!("rows of {} bytes for {width} pixels", stride.get()));
        }
    }
    Ok(Format {
        pixels,
        width: Count::new(width),
        height,
        interval: interval.and_then(|[num, den]| Interval::new(num, den)),
        stride,
        colour: colour(reply.space, reply.more),
    })
}
