//! [FarSource](eventfull_source::FarSource) over a home and a link keeps the promises of every source.

use std::sync::Arc;

use eventfull_home::{Grant, HomeLimits, PeerId};
use eventfull_marks_api::{At, CallId, May};
use eventfull_source::{CallGot, FarSource};
use eventfull_source_testkit::{LinkWays, Maker, Rig, source_promises};
use eventfull_store::Store;

use crate::rig::{CALM, Joined, WILD};

const PEER: PeerId = PeerId(3);

struct Far(LinkWays);

struct FarRig {
    joined: Joined,
    source: Arc<FarSource>,
}

impl Maker for Far {
    type Rig = FarRig;

    fn make(&self, store: &Arc<Store>, may: May) -> FarRig {
        let joined = Joined::new(store, HomeLimits::default());
        let grant = Grant { questions: may.question, call: may.call, ..Grant::everything() };
        let source = joined.window(PEER, grant, self.0);
        // the hello
        joined.settle();
        FarRig { joined, source }
    }
}

impl Rig for FarRig {
    type Source = FarSource;

    fn source(&self) -> &FarSource {
        &self.source
    }

    fn shared(&self) -> Arc<FarSource> {
        Arc::clone(&self.source)
    }

    fn settle(&self) {
        self.joined.settle();
        while self.joined.work() {
            self.joined.settle();
        }
    }

    fn settle_without_work(&self) {
        self.joined.settle();
    }

    fn at(&self) -> At {
        self.joined.home(|h| h.at_of(PEER)).expect("connected")
    }

    fn call_came(&self) -> Option<(CallId, Vec<u8>)> {
        self.joined.settle();
        self.joined.home(|h| h.call_came()).map(|(_, c)| (c.id, c.bytes))
    }

    fn end_call(&self, id: CallId, end: CallGot) {
        self.joined.home(|h| h.end_call(PEER, id, end)).expect("it is open");
        self.joined.settle();
    }
}

mod calm {
    use super::*;
    source_promises!(Far(CALM));
}

mod wild {
    use super::*;
    source_promises!(Far(WILD));
}
