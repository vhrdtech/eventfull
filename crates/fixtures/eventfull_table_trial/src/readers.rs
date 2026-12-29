//! The honest reader: files of counts, a made-up format.
//!
//! After four letters comes the number of curves as one byte. Each curve has the length of its name as one byte, the name, the
//! number of its counts as four bytes, and its counts of two bytes each.

use eventfull_reader_module::api::{
    Extent, FileHeadOwned, FoundOwned, LeftOutOwned, PartOwned, PartShapeOwned, ReaderInfoOwned, RequestOwned, RestOwned, SignatureOwned,
    Sure,
};
use eventfull_reader_module::tables::{
    CellsOwned, ColumnOwned, ConditionOwned, ConditionValueOwned, KindOwned, Place, Role, Stored, ValuesOwned, name as name_of,
};
use eventfull_reader_module::{Desk, Group as _, Module, Reader, Result, Work, settings, unfit};

use crate::{CountsSettings, Order};

/// The letters such a file starts with.
const MAGIC: &[u8] = b"CNTS";
/// The counts read at once.
const COUNTS_AT_ONCE: u64 = 1000;

/// An honest module of one reader.
pub fn readers() -> Module {
    Module::new("tech.vhrd.trial-readers", "Trial readers", "1.0.0", "MIT")
        .reader(Counts)
        .group::<CountsSettings>()
}

/// A file of `curves`, each a name and its counts, with `after` behind them.
///
/// # Panics
///
/// When a name or a list is longer than the format takes.
pub fn counts_file(curves: &[(&str, &[u16])], after: &[u8]) -> Vec<u8> {
    let mut file = MAGIC.to_vec();
    file.push(u8::try_from(curves.len()).expect("few curves"));
    for (name, counts) in curves {
        file.push(u8::try_from(name.len()).expect("a short name"));
        file.extend_from_slice(name.as_bytes());
        file.extend_from_slice(&u32::try_from(counts.len()).expect("a short list").to_le_bytes());
        file.extend(counts.iter().flat_map(|count| count.to_le_bytes()));
    }
    file.extend_from_slice(after);
    file
}

/// Reads files of counts.
struct Counts;

/// Where the counts of a curve are.
struct Curve {
    at: u64,
    counts: u64,
}

impl Reader for Counts {
    fn info(&self) -> ReaderInfoOwned {
        ReaderInfoOwned {
            id: "counts".to_owned(),
            label: "Counts".to_owned(),
            about: "Reads curves of 16-bit counts.".to_owned(),
            extensions: vec!["cnt".to_owned()],
            signatures: vec![SignatureOwned { at: 0, bytes: MAGIC.to_vec() }],
            settings: vec![CountsSettings::ID.to_owned()],
        }
    }

    fn recognise(&self, file: &FileHeadOwned) -> Option<(Sure, String)> {
        file.head.starts_with(MAGIC).then(|| (Sure::Sure, "The file starts with CNTS.".to_owned()))
    }

    fn read(&self, request: RequestOwned, mut desk: Desk) -> Work<Result<RestOwned>> {
        Box::pin(async move {
            let order = settings::<CountsSettings>(&request.settings)?.order;
            let (found, curves) = find(&mut desk).await?;
            for part in desk.choose(found).await.parts {
                let curve = curves.get(usize::from(part)).ok_or_else(|| unfit(Place::All, "The curve is not there."))?;
                for from in (0..curve.counts).step_by(COUNTS_AT_ONCE as usize) {
                    let more = (curve.counts - from).min(COUNTS_AT_ONCE);
                    let bytes = desk.bytes(curve.at + from * 2, more * 2).await?;
                    let count = |two: &[u8; 2]| match order {
                        Order::HighFirst => u16::from_be_bytes(*two),
                        Order::LowFirst | Order::Unknown(_) => u16::from_le_bytes(*two),
                    };
                    let values = ValuesOwned::U16(bytes.as_chunks().0.iter().map(count).collect());
                    desk.give(part, vec![CellsOwned { missing: vec![], values }]).await;
                }
            }
            Ok(RestOwned::default())
        })
    }
}

/// What the file holds, and where.
async fn find(desk: &mut Desk) -> Result<(FoundOwned, Vec<Curve>)> {
    let head = desk.bytes(0, 5).await?;
    let Some([count]) = head.strip_prefix(MAGIC) else {
        return Err(unfit(Place::All, "The file does not start with CNTS."));
    };
    let (mut parts, mut curves) = (Vec::new(), Vec::new());
    let mut at = 5;
    for n in 0..*count {
        let len = desk.bytes(at, 1).await?.first().copied().map_or(0, u64::from);
        let name = desk.bytes(at + 1, len + 4).await?;
        let (name, counts) = name.split_last_chunk().unwrap_or((&[], &[0; 4]));
        let counts = u64::from(u32::from_le_bytes(*counts));
        let name = name_of(&String::from_utf8_lossy(name));
        at += len + 5;
        // the counts lie within the file before anything of them is told
        if at + counts * 2 > desk.size() {
            return Err(unfit(Place::All, format!("The file is cut short: curve {n} has {counts} counts.")));
        }
        curves.push(Curve { at, counts });
        parts.push(part(if name.is_empty() { format!("Curve {n}") } else { name }, counts));
        at += counts * 2;
    }
    if parts.is_empty() {
        return Err(unfit(Place::All, "The file has no curves."));
    }
    let mut left_out = Vec::new();
    if at < desk.size() {
        let len = desk.size() - at;
        left_out.push(LeftOutOwned {
            text: "Bytes behind the last curve.".to_owned(),
            at: Some(Extent { at, len }),
        });
    }
    Ok((FoundOwned { parts, left_out, ..FoundOwned::default() }, curves))
}

fn part(name: String, counts: u64) -> PartOwned {
    let column = ColumnOwned {
        name: "counts".to_owned(),
        unit: String::new(),
        role: Role::Measured,
        kind: KindOwned::Number { stored: Stored::U16 },
    };
    PartOwned {
        name,
        conditions: vec![ConditionOwned {
            name: "instrument".to_owned(),
            value: ConditionValueOwned::Text("trial".to_owned()),
        }],
        shape: PartShapeOwned::Table { columns: vec![column], rows: Some(counts) },
    }
}
