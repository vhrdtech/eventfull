//! What a lane's head says of the keep rule in force: the sign's line and its warning, and the rows of its card.

use eventfull_core::{AroundWhat, KeepOnDisk, KeepRule, OnHungJudge, OnKeptFull};
use eventfull_store::{JudgeMark, KeepNow};
use eventfull_time::{Clock, Tick};
use exact_units::Nanos;

use super::keep_name;
use crate::amount::Size;
use crate::holes::window_text;
use crate::time_text::{duration_of, duration_on};

/// Nanoseconds of a second.
const NANOS_PER_S: i128 = 1_000_000_000;

/// What a track under a rule being written holds, as its head tells it.
#[derive(Debug, Clone, Copy)]
pub struct KeepLive<'a> {
    /// The rule in force.
    pub rule: &'a KeepRule,
    /// What it holds; none for a track its rule lets nothing go of ([`Store::keep_now`](eventfull_store::Store::keep_now)).
    pub now: Option<&'a KeepNow>,
    /// The kept stretches held.
    pub stretches: usize,
    /// Kept data went, or was not kept, at [KeepRule::kept_max] ([Store::is_kept_full](eventfull_store::Store::is_kept_full)).
    pub is_full: bool,
    /// How far the track is recorded, and the clock it counts.
    pub live: Option<(Tick, &'a Clock)>,
}

/// The sign of a rule in force on a lane's head.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeepSign {
    /// "last 1 min, 14 stretches kept, 120 MB of 200 MB".
    pub text: String,
    /// What a person should see to; none while all is well.
    pub warning: Option<String>,
}

impl KeepSign {
    /// The sign of `live`.
    pub fn new(live: &KeepLive<'_>) -> Self {
        let KeepLive { rule, now, stretches, is_full, .. } = *live;
        let window = window_text(&rule.window);
        let text = if rule.kept_max.get() > 0 {
            let kept = now.map_or(0, |n| n.kept.get());
            let many = counted(stretches, "stretch", "stretches");
            format!("last {window}, {many} kept, {} of {}", Size(kept), Size(rule.kept_max.get()))
        } else {
            format!("last {window}")
        };
        Self { text, warning: now.and_then(|n| warning(rule, n, is_full)) }
    }
}

/// What is wrong, the worst first.
fn warning(rule: &KeepRule, now: &KeepNow, is_full: bool) -> Option<String> {
    let behind = now.judges.first().map_or_else(|| "a judge".to_owned(), |j| keep_name(&j.name));
    let wait_max = Size(rule.wait_max.get());
    if now.is_stopped {
        return Some(format!("The recording stopped: {wait_max} waited for {behind}, all that may."));
    }
    // while a judge hangs, nearly all that may wait does: what went is the news
    if now.unjudged.get() > 0 {
        return Some(format!("{} went before every judge had looked at it.", Size(now.unjudged.get())));
    }
    if let Some(left) = &now.unwritten {
        let many = counted(left.pieces.len(), "file", "files");
        return Some(format!("The disk refused {many}: what they hold is only in memory."));
    }
    if now.waiting.get() > rule.wait_max.get() / 2 {
        return Some(format!("{behind} is behind: {} of at most {wait_max} wait for it.", Size(now.waiting.get())));
    }
    if now.around.too_many > 0 {
        let many = counted(now.around.too_many, "stretch was", "stretches were");
        return Some(format!("{many} not kept: the run has as many as it may."));
    }
    // a rule that keeps nothing past its window has no limit to reach
    (is_full && rule.kept_max.get() > 0).then(|| match rule.full {
        OnKeptFull::KeepNewest => "Kept data reached its limit: the oldest stretches go for new ones.".to_owned(),
        _ => "Kept data reached its limit: new stretches are not kept.".to_owned(),
    })
}

