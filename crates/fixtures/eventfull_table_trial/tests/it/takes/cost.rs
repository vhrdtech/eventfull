//! What a reader costs by the way it reads: the calls that bring bytes, and the bytes.

use eventfull_reader_module::api::{FileHeadOwned, ReaderInfoOwned, RequestOwned, RestOwned, Sure};
use eventfull_reader_module::{Desk, Module, Reader, Result, Work, only};
use futures_lite::future::block_on;

use super::host::{Cost, Job, all, read};

/// The bytes of the file.
const SIZE: u64 = 4 << 20;

/// How a reader goes through the file.
#[derive(Clone, Copy)]
enum Way {
    /// 16 bytes at a time, from the start to the end.
    Steps,
    /// 16 bytes at each 64 KiB, from the end to the start, as an index leads.
    Jumps,
    /// 16 bytes at a time through all of it, as often as a job may ask for a file.
    Again,
}

impl Reader for Way {
    fn info(&self) -> ReaderInfoOwned {
        ReaderInfoOwned {
            id: "way".to_owned(),
            label: "Way".to_owned(),
            about: "Reads in its way.".to_owned(),
            extensions: vec![],
            signatures: vec![],
            settings: vec![],
        }
    }

    fn recognise(&self, _: &FileHeadOwned) -> Option<(Sure, String)> {
        None
    }

    fn read(&self, _: RequestOwned, mut desk: Desk) -> Work<Result<RestOwned>> {
        let way = *self;
        Box::pin(async move {
            let places: Box<dyn Iterator<Item = u64> + Send> = match way {
                Self::Steps => Box::new((0..SIZE).step_by(16)),
                Self::Jumps => Box::new((0..SIZE >> 16).rev().map(|n| n << 16)),
                Self::Again => Box::new((0..16).flat_map(|_| (0..SIZE).step_by(16))),
            };
            let mut sum = 0_u64;
            for at in places {
                sum += desk.bytes(at, 16).await?.iter().map(|byte| u64::from(*byte)).sum::<u64>();
            }
            desk.choose(only(crate::part_of(sum))).await;
            Ok(RestOwned::default())
        })
    }
}

fn cost(way: Way) -> Cost {
    let module = Module::new("org.example.way", "Way", "1.0.0", "MIT").reader(way);
    let file: Vec<u8> = (0..SIZE).map(|n| (n % 251) as u8).collect();
    let job = Job {
        reader: "way",
        file: &file,
        settings: vec![],
        limits: eventfull_feed_api::Limits::DEFAULT,
        choose: all,
    };
    let attach = async |request| super::attach(&module, 8, |end| Box::new(end), &request);
    block_on(read(&module, attach, &job)).unwrap().1
}

/// Small reads in a row are read ahead: 4 KiB, then twice as much each time up to 256 KiB.
#[test]
fn small_steps_cost_few_calls_and_the_file_once() {
    let cost = cost(Way::Steps);
    assert_eq!((cost.gives, cost.bytes), (21, SIZE));
}

/// A reader that jumps gets no more than the least that an ask counts for: 4 KiB.
#[test]
fn jumps_cost_a_call_each_and_no_large_pieces() {
    let cost = cost(Way::Jumps);
    assert_eq!((cost.gives, cost.bytes), (64, 64 * 4096));
}

/// What is read ahead never uses up what a job may ask for: 16 times the file and 16 MiB.
#[test]
fn a_file_read_as_often_as_allowed_is_not_refused_for_what_was_read_ahead() {
    let cost = cost(Way::Again);
    assert_eq!(cost.bytes, 16 * SIZE);
    assert!(cost.gives < 400, "{cost:?}");
}
