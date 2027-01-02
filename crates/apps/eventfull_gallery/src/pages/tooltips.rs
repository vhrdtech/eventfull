//! The tooltips page (TL-144, TL-55, TL-325): every card over a lane, in both themes. Packets of the sample video, a CAN
//! frame, a log line, an outcome and two groups of CAN frames; a value against the expected one, two
//! runs, an item and its answer; then each reason a stretch of a lane shows no data.

use core::time::Duration;

use egui::{Frame, RichText, ScrollArea, Ui};
use eventfull_core::{Eviction, FactRef, FrameType, KeepWindow, NotOnDisk, RunId};
use eventfull_datagen::can::{Fault, Frame as CanFrame};
use eventfull_samples::media::{VIDEO_FRAME, VideoPacket, video_packets};
use eventfull_store::{Hole, HoleWhy, ItemTimes, KeepHole, KeepHoleWhy, Missing};
use eventfull_time::{Clock, FloatSecs, Moment, Tick, TickSpan};
use eventfull_timeline::card::{self, ItemsCard, QUICK_WIDTH_PX_MAX};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_view::card::{
    Answered, CARD_FIELDS_MAX, CardClock, ComparedRun, ComparedRuns, GroupCard, Judged, KeyValue, LastOfKind, Mark, PairCard, QuickCard,
    Row, Tone,
};
use eventfull_view::colour::LaneColour;
use eventfull_view::decode::{Decoders, Group, LaneDecoder, Tooltip, TrackDecoder, listed_near, packet_type};
use eventfull_view::events::Checked;
use eventfull_view::holes::HoleMark;
use eventfull_view::no_data::{Expected, MissingSource, Near, NoData, NoDataCard, NoDataKey, Unrecorded};
use eventfull_view::status::{Progress, StaleCause, StaleWhy};
use exact_units::{Bytes, Nanos};

use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Item tooltips",
        group: "Assembly",
        element: "Tooltips",
        order: 971,
        story: Story {
            problem: "A card over a lane listed every row a decoder knows, and an empty stretch of a lane had no card \
                      of its own look: what matters was hard to find at a glance.",
            setup: "Every card a lane can show, each in the dark and the light theme. First the items: two packets, a \
                    CAN frame, a log line, an outcome and two groups. Then two things held against each other, and \
                    each reason a stretch shows no data.",
            try_it: "Look for the same thing on several cards: the key value is at the top right, the duration under \
                     it, distances have their sign. Numbers align on their decimal mark.",
            solution: "Every card has its lines in one order, at most eight: title, time, distance, a text or three \
                       fields, foot. A line without content is left out, and a number is never cut.",
        },
        make: || Box::new(TooltipsPage::new()),
    }
}

/// Between two examples and between the two themes, in points.
const GAP_PX: f32 = 12.0;
/// Items in the group shown.
const GROUP_ITEMS: u32 = 40;
/// Frames of video decoded for the page: one group of pictures and some.
const VIDEO_FRAMES: u64 = 45;
/// How finely the pointer tells a time on the page: a millisecond a point.
const POINT: FloatSecs = FloatSecs::of(1e-3);

/// Millisecond `n` on the page's clock, whose tick is a nanosecond.
const fn ms(n: i64) -> Tick {
    Tick(n * 1_000_000)
}

/// The inputs of an item card.
struct Items {
    count: u64,
    items: Vec<ItemTimes>,
    shown: Vec<Option<Tick>>,
    tooltip: Tooltip,
    group: Option<GroupCard>,
    near: u64,
}

