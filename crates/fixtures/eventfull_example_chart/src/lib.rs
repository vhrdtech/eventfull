//! The example chart of the guide to modules (MOD-16): who sent which frame to whom, with time down.
#![forbid(unsafe_code)]

use eventfull_chart_module::api::{Arrows, AxisOwned, ChartInfoOwned, ChartKind, ClickOwned, MarkOwned, RequestOwned, Role};
use eventfull_chart_module::tables::{ColumnAt, InputInfoOwned, KindNeeded, Place, RoleNeeded};
use eventfull_chart_module::{
    Chart, Desk, Module, Result as ChartResult, Sent, Sheet, Work, axis, choice, is_place, layer, names_axis, need, pane, too_large, unfit,
    xy,
};

/// The most frames of a ladder: with more of them nobody can tell the arrows apart.
const FRAMES_MAX: u64 = 20_000;
/// The most peers, for the same reason.
const PEERS_MAX: usize = 24;

/// The module: its one chart.
pub fn module() -> Module {
    Module::new("org.example.ladder", "Ladder", "1.0.0", "MIT OR Apache-2.0").chart(Ladder)
}

struct Ladder;

impl Chart for Ladder {
    fn info(&self) -> ChartInfoOwned {
        ChartInfoOwned {
            id: "ladder".to_owned(),
            label: "Ladder of frames".to_owned(),
            about: "Each frame as an arrow from its sender to its receiver, time down. A frame without a time, a sender or \
                    a receiver is left out."
                .to_owned(),
            menu: "Protocols".to_owned(),
            settings: vec![],
            kind: ChartKind::Tile,
            inputs: vec![InputInfoOwned {
                label: "Frames".to_owned(),
                tables_min: 1,
                tables_max: 1,
                needs: vec![
                    need("Time", KindNeeded::Number, RoleNeeded::Independent),
                    need("From", KindNeeded::Text, RoleNeeded::Label),
                    need("To", KindNeeded::Text, RoleNeeded::Label),
                ],
            }],
            tracks_max: 0,
            properties_max: 0,
        }
    }

    fn draw(&self, request: RequestOwned, mut desk: Desk) -> Work<ChartResult<Sent>> {
        Box::pin(async move {
            // the kit checked the request: one table with three columns
            let table = request.tables.into_iter().next().ok_or_else(|| unfit(Place::All, "There is no table."))?;
            if table.rows > FRAMES_MAX {
                return Err(too_large(format!("A ladder shows {FRAMES_MAX} frames at most. Filter the table first.")));
            }
            let mut frames = Frames::default();
            let mut first = 0;
            while let Some(block) = desk.next().await {
                let [times, from, to] = block.columns.as_slice() else { continue };
                let times = times.as_numbers().unwrap_or_default();
                for (at, time) in times.iter().enumerate() {
                    if let (true, Some(from), Some(to)) = (is_place(*time), from.text(at), to.text(at)) {
                        let (from, to) = (frames.peer(from)?, frames.peer(to)?);
                        frames.list.push(Frame { row: first + at as u32, time: *time, from, to });
                    }
                }
                first += times.len() as u32;
            }
            if frames.list.is_empty() {
                return Err(unfit(Place::Table(0), "No frame has a time, a sender and a receiver."));
            }
            let unit = table.columns.first().map_or("", |time| &time.column.unit);
            Ok(frames.ladder(unit))
        })
    }
}

/// A frame of the table.
struct Frame {
    row: u32,
    time: f64,
    /// The places of its sender and its receiver among the peers.
    from: u32,
    to: u32,
}

/// What the ladder shows.
#[derive(Default)]
struct Frames {
    /// Each peer once, in the order they are first seen.
    peers: Vec<String>,
    list: Vec<Frame>,
}

impl Frames {
    /// The place of the peer `name`, which may be new.
    fn peer(&mut self, name: &str) -> ChartResult<u32> {
        let known = self.peers.iter().position(|peer| peer == name);
        let at = known.unwrap_or(self.peers.len());
        if at == PEERS_MAX {
            let place = Place::Column(ColumnAt { table: 0, column: 1 });
            return Err(unfit(place, format!("A ladder shows {PEERS_MAX} peers at most. Filter the table first.")));
        }
        if known.is_none() {
            self.peers.push(name.to_owned());
        }
        Ok(at as u32)
    }

    fn ladder(self, unit: &str) -> Sent {
        let mut sheet = Sheet::default();
        let times = sheet.numbers(self.list.iter().map(|frame| frame.time));
        let from = sheet.whole(self.list.iter().map(|frame| frame.from));
        let to = sheet.whole(self.list.iter().map(|frame| frame.to));
        let mark = Arrows { from_x: from, from_y: times, to_x: to, to_y: times };
        let mut arrows = layer("", MarkOwned::Arrows(mark), Role::Series(0));
        arrows.card = vec![choice("From", self.peers.clone(), from), choice("To", self.peers.clone(), to)];
        let rows = sheet.whole(self.list.iter().map(|frame| frame.row));
        arrows.click = Some(ClickOwned::Select { table: 0, rows });
        let time = AxisOwned { reversed: true, ..axis("Time", unit) };
        sheet.chart(vec![pane(xy(names_axis("", self.peers), time), vec![arrows])], &[])
    }
}
