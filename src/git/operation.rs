//! Merges, rebases, cherry-picks and reverts that stopped on conflicts: what is in progress,
//! the three versions of a conflicted file, and how to go on, skip or abort.

use super::commands::shown_text;
use super::{git, run};
use crate::{Path, PathBuf, workspace};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Rebase,
    Merge,
    CherryPick,
    Revert,
}

impl Kind {
    /// The git command that goes on with it, skips a step or aborts it.
    fn command(self) -> &'static str {
        match self {
            Self::Rebase => "rebase",
            Self::Merge => "merge",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
        }
    }

    /// A merge is one step: there is nothing to skip.
    pub fn can_skip(self) -> bool {
        self != Self::Merge
    }
}

/// What stopped, and what the two sides of its conflicts are.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Operation {
    pub kind: Kind,
    /// The commit being applied and how many there are, for a rebase.
    pub step: Option<(usize, usize)>,
    /// The side that was there before: the branch, or what a rebase puts the commits onto.
    pub local: String,
    pub local_hash: String,
    /// The side that comes in: the commit being applied, or the merged branch.
    pub incoming: String,
    pub incoming_hash: String,
    /// The subject of the incoming commit.
    pub subject: String,
    /// The reference that names the incoming commit while the operation is stopped.
    pub incoming_ref: &'static str,
}

/// How a path is in conflict, from the two letters git status gives it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Conflict {
    BothModified,
    BothAdded,
    /// Removed on the local side, changed on the incoming one.
    DeletedByUs,
    /// Changed on the local side, removed on the incoming one.
    DeletedByThem,
    AddedByUs,
    AddedByThem,
    BothDeleted,
}

impl Conflict {
    pub fn from_status(index: char, tree: char) -> Option<Self> {
        Some(match (index, tree) {
            ('U', 'U') => Self::BothModified,
            ('A', 'A') => Self::BothAdded,
            ('D', 'U') => Self::DeletedByUs,
            ('U', 'D') => Self::DeletedByThem,
            ('A', 'U') => Self::AddedByUs,
            ('U', 'A') => Self::AddedByThem,
            ('D', 'D') => Self::BothDeleted,
            _ => return None,
        })
    }

