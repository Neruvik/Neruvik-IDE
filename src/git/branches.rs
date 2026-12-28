//! The Branches tab of the bottom panel: the git commands behind listing branches and tags,
//! changing them, and comparing one with the branch that is checked out.

use super::stash::{self, Listing, Rev};
use super::{Path, git, remote, rewrite, run};

/// How many commits of each side a comparison lists.
const COMMIT_LIMIT: usize = 200;

/// What a name in the list refers to.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Kind {
    Local,
    Remote,
    Tag,
}

/// A local branch, a remote-tracking branch or a tag.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Branch {
    /// `main`, `origin/main` or `v1.0`.
    pub name: String,
    pub kind: Kind,
    pub hash: String,
    /// The branch that is checked out.
    pub current: bool,
    /// The remote branch a local branch follows.
    pub upstream: Option<String>,
    /// Commits the branch has that its upstream lacks.
    pub ahead: usize,
    /// Commits its upstream has that the branch lacks.
    pub behind: usize,
    /// The upstream is set but the remote branch no longer exists.
    pub gone: bool,
    /// When its last commit was made, in seconds since the epoch.
    pub time: i64,
}

impl Branch {
    /// The remote's name, for a remote branch: `origin` in `origin/main`.
    pub fn remote(&self) -> Option<&str> {
        (self.kind == Kind::Remote)
            .then(|| self.name.split_once('/').map(|(remote, _)| remote))
            .flatten()
    }

    /// Whether the name matches what is typed in the filter.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || query
                .split_whitespace()
                .all(|word| self.name.to_lowercase().contains(word))
    }
}

/// Parse `ahead 2, behind 1` (`%(upstream:track,nobracket)`).
fn parse_track(track: &str) -> (usize, usize, bool) {
    let (mut ahead, mut behind) = (0, 0);
    for part in track.split(',').map(str::trim) {
        if let Some(count) = part.strip_prefix("ahead ") {
            ahead = count.parse().unwrap_or(0);
        } else if let Some(count) = part.strip_prefix("behind ") {
            behind = count.parse().unwrap_or(0);
        }
    }
    (ahead, behind, track.trim() == "gone")
}

/// Parse the output of the `for-each-ref` call in [`list`].
pub fn parse(output: &str) -> Vec<Branch> {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\x1f');
            let reference = fields.next()?;
            let hash = fields.next()?.to_owned();
            let upstream = fields.next()?.to_owned();
            let (ahead, behind, gone) = parse_track(fields.next()?);
            let current = fields.next()? == "*";
            let time = fields.next().and_then(|time| time.parse().ok());
            let (kind, name) = if let Some(name) = reference.strip_prefix("refs/heads/") {
                (Kind::Local, name)
            } else if let Some(name) = reference.strip_prefix("refs/remotes/") {
                (Kind::Remote, name)
            } else {
                (Kind::Tag, reference.strip_prefix("refs/tags/")?)
            };
            if name.ends_with("/HEAD") && kind == Kind::Remote {
                return None;
            }
            Some(Branch {
                name: name.to_owned(),
                kind,
                hash,
                current,
                upstream: (!upstream.is_empty()).then_some(upstream),
                ahead,
                behind,
                gone,
                time: time.unwrap_or_default(),
            })
        })
        .collect()
}

/// Every local branch, remote branch and tag. Tags are listed newest first, branches by name.
pub fn list(root: &Path) -> Result<Vec<Branch>, String> {
    let mut command = git(root);
    command.args([
        "for-each-ref",
        "--sort=refname",
        "--format=%(refname)%1f%(objectname)%1f%(upstream:short)%1f%(upstream:track,nobracket)%1f%(HEAD)%1f%(committerdate:unix)",
        "refs/heads",
        "refs/remotes",
        "refs/tags",
    ]);
    let output = run(command, &[])?;
    let mut all = parse(&String::from_utf8_lossy(&output));
    all.sort_by(|a, b| {
        a.kind.cmp(&b.kind).then_with(|| match a.kind {
            // The current branch leads the local ones, and the newest tag leads the tags.
            Kind::Local => b.current.cmp(&a.current).then_with(|| a.name.cmp(&b.name)),
            Kind::Tag => version_key(&b.name).cmp(&version_key(&a.name)),
            Kind::Remote => a.name.cmp(&b.name),
        })
    });
    Ok(all)
}