/// A card shown.
enum Shown {
    /// The items a decoder read.
    Items(Items),
    /// An item's card as data.
    Quick(QuickCard<'static>),
    /// Something held against another.
    Pair(PairCard),
    /// A stretch without data.
    NoData(NoDataCard<'static>),
}

/// One example: what it is, and its card.
struct Example {
    name: &'static str,
    card: Shown,
}

struct TooltipsPage {
    clock: Option<Clock>,
    examples: Result<Vec<Example>, String>,
}

impl TooltipsPage {
    fn new() -> Self {
        let clock = eventfull_samples::ns_clock().ok();
        let mut examples = item_examples();
        if let (Ok(all), Some(clock)) = (&mut examples, &clock) {
            all.extend(pair_examples(clock));
            all.extend(no_data_examples(clock));
        }
        Self { clock, examples }
    }
}

/// The cards over items: an IDR and a B packet, a CAN frame, a log line, an outcome, two groups of CAN frames.
fn item_examples() -> Result<Vec<Example>, String> {
    let packets = video_packets(VIDEO_FRAMES).map_err(|e| e.to_string())?;
    let video = Decoders::default().for_type(Some(&packet_type()));
    let first_of = |t: FrameType| packets.iter().position(|p| p.frame_type == t).ok_or("no such frame");
    let idr = first_of(FrameType::Idr)?;
    let b = first_of(FrameType::B)?;
    let of = |name, items| Example { name, card: Shown::Items(items) };
    Ok(vec![
        of("An IDR packet", packet_items(&video, &packets, idr..idr + 1)),
        of("A B packet", packet_items(&video, &packets, b..b + 1)),
        of("A CAN frame", can_items()),
        Example { name: "A log line", card: Shown::Quick(log_line()) },
        Example { name: "An outcome", card: Shown::Quick(outcome()) },
        of("A group of several kinds", can_group(&[0x0C4, 0x123, 0x0C4, 0x2A0, 0x0C4])?),
        of("A group of one kind", can_group(&[0x0C4])?),
    ])
}

/// A CAN frame, the last one of its id 10 ms before it.
fn can_items() -> Items {
    let frame = CanFrame {
        start: 1_250_000,
        end: 1_480_000,
        id: 0x123,
        data: vec![0x10, 0x27, 0x64, 0x00],
        fault: Fault::None,
    };
    let item = eventfull_samples::can::item(&frame);
    let mut tooltip = Tooltip::default();
    tooltip.item(0);
    eventfull_sample_decoders::can().tooltip(&item.payload, item.flags, &mut tooltip);
    tooltip.set_last("0x123", Tick(item.start.0 - ms(10).0));
    let times = ItemTimes {
        ordinal: 0,
        start: item.start.0,
        end: item.end.0,
        flags: item.flags,
    };
    Items {
        count: 1,
        items: vec![times],
        shown: Vec::new(),
        tooltip,
        group: None,
        near: 0,
    }
}

/// The card's inputs over a group of CAN frames of the `ids` in turn, the pointer in its middle; the last frame's CRC does
/// not match, where they are of several ids.
fn can_group(ids: &[u16]) -> Result<Items, String> {
    let frames: Vec<CanFrame> = (0..GROUP_ITEMS)
        .zip(ids.iter().cycle())
        .map(|(n, &id)| {
            // 250 µs apart, every seventh 40 µs late
            let start = 3_398_000_000 + 250_000 * i64::from(n) + if n % 7 == 6 { 40_000 } else { 0 };
            let failed = ids.len() > 1 && n + 2 == GROUP_ITEMS;
            CanFrame {
                start,
                end: start + 120_000,
                id,
                data: vec![0x10, 0x27, 0x64, 0x00],
                fault: if failed { Fault::Crc { stuff_bit: 41 } } else { Fault::None },
            }
        })
        .collect();
    let run = eventfull_samples::can::run(&frames).map_err(|e| e.to_string())?;
    let reads = run.reads().map_err(|e| e.to_string())?;
    let decoder = eventfull_sample_decoders::can();
    let lane = LaneDecoder::new(&decoder, &reads);
    let (mut tooltip, mut held) = (Tooltip::default(), Group::default());
    let (all, near) = (0..u64::from(GROUP_ITEMS), u64::from(GROUP_ITEMS / 2));
    lane.tooltip(all.clone(), near, &mut tooltip).map_err(|e| e.to_string())?;
    lane.group(&all, &mut held);
    let clock = eventfull_samples::ns_clock().map_err(|e| e.to_string())?;
    let items = listed_near(&all, near).filter_map(|o| reads.times(o).ok().flatten()).collect();
    Ok(Items {
        count: all.end,
        items,
        shown: Vec::new(),
        tooltip,
        group: Some(GroupCard::of(&held, &clock)),
        near,
    })
}

/// A line of a log, long enough to wrap.
fn log_line() -> QuickCard<'static> {
    QuickCard {
        mark: Mark::Category(2),
        title: "motor",
        key: Some(KeyValue { value: "warning", unit: "", tone: Tone::Warn }),
        time: Some(TickSpan::instant(ms(3_400))),
        cursor: Some(Moment::at(ms(3_520))),
        text: Some("Current limit reached on phase B, torque held at 3.2 N·m until the winding is under 90 °C again."),
        ..QuickCard::default()
    }
}

/// A transfer that failed: its outcome a word in its colour, a path cut in its middle.
fn outcome() -> QuickCard<'static> {
    let row = |name, value, unit| Some(Row { heading: None, name, value, unit, mark: Mark::None });
    let fields: [_; CARD_FIELDS_MAX] = [
        row("sent", "11.75", "MB"),
        row("rate", "0.482", "MB/s"),
        row("file", "/var/lib/recorder/2026-12-04/bench-3/axis-two/position.tape", ""),
    ];
    QuickCard {
        mark: Mark::Category(4),
        title: "upload",
        key: Some(KeyValue { value: "timed out", unit: "", tone: Tone::Error }),
        time: TickSpan::new(ms(1_000), ms(25_400)),
        cursor: Some(Moment::at(ms(900))),
        last: Some(LastOfKind { kind: "upload", at: ms(-61_000) }),
        fields,
        ..QuickCard::default()
    }
}

