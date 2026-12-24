//! Samples as a group: the number of the frame as its time, and a channel for each of theirs.

use eventfull_export_module::api::{ChannelOwned, DataOwned, LossKind, LossOwned, Place, Ratio, Scale, Stored, ValuesOwned};
use eventfull_export_module::{Result, bad_block, losses, too_large, unfit};

use crate::blocks::Blocks;
use crate::group::{About, Channel, Form, Group, Linear};
use crate::plan::{Draft, Exact, Names, WHOLE_MAX};

/// Samples being written.
pub(crate) struct Clip {
    pub(crate) group: Group,
    channels: usize,
    /// Bytes of a sample.
    width: usize,
    /// The number of the next frame that is not missing.
    next: u64,
    /// Frames missing right before it that are not written yet.
    gap: u64,
    exact: Exact,
}

/// What samples of a track are.
#[derive(Clone, Copy)]
pub(crate) struct Of {
    pub(crate) stored: Stored,
    /// Frames a second.
    pub(crate) rate: Ratio,
    /// The tick of the first frame.
    pub(crate) first: i64,
    /// Whether no frame is missing.
    pub(crate) whole: bool,
}

impl Clip {
    pub(crate) fn plan(draft: &mut Draft<'_>, channels: &[ChannelOwned], of: Of) -> Result<Self> {
        let track = Place::Track(draft.n);
        let form = form(of.stored).ok_or_else(|| unfit(track, "This version does not know the type of the samples."))?;
        let clock = draft.track.clock;
        let ticks = i128::from(of.first) - i128::from(clock.start);
        let Ratio { num, den } = clock.ticks_per_second;
        let first = ticks as f64 * den as f64 / num as f64;
        let step = Ratio { num: of.rate.den, den: of.rate.num };
        let (time, exact) = (draft.seconds(track, first, step), draft.exact(first, step));

        let mut names = Names::with_time();
        let mut described = vec![Channel::time(time)];
        for (n, channel) in channels.iter().enumerate() {
            let place = Place::Part { track: draft.n, part: n as u16 };
            match channel.scale {
                Some(scale) if !is_exact(scale, of.stored) => draft.losses.push(losses::scaled_to_double(place)),
                None if form.width() == 8 && !matches!(form, Form::Float(_)) => draft.losses.push(losses::read_rounded(place)),
                _ => {}
            }
            described.push(Channel {
                name: names.name(&channel.name, n),
                unit: channel.unit.clone(),
                description: channel.description.clone(),
                form,
                scale: channel.scale.map(linear),
                parts: Vec::new(),
            });
        }
        names.tell(draft);
        if !of.whole {
            let text = "Of a stretch of missing frames only the first and the last are written, as not valid.";
            draft.lose(track, LossKind::NotHeld, text);
        }
        let about = About {
            name: draft.track.name.clone(),
            comment: core::mem::take(&mut draft.comment),
            channels: described,
            timed: true,
            marked: !of.whole,
            bus: false,
        };
        Ok(Self {
            group: Group::new(about),
            channels: channels.len(),
            width: form.width() as usize,
            next: 0,
            gap: 0,
            exact,
        })
    }

    pub(crate) fn take(&mut self, data: &DataOwned, blocks: &mut Blocks) -> Result<()> {
        let DataOwned::Samples { missing, values } = data else {
            return Err(bad_block("The block holds no samples."));
        };
        self.gap = self.gap.checked_add(*missing).ok_or_else(long)?;
        if values.is_empty() {
            return Ok(());
        }
        self.write_gap(blocks)?;
        let mut samples = 0..values.len();
        while !samples.is_empty() {
            self.time(self.next)?;
            for n in samples.by_ref().take(self.channels) {
                let sample = sample(values, n).and_then(|bytes| bytes.get(..self.width).map(|bytes| self.group.put(bytes)));
                sample.ok_or_else(|| bad_block("The samples are not of the type the track has."))?;
            }
            self.group.end(blocks)?;
            self.next = self.next.checked_add(1).ok_or_else(long)?;
        }
        Ok(())
    }

    /// Ends the samples: no frame follows. What only they could show goes to `told`.
    pub(crate) fn close(&mut self, blocks: &mut Blocks, told: &mut Vec<LossOwned>) -> Result<()> {
        self.write_gap(blocks)?;
        told.extend(self.exact.loss());
        self.group.close(blocks)
    }

