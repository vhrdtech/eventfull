use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::Duration;

use eventfull_audio_check::{Followed, follow, show};
use eventfull_audio_in::{ChangeKind, FakeEndpoint, FakeInput, ProbeCause, UMC202HD_ID};

/// Longest the follow may take: only a guard, far past the settle and any load.
const GUARD: Duration = Duration::from_secs(600);

#[test]
fn a_follow_reports_the_first_probe_each_change_and_the_probe_after_it() {
    let input = Arc::new(FakeInput::new(FakeEndpoint::umc202hd()));
    let teller = Arc::clone(&input);
    let mut seen = Vec::new();
    follow(&input, UMC202HD_ID, GUARD, |followed| {
        if let Followed::Probed(probed) = followed
            && probed.cause == ProbeCause::First
        {
            teller.tell_change(UMC202HD_ID, ChangeKind::Property);
        }
        seen.push(followed);
        let told = seen.iter().any(|f| matches!(f, Followed::Changed { kind: ChangeKind::Property, .. }));
        let again = seen.iter().any(|f| matches!(f, Followed::Probed(p) if p.count.get() == 2));
        if told && again {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })
    .expect("follows");

    let Some(Followed::Probed(first)) = seen.first() else {
        panic!("the first probe comes first: {seen:?}")
    };
    assert_eq!(first.count.get(), 1);
    let again = seen.iter().find_map(|f| {
        if let Followed::Probed(p) = f {
            (p.count.get() == 2).then_some(*p)
        } else {
            None
        }
    });
    assert_eq!(again.map(|p| p.cause), Some(ProbeCause::Changed { kind: ChangeKind::Property }), "{seen:?}");
    let lines: String = seen.iter().map(|f| show::followed(f, &|_, text| text.to_owned())).collect();
    assert!(lines.contains("probed     #1 the first"), "{lines}");
    assert!(lines.contains("told     one of its properties changed"), "{lines}");
    assert!(lines.contains("probed     #2 again: one of its properties changed"), "{lines}");
}