/// The cards of two things held against each other: a value and the expected one, two runs, an item and its answer.
fn pair_examples(clock: &Clock) -> Vec<Example> {
    let judged = PairCard::judged(&Judged {
        title: "v.out",
        at: ms(3_400),
        measured: (4.71, LaneColour::palette(0)),
        expected: (5.0, LaneColour::palette(1)),
        limit: Some(0.2),
        unit: "V".into(),
        digits: 3,
    });
    let run = |name, value, index| ComparedRun { name, value, colour: LaneColour::palette(index) };
    let compared = PairCard::compared(&ComparedRuns {
        title: "torque",
        at: ms(3_400),
        of: run("run B", -2.88, 3),
        to: run("run A", -3.2, 0),
        own: Some((clock, ms(41_225))),
        unit: "N·m".into(),
        digits: 3,
    });
    let answered = Answered {
        title: "read 12",
        outcome: Some(("ok", Tone::Plain)),
        time: TickSpan::instant(ms(3_398)),
        link: "answered by",
        other: ("ok 12", Mark::Category(2)),
        other_at: Tick(ms(3_399).0 + 310_000),
    };
    [
        ("A value and the one expected", judged),
        ("Two runs compared", compared),
        ("An item and its answer", PairCard::answered(&answered, clock)),
    ]
    .map(|(name, card)| Example { name, card: Shown::Pair(card) })
    .into()
}

/// A mark over `span` for a hole `why`, `joined` holes in it after the first.
fn hole(why: HoleWhy, span: TickSpan, joined: u32) -> HoleMark {
    let run = RunId { record: [1; 16], nonce: 0 };
    HoleMark {
        along: (0.0, 1.0),
        span,
        hole: Hole { layer: run, run, span, why },
        joined,
        has_overview: false,
    }
}

/// A card for each reason a stretch shows no data, times on `clock`.
fn no_data_examples(clock: &Clock) -> Vec<Example> {
    let at = ms(3_400);
    let until = TickSpan::new(Tick(i64::MIN), at).unwrap_or(TickSpan::instant(at));
    let gap = TickSpan::new(ms(3_100), ms(3_700)).unwrap_or(TickSpan::instant(at));
    let near = |name, at: i64| Some(Near { name, at: ms(at) });
    let source = MissingSource {
        project: "bench 3",
        was_on: Some("drive LAB-3, not connected"),
        returns: Some("Its items show again when the drive is back."),
    };
    let expected = Expected {
        waits_for: "Starts when the device sends its first sample.",
        from: Some("power meter, port 2"),
    };
    let unrecorded = Unrecorded {
        span: gap,
        why: Some("Recording was stopped by hand."),
        before: Some("21.4 °C"),
    };
    let computing = NoData::Computing {
        progress: Some(Progress::Steps {
            done: 62,
            of: core::num::NonZeroU64::new(100).unwrap_or(core::num::NonZeroU64::MIN),
        }),
        reached: None,
        reaches_in: Some(Duration::from_secs(40)),
    };
    let said = [
        ("Before the project", NoData::Before { at: ms(-200), start: Tick(0) }),
        ("After the project", NoData::After { at, end: ms(3_000) }),
        ("After now", NoData::NotYet { at, now: ms(3_000), records: true }),
        ("A source missing", NoData::SourceMissing(source)),
        ("A computation failed", NoData::Failed { reason: "Its input holds samples of another shape." }),
        ("Being computed", computing),
        ("Expected", NoData::Expected(expected)),
        ("Not recording", NoData::NotRecorded(unrecorded)),
        ("Being read", NoData::Reading { at }),
        (
            "Nothing happened",
            NoData::Nothing {
                at,
                around: (near("READY", 3_398), near("T=21.4", 3_412)),
                computed: false,
            },
        ),
    ];
    let evicted = HoleWhy::Evicted(Eviction {
        span: until,
        bytes_max: exact_units::Bytes::new(512_000_000),
        first: Tick(0),
        last: Tick(0),
    });
    let limit = Bytes::new(200_000_000);
    let minute = KeepWindow { age: Some(Nanos::new(60_000_000_000)), bytes: None };
    let of_rule = |why| {
        HoleWhy::Dropped(KeepHole {
            span: until,
            items: (0, 48_000),
            bytes: Bytes::new(3_100_000),
            rule: FactRef { run: RunId { record: [1; 16], nonce: 0 }, ordinal: 1 },
            why,
            from: Tick(0),
            to: Tick(0),
        })
    };
    let holes = [
        ("Dropped", evicted, until, 0),
        ("Past the window of a keep rule", of_rule(KeepHoleWhy::PastWindow(minute)), until, 0),
        ("Gone before a judge saw it", of_rule(KeepHoleWhy::Unjudged(limit)), until, 0),
        ("No room for kept data", of_rule(KeepHoleWhy::KeptFull(limit)), until, 0),
        ("Kept, then let go", of_rule(KeepHoleWhy::LetGo(limit)), until, 0),
        ("In memory in a crash", of_rule(KeepHoleWhy::NotOnDisk(NotOnDisk::WriterStopped)), until, 0),
        ("Pruned", HoleWhy::Pruned, gap, 2),
        ("A run missing", HoleWhy::Missing(Missing::Gone), gap, 0),
    ];
    let key = NoDataKey { value: "3.2".to_owned(), unit: "N·m".to_owned() };
    let stale = (
        "A stale value",
        NoDataCard::stale("torque", key, at, &[StaleCause { name: "current".to_owned(), why: StaleWhy::Grew }]),
    );
    said.into_iter()
        .map(|(name, why)| (name, why.card(clock, Some(POINT))))
        .chain(holes.map(|(name, why, span, joined)| (name, NoDataCard::hole(&hole(why, span, joined), false))))
        .chain([stale, ("Not computed", NoDataCard::not_computed("20:46:18.1, 1.26 s"))])
        .map(|(name, card)| Example { name, card: Shown::NoData(card) })
        .collect()
}