/// A tag name as numbers and text, so `v1.10` sorts after `v1.9`.
fn version_key(name: &str) -> Vec<(u64, String)> {
    let mut key = Vec::new();
    let mut digits = String::new();
    let mut text = String::new();
    let mut flush = |digits: &mut String, text: &mut String| {
        if !digits.is_empty() || !text.is_empty() {
            key.push((digits.parse().unwrap_or(0), std::mem::take(text)));
            digits.clear();
        }
    };
    for c in name.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
        } else {
            if !digits.is_empty() {
                flush(&mut digits, &mut text);
            }
            text.push(c);
        }
    }
    flush(&mut digits, &mut text);
    key
}

/// A commit in a comparison.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Line {
    pub short: String,
    pub subject: String,
    /// Seconds since the epoch.
    pub time: i64,
}

/// What two branches have that the other lacks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comparison {
    /// The checked-out branch, or `HEAD` when none is.
    pub current: String,
    pub target: String,
    pub only_current: Vec<Line>,
    pub only_target: Vec<Line>,
    /// How many commits each side has, which can be more than the lines listed.
    pub current_total: usize,
    pub target_total: usize,
    pub files: Listing,
}

fn commits(root: &Path, spec: &[&str]) -> Result<Vec<Line>, String> {
    let mut command = git(root);
    command
        .args([
            "log",
            "--no-color",
            "--format=%h%x1f%s%x1f%ct",
            &format!("--max-count={COMMIT_LIMIT}"),
        ])
        .args(spec)
        .arg("--");
    let output = run(command, &[])?;
    Ok(String::from_utf8_lossy(&output)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\x1f');
            Some(Line {
                short: fields.next()?.to_owned(),
                subject: fields.next()?.to_owned(),
                time: fields.next()?.parse().ok()?,
            })
        })
        .collect())
}

fn count(root: &Path, spec: &str) -> usize {
    let mut command = git(root);
    command.args(["rev-list", "--count", spec, "--"]);
    run(command, &[]).map_or(0, |out| {
        String::from_utf8_lossy(&out).trim().parse().unwrap_or(0)
    })
}

/// The commits only `current` has, those only `target` has, and the files that differ.
pub fn compare(root: &Path, current: &str, target: &str) -> Result<Comparison, String> {
    let ours = format!("{target}..{current}");
    let theirs = format!("{current}..{target}");
    Ok(Comparison {
        current: current.to_owned(),
        target: target.to_owned(),
        only_current: commits(root, &[&ours])?,
        only_target: commits(root, &[&theirs])?,
        current_total: count(root, &ours),
        target_total: count(root, &theirs),
        files: stash::compare_listing(
            root,
            &Rev::Ref(current.to_owned()),
            &Rev::Ref(target.to_owned()),
            false,
        )?,
    })
}

/// A change to a branch or tag the tab asks for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Job {
    /// Switch to a branch, create the local branch of a remote one, or detach at a tag.
    Checkout {
        name: String,
        kind: Kind,
    },
    /// Create a branch at `start` and switch to it.
    Create {
        name: String,
        start: String,
    },
    Rename {
        old: String,
        new: String,
    },
    /// Remove a branch or tag; `force` drops a local branch that is not merged.
    Delete {
        name: String,
        kind: Kind,
        force: bool,
    },
    /// Publish a local branch and make the remote one its upstream.
    Push {
        name: String,
    },
    /// Merge a branch into the checked-out one.
    Merge(String),
    /// Replay the checked-out branch on top of another one.
    Rebase(String),
}

/// Which kind of job finished, for the message the status bar shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Done {
    Checkout,
    Create,
    Rename,
    Delete,
    Push,
    Merge,
    Rebase,
}

impl Job {
    pub fn done(&self) -> Done {
        match self {
            Self::Checkout { .. } => Done::Checkout,
            Self::Create { .. } => Done::Create,
            Self::Rename { .. } => Done::Rename,
            Self::Delete { .. } => Done::Delete,
            Self::Push { .. } => Done::Push,
            Self::Merge(_) => Done::Merge,
            Self::Rebase(_) => Done::Rebase,
        }
    }
}

