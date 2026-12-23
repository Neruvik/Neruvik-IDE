//! The state of the working directory, read from the porcelain output of `git status`.

use super::{Path, PathBuf, git, operation, run, workspace};

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub path: PathBuf,
    pub original: Option<PathBuf>,
    pub mark: char,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Place {
    Work,
    Staged,
    Head,
}

#[derive(Debug, Default, PartialEq)]
pub struct Status {
    pub(super) tracked: std::collections::HashSet<PathBuf>,
    pub branch: Option<String>,
    /// Tracked remote branch and how many commits HEAD is ahead of and behind it.
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub work: Vec<Change>,
    pub staged: Vec<Change>,
    /// The files in conflict, with how.
    pub conflicts: Vec<operation::Conflicted>,
    /// A merge, rebase, cherry-pick or revert that is waiting for the conflicts to be settled.
    pub operation: Option<operation::Operation>,
}

impl Status {
    pub fn count(&self) -> usize {
        let mut paths: Vec<_> = self
            .work
            .iter()
            .chain(&self.staged)
            .map(|change| &change.path)
            .collect();
        paths.sort();
        paths.dedup();
        paths.len()
    }

    pub fn mark(&self, path: &Path) -> Option<char> {
        self.work
            .iter()
            .chain(&self.staged)
            .find(|change| change.path == path)
            .map(|change| change.mark)
    }

    /// Clean tracked files get a check mark only in the tree, never in the diff list.
    pub(crate) fn tree_mark(&self, path: &Path) -> Option<char> {
        self.mark(path)
            .or_else(|| self.tracked.contains(path).then_some('✓'))
    }

    /// Working tree changes git does not track yet.
    pub(crate) fn untracked(&self) -> Vec<Change> {
        self.work
            .iter()
            .filter(|change| change.mark == 'U')
            .cloned()
            .collect()
    }

    /// Working tree changes to files git already tracks, conflicts included.
    pub(crate) fn changed(&self) -> Vec<Change> {
        self.work
            .iter()
            .filter(|change| change.mark != 'U')
            .cloned()
            .collect()
    }
}

pub fn parse(output: &[u8], prefix: &str) -> Status {
    let mut status = Status::default();
    let mut entries = output
        .split(|byte| *byte == 0)
        .map(|entry| String::from_utf8_lossy(entry).into_owned());
    while let Some(entry) = entries.next() {
        let mut chars = entry.chars();
        let (Some(index), Some(tree), Some(' ')) = (chars.next(), chars.next(), chars.next())
        else {
            continue;
        };
        let original = matches!(index, 'R' | 'C')
            .then(|| entries.next())
            .flatten()
            .and_then(|path| relative(&path, prefix));
        let Some(path) = relative(&entry[3..], prefix) else {
            continue;
        };
        let change = |mark| Change {
            path: path.clone(),
            original: original.clone(),
            mark,
        };
        match (index, tree) {
            ('?', '?') => status.work.push(change('U')),
            ('!', '!') => {}
            ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D') => {
                status.work.push(change('!'));
                if let Some(kind) = operation::Conflict::from_status(index, tree) {
                    status.conflicts.push(operation::Conflicted {
                        path: path.clone(),
                        kind,
                        count: 1,
                    });
                }
            }
            _ => {
                if index != ' ' {
                    status.staged.push(change(index));
                }
                if tree != ' ' {
                    status.work.push(Change {
                        original: None,
                        ..change(tree)
                    });
                }
            }
        }
    }
    status
}

fn relative(path: &str, prefix: &str) -> Option<PathBuf> {
    path.strip_prefix(prefix)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

pub fn status(root: &Path) -> Result<Option<Status>, String> {
    let mut probe = git(root);
    probe.args(["rev-parse", "--show-prefix"]);
    let prefix = run(probe, &[])?;
    let prefix = String::from_utf8_lossy(&prefix).trim().to_owned();
    let mut command = git(root);
    command.args([
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--",
        ".",
    ]);
    let mut status = parse(&run(command, &[])?, &prefix);
    let mut index = git(root);
    index.args(["ls-files", "--cached", "-z", "--", "."]);
    status.tracked = run(index, &[])?
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(String::from_utf8_lossy(path).as_ref()))
        .collect();
    status.branch = workspace::git_branch(root);
    status.operation = operation::operation(root);
    for conflict in &mut status.conflicts {
        conflict.count = operation::conflict_count(root, &conflict.path, conflict.kind);
    }
    let mut upstream = git(root);
    upstream.args([
        "rev-parse",
        "--abbrev-ref",
        "--symbolic-full-name",
        "@{upstream}",
    ]);
    if let Ok(name) = run(upstream, &[]) {
        status.upstream = Some(String::from_utf8_lossy(&name).trim().to_owned());
        let mut counts = git(root);
        counts.args(["rev-list", "--left-right", "--count", "@{upstream}...HEAD"]);
        if let Ok(output) = run(counts, &[]) {
            let text = String::from_utf8_lossy(&output);
            let mut numbers = text.split_whitespace().map(|n| n.parse().unwrap_or(0));
            status.behind = numbers.next().unwrap_or(0);
            status.ahead = numbers.next().unwrap_or(0);
        }
    }
    Ok(Some(status))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::change;

    #[test]
    fn porcelain_entries_split_into_work_and_staged() {
        let output = b"M  src/a.rs\0 M src/b.rs\0MM src/c.rs\0A  new.rs\0?? notes.txt\0R  moved.rs\0old.rs\0 D gone.rs\0UU clash.rs\0";
        let status = parse(output, "");
        assert_eq!(
            status.staged,
            vec![
                change("src/a.rs", 'M'),
                change("src/c.rs", 'M'),
                change("new.rs", 'A'),
                Change {
                    original: Some("old.rs".into()),
                    ..change("moved.rs", 'R')
                },
            ]
        );
        assert_eq!(
            status.work,
            vec![
                change("src/b.rs", 'M'),
                change("src/c.rs", 'M'),
                change("notes.txt", 'U'),
                change("gone.rs", 'D'),
                change("clash.rs", '!'),
            ]
        );
        assert_eq!(status.count(), 8);
        assert_eq!(status.mark(Path::new("notes.txt")), Some('U'));
    }

    #[test]
    fn paths_are_relative_to_the_project_inside_a_larger_repository() {
        let status = parse(b" M app/src/a.rs\0?? app/b.rs\0", "app/");
        assert_eq!(
            status.work,
            vec![change("src/a.rs", 'M'), change("b.rs", 'U')]
        );
    }
}
