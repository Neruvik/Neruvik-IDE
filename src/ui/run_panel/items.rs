//! What the list of the panel Run has: the targets of the Makefile, the configurations and what
//! else ran, with the state of each.

use super::{Key, RunId, State, command_line, name_of};
use crate::runs::{Outcome, Past};
use crate::workspace::RunConfig;
use std::time::Duration;

/// Where something that can be run is written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Place {
    /// The line of the Makefile, from 0.
    Makefile(usize),
    /// The place in the list of configurations.
    Configuration(usize),
    /// Only its output is there: a file that ran, or one more run of the same thing.
    Gone,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Section {
    Pinned,
    Makefile,
    Configurations,
    Others,
}

impl Section {
    pub(super) fn title(self) -> String {
        let title = match self {
            Self::Pinned => t!("run_panel.pinned"),
            Self::Makefile => t!("run_panel.makefile"),
            Self::Configurations => t!("run_panel.configurations"),
            Self::Others => t!("run_panel.others"),
        };
        title.into_owned()
    }
}

#[derive(Clone, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is an independent fact about a run"
)]
pub(super) struct Item {
    pub key: Key,
    /// What it is remembered under.
    pub id: String,
    pub name: String,
    pub about: String,
    pub config: RunConfig,
    /// The command as the person would type it.
    pub command: String,
    pub place: Place,
    pub run: Option<RunId>,
    pub state: Option<State>,
    pub time: Option<Duration>,
    pub past: Vec<Past>,
    /// The place among the pinned ones.
    pub pinned: Option<usize>,
    pub asks: bool,
    /// It starts again once it has ended.
    pub restarts: bool,
    /// The agent repairs what it shows.
    pub fixed: bool,
    pub tests: bool,
}

impl Item {
    pub(super) fn new(
        key: Key,
        name: String,
        about: String,
        config: RunConfig,
        place: Place,
    ) -> Self {
        let mut command = command_line(&[config.program.trim().to_owned()]);
        if !config.args.trim().is_empty() {
            command = format!("{command} {}", config.args.trim());
        }
        Self {
            id: name_of(&key),
            key,
            name,
            about,
            config,
            command,
            place,
            run: None,
            state: None,
            time: None,
            past: Vec::new(),
            pinned: None,
            asks: false,
            restarts: false,
            fixed: false,
            tests: false,
        }
    }

    pub(super) fn section(&self) -> Section {
        match self.place {
            _ if self.pinned.is_some() => Section::Pinned,
            Place::Makefile(_) => Section::Makefile,
            Place::Configuration(_) => Section::Configurations,
            Place::Gone => Section::Others,
        }
    }

    pub(super) fn goes(&self) -> bool {
        matches!(self.state, Some(State::Running | State::Stopping))
    }

    /// How it is now, or how the last run ended.
    pub(super) fn outcome(&self) -> Option<State> {
        self.state.or_else(|| {
            Some(match self.past.last()?.outcome {
                Outcome::Passed => State::Passed,
                Outcome::Failed => State::Failed,
                Outcome::Stopped => State::Stopped,
            })
        })
    }

    pub(super) fn state_name(&self) -> Option<String> {
        let name = match self.outcome()? {
            State::Stopping if self.restarts => t!("dock.run.restarting"),
            State::Stopping => t!("dock.run.stopping"),
            State::Running => t!("dock.run.running"),
            State::Passed => t!("dock.run.passed"),
            State::Failed => t!("dock.run.failed"),
            State::Stopped => t!("dock.run.stopped"),
        };
        Some(name.into_owned())
    }

    /// Whether the command can be typed into the terminal and does the same there.
    pub(super) fn here(&self) -> bool {
        let config = &self.config;
        let plain = config.before.trim().is_empty() && config.variables.trim().is_empty();
        config.target.is_none() && plain && matches!(config.directory.trim(), "" | ".")
    }

    /// Whether the search finds it by its name or by what is beside it.
    fn matches(&self, search: &str) -> bool {
        [&self.name, &self.about, &self.command]
            .iter()
            .any(|text| text.to_lowercase().contains(search))
    }
}

/// A line of the list.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Row {
    Caption(String, usize),
    /// The place among the items.
    Item(usize),
}

/// The rows by section, or those that the search finds.
pub(super) fn rows(items: &[Item], search: &str) -> Vec<Row> {
    let typed = search.trim();
    if !typed.is_empty() {
        let search = typed.to_lowercase();
        let all = 0..items.len();
        let mut found: Vec<usize> = all.filter(|at| items[*at].matches(&search)).collect();
        // What has it in its name comes first.
        found.sort_by_key(|at| !items[*at].name.to_lowercase().contains(&search));
        let title = t!("run_panel.found", text = typed).into_owned();
        let caption = Row::Caption(title, found.len());
        return std::iter::once(caption)
            .chain(found.into_iter().map(Row::Item))
            .collect();
    }
    let sections = [
        Section::Pinned,
        Section::Makefile,
        Section::Configurations,
        Section::Others,
    ];
    let mut rows = Vec::new();
    for section in sections {
        let all = 0..items.len();
        let mut of: Vec<usize> = all.filter(|at| items[*at].section() == section).collect();
        of.sort_by_key(|at| items[*at].pinned);
        if !of.is_empty() {
            rows.push(Row::Caption(section.title(), of.len()));
            rows.extend(of.into_iter().map(Row::Item));
        }
    }
    rows
}
