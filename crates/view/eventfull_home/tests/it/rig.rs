//! A home and windows joined by made-up links.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use eventfull_home::{Grant, Home, HomeLimits, PeerId};
use eventfull_marks_api::SessionId;
use eventfull_source::FarSource;
use eventfull_source_testkit::{LinkWays, MadeLink};
use eventfull_store::Store;
use exact_units::{Count, Nanos};

/// A tick of the links, on the clock of the home.
const TICK: u64 = 5_000_000;

pub const CALM: LinkWays = LinkWays { delay_max: Count::new(1), twice_permille: 0 };
pub const WILD: LinkWays = LinkWays { delay_max: Count::new(12), twice_permille: 300 };

struct Window {
    source: Arc<FarSource>,
    up: MadeLink,
    down: MadeLink,
    is_linked: bool,
}

/// What went over a link.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Went {
    pub up: usize,
    pub down: usize,
    pub down_bytes: usize,
}

struct World {
    home: Home,
    windows: BTreeMap<PeerId, Window>,
    now: u64,
    went: Went,
    /// Every byte that windows got
    kept: Vec<Vec<u8>>,
}

pub struct Joined {
    world: Mutex<World>,
    grants: Arc<Mutex<BTreeMap<PeerId, Arc<Grant>>>>,
}

impl Joined {
    pub fn new(store: &Arc<Store>, limits: HomeLimits) -> Self {
        let grants = Arc::new(Mutex::new(BTreeMap::<PeerId, Arc<Grant>>::new()));
        let of = Arc::clone(&grants);
        let grant = move |peer| of.lock().expect("unlocked").get(&peer).cloned().unwrap_or_default();
        let home = Home::new(Arc::clone(store), SessionId([7; 16]), limits, Arc::new(grant));
        let world = World {
            home,
            windows: BTreeMap::new(),
            now: 0,
            went: Went::default(),
            kept: vec![],
        };
        Self { world: Mutex::new(world), grants }
    }

    fn lock(&self) -> MutexGuard<'_, World> {
        self.world.lock().expect("unlocked")
    }

    /// What `peer` may do from now on.
    pub fn grant(&self, peer: PeerId, grant: Grant) {
        self.grants.lock().expect("unlocked").insert(peer, Arc::new(grant));
    }

    /// A window with `grant`, its link there.
    pub fn window(&self, peer: PeerId, grant: Grant, ways: LinkWays) -> Arc<FarSource> {
        self.grant(peer, grant);
        let source = Arc::new(FarSource::default());
        let window = Window {
            source: Arc::clone(&source),
            up: MadeLink::new(ways, peer.0 * 2),
            down: MadeLink::new(ways, peer.0 * 2 + 1),
            is_linked: false,
        };
        self.lock().windows.insert(peer, window);
        self.link(peer);
        source
    }

    pub fn link(&self, peer: PeerId) {
        let mut world = self.lock();
        world.home.connect(peer).expect("room");
        let window = world.windows.get_mut(&peer).expect("made");
        window.is_linked = true;
        window.source.connected();
    }

    pub fn lose(&self, peer: PeerId) {
        let mut world = self.lock();
        world.home.disconnect(peer);
        let window = world.windows.get_mut(&peer).expect("made");
        window.is_linked = false;
        window.up.lose();
        window.down.lose();
        window.source.disconnected();
    }

    pub fn home<T>(&self, with: impl FnOnce(&mut Home) -> T) -> T {
        with(&mut self.lock().home)
    }

    pub fn now(&self) -> Nanos<u64> {
        Nanos::new(self.lock().now)
    }

    pub fn went(&self) -> Went {
        self.lock().went
    }

    /// Every message that came to a window since the last call.
    pub fn take_kept(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.lock().kept)
    }

    /// Runs the questions that wait.
    pub fn work(&self) -> bool {
        let now = self.now();
        let mut worked = false;
        while let Some(work) = self.home(|h| h.work(now)) {
            work.run();
            worked = true;
        }
        worked
    }

    /// One tick: what is to be sent goes, what has come is taken. Whether anything was done or is under way.
    pub fn tick(&self) -> bool {
        let mut world = self.lock();
        let World { home, windows, now, went, kept } = &mut *world;
        *now += TICK;
        let at = Nanos::new(*now);
        let mut is_busy = false;
        for (peer, window) in windows.iter_mut().filter(|(_, w)| w.is_linked) {
            window.up.tick();
            window.down.tick();
            while let Some(bytes) = window.up.come() {
                home.message_came(*peer, &bytes);
                is_busy = true;
            }
            while let Some(bytes) = window.down.come() {
                window.source.message_came(&bytes);
                kept.push(bytes);
                is_busy = true;
            }
            while let Some(bytes) = window.source.next_message() {
                went.up += 1;
                window.up.send(&bytes);
            }
        }
        while let Some(out) = home.next_message(at, |p| windows.get(&p).is_some_and(|w| w.is_linked)) {
            went.down += 1;
            went.down_bytes += out.bytes.len();
            if let Some(window) = windows.get_mut(&out.to) {
                window.down.send(&out.bytes);
            }
        }
        is_busy
            | windows.values().any(|w| !w.up.is_empty() || !w.down.is_empty())
            | home.due().is_some_and(|due| due.get() < at.get() + 1_000_000_000)
    }

    /// Until nothing is under way.
    pub fn settle(&self) {
        for _ in 0..100_000 {
            if !self.tick() {
                return;
            }
        }
        panic!("it does not settle");
    }
}