    /// Writes the first and the last of the frames that are missing.
    fn write_gap(&mut self, blocks: &mut Blocks) -> Result<()> {
        let missing = core::mem::take(&mut self.gap);
        if missing == 0 {
            return Ok(());
        }
        if !self.group.about.marked {
            return Err(bad_block("Frames are missing, and the track said that none are."));
        }
        let first = self.next;
        self.next = first.checked_add(missing).ok_or_else(long)?;
        let last = self.next - 1;
        for frame in core::iter::once(first).chain((last != first).then_some(last)) {
            self.time(frame)?;
            self.group.zeros(self.channels * self.width);
            // the first channel is the time
            (1..=self.channels).for_each(|n| self.group.mark(n));
            self.group.end(blocks)?;
        }
        Ok(())
    }

    fn time(&mut self, frame: u64) -> Result<()> {
        let frame = i64::try_from(frame).map_err(|e| too_large(format!("A frame has a number of 2^63 or more ({e}).")))?;
        self.exact.see(frame);
        self.group.put(&frame.to_le_bytes());
        Ok(())
    }
}

fn long() -> eventfull_export_module::api::ExportErrorOwned {
    too_large("The track has 2^64 frames or more.")
}

const fn form(stored: Stored) -> Option<Form> {
    Some(match stored {
        Stored::I8 => Form::Signed(1),
        Stored::U8 => Form::Unsigned(1),
        Stored::I16 => Form::Signed(2),
        Stored::U16 => Form::Unsigned(2),
        Stored::I24 => Form::Signed(3),
        Stored::I32 => Form::Signed(4),
        Stored::U32 => Form::Unsigned(4),
        Stored::I64 => Form::Signed(8),
        Stored::U64 => Form::Unsigned(8),
        Stored::F32 => Form::Float(4),
        Stored::F64 => Form::Float(8),
        Stored::Unknown(_) => return None,
    })
}

fn linear(scale: Scale) -> Linear {
    Linear {
        offset: scale.offset_num as f64 / scale.offset_den as f64,
        factor: scale.factor_num as f64 / scale.factor_den as f64,
    }
}

/// Whether `offset + factor * n` is exact in doubles for every number `n` of the type `stored`.
fn is_exact(scale: Scale, stored: Stored) -> bool {
    let Some(Form::Signed(bytes) | Form::Unsigned(bytes)) = form(stored) else {
        return false;
    };
    let Scale { factor_num, factor_den, offset_num, offset_den } = scale;
    let den = factor_den.max(offset_den);
    if !factor_den.is_power_of_two() || !offset_den.is_power_of_two() {
        return false;
    }
    // the largest size of either term, counted in steps of the finer one
    let steps = |size: u128, of: u64| size.checked_mul(u128::from(den / of));
    let factor = (1_u128 << (bytes * 8)).checked_mul(factor_num.unsigned_abs().into());
    let factor = factor.and_then(|size| steps(size, factor_den));
    let offset = steps(offset_num.unsigned_abs().into(), offset_den);
    let sum = factor.zip(offset).and_then(|(factor, offset)| factor.checked_add(offset));
    sum.is_some_and(|sum| sum <= WHOLE_MAX)
}

/// Sample `n` with its lowest byte first; what is left of the 8 bytes is of no meaning.
fn sample(values: &ValuesOwned, n: usize) -> Option<[u8; 8]> {
    Some(match values {
        ValuesOwned::I8(v) => i64::from(*v.get(n)?).to_le_bytes(),
        ValuesOwned::U8(v) => u64::from(*v.get(n)?).to_le_bytes(),
        ValuesOwned::I16(v) => i64::from(*v.get(n)?).to_le_bytes(),
        ValuesOwned::U16(v) => u64::from(*v.get(n)?).to_le_bytes(),
        ValuesOwned::I32(v) => i64::from(*v.get(n)?).to_le_bytes(),
        ValuesOwned::U32(v) => u64::from(*v.get(n)?).to_le_bytes(),
        ValuesOwned::I64(v) => v.get(n)?.to_le_bytes(),
        ValuesOwned::U64(v) => v.get(n)?.to_le_bytes(),
        ValuesOwned::F32(v) => u64::from(v.get(n)?.to_bits()).to_le_bytes(),
        ValuesOwned::F64(v) => v.get(n)?.to_le_bytes(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{Scale, Stored, is_exact};

    #[test]
    fn a_scale_is_exact_where_doubles_hold_every_value() {
        let scale = |factor_num, factor_den, offset_num, offset_den| Scale { factor_num, factor_den, offset_num, offset_den };
        assert!(is_exact(scale(3, 256, -1, 2), Stored::I16));
        assert!(!is_exact(scale(1, 3, 0, 1), Stored::I16));
        assert!(!is_exact(scale(1, 1 << 60, 1, 1), Stored::I16), "the sum has too many digits");
        assert!(!is_exact(scale(1, 1, 0, 1), Stored::I64));
        assert!(!is_exact(scale(1, 1, 0, 1), Stored::F32));
        assert!(!is_exact(scale(i64::MIN, 1 << 63, i64::MAX, 1), Stored::U64));
    }
}