fn text(root: &Path, args: &[&str]) -> Result<(), String> {
    let mut command = git(root);
    command.args(args);
    run(command, &[]).map(drop)
}

fn exists(root: &Path, reference: &str) -> bool {
    let mut command = git(root);
    command.args(["show-ref", "--verify", "--quiet", reference]);
    run(command, &[]).is_ok()
}

/// The remote a name such as `origin/feature/x` belongs to, and the branch on it.
fn split_remote(root: &Path, name: &str) -> Option<(String, String)> {
    let mut remotes = remote::remotes(root);
    remotes.sort_by_key(|remote| std::cmp::Reverse(remote.len()));
    remotes.into_iter().find_map(|remote| {
        name.strip_prefix(&format!("{remote}/"))
            .map(|branch| (remote.clone(), branch.to_owned()))
    })
}

fn checkout(root: &Path, name: &str, kind: Kind) -> Result<(), String> {
    match kind {
        Kind::Local => text(root, &["checkout", "--quiet", name, "--"]),
        Kind::Tag => text(
            root,
            &[
                "checkout",
                "--quiet",
                "--detach",
                &format!("refs/tags/{name}"),
            ],
        ),
        Kind::Remote => {
            let (_, branch) = split_remote(root, name)
                .or_else(|| {
                    name.split_once('/')
                        .map(|(a, b)| (a.to_owned(), b.to_owned()))
                })
                .ok_or_else(|| t!("git.branches.error.remote", name = name).into_owned())?;
            if exists(root, &format!("refs/heads/{branch}")) {
                text(root, &["checkout", "--quiet", &branch, "--"])
            } else {
                text(root, &["checkout", "--quiet", "--track", name, "--"])
            }
        }
    }
}

fn delete(root: &Path, name: &str, kind: Kind, force: bool) -> Result<(), String> {
    match kind {
        Kind::Local => text(
            root,
            &["branch", if force { "-D" } else { "-d" }, "--", name],
        ),
        Kind::Tag => text(root, &["tag", "--delete", name]),
        Kind::Remote => {
            let (remote, branch) = split_remote(root, name)
                .ok_or_else(|| t!("git.branches.error.remote", name = name).into_owned())?;
            remote::run_logged(root, &["push".into(), remote, "--delete".into(), branch]).map(drop)
        }
    }
}

/// The remote a branch is published to: its own, or `origin`, or the only one there is.
fn publish_remote(root: &Path, name: &str) -> Result<String, String> {
    let mut command = git(root);
    command.args(["config", "--get", &format!("branch.{name}.remote")]);
    if let Ok(out) = run(command, &[1]) {
        let configured = String::from_utf8_lossy(&out).trim().to_owned();
        if !configured.is_empty() && configured != "." {
            return Ok(configured);
        }
    }
    let remotes = remote::remotes(root);
    if remotes.iter().any(|remote| remote == "origin") {
        return Ok("origin".to_owned());
    }
    remotes
        .into_iter()
        .next()
        .ok_or_else(|| t!("git.branches.error.no_remote").into_owned())
}