impl KeepLive<'_> {
    /// The settings of the rule, name and value.
    pub fn settings(&self) -> Vec<(String, String)> {
        let rule = self.rule;
        let kept = match rule.kept_max.get() {
            0 => "nothing".to_owned(),
            max => format!("up to {}", Size(max)),
        };
        let mut out = vec![
            row("window", format!("the last {}", window_text(&rule.window))),
            row("keeps past it", kept),
            row(
                "once that is full",
                match rule.full {
                    OnKeptFull::KeepFirst => "the first stay",
                    OnKeptFull::KeepNewest => "the newest stay",
                    OnKeptFull::Unknown(_) => "not known here",
                },
            ),
            row("waits for judges", format!("up to {}", Size(rule.wait_max.get()))),
            row(
                "if one hangs",
                match rule.hung {
                    OnHungJudge::DropAndTell => "data goes unseen",
                    OnHungJudge::StopRecording => "the recording stops",
                    OnHungJudge::Unknown(_) => "not known here",
                },
            ),
        ];
        out.extend(rule.around.iter().map(|a| {
            let what = match a.what {
                AroundWhat::Errors => "around errors",
                AroundWhat::Warnings => "around warnings",
                AroundWhat::Unknown(_) => "around others",
            };
            row(what, format!("{} before, {} after", nanos(a.before), nanos(a.after)))
        }));
        out.push(row("overview of the rest", if rule.overview { "on" } else { "off" }));
        out.push(row(
            "to disk",
            match rule.disk {
                KeepOnDisk::KeptWhileRecording => "kept data, while recording",
                KeepOnDisk::Nothing => "nothing",
                KeepOnDisk::Window => "the window too",
                KeepOnDisk::Unknown(_) => "not known here",
            },
        ));
        out
    }

    /// What the track holds and what came of the rule, name and value: what is none of is left out past the first two.
    pub fn numbers(&self) -> Vec<(String, String)> {
        let Some(now) = self.now else {
            return Vec::new();
        };
        let size = |bytes: u64| Size(bytes).to_string();
        let kept = format!("{}, {}", counted(self.stretches, "stretch", "stretches"), size(now.kept.get()));
        let mut out = vec![row("held in the window", size(now.window.get())), row("kept past it", kept)];
        let around = &now.around;
        let mut some = |name: &str, n: u64, value: String| out.extend((n > 0).then(|| row(name, value)));
        some("waits for judges", now.waiting.get(), size(now.waiting.get()));
        some("went unseen", now.unjudged.get(), size(now.unjudged.get()));
        some("from before the rule", now.without_rule.get(), size(now.without_rule.get()));
        some("only in memory", now.in_memory.get(), size(now.in_memory.get()));
        some("written to disk", now.written.get(), size(now.written.get()));
        some("errors not kept", around.too_many, around.too_many.to_string());
        some("kept in part", around.cuts, around.cuts.to_string());
        some("came too late", around.late, counted(around.late, "item", "items"));
        some("not read", around.not_read, counted(around.not_read, "item", "items"));
        out
    }

    /// The readers the rule asks before data goes, the one furthest behind first, each with how far it is.
    pub fn judges(&self) -> Vec<(String, String)> {
        let judges = self.now.map_or(&[][..], |n| n.judges.as_slice());
        judges.iter().map(|j| (keep_name(&j.name), self.behind(j))).collect()
    }

    /// The readers the rule waits for none of, as the track has as many judges as it may; none where there is none.
    pub fn no_judges(&self) -> Option<String> {
        let around = &self.now?.around;
        let mut names: Vec<String> = around.without_judge.iter().map(|n| keep_name(n)).collect();
        if around.without_judge_more > 0 {
            names.push(counted(around.without_judge_more, "other reader", "other readers"));
        }
        (!names.is_empty()).then(|| format!("Not waited for, as the track has all the judges it may: {}.", names.join(", ")))
    }

    fn behind(&self, judge: &JudgeMark) -> String {
        if judge.is_lost {
            return "ended early, data waits for it".to_owned();
        }
        match (judge.mark, self.live) {
            (None, _) => "has looked at nothing yet".to_owned(),
            (Some(mark), Some((live, clock))) if mark < live => {
                format!("{} behind", duration_on(clock, i128::from(live.0) - i128::from(mark.0)).brief())
            }
            _ => "up to date".to_owned(),
        }
    }
}

fn row(name: impl Into<String>, value: impl Into<String>) -> (String, String) {
    (name.into(), value.into())
}

/// A length as a rule gives it.
fn nanos(n: Nanos<u64>) -> String {
    duration_of(i128::from(n.get()), NANOS_PER_S).brief().to_string()
}

