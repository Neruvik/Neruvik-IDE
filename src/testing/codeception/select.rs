//! What to give `codecept run` so that exactly the chosen tests run.
//!
//! One argument names a suite, or a suite and a filter (`Unit:/…/`). Both Codeception 4 and 5
//! read it, while only 5 has `--filter`. A second argument names one file of the suite, with its
//! filter. The filter sees `Class:method`, `NameCept` or `file:Scenario`, and the data set after
//! it: ` with data set #0` or ` with data set "key"` (version 4 leaves the quotes out).

use super::Locator;
use crate::testing::pcre::{LONGEST, escape};
use crate::testing::runner::Pick;

/// The arguments of one `codecept run`: the suites (all when empty), and one file of the suite.
#[derive(Debug, PartialEq)]
pub(super) struct Target {
    pub what: String,
    pub file: Option<String>,
}

/// Tests that one program can run together: those of a suite, in one file when it is known.
struct Group<'a> {
    suite: &'a str,
    /// The file as `codecept` takes it, when all of them are in one.
    file: Option<&'a str>,
    /// The file of a Cept or feature, which its name alone does not tell apart.
    own: bool,
    alternatives: Vec<String>,
}

/// Whether a path can stand before the filter in an argument: a colon would start it. What
/// leads up, perhaps out of the project, is not taken either.
fn usable(file: &str) -> bool {
    !file.contains([':', '\n', '\r'])
        && !file.starts_with('-')
        && file.split(['/', '\\']).all(|part| part != "..")
}

/// The file in an ID is relative to the directory of its suite.
fn own_file(file: &str) -> bool {
    usable(file) && !file.starts_with(['/', '\\'])
}

/// The filter for one pick.
fn alternative(locator: &Locator<'_>, set: Option<&str>, version: Option<(u32, u32)>) -> String {
    let (name, outline) = match locator {
        Locator::Method { class, method } => (format!("{class}:{method}"), false),
        Locator::Cept { file } => (super::stem(file).to_owned(), false),
        Locator::Feature { file, title } => (format!("{}:{title}", super::stem(file)), true),
        Locator::Other(name) => ((*name).to_owned(), false),
    };
    // Version 4 does not give its filter the data sets of tests in the style of `PHPUnit`.
    let without = version.is_some_and(|(major, _)| major < 5)
        && matches!(locator, Locator::Method { class, .. } if !class.ends_with("Cest"));
    let name = escape(&name);
    let Some(set) = set.filter(|_| !without) else {
        return match locator {
            Locator::Cept { .. } => name,
            _ if outline => format!("{name}(?: \\| .*)?"),
            _ => format!("{name}(?: with data set .*)?"),
        };
    };
    if outline && set.starts_with('|') {
        // A row of the examples of a scenario outline.
        format!("{name} {}", escape(set))
    } else if let Some(key) = set.strip_prefix('"').and_then(|key| key.strip_suffix('"')) {
        let key = escape(key);
        format!("{name} with data set (?:\\x22{key}\\x22|\\#{key})")
    } else {
        format!("{name} with data set {}", escape(set))
    }
}

/// `s` lets a dot be a line break and `D` keeps the end from passing one over.
fn filter(alternatives: &[String]) -> String {
    format!("/\\A(?:{})\\z/sD", alternatives.join("|"))
}

pub(super) fn targets(version: Option<(u32, u32)>, picks: &[Pick]) -> Vec<Target> {
    if picks.is_empty() {
        return vec![Target {
            what: String::new(),
            file: None,
        }];
    }
    let mut targets = Vec::new();
    let mut groups: Vec<Group<'_>> = Vec::new();
    for pick in picks {
        if pick.suite {
            targets.push(Target {
                what: pick.id.clone(),
                file: None,
            });
            continue;
        }
        let (suite, rest) = pick.id.split_once("::").unwrap_or(("", &pick.id));
        let locator = Locator::of(rest);
        let (file, own) = match &locator {
            Locator::Cept { file } | Locator::Feature { file, .. } if own_file(file) => {
                (Some(*file), true)
            }
            _ => (pick.file.as_deref().filter(|file| usable(file)), false),
        };
        let alternative = alternative(&locator, pick.set.as_deref(), version);
        // A Cept or feature has a group of its own file; the classes of a suite share one.
        let same = |group: &&mut Group<'_>| {
            group.suite == suite && group.own == own && (!own || group.file == file)
        };
        match groups.iter_mut().find(same) {
            Some(group) => {
                if group.file != file {
                    group.file = None;
                }
                if !group.alternatives.contains(&alternative) {
                    group.alternatives.push(alternative);
                }
            }
            None => groups.push(Group {
                suite,
                file,
                own,
                alternatives: vec![alternative],
            }),
        }
    }
    for group in groups {
        let mut left = group.alternatives.as_slice();
        while !left.is_empty() {
            let mut length = 0;
            let fits = left
                .iter()
                .take_while(|alternative| {
                    length += alternative.len() + 1;
                    length <= LONGEST
                })
                .count();
            let (now, later) = left.split_at(fits.max(1));
            left = later;
            let filter = filter(now);
            targets.push(match group.file {
                Some(file) => Target {
                    what: group.suite.to_owned(),
                    file: Some(format!("{file}:{filter}")),
                },
                None => Target {
                    what: format!("{}:{filter}", group.suite),
                    file: None,
                },
            });
        }
    }
    targets
}
