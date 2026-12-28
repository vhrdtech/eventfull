//! The commands: each registers itself, and help, completion and the run are made from the registrations.

use std::fmt;

use clap::{ArgMatches, Command, FromArgMatches};
use eventfull_query::QueryError;
use eventfull_query_mcp::{NotAsked, ServeError};

/// A command, as its module registers it.
pub(crate) struct Registered {
    /// Its place in the help.
    pub order: usize,
    pub command: fn() -> Command,
    /// Runs it to its exit code.
    pub run: fn(&ArgMatches) -> Result<u8, Failed>,
}

inventory::collect!(Registered);

/// Why a command gave no answer.
#[derive(Debug)]
pub(crate) enum Failed {
    Args(clap::Error),
    Asked(QueryError),
    Json(serde_json::Error),
    Out(std::io::Error),
    Paths(NotAsked),
    Served(ServeError),
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Args(e) => e.fmt(f),
            Self::Asked(e) => e.fmt(f),
            Self::Paths(e) => e.fmt(f),
            Self::Served(e) => e.fmt(f),
            Self::Json(_) => f.write_str("the answer does not write as JSON"),
            Self::Out(_) => f.write_str("the answer can not be written"),
        }
    }
}

impl std::error::Error for Failed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Args(_) | Self::Paths(_) => None,
            Self::Asked(e) => e.source(),
            Self::Served(e) => e.source(),
            Self::Json(e) => Some(e),
            Self::Out(e) => Some(e),
        }
    }
}

impl From<std::io::Error> for Failed {
    fn from(e: std::io::Error) -> Self {
        Self::Out(e)
    }
}

/// The arguments of a command.
pub(crate) fn parsed<A: FromArgMatches>(matches: &ArgMatches) -> Result<A, Failed> {
    A::from_arg_matches(matches).map_err(Failed::Args)
}

/// Every command in the order of the help.
fn commands() -> Vec<(Command, &'static Registered)> {
    let mut all: Vec<&Registered> = inventory::iter::<Registered>.into_iter().collect();
    all.sort_by_key(|r| r.order);
    all.into_iter().map(|r| ((r.command)().display_order(r.order), r)).collect()
}

/// `root` with every command under it.
pub(crate) fn root(root: Command) -> Command {
    root.subcommand_required(true)
        .arg_required_else_help(true)
        .subcommands(commands().into_iter().map(|(command, _)| command))
}

/// Runs the command that `matches` chose, to its exit code.
pub(crate) fn run(matches: &ArgMatches) -> Result<u8, Failed> {
    let chosen = matches.subcommand().and_then(|(name, args)| {
        let (_, registered) = commands().into_iter().find(|(c, _)| c.get_name() == name)?;
        Some((registered, args))
    });
    let (registered, args) = chosen.ok_or_else(|| Failed::Args(clap::Error::new(clap::error::ErrorKind::MissingSubcommand)))?;
    (registered.run)(args)
}

#[cfg(test)]
mod tests {
    #[test]
    fn registered_commands_are_the_expected_ones() {
        let names: Vec<String> = super::commands().iter().map(|(c, _)| c.get_name().to_owned()).collect();
        let expected = "summary tracks track type runs run made-from layers clocks storage items stats buckets histogram spectrum search compare check reads mcp";
        assert_eq!(names.join(" "), expected);
    }

    #[test]
    fn every_question_has_a_command() {
        let commands = super::commands();
        for q in eventfull_query::questions() {
            assert!(commands.iter().any(|(c, _)| c.get_name() == q.name), "{}", q.name);
        }
    }
}