/// "1 stretch", "14 stretches".
fn counted(n: impl TryInto<u64>, one: &str, many: &str) -> String {
    let n = n.try_into().unwrap_or(u64::MAX);
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use eventfull_core::{KeepAround, KeepWindow};
    use eventfull_store::{AroundNow, Unwritten};
    use exact_units::Bytes;

    use super::*;

    const MB: u64 = 1_000_000;

    fn rule() -> KeepRule {
        let window = KeepWindow { age: Some(Nanos::new(60_000_000_000)), bytes: None };
        KeepRule::new(window, Bytes::new(64 * MB), Bytes::new(200 * MB))
    }

    fn now(kept: u64, waiting: u64) -> KeepNow {
        KeepNow {
            rule: Some(rule()),
            window: Bytes::new(50 * MB),
            waiting: Bytes::new(waiting * MB),
            kept: Bytes::new(kept * MB),
            without_rule: Bytes::new(0),
            judges: Vec::new(),
            unjudged: Bytes::new(0),
            undeleted: None,
            in_memory: Bytes::new(0),
            written: Bytes::new(0),
            unwritten: None,
            unsynced: Bytes::new(0),
            behind: Bytes::new(0),
            waits: eventfull_store::WriterWaits::default(),
            is_stopped: false,
            around: AroundNow::default(),
        }
    }

    fn sign(rule: &KeepRule, now: &KeepNow) -> KeepSign {
        let is_full = now.kept.get() == 190 * MB;
        KeepSign::new(&KeepLive { rule, now: Some(now), stretches: 14, is_full, live: None })
    }

    #[test]
    fn the_sign_says_the_window_and_the_budget() {
        let s = sign(&rule(), &now(120, 32));
        assert_eq!(s.text, "last 1 min, 14 stretches kept, 120 MB of 200 MB");
        assert_eq!(s.warning, None, "half of what may wait is no warning yet");
        let none = KeepRule { kept_max: Bytes::new(0), ..rule() };
        assert_eq!(sign(&none, &now(0, 0)).text, "last 1 min", "nothing is ever kept past it");
    }

    /// While a judge hangs nearly all that may wait does, which hides no loss.
    #[test]
    fn a_loss_is_told_before_a_judge_behind() {
        let hangs = KeepNow { unjudged: Bytes::new(3 * MB), ..now(0, 64) };
        let told = sign(&rule(), &hangs).warning;
        assert_eq!(told.as_deref(), Some("3 MB went before every judge had looked at it."));
    }

    #[test]
    fn each_state_that_needs_a_look_has_its_warning() {
        let warns = |rule: &KeepRule, now: KeepNow| sign(rule, &now).warning.unwrap_or_default();
        assert_eq!(warns(&rule(), now(0, 33)), "a judge is behind: 33 MB of at most 64 MB wait for it.");
        let stopped = KeepNow { is_stopped: true, ..now(0, 64) };
        assert_eq!(warns(&rule(), stopped), "The recording stopped: 64 MB waited for a judge, all that may.");
        let unseen = KeepNow { unjudged: Bytes::new(3 * MB), ..now(0, 0) };
        assert_eq!(warns(&rule(), unseen), "3 MB went before every judge had looked at it.");
        let on_full_disk = KeepNow {
            unwritten: Some(Unwritten { pieces: vec![3, 4], why: "no space left".to_owned() }),
            ..now(0, 33)
        };
        assert_eq!(warns(&rule(), on_full_disk), "The disk refused 2 files: what they hold is only in memory.");
        let refused = KeepNow {
            around: AroundNow { too_many: 2, ..AroundNow::default() },
            ..now(0, 0)
        };
        assert_eq!(warns(&rule(), refused), "2 stretches were not kept: the run has as many as it may.");
        assert_eq!(warns(&rule(), now(190, 0)), "Kept data reached its limit: new stretches are not kept.");
        let newest = KeepRule { full: OnKeptFull::KeepNewest, ..rule() };
        assert_eq!(warns(&newest, now(190, 0)), "Kept data reached its limit: the oldest stretches go for new ones.");
    }

    #[test]
    fn the_card_has_every_setting_and_only_the_numbers_there_are() {
        let mut rule = rule();
        rule.around.push(KeepAround::default()).expect("room for one");
        let around = AroundNow {
            too_many: 1,
            late: 7,
            without_judge: ["x\ny".to_owned()].into(),
            ..AroundNow::default()
        };
        let now = KeepNow {
            around,
            in_memory: Bytes::new(51 * MB),
            written: Bytes::new(120 * MB),
            ..now(120, 0)
        };
        let live = KeepLive {
            rule: &rule,
            now: Some(&now),
            stretches: 1,
            is_full: false,
            live: None,
        };
        let settings = live.settings();
        assert!(settings.contains(&row("around errors", "10 ms before, 10 ms after")), "{settings:?}");
        assert!(settings.contains(&row("if one hangs", "data goes unseen")), "{settings:?}");
        let numbers = [
            row("held in the window", "50 MB"),
            row("kept past it", "1 stretch, 120 MB"),
            row("only in memory", "51 MB"),
            row("written to disk", "120 MB"),
            row("errors not kept", "1"),
            row("came too late", "7 items"),
        ];
        assert_eq!(live.numbers(), numbers);
        assert_eq!(live.no_judges().as_deref(), Some("Not waited for, as the track has all the judges it may: x y."));
        assert_eq!(KeepLive { now: None, ..live }.numbers(), [], "not known, not zero");
    }
}