    /// One side deleted the file and the other changed it: the choice is to keep or delete it.
    pub fn is_deletion(self) -> bool {
        matches!(self, Self::DeletedByUs | Self::DeletedByThem)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Conflicted {
    pub path: PathBuf,
    pub kind: Conflict,
    /// How many conflicts the file has to settle: the blocks of a text file, otherwise one.
    pub count: usize,
}

/// The three versions of a conflicted file; `None` where the file does not exist.
#[derive(Clone, Debug, Default)]
pub struct Versions {
    pub base: Option<String>,
    pub local: Option<String>,
    pub incoming: Option<String>,
}

fn text(root: &Path, args: &[&str]) -> Option<String> {
    let mut command = git(root);
    command.args(args);
    run(command, &[])
        .ok()
        .map(|out| String::from_utf8_lossy(&out).trim().to_owned())
        .filter(|text| !text.is_empty())
}

fn short(root: &Path, rev: &str) -> Option<String> {
    text(
        root,
        &["rev-parse", "--short=7", "--verify", "--quiet", rev],
    )
}

fn name_of(root: &Path, rev: &str) -> Option<String> {
    text(
        root,
        &[
            "name-rev",
            "--name-only",
            "--no-undefined",
            "--refs=refs/heads/*",
            rev,
        ],
    )
    .or_else(|| {
        text(
            root,
            &["name-rev", "--name-only", "--no-undefined", "--always", rev],
        )
    })
    .filter(|name| !name.contains('~') && !name.contains('^'))
}

/// What is in progress in the repository, if a merge, rebase, cherry-pick or revert is.
pub fn operation(root: &Path) -> Option<Operation> {
    let dir = PathBuf::from(text(root, &["rev-parse", "--absolute-git-dir"])?);
    let read = |name: &str| {
        std::fs::read_to_string(dir.join(name))
            .ok()
            .map(|text| text.trim().to_owned())
    };
    let branch = workspace::git_branch(root);
    let head = short(root, "HEAD").unwrap_or_default();
    let (kind, step, incoming_rev) = if dir.join("rebase-merge").is_dir() {
        let step = read("rebase-merge/msgnum")
            .zip(read("rebase-merge/end"))
            .and_then(|(at, end)| Some((at.parse().ok()?, end.parse().ok()?)));
        (Kind::Rebase, step, "REBASE_HEAD")
    } else if dir.join("rebase-apply").is_dir() {
        let step = read("rebase-apply/next")
            .zip(read("rebase-apply/last"))
            .and_then(|(at, end)| Some((at.parse().ok()?, end.parse().ok()?)));
        (Kind::Rebase, step, "REBASE_HEAD")
    } else if dir.join("MERGE_HEAD").is_file() {
        (Kind::Merge, None, "MERGE_HEAD")
    } else if dir.join("CHERRY_PICK_HEAD").is_file() {
        (Kind::CherryPick, None, "CHERRY_PICK_HEAD")
    } else if dir.join("REVERT_HEAD").is_file() {
        (Kind::Revert, None, "REVERT_HEAD")
    } else {
        return None;
    };
    let incoming_hash = short(root, incoming_rev).unwrap_or_default();
    let subject = text(root, &["log", "-1", "--format=%s", incoming_rev]).unwrap_or_default();
    let (local, incoming) = match kind {
        Kind::Rebase => {
            let onto = read("rebase-merge/onto").or_else(|| read("rebase-apply/onto"));
            let local = onto
                .as_deref()
                .and_then(|onto| name_of(root, onto))
                .or_else(|| onto.as_deref().and_then(|onto| short(root, onto)))
                .unwrap_or_else(|| head.clone());
            let incoming = read("rebase-merge/head-name")
                .or_else(|| read("rebase-apply/head-name"))
                .map(|name| name.trim_start_matches("refs/heads/").to_owned())
                .filter(|name| name != "detached HEAD")
                .unwrap_or_else(|| incoming_hash.clone());
            (local, incoming)
        }
        Kind::Merge => {
            let named = read("MERGE_MSG").and_then(|message| merged_name(&message));
            let incoming = named
                .or_else(|| name_of(root, "MERGE_HEAD"))
                .unwrap_or_else(|| incoming_hash.clone());
            (branch.unwrap_or_else(|| head.clone()), incoming)
        }
        Kind::CherryPick | Kind::Revert => (
            branch.unwrap_or_else(|| head.clone()),
            incoming_hash.clone(),
        ),
    };
    Some(Operation {
        kind,
        step,
        local,
        local_hash: head,
        incoming,
        incoming_hash,
        subject,
        incoming_ref: incoming_rev,
    })
}

/// The branch a merge message names: `Merge branch 'feature' into main`.
fn merged_name(message: &str) -> Option<String> {
    let first = message.lines().next()?;
    let start = first.find('\'')? + 1;
    let end = start + first[start..].find('\'')?;
    Some(first[start..end].to_owned())
}

/// The version of a conflicted file at a stage of the index: 1 is the base, 2 the local side,
/// 3 the incoming one.
fn stage_blob(root: &Path, path: &Path, stage: u8) -> Option<Vec<u8>> {
    let relative = path.to_string_lossy().replace('\\', "/");
    let spec = format!(":{stage}:./{relative}");
    let mut exists = git(root);
    exists.args(["cat-file", "-e", "--end-of-options", &spec]);
    run(exists, &[]).ok()?;
    let mut command = git(root);
    command.args(["cat-file", "blob", "--end-of-options", &spec]);
    run(command, &[]).ok()
}

fn stage_text(root: &Path, path: &Path, stage: u8) -> Option<String> {
    stage_blob(root, path, stage).map(|blob| shown_text(&blob, &root.join(path)))
}

pub fn versions(root: &Path, path: &Path) -> Versions {
    Versions {
        base: stage_text(root, path, 1),
        local: stage_text(root, path, 2),
        incoming: stage_text(root, path, 3),
    }
}

/// The commit that last changed the path on a side, with its subject, author and age:
/// `hash<TAB>subject<TAB>author<TAB>unix time`.
pub fn last_change(root: &Path, rev: &str, path: &Path) -> Option<[String; 4]> {
    let relative = path.to_string_lossy().replace('\\', "/");
    let out = text(
        root,
        &[
            "log",
            "-1",
            "--format=%h%x09%s%x09%an%x09%ct",
            rev,
            "--",
            &relative,
        ],
    )?;
    let mut parts = out.split('\t').map(str::to_owned);
    Some([parts.next()?, parts.next()?, parts.next()?, parts.next()?])
}

/// Which kind of conflict a path is in, from the stages the index holds for it.
pub fn conflict_of(root: &Path, path: &Path) -> Option<Conflict> {
    let relative = path.to_string_lossy().replace('\\', "/");
    let mut command = git(root);
    command.args(["ls-files", "-u", "-z", "--"]).arg(&relative);
    let out = run(command, &[]).ok()?;
    let mut stages = [false; 3];
    for entry in out.split(|byte| *byte == 0) {
        // `mode object stage<TAB>path`
        let head = entry.split(|byte| *byte == b'\t').next()?;
        if let Some(stage @ b'1'..=b'3') = head.last().copied() {
            stages[usize::from(stage - b'1')] = true;
        }
    }
    Some(match stages {
        [true, true, true] => Conflict::BothModified,
        [false, true, true] => Conflict::BothAdded,
        [true, false, true] => Conflict::DeletedByUs,
        [true, true, false] => Conflict::DeletedByThem,
        [false, true, false] => Conflict::AddedByUs,
        [false, false, true] => Conflict::AddedByThem,
        [true, false, false] => Conflict::BothDeleted,
        [false, false, false] => return None,
    })
}

/// How many conflicts a text file has to settle.
pub fn conflict_count(root: &Path, path: &Path, kind: Conflict) -> usize {
    if kind.is_deletion() || kind == Conflict::BothDeleted {
        return 1;
    }
    let versions = versions(root, path);
    let text = |side: Option<String>| side.unwrap_or_default();
    let merge = crate::merge::Merge::new(
        &text(versions.base),
        &text(versions.local),
        &text(versions.incoming),
        crate::diff_view::Whitespace::Keep,
    );
    merge.conflict_count().max(1)
}

/// Whether any file is still conflicted.
fn has_conflicts(root: &Path) -> bool {
    text(root, &["diff", "--name-only", "--diff-filter=U"]).is_some()
}

/// What the person decides to do with an operation that stopped.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Step {
    Continue,
    Skip,
    Abort,
}

pub fn run_step(root: &Path, kind: Kind, step: Step) -> Result<(), String> {
    match step {
        Step::Continue => go_on(root, kind),
        Step::Skip => skip(root, kind),
        Step::Abort => abort(root, kind),
    }
}

/// Keep going with a step that stopped: a merge is committed, the others carry on. When the next
/// step stops on conflicts too, that is not a failure.
pub fn go_on(root: &Path, kind: Kind) -> Result<(), String> {
    if has_conflicts(root) {
        return Err(t!("git.operation.unresolved").into_owned());
    }
    let mut command = git(root);
    command.env("GIT_EDITOR", "true");
    match kind {
        Kind::Merge => command.args(["commit", "--no-edit"]),
        _ => command.args([kind.command(), "--continue"]),
    };
    finish(root, command)
}

pub fn skip(root: &Path, kind: Kind) -> Result<(), String> {
    if !kind.can_skip() {
        return Err(t!("git.operation.cannot_skip").into_owned());
    }
    let mut command = git(root);
    command.env("GIT_EDITOR", "true");
    command.args([kind.command(), "--skip"]);
    finish(root, command)
}

pub fn abort(root: &Path, kind: Kind) -> Result<(), String> {
    let mut command = git(root);
    command.args([kind.command(), "--abort"]);
    run(command, &[]).map(drop)
}

fn finish(root: &Path, command: std::process::Command) -> Result<(), String> {
    match run(command, &[]) {
        Ok(_) => Ok(()),
        Err(_) if has_conflicts(root) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Settle a file that was deleted on one side and changed on the other: keep the changed file,
/// or delete it. Both are staged.
pub fn settle_deletion(root: &Path, conflict: &Conflicted, keep: bool) -> Result<(), String> {
    let mut command = git(root);
    if keep {
        // Keeping the file means the side that still has it: its stage is the work tree's copy.
        let present = match conflict.kind {
            Conflict::DeletedByUs => 3,
            _ => 2,
        };
        let blob = stage_blob(root, &conflict.path, present).ok_or_else(|| {
            t!("conflicts.error.missing", name = conflict.path.display()).into_owned()
        })?;
        workspace::write_atomic(&root.join(&conflict.path), &blob)
            .map_err(|error| error.to_string())?;
        command.args(["add", "--"]).arg(&conflict.path);
    } else {
        command.args(["rm", "-q", "--"]).arg(&conflict.path);
    }
    run(command, &[]).map(drop)
}

/// Take the file out of Git but leave the copy of the side that still has it in the work tree,
/// untracked. `present` is the stage of that side.
pub fn untrack(root: &Path, path: &Path, present: u8) -> Result<(), String> {
    let blob = stage_blob(root, path, present)
        .ok_or_else(|| t!("conflicts.error.missing", name = path.display()).into_owned())?;
    workspace::write_atomic(&root.join(path), &blob).map_err(|error| error.to_string())?;
    let mut command = git(root);
    command.args(["rm", "--cached", "-q", "--"]).arg(path);
    run(command, &[]).map(drop)
}
