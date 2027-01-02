//! [LocalSource] keeps the promises of every source.

use std::sync::Arc;

use eventfull_home::LocalSource;
use eventfull_marks_api::{At, CallId, May, SessionId};
use eventfull_source::CallGot;
use eventfull_source_testkit::{Maker, Rig, source_promises};
use eventfull_store::Store;

struct Local;

struct LocalRig(Arc<LocalSource>);

impl Maker for Local {
    type Rig = LocalRig;

    fn make(&self, store: &Arc<Store>, may: May) -> LocalRig {
        LocalRig(Arc::new(LocalSource::new(Arc::clone(store), SessionId([7; 16]), may)))
    }
}

impl Rig for LocalRig {
    type Source = LocalSource;

    fn source(&self) -> &LocalSource {
        &self.0
    }

    fn shared(&self) -> Arc<LocalSource> {
        Arc::clone(&self.0)
    }

    fn settle(&self) {
        while let Some(work) = self.0.work() {
            work.run();
        }
    }

    fn settle_without_work(&self) {}

    fn at(&self) -> At {
        self.0.at()
    }

    fn call_came(&self) -> Option<(CallId, Vec<u8>)> {
        self.0.call_came().map(|c| (c.id, c.bytes))
    }

    fn end_call(&self, id: CallId, end: CallGot) {
        assert!(self.0.end_call(id, end), "it is open");
    }
}

source_promises!(Local);
