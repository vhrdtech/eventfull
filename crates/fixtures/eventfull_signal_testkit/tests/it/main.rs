//! The signals of `eventfull_signal` against the promises and the model (CORE-274): in memory, joined, picked, on
//! other clocks.
#![expect(
    clippy::indexing_slicing,
    clippy::cast_possible_wrap,
    clippy::print_stdout,
    reason = "a test indexes and counts what it built, and a failed one prints the case it failed at"
)]

mod mapped;
mod refused;

mod in_memory {
    eventfull_signal_testkit::signal_promises!(eventfull_signal_testkit::MemoryMaker);
}

mod joined {
    use eventfull_signal_testkit::{JoinedMaker, MemoryMaker};

    eventfull_signal_testkit::signal_promises!(JoinedMaker(MemoryMaker));
}

mod joined_from_several {
    use eventfull_signal::{Alphabet, joined};
    use eventfull_signal_testkit::{JoinedMaker, Maker, MemoryMaker, Model, Random, Shape, check_signal};

    /// Three signals of `shape` that `maker` makes, joined, against their models joined.
    fn check(maker: &dyn Maker, shape: Shape) {
        for seed in 0..60 {
            let mut random = Random::new(seed);
            let models = [shape.model(&mut random), shape.model(&mut random), shape.model(&mut random)];
            let parts: Vec<_> = models.iter().map(|m| maker.make(m)).collect();
            check_signal(&*joined(&parts).expect("one clock"), &Model::join(&models));
        }
    }

    const SHAPE: Shape = Shape {
        width: 3,
        alphabet: Alphabet::Nine,
        ticks: 30,
        several: 1,
        step: 1,
        gap_every: 10,
    };

    #[test]
    fn changes_of_one_tick_are_joined_one_by_one() {
        check(&MemoryMaker, Shape { several: 3, ..SHAPE });
    }

    #[test]
    fn joined_signals_join() {
        check(&JoinedMaker(MemoryMaker), SHAPE);
    }

    #[test]
    fn signals_of_many_words_join() {
        check(&MemoryMaker, Shape { width: 50, ..SHAPE });
    }
}