/// Packets `range` of `packets`, decoded by `decoder`.
fn packet_items(decoder: &TrackDecoder, packets: &[VideoPacket], range: std::ops::Range<usize>) -> Items {
    let mut tooltip = Tooltip::default();
    let mut items = Vec::new();
    let mut shown = Vec::new();
    for (i, p) in packets.iter().enumerate().skip(range.start).take(range.len()) {
        let ordinal = i as u64;
        tooltip.item(ordinal);
        decoder.tooltip(&p.payload, 0, &mut tooltip);
        let end = p.start.0 + VIDEO_FRAME.0;
        items.push(ItemTimes { ordinal, start: p.start.0, end, flags: 0 });
        shown.push(Some(p.shown));
    }
    Items {
        count: range.len() as u64,
        items,
        shown,
        tooltip,
        group: None,
        near: range.start as u64,
    }
}

/// Draws `e`'s card in `theme`.
fn draw(ui: &mut Ui, theme: &Theme, clock: &Clock, e: &Example) {
    let on = CardClock { clock, point: Some(POINT) };
    card::frame(theme).show(ui, |ui| match &e.card {
        Shown::Items(e) => {
            let input = ItemsCard {
                clock,
                cursor: Some(Moment::at(Tick(0))),
                point: on.point,
                count: e.count,
                group: e.group.as_ref(),
                near: e.near,
                items: &e.items,
                shown: &e.shown,
                tooltip: &e.tooltip,
                checked: Checked::Read,
                unread: 0,
            };
            card::items(ui, theme, &input);
        }
        Shown::Quick(q) => card::quick(ui, theme, q, on),
        Shown::Pair(p) => card::pair(ui, theme, p, on),
        Shown::NoData(n) => card::no_data(ui, theme, n, (on, theme.colors.lane(LaneColour::palette(2)))),
    });
}

/// `e` on the ground of each theme, side by side.
fn example(ui: &mut Ui, theme: &Theme, clock: &Clock, e: &Example) {
    ui.vertical(|ui| {
        ui.label(RichText::new(e.name).font(theme.ui_font()).color(theme.colors.ink2));
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for mode in [Mode::Dark, Mode::Light] {
                let theme = Theme { mode, colors: Theme::of(mode).colors, ..*theme };
                Frame::new().fill(theme.colors.bg).inner_margin(GAP_PX / 2.0).show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(QUICK_WIDTH_PX_MAX);
                        draw(ui, &theme, clock, e);
                    });
                });
            }
        });
    });
}

impl Page for TooltipsPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let theme = &g.theme;
        let (Some(clock), Ok(examples)) = (&self.clock, &self.examples) else {
            let why = self.examples.as_ref().err().map_or("no clock", String::as_str);
            ui.label(RichText::new(format!("No examples: {why}")).color(theme.colors.error));
            return;
        };
        ScrollArea::both().show(ui, |ui| {
            for pair in examples.chunks(2) {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP_PX;
                    for e in pair {
                        example(ui, theme, clock, e);
                    }
                });
                ui.add_space(GAP_PX);
            }
        });
    }
}
