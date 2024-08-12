use std::sync::Arc;
use std::time::Duration;

use tokio::sync::RwLock;

use crate::event::{Event, EventId};
use crate::time::Instant;
use crate::timeline::Track;

#[derive(Clone)]
pub struct Settings {
    pub paused: bool,
    pub start_from: Instant,
    pub delay: Delay,
    /// If None - events, if Some - spans
    pub event_duration: Option<crate::time::Duration>,
    /// Batch N events together, sleeping N*delay in between
    pub batch: Option<u32>,
}

#[derive(Clone)]
pub enum Delay {
    Constant(crate::time::Duration),
    // RandomInRange(NanoSeconds, NanoSeconds),
    // RandomFromSet(Vec<NanoSeconds>),
}

pub async fn event_generator(track: Arc<RwLock<Track>>, settings: Arc<RwLock<Settings>>) {
    let mut event_id = 0;
    let mut event_time = Instant(0);
    loop {
        let settings = settings.read().await.clone();

        if settings.paused {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        }

        let mut events = vec![];
        for _ in 0..settings
            .batch
            .map(|b| if b == 0 { 1 } else { b })
            .unwrap_or(1)
        {
            let event = Event {
                event_id: EventId(event_id),
                data: None,
            };
            event_id += 1;
            let event_end = settings
                .event_duration
                .map(|d| Instant(event_time.0 + d.0 as i64))
                .unwrap_or(Instant(event_time.0 + 1));
            events.push((event_time..event_end, event));
            match settings.delay {
                Delay::Constant(delay) => {
                    event_time = Instant(event_time.0 + delay.0 as i64);
                }
            }
        }
        println!("pushing: {:?}", events);
        {
            let mut track = track.write().await;
            track.push_non_periodic(&events);
        }

        match settings.delay {
            Delay::Constant(delay) => {
                tokio::time::sleep(Duration::from_nanos(delay.0)).await;
            }
        };
    }
}
