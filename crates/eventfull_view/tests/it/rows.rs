//! Row order, default and user groups, pinned and hidden rows, and clock lane groups.

use eventfull_core::TrackId;
use eventfull_time::ClockKey;
use eventfull_view::rows::{Entry, Rows, TrackInfo, build};
use eventfull_view::{GroupDefOwned, GroupKeyOwned, LayoutOwned};

fn t(id: u64, path: &str, clock: u64) -> TrackInfo {
    TrackInfo {
        id: TrackId(id),
        path: path.split('.').map(str::to_owned).collect(),
        clock: ClockKey(clock),
    }
}

fn tracks() -> Vec<TrackInfo> {
    vec![
        t(50, "link[1].tx.frames", 1),
        t(10, "link[1].rx.frames", 1),
        t(11, "link[1].rx.errors", 1),
        t(20, "power.vbus", 2),
        t(30, "adc.ch0", 3),
        t(40, "cpu", 1),
    ]
}

/// Clock 2 maps to clock 1; clock 3 has no path.
fn has_path(from: ClockKey, to: ClockKey) -> bool {
    from == ClockKey(2) && to == ClockKey(1)
}

/// Each lane's lines as `depth:label`, groups marked `+` (open) or `-` (folded).
fn lines(rows: &Rows) -> Vec<Vec<String>> {
    rows.lanes
        .iter()
        .map(|l| {
            let pinned = l.pinned.iter().map(|e| format!("pin:{}", line(e)));
            pinned.chain(l.entries.iter().map(line)).collect()
        })
        .collect()
}

fn line(e: &Entry) -> String {
    match e {
        Entry::Group { label, depth, collapsed, .. } => format!("{depth}{}{label}", if *collapsed { '-' } else { '+' }),
        Entry::Track { track, depth, .. } => format!("{depth}:{}", track.0),
    }
}

#[test]
fn identity_order_and_default_groups() {
    let rows = build(&tracks(), &LayoutOwned::new("x"), ClockKey(1), has_path);
    assert_eq!(
        lines(&rows),
        [
            vec!["0:40", "0+link[1]", "1+rx", "2:11", "2:10", "1+tx", "2:50", "0+power", "1:20"],
            vec!["0+adc", "1:30"],
        ]
    );
    assert!(rows.lanes.first().is_some_and(|l| l.main && l.clock == ClockKey(1)));
    assert!(
        rows.lanes.get(1).is_some_and(|l| !l.main && l.clock == ClockKey(3)),
        "an unmapped clock gets its own lane"
    );
}

#[test]
fn input_order_never_changes_rows() {
    let mut shuffled = tracks();
    let layout = LayoutOwned::new("x");
    let first = build(&shuffled, &layout, ClockKey(1), has_path);
    for _ in 0..shuffled.len() {
        shuffled.rotate_left(1);
        shuffled.swap(0, 2);
        assert_eq!(build(&shuffled, &layout, ClockKey(1), has_path), first);
    }
    shuffled.extend(tracks());
    assert_eq!(build(&shuffled, &layout, ClockKey(1), has_path), first, "a track listed twice counts once");
}

#[test]
fn layout_orders_pins_hides_folds_and_groups() {
    let mut layout = LayoutOwned::new("x");
    layout.row_mut(TrackId(50)).across_px = Some(40);
    layout.row_mut(TrackId(40)).pinned = true;
    layout.row_mut(TrackId(11)).hidden = true;
    layout.groups.push(GroupDefOwned { name: "mine".into(), members: vec![TrackId(20), TrackId(30)] });
    layout.set_collapsed(&GroupKeyOwned::Path { segments: vec!["link[1]".into(), "rx".into()] }, true);
    let rows = build(&tracks(), &layout, ClockKey(1), has_path);
    assert_eq!(
        lines(&rows),
        [
            vec!["pin:0:40", "0+mine", "1:20", "0+link[1]", "1+tx", "2:50", "1-rx"],
            vec!["0+mine", "1:30"]
        ]
    );
    assert_eq!(rows.hidden, [TrackId(11)]);
    let tx = rows
        .lanes
        .first()
        .and_then(|l| l.entries.iter().find(|e| matches!(e, Entry::Track { track: TrackId(50), .. })));
    assert!(matches!(tx, Some(Entry::Track { across_px: Some(40), .. })));
    let rx = rows
        .lanes
        .first()
        .and_then(|l| l.entries.iter().find(|e| matches!(e, Entry::Group { collapsed: true, .. })));
    assert!(
        matches!(rx, Some(Entry::Group { members, .. }) if members == &[TrackId(10)]),
        "a folded group lists its members"
    );
}

#[test]
fn depth_limit_flattens_deep_paths() {
    let mut layout = LayoutOwned::new("x");
    layout.depth_max = 1;
    let rows = build(&tracks(), &layout, ClockKey(1), has_path);
    let main = lines(&rows).into_iter().next().expect("main lane");
    assert_eq!(main, ["0:40", "0+link[1]", "1:11", "1:10", "1:50", "0+power", "1:20"]);
    layout.depth_max = 0;
    let rows = build(&tracks(), &layout, ClockKey(1), has_path);
    assert!(rows.lanes.iter().flat_map(|l| &l.entries).all(|e| matches!(e, Entry::Track { depth: 0, .. })));
}

#[test]
fn reference_clock_picks_the_main_lane() {
    let rows = build(&tracks(), &LayoutOwned::new("x"), ClockKey(3), has_path);
    let clocks: Vec<(ClockKey, bool)> = rows.lanes.iter().map(|l| (l.clock, l.main)).collect();
    assert_eq!(clocks, [(ClockKey(3), true), (ClockKey(1), false), (ClockKey(2), false)]);
}
