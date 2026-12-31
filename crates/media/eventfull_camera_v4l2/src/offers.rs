//! What a camera offers: its pixel formats, their sizes and intervals, each list with a limit and each number checked.

use eventfull_camera_in::{FourCc, Interval, IntervalRange, OfferOwned, RefusalOwned, SIDE_MAX, Side};
use exact_units::Count;
use exact_units::units::Item;

use crate::driver::{Calls, Errno};
use crate::notes::Notes;
use crate::reply::{ListReply, PixelsReply};

/// Most pixel formats read of a camera.
pub const FORMATS_MAX: Count<Item, u32> = Count::new(64);

/// Most sizes read of a pixel format.
pub const SIZES_MAX: Count<Item, u32> = Count::new(256);

/// Most sizes read of a camera, over all its pixel formats.
pub const OFFERS_MAX: Count<Item, u32> = Count::new(1024);

/// Most intervals read of a size.
pub const INTERVALS_MAX: Count<Item, u32> = Count::new(64);

/// `V4L2_FRMSIZE_TYPE_DISCRETE`, and the same for intervals: one entry alone. Others are a range, the only entry.
const DISCRETE: u32 = 1;

/// The end of a list, as the kernel's documentation has it, or a driver without the call.
fn ended(errno: Errno) -> Result<(), RefusalOwned> {
    match errno {
        Errno::INVAL | Errno::NOTTY => Ok(()),
        errno => Err(errno.refusal("a list of the camera's formats")),
    }
}

/// Every size of every pixel format.
///
/// # Errors
///
/// A code other than a list's end.
pub(crate) fn offers(driver: &impl Calls, notes: &mut Notes) -> Result<Vec<OfferOwned>, RefusalOwned> {
    let mut offers = Vec::new();
    for index in 0..FORMATS_MAX.get() {
        let pixels = match PixelsReply::ask(driver, index) {
            Ok(pixels) => pixels,
            Err(errno) => {
                ended(errno)?;
                return Ok(offers);
            }
        };
        sizes(driver, &pixels, &mut offers, notes)?;
        if offers.len() >= OFFERS_MAX.get() as usize {
            notes.add(format!("sizes past the first {}", OFFERS_MAX.get()));
            return Ok(offers);
        }
    }
    notes.add(format!("pixel formats past the first {}", FORMATS_MAX.get()));
    Ok(offers)
}

/// The sizes of `pixels`, added to `offers`.
fn sizes(driver: &impl Calls, pixels: &PixelsReply, offers: &mut Vec<OfferOwned>, notes: &mut Notes) -> Result<(), RefusalOwned> {
    let code = FourCc { code: pixels.code };
    for index in 0..SIZES_MAX.get() {
        if offers.len() >= OFFERS_MAX.get() as usize {
            return Ok(());
        }
        let reply = match ListReply::sizes(driver, pixels.code, index) {
            Ok(reply) => reply,
            Err(errno) => {
                ended(errno)?;
                if index == 0 {
                    notes.add(format!("{code}: the driver lists no size of it"));
                }
                return Ok(());
            }
        };
        let alone = reply.kind == DISCRETE;
        let [a, b, c, d, e, f] = reply.numbers;
        let sides = if alone {
            [side(a, a, 1), side(b, b, 1)]
        } else {
            [side(a, b, c), side(d, e, f)]
        };
        match sides {
            [Some(width), Some(height)] => {
                let intervals = intervals(driver, code, [width.max.get(), height.max.get()], notes)?;
                let name = pixels.name.clone();
                offers.push(OfferOwned {
                    pixels: code,
                    name,
                    compressed: pixels.compressed,
                    width,
                    height,
                    intervals,
                });
            }
            _ => notes.add(format!("{code}: a size that cannot be: {:?}", reply.numbers)),
        }
        if !alone {
            return Ok(());
        }
    }
    notes.add(format!("{code}: sizes past the first {}", SIZES_MAX.get()));
    Ok(())
}

/// A side from `min` to `max`; `None` for one that cannot be.
fn side(min: u32, max: u32, step: u32) -> Option<Side> {
    let can_be = min > 0 && min <= max && max <= SIDE_MAX.get();
    can_be.then(|| Side {
        min: Count::new(min),
        max: Count::new(max),
        step: Count::new(step.max(1)),
    })
}

/// The intervals at `size`.
fn intervals(driver: &impl Calls, code: FourCc, size: [u32; 2], notes: &mut Notes) -> Result<Vec<IntervalRange>, RefusalOwned> {
    let mut found = Vec::new();
    for index in 0..INTERVALS_MAX.get() {
        let reply = match ListReply::intervals(driver, code.code, size, index) {
            Ok(reply) => reply,
            Err(errno) => return ended(errno).map(|()| found),
        };
        let alone = reply.kind == DISCRETE;
        let [a, b, c, d, ..] = reply.numbers;
        let ends = if alone {
            [Interval::new(a, b); 2]
        } else {
            [Interval::new(a, b), Interval::new(c, d)]
        };
        match ends {
            [Some(min), Some(max)] if !max.shorter(min) => found.push(IntervalRange { min, max }),
            _ => notes.add(format!("{code} {}x{}: an interval that cannot be: {:?}", size[0], size[1], &reply.numbers[..4])),
        }
        if !alone {
            return Ok(found);
        }
    }
    notes.add(format!("{code} {}x{}: intervals past the first {}", size[0], size[1], INTERVALS_MAX.get()));
    Ok(found)
}
