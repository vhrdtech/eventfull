//! From a command's arguments to its question.

use std::path::Path;

use eventfull_query::{
    ClocksArgs, ItemsArgs, LayersArgs, MadeFromArgs, NoArgs, Question, RunArgs, RunsArgs, StatsArgs, StorageArgs, TrackArgs, TracksArgs,
    TypeArgs,
};

use crate::{
    ClocksCommand, ItemsCommand, LayersCommand, MadeFromCommand, PageArgs, RunCommand, RunsCommand, StatsCommand, StorageCommand,
    SummaryCommand, TrackCommand, TracksCommand, TypeCommand,
};

/// A command that asks a question of one file.
pub trait Asks: clap::Args {
    /// The command's name.
    const NAME: &'static str;

    /// The file asked.
    fn path(&self) -> &Path;

    /// Whether the answer is written as JSON.
    fn json(&self) -> bool;

    /// How much of its list is given; none for an answer that comes whole.
    fn page(&self) -> Option<&PageArgs> {
        None
    }

    /// The question, its page `limit` rows from `cursor`.
    fn question(&self, limit: Option<u32>, cursor: Option<String>) -> Question;
}

macro_rules! asks {
    ($ty:ident, $name:literal, $($page:ident,)? |$c:ident, $limit:ident, $cursor:ident| $question:expr) => {
        impl Asks for $ty {
            const NAME: &'static str = $name;

            fn path(&self) -> &Path {
                self.file.path()
            }

            fn json(&self) -> bool {
                self.write.json
            }

            $(fn page(&self) -> Option<&PageArgs> {
                Some(&self.$page)
            })?

            fn question(&self, $limit: Option<u32>, $cursor: Option<String>) -> Question {
                let $c = self.clone();
                $question
            }
        }
    };
}

asks!(SummaryCommand, "summary", |_c, _limit, _cursor| Question::Summary(NoArgs {}));
asks!(TracksCommand, "tracks", page, |c, limit, cursor| Question::Tracks(TracksArgs {
    name: c.name,
    run: c.run.run,
    limit,
    cursor
}));
asks!(TrackCommand, "track", |c, _limit, _cursor| Question::Track(TrackArgs {
    track: c.pick.track,
    run: c.pick.run.run
}));
asks!(TypeCommand, "type", |c, _limit, _cursor| Question::Type(TypeArgs {
    track: c.pick.track,
    run: c.pick.run.run,
    record: c.record
}));
asks!(RunsCommand, "runs", page, |_c, limit, cursor| Question::Runs(RunsArgs { limit, cursor }));
asks!(RunCommand, "run", |c, _limit, _cursor| Question::Run(RunArgs { run: c.run }));
asks!(MadeFromCommand, "made-from", page, |c, limit, cursor| Question::MadeFrom(MadeFromArgs {
    track: c.track,
    run: c.run.run,
    limit,
    cursor
}));
asks!(LayersCommand, "layers", page, |c, limit, cursor| Question::Layers(LayersArgs {
    track: c.track,
    from: c.range.from,
    to: c.range.to,
    limit,
    cursor
}));
asks!(ClocksCommand, "clocks", page, |_c, limit, cursor| Question::Clocks(ClocksArgs { limit, cursor }));
asks!(StorageCommand, "storage", |c, _limit, _cursor| Question::Storage(StorageArgs {
    track: c.pick.track,
    run: c.pick.run.run,
    every_run: c.every_run
}));
asks!(ItemsCommand, "items", page, |c, limit, cursor| Question::Items(ItemsArgs {
    track: c.pick.track,
    run: c.pick.run.run,
    from: c.range.from,
    to: c.range.to,
    limit,
    cursor
}));
asks!(StatsCommand, "stats", |c, _limit, _cursor| Question::Stats(StatsArgs {
    track: c.pick.track,
    run: c.pick.run.run,
    from: c.range.from,
    to: c.range.to
}));
