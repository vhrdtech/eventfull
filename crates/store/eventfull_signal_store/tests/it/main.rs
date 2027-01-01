//! Series of bits (CORE-274) and banks (CORE-284) of a store as signals: the promises of `SignalRead` over them, and what
//! only each of them has.
#![expect(
    clippy::indexing_slicing,
    clippy::cast_possible_wrap,
    clippy::cast_possible_truncation,
    reason = "a test indexes and counts what it built, a few thousand samples; a wrong one is a failed test"
)]

mod away;
mod banks;
mod in_banks;
mod nodes;
mod series;
mod written;

mod of_series {
    eventfull_signal_testkit::signal_promises!(crate::written::SeriesMaker::default());
}

mod of_summed_series {
    eventfull_signal_testkit::signal_promises!(crate::written::SeriesMaker::summed());
}

mod of_joined_series {
    eventfull_signal_testkit::signal_promises!(eventfull_signal_testkit::JoinedMaker(crate::written::SeriesMaker::default()));
}

mod of_bank {
    eventfull_signal_testkit::signal_promises!(crate::in_banks::BankMaker::default());
}

mod of_cut_bank {
    eventfull_signal_testkit::signal_promises!(crate::in_banks::BankMaker::cut(3));
}

mod of_bank_in_a_file_of_its_own {
    eventfull_signal_testkit::signal_promises!(crate::in_banks::BankMaker::own(5));
}

mod of_bank_in_pieces_of_its_own {
    eventfull_signal_testkit::signal_promises!(crate::in_banks::BankMaker::pieces(5));
}

mod of_restarted_bank {
    eventfull_signal_testkit::signal_promises!(crate::in_banks::BankMaker::restarted(4));
}

mod of_joined_banks {
    eventfull_signal_testkit::signal_promises!(eventfull_signal_testkit::JoinedMaker(crate::in_banks::BankMaker::cut(4)));
}
