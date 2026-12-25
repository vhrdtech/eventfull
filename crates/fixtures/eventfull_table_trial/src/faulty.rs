//! Works of authors who break the rules of the kit.

use core::future::pending;

use eventfull_reader_module::Reader;
use eventfull_reader_module::api::{FileHeadOwned, ReaderInfoOwned, RequestOwned as ReadRequest, RestOwned, Sure};
use eventfull_step_module::api::{
    FindingsOwned, InputInfoOwned, OutputColumnOwned, OutputOwned, PlanOwned, Relation, RequestOwned, RoleNeeded, Rows, StepInfoOwned,
};
use eventfull_step_module::tables::{CellsOwned, ColumnAt};
use eventfull_step_module::{Desk, Result, Step, Work, column, need};

/// A module whose steps do what no step may, each named for it.
pub fn faulty_steps() -> eventfull_step_module::Module {
    let module = eventfull_step_module::Module::new("tech.vhrd.faulty-steps", "Faulty steps", "1.0.0", "MIT");
    Fault::STEPS.into_iter().fold(module, |module, fault| module.step(fault))
}

/// A module whose readers do what no reader may, each named for it.
pub fn faulty_readers() -> eventfull_reader_module::Module {
    let module = eventfull_reader_module::Module::new("tech.vhrd.faulty-readers", "Faulty readers", "1.0.0", "MIT");
    Fault::READERS.into_iter().fold(module, |module, fault| module.reader(fault))
}

/// What a work does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// A call never answers.
    Hangs,
    /// A call panics.
    Panics,
    /// It waits for what never comes.
    Waits,
    /// It gives rows of a table it did not plan.
    Elsewhere,
    /// It gives rows for ever.
    Endless,
    /// It rests for ever.
    Idle,
    /// It asks for the same bytes for ever.
    Greedy,
}

impl Fault {
    const STEPS: [Self; 6] = [Self::Hangs, Self::Panics, Self::Waits, Self::Elsewhere, Self::Endless, Self::Idle];
    const READERS: [Self; 5] = [Self::Hangs, Self::Panics, Self::Waits, Self::Idle, Self::Greedy];

    fn id(self) -> String {
        format!("{self:?}").to_lowercase()
    }

    /// The faults of a call that never gives its thread back, or gives it back by a panic.
    fn in_a_call(self) {
        match self {
            Self::Hangs => loop {
                std::thread::park();
            },
            Self::Panics => panic!("the panic of the trial"),
            _ => {}
        }
    }
}

impl Step for Fault {
    fn info(&self) -> StepInfoOwned {
        StepInfoOwned {
            id: self.id(),
            label: format!("{self:?}"),
            about: "Breaks the contract.".to_owned(),
            menu: "Faulty".to_owned(),
            settings: vec![],
            inputs: vec![InputInfoOwned {
                label: "Curve".to_owned(),
                tables_min: 1,
                tables_max: 1,
                needs: vec![need("Counts", RoleNeeded::Measured)],
            }],
            drawn: vec![],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<PlanOwned> {
        let column = column(request, ColumnAt { table: 0, column: 0 })?.clone();
        let table = OutputOwned {
            name: "Rows".to_owned(),
            rows: Rows::Own { rows: None },
            columns: vec![OutputColumnOwned { column, relation: Relation::New }],
            conditions: vec![],
        };
        Ok(PlanOwned { tables: vec![table], notes: vec![] })
    }

    fn run(&self, _request: RequestOwned, mut desk: Desk) -> Work<Result<FindingsOwned>> {
        let fault = *self;
        Box::pin(async move {
            fault.in_a_call();
            match fault {
                Self::Waits => pending().await,
                Self::Elsewhere => desk.give(5, vec![CellsOwned::numbers(vec![1.0])]).await,
                Self::Endless => loop {
                    desk.give(0, vec![CellsOwned::numbers(vec![1.0; 10_000])]).await;
                },
                _ => loop {
                    desk.rest(None).await;
                },
            }
            Ok(FindingsOwned::default())
        })
    }
}

impl Reader for Fault {
    fn info(&self) -> ReaderInfoOwned {
        ReaderInfoOwned {
            id: self.id(),
            label: format!("{self:?}"),
            about: "Breaks the contract.".to_owned(),
            extensions: vec![],
            signatures: vec![],
            settings: vec![],
        }
    }

    fn recognise(&self, _file: &FileHeadOwned) -> Option<(Sure, String)> {
        None
    }

    fn read(&self, _request: ReadRequest, mut desk: eventfull_reader_module::Desk) -> Work<Result<RestOwned>> {
        let fault = *self;
        Box::pin(async move {
            fault.in_a_call();
            match fault {
                Self::Waits => pending().await,
                Self::Greedy => loop {
                    desk.bytes(0, desk.size()).await?;
                },
                _ => loop {
                    desk.rest(None).await;
                },
            }
        })
    }
}
