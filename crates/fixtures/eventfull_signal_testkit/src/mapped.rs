//! A model on another clock: [map_model].

use eventfull_signal::{GapCause, SignalInfo};
use eventfull_time::{ClockMap, Rounding, Tick, Ticks};

use crate::model::{Model, Slot, Value};

/// The target clock's ticks written so far, and what the signal is there.
struct Writing {
    slots: Vec<Slot>,
    /// The level now, None in a gap
    level: Option<Value>,
    cause: GapCause,
    /// The gap lasts up to here at least
    gap_to: i64,
}

impl Writing {
    /// Go on to tick `to`.
    fn to(&mut self, to: i64) {
        while (self.slots.len() as i64) < to {
            self.slots.push(match self.level {
                Some(_) => Slot::Known(Vec::new()),
                None => Slot::Gap { cause: self.cause, part: 0 },
            });
        }
    }

    /// Not known from `at` on, that tick at least.
    fn lose(&mut self, at: i64, cause: GapCause) {
        if self.level.is_some() {
            self.to(at);
            self.level = None;
            self.cause = cause;
            self.slots.truncate(at.max(0) as usize);
            self.gap_to = at + 1;
        }
    }

    /// Goes to `value` at `at`; `is_stated` where it is no change.
    fn put(&mut self, at: i64, value: &Value, is_stated: bool) {
        match &self.level {
            None => {
                self.to(at.max(self.gap_to));
                self.slots.push(Slot::Known(vec![value.clone()]));
            }
            Some(_) if at + 1 < self.slots.len() as i64 => {
                // it lands inside the tick a gap hid
                self.slots.pop();
                self.slots.push(Slot::Known(vec![value.clone()]));
            }
            Some(_) if is_stated => {}
            Some(_) => {
                self.to(at + 1);
                if let Some(Slot::Known(values)) = self.slots.last_mut() {
                    values.push(value.clone());
                }
            }
        }
        self.level = Some(value.clone());
    }
}

/// `model` through the two-way `map`, tick by tick. Its clock's ticks from 0 on are looked at only, as those of the
/// result.
///
/// # Panics
///
/// For a map whose ticks are too far apart to list.
pub fn map_model(model: &Model, map: &ClockMap) -> Model {
    let onto = |t: i64| map.segment_at(Tick(t)).and_then(|s| s.map(Tick(t), Rounding::Floor)).map(|t| t.0);
    let known_to = known_to(model, map);
    let mut out = Writing {
        slots: Vec::new(),
        level: None,
        cause: GapCause::NotMapped,
        gap_to: 0,
    };
    let mut is_mapped = true;
    // the first tick not known yet may still lie in a hole of the map
    for t in 0..=model.known_to() {
        let Some(at) = onto(t) else {
            // the tick before is the last mapped one: what follows it on the target clock is not known
            if is_mapped && let Some(before) = t.checked_sub(1).and_then(|b| map.segment_at(Tick(b))) {
                let end = before.map_line(Tick(t), Rounding::Ceil).expect("small ticks").0;
                let next = map.segments().iter().find(|s| s.a0().0 >= t).map_or(end, |s| s.b0().0);
                if end.min(next) < known_to {
                    out.lose(end.min(next), GapCause::NotMapped);
                    out.to(end.min(next));
                    out.cause = GapCause::NotMapped;
                }
            }
            is_mapped = false;
            continue;
        };
        let was_mapped = std::mem::replace(&mut is_mapped, true);
        let Some(slot) = model.slots.get(t as usize) else { break };
        match slot {
            Slot::Gap { cause, .. } => {
                if out.level.is_some() {
                    out.lose(at, *cause);
                } else {
                    // the gap goes on, for a reason of its own from here
                    out.to(at);
                    out.cause = *cause;
                }
            }
            Slot::Known(values) => {
                if !was_mapped && let Some(level) = model.level_before(t) {
                    out.put(at, &level, true);
                }
                let is_stated = !model.is_known(t - 1);
                for (i, value) in values.iter().enumerate() {
                    out.put(at, value, is_stated && i == 0);
                }
            }
        }
    }
    out.to(known_to);
    out.slots.truncate(known_to.max(0) as usize);
    let early = early(model.info.early, map);
    let info = SignalInfo { clock: map.to(), early, ..model.info };
    Model {
        before: GapCause::NotMapped,
        is_any_cause: true,
        ..Model::of_slots(info, out.slots, model.is_ended)
    }
}

/// Up to where the result is known.
fn known_to(model: &Model, map: &ClockMap) -> i64 {
    let (last, end) = (model.known_to() - 1, model.known_to());
    // the first tick still to come that lands anywhere
    let next = (end..end + 1000).find_map(|t| map.segment_at(Tick(t)).map(|s| (t, s)));
    match next {
        Some((t, s)) if t == end && model.is_ended && t > s.a0().0 => s.map_line(Tick(t), Rounding::Ceil),
        Some((t, s)) => s.map_line(Tick(t), Rounding::Floor),
        None => map.segments().last().and_then(|s| s.map_line(s.a1().unwrap_or(Tick(last + 1)), Rounding::Ceil)),
    }
    .expect("small ticks")
    .0
}

/// `early` by the steepest slope, rounded up.
fn early(early: Ticks, map: &ClockMap) -> Ticks {
    let of = |s: &eventfull_time::MapSegment| {
        let (num, den) = s.slope().parts();
        (early.0 * num as i64).div_euclid(den as i64) + i64::from((early.0 * num as i64) % den as i64 != 0)
    };
    Ticks(map.segments().iter().map(of).max().unwrap_or(early.0))
}