/// Run a job. A merge or rebase that stops on conflicts is not a failure: it is in progress.
pub fn run_job(root: &Path, job: &Job) -> Result<(), String> {
    match job {
        Job::Checkout { name, kind } => checkout(root, name, *kind),
        Job::Create { name, start } => {
            text(root, &["checkout", "--quiet", "-b", name, start, "--"])
        }
        Job::Rename { old, new } => text(root, &["branch", "--move", "--", old, new]),
        Job::Delete { name, kind, force } => delete(root, name, *kind, *force),
        Job::Push { name } => {
            let remote = publish_remote(root, name)?;
            remote::run_logged(
                root,
                &[
                    "push".into(),
                    "--set-upstream".into(),
                    remote,
                    format!("refs/heads/{name}:refs/heads/{name}"),
                ],
            )
            .map(drop)
        }
        Job::Merge(name) => {
            let mut command = git(root);
            command
                .env("GIT_EDITOR", "true")
                .args(["merge", "--no-edit", name]);
            rewrite::settle(root, command)
        }
        Job::Rebase(onto) => {
            let mut command = git(root);
            command.env("GIT_EDITOR", "true").args(["rebase", onto]);
            rewrite::settle(root, command)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn git_in(root: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .current_dir(root)
            .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn commit(root: &Path, file: &str, text: &str) {
        fs::write(root.join(file), text).unwrap();
        git_in(root, &["add", "."]);
        git_in(
            root,
            &["commit", "--quiet", "--message", &format!("Add {file}")],
        );
    }

    /// `main` with a commit, `feature` one commit ahead of it and one behind, and a tag.
    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_in(root, &["init", "--quiet", "--initial-branch=main"]);
        git_in(root, &["config", "user.name", "T"]);
        git_in(root, &["config", "user.email", "t@example.com"]);
        commit(root, "one.txt", "one");
        git_in(root, &["tag", "v1.9"]);
        git_in(root, &["tag", "v1.10"]);
        git_in(root, &["checkout", "--quiet", "-b", "feature"]);
        commit(root, "feature.txt", "feature");
        git_in(root, &["checkout", "--quiet", "main"]);
        commit(root, "main.txt", "main");
        dir
    }

    fn named<'a>(all: &'a [Branch], name: &str) -> &'a Branch {
        all.iter().find(|branch| branch.name == name).unwrap()
    }

    #[test]
    fn tracking_counts_are_read() {
        assert_eq!(parse_track("ahead 2, behind 1"), (2, 1, false));
        assert_eq!(parse_track("behind 12"), (0, 12, false));
        assert_eq!(parse_track("gone"), (0, 0, true));
        assert_eq!(parse_track(""), (0, 0, false));
    }

    #[test]
    fn lists_branches_with_the_current_first_and_tags_by_version() {
        let dir = repo();
        let all = list(dir.path()).unwrap();
        let locals: Vec<_> = all
            .iter()
            .filter(|b| b.kind == Kind::Local)
            .map(|b| b.name.as_str())
            .collect();
        assert_eq!(locals, ["main", "feature"]);
        assert!(named(&all, "main").current);
        let tags: Vec<_> = all
            .iter()
            .filter(|b| b.kind == Kind::Tag)
            .map(|b| b.name.as_str())
            .collect();
        assert_eq!(tags, ["v1.10", "v1.9"]);
    }

    #[test]
    fn a_remote_branch_knows_its_remote_and_counts_against_it() {
        let dir = repo();
        let remote = tempfile::tempdir().unwrap();
        git_in(remote.path(), &["init", "--quiet", "--bare"]);
        let root = dir.path();
        git_in(
            root,
            &["remote", "add", "origin", remote.path().to_str().unwrap()],
        );
        run_job(
            root,
            &Job::Push {
                name: "main".into(),
            },
        )
        .unwrap();
        commit(root, "more.txt", "more");
        let all = list(root).unwrap();
        let main = named(&all, "main");
        assert_eq!(main.upstream.as_deref(), Some("origin/main"));
        assert_eq!((main.ahead, main.behind), (1, 0));
        let origin = named(&all, "origin/main");
        assert_eq!(origin.remote(), Some("origin"));
        assert!(!origin.current);
    }

    #[test]
    fn a_comparison_lists_commits_and_files_on_each_side() {
        let dir = repo();
        let result = compare(dir.path(), "main", "feature").unwrap();
        assert_eq!(result.only_current.len(), 1);
        assert_eq!(result.only_current[0].subject, "Add main.txt");
        assert_eq!(result.only_target[0].subject, "Add feature.txt");
        assert_eq!((result.current_total, result.target_total), (1, 1));
        let files: Vec<_> = result
            .files
            .files
            .iter()
            .map(|change| (change.path.to_string_lossy().into_owned(), change.mark))
            .collect();
        assert_eq!(
            files,
            [
                ("feature.txt".to_owned(), 'A'),
                ("main.txt".to_owned(), 'D')
            ]
        );
    }

    #[test]
    fn branches_are_created_renamed_and_deleted() {
        let dir = repo();
        let root = dir.path();
        run_job(
            root,
            &Job::Create {
                name: "topic".into(),
                start: "feature".into(),
            },
        )
        .unwrap();
        assert_eq!(git_in(root, &["branch", "--show-current"]), "topic");
        run_job(
            root,
            &Job::Rename {
                old: "topic".into(),
                new: "renamed".into(),
            },
        )
        .unwrap();
        assert_eq!(git_in(root, &["branch", "--show-current"]), "renamed");
        run_job(
            root,
            &Job::Checkout {
                name: "main".into(),
                kind: Kind::Local,
            },
        )
        .unwrap();
        let unmerged = Job::Delete {
            name: "renamed".into(),
            kind: Kind::Local,
            force: false,
        };
        // `renamed` holds the feature commit, which main lacks.
        assert!(run_job(root, &unmerged).is_err());
        run_job(
            root,
            &Job::Delete {
                name: "renamed".into(),
                kind: Kind::Local,
                force: true,
            },
        )
        .unwrap();
        assert!(list(root).unwrap().iter().all(|b| b.name != "renamed"));
        run_job(
            root,
            &Job::Delete {
                name: "v1.9".into(),
                kind: Kind::Tag,
                force: false,
            },
        )
        .unwrap();
        assert!(list(root).unwrap().iter().all(|b| b.name != "v1.9"));
    }

    #[test]
    fn a_tag_is_checked_out_detached_and_a_remote_branch_gets_a_local_one() {
        let dir = repo();
        let remote = tempfile::tempdir().unwrap();
        git_in(remote.path(), &["init", "--quiet", "--bare"]);
        let root = dir.path();
        git_in(
            root,
            &["remote", "add", "origin", remote.path().to_str().unwrap()],
        );
        run_job(
            root,
            &Job::Push {
                name: "feature".into(),
            },
        )
        .unwrap();
        git_in(root, &["branch", "--delete", "--force", "feature"]);
        run_job(
            root,
            &Job::Checkout {
                name: "origin/feature".into(),
                kind: Kind::Remote,
            },
        )
        .unwrap();
        assert_eq!(git_in(root, &["branch", "--show-current"]), "feature");
        assert_eq!(
            list(root)
                .unwrap()
                .iter()
                .find(|b| b.name == "feature")
                .unwrap()
                .upstream
                .as_deref(),
            Some("origin/feature")
        );
        run_job(
            root,
            &Job::Checkout {
                name: "v1.9".into(),
                kind: Kind::Tag,
            },
        )
        .unwrap();
        assert_eq!(git_in(root, &["branch", "--show-current"]), "");
    }

    #[test]
    fn merge_and_rebase_join_the_branches() {
        let dir = repo();
        let root = dir.path();
        run_job(root, &Job::Merge("feature".into())).unwrap();
        assert!(root.join("feature.txt").exists());
        git_in(root, &["reset", "--quiet", "--hard", "HEAD~1"]);
        git_in(root, &["checkout", "--quiet", "feature"]);
        run_job(root, &Job::Rebase("main".into())).unwrap();
        assert!(root.join("main.txt").exists());
        assert_eq!(git_in(root, &["rev-list", "--count", "main..feature"]), "1");
    }

    #[test]
    fn a_merge_that_conflicts_is_in_progress_and_not_an_error() {
        let dir = repo();
        let root = dir.path();
        git_in(root, &["checkout", "--quiet", "feature"]);
        commit(root, "same.txt", "feature");
        git_in(root, &["checkout", "--quiet", "main"]);
        commit(root, "same.txt", "main");
        run_job(root, &Job::Merge("feature".into())).unwrap();
        assert!(root.join(".git/MERGE_HEAD").exists());
    }

    #[test]
    fn the_filter_matches_every_word_of_the_name() {
        let branch = Branch {
            name: "feature/file-tree".into(),
            kind: Kind::Local,
            hash: String::new(),
            current: false,
            upstream: None,
            ahead: 0,
            behind: 0,
            gone: false,
            time: 0,
        };
        assert!(branch.matches(""));
        assert!(branch.matches("FILE tree"));
        assert!(!branch.matches("stash"));
    }
}
