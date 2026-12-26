//! What a list of marks costs on its way from a module to a picture: `cargo run --release -p eventfull_chart_trial --example measure`.

#![expect(clippy::print_stdout, reason = "it prints what it measured")]

use std::hint::black_box;
use std::time::Instant;

use eventfull_chart_api::Filler;
use eventfull_chart_trial::{Many, Sent, many, many_boxes, offered};
use ve_chart::{Canvas, Layout, Words};

/// Runs of each step; the middle one counts.
const RUNS: usize = 5;

fn middle<T>(what: &str, mut step: impl FnMut() -> T) -> T {
    let mut times = Vec::new();
    let mut last = None;
    for _ in 0..RUNS {
        let start = Instant::now();
        last = Some(black_box(step()));
        times.push(start.elapsed().as_secs_f64() * 1e3);
    }
    times.sort_by(f64::total_cmp);
    println!("  {what:<28} {:>9.2} ms", times.get(RUNS / 2).expect("at least one run"));
    last.expect("at least one run")
}

fn way(what: &str, sent: &Sent) {
    let offered = offered(false);
    println!("{what}");
    let messages = middle("encode", || sent.messages().expect("a drawing has a wire form"));
    let bytes: usize = messages.iter().map(Vec::len).sum();
    println!("  {:<28} {:>9} in {} messages", "bytes", bytes, messages.len());
    let (whole, blocks) = messages.split_first().expect("a drawing comes first");
    let taken = middle("read and check", || {
        let mut filler = Filler::new(whole, &offered)?;
        blocks.iter().try_for_each(|block| filler.block(block))?;
        filler.finish(&())
    });
    let checked = match taken {
        Ok(checked) => checked,
        Err(refused) => return println!("  refused: {refused}"),
    };
    let chart = middle("convert", || eventfull_chart_draw::chart(&checked)).expect("a checked drawing is a chart");
    let words = Words::default();
    let mut layout = Layout::new();
    middle("lay out", || {
        chart.lay_out(&mut layout, &Canvas::new([1200.0, 700.0], &words)).map(|scene| scene.shapes().len())
    })
    .expect("a chart with values has a layout");
}

fn main() {
    for count in [10_000, 100_000] {
        way(&format!("{count} boxes with a colour, an id, a card and a click"), &many_boxes(count));
    }
    for kind in [Many::Arrows, Many::Points, Many::Outline] {
        way(&format!("100000 {kind:?}"), &many(kind, 100_000));
    }
    for (kind, count) in [(Many::Circles, 4_000), (Many::Discs, 4_000), (Many::Names, 1_900)] {
        way(&format!("{count} {kind:?}"), &many(kind, count));
    }
    way("a line of 2 million values", &many(Many::Line, 2_000_000));
    way("1024 x 1024 cells", &many(Many::Cells, 1024 * 1024));
    for side in [64, 90] {
        way(
            &format!("{side} x {side} cells of noise, 8 lines of equal value"),
            &many(Many::Contours, side * side),
        );
    }
}
