//! What the context menu of a commit does to history: cherry-pick, revert, reset, new branches
//! and tags, and the rewrites (drop, squash, reword, interactive rebase) that run as one
//! `git rebase --interactive` with a todo list written here instead of in an editor.

use super::{Path, PathBuf, git, operation, run};
use std::collections::HashMap;
use std::fmt::Write as _;

/// How far `git reset` goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// Move the branch only: the changes stay staged.
    Soft,
    /// Move the branch and the index: the changes stay in the working directory.
    Mixed,
    /// Move everything: uncommitted changes are lost.
    Hard,
}

impl Mode {
    fn flag(self) -> &'static str {
        match self {
            Self::Soft => "--soft",
            Self::Mixed => "--mixed",
            Self::Hard => "--hard",
        }
    }
}

/// What a line of the rebase todo list does with its commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Verb {
    Pick,
    Reword,
    Squash,
    Fixup,
    Drop,
}

impl Verb {
    pub const ALL: [Self; 5] = [
        Self::Pick,
        Self::Reword,
        Self::Squash,
        Self::Fixup,
        Self::Drop,
    ];

    /// The word git (and the dialog) uses for it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Pick => "pick",
            Self::Reword => "reword",
            Self::Squash => "squash",
            Self::Fixup => "fixup",
            Self::Drop => "drop",
        }
    }

    /// The commit joins the one before it.
    pub fn joins(self) -> bool {
        matches!(self, Self::Squash | Self::Fixup)
    }
}

/// One commit of a rebase and what to do with it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Step {
    pub hash: String,
    pub subject: String,
    pub verb: Verb,
    /// Some remote branch already has the commit.
    pub pushed: bool,
}

/// A rebase of the commits after `base`, oldest first.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Plan {
    /// What the commits are replayed onto; `None` rebases from the first commit of the history.
    pub base: Option<String>,
    pub steps: Vec<Step>,
    /// The messages that replace those of a `reword` and of the commit a squash group
    /// ends up in, by the hash of that commit.
    pub messages: HashMap<String, String>,
    /// Keep a copy of the branch as it was.
    pub backup: bool,
    pub autostash: bool,
    /// A squashed commit gets the current author instead of the first commit's.
    pub reset_author: bool,
}

/// A change to the repository the menu asks for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Job {
    CherryPick(String),
    Revert(String),
    Reset { hash: String, mode: Mode },
    Branch { hash: String, name: String },
    Tag { hash: String, name: String },
    Rebase(Plan),
}

/// Which kind of job finished, for the message the status bar shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    CherryPick,
    Revert,
    Reset,
    Branch,
    Tag,
    Rebase,
}

impl Job {
    pub fn kind(&self) -> Kind {
        match self {
            Self::CherryPick(_) => Kind::CherryPick,
            Self::Revert(_) => Kind::Revert,
            Self::Reset { .. } => Kind::Reset,
            Self::Branch { .. } => Kind::Branch,
            Self::Tag { .. } => Kind::Tag,
            Self::Rebase(_) => Kind::Rebase,
        }
    }
}

/// What a rewrite touches, for the warning that comes before it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Impact {
    /// Commits that are rewritten, or that leave the branch.
    pub commits: usize,
    /// How many of them some remote branch already has.
    pub pushed: usize,
    /// A remote branch that has the oldest of them, such as `origin/main`.
    pub remote: Option<String>,
    /// Files with uncommitted changes, which a hard reset throws away.
    pub dirty: usize,
}

fn text(root: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = git(root);
    command.args(args);
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).trim().to_owned())
}

/// The commit's parent, when it has one.
pub fn parent_of(root: &Path, hash: &str) -> Option<String> {
    text(
        root,
        &["rev-parse", "--verify", "--quiet", &format!("{hash}^")],
    )
    .ok()
    .filter(|parent| !parent.is_empty())
}

/// The commits after `base` up to HEAD, oldest first, with whether a remote branch has each.
pub fn steps(root: &Path, base: Option<&str>) -> Result<Vec<Step>, String> {
    let range = base.map_or_else(|| "HEAD".to_owned(), |base| format!("{base}..HEAD"));
    let listed = |extra: &[&str]| -> Result<String, String> {
        let mut command = git(root);
        command
            .args(["log", "--reverse", "--topo-order", "--no-merges"])
            .args(["--format=%H%x1f%s"])
            .arg(&range)
            .args(extra);
        run(command, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())
    };
    let local = listed(&["--not", "--remotes"])?;
    let local: std::collections::HashSet<&str> = local
        .lines()
        .filter_map(|line| line.split('\x1f').next())
        .collect();
    Ok(listed(&[])?
        .lines()
        .filter_map(|line| {
            let (hash, subject) = line.split_once('\x1f')?;
            Some(Step {
                hash: hash.to_owned(),
                subject: subject.to_owned(),
                verb: Verb::Pick,
                pushed: !local.contains(hash),
            })
        })
        .collect())
}

/// The full message of each commit after `base`, by hash.
pub fn full_messages(root: &Path, base: Option<&str>) -> HashMap<String, String> {
    let range = base.map_or_else(|| "HEAD".to_owned(), |base| format!("{base}..HEAD"));
    let mut command = git(root);
    command
        .args(["log", "--no-merges", "--format=%H%x1f%B%x1e"])
        .arg(range);
    let Ok(out) = run(command, &[]) else {
        return HashMap::new();
    };
    String::from_utf8_lossy(&out)
        .split('\x1e')
        .filter_map(|record| {
            let (hash, body) = record.trim_start().split_once('\x1f')?;
            Some((hash.to_owned(), body.trim().to_owned()))
        })
        .collect()
}

/// A remote branch that holds `hash`, preferring the one named like the current branch.
fn remote_holding(root: &Path, hash: &str) -> Option<String> {
    let listed = text(root, &["branch", "--remotes", "--contains", hash]).ok()?;
    let names: Vec<&str> = listed
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty() && !name.contains("->"))
        .collect();
    let branch = text(root, &["symbolic-ref", "--short", "--quiet", "HEAD"]).ok();
    names
        .iter()
        .find(|name| {
            branch
                .as_deref()
                .is_some_and(|branch| name.ends_with(&format!("/{branch}")))
        })
        .or(names.first())
        .map(|name| (*name).to_owned())
}

fn dirty_files(root: &Path) -> usize {
    text(root, &["status", "--porcelain", "--untracked-files=no"])
        .map_or(0, |status| status.lines().count())
}

/// What rewriting `hash` and everything after it touches.
pub fn impact_of_rewrite(root: &Path, hash: &str) -> Impact {
    let base = parent_of(root, hash);
    let rewritten = steps(root, base.as_deref()).unwrap_or_default();
    let pushed = rewritten.iter().filter(|step| step.pushed).count();
    Impact {
        commits: rewritten.len(),
        pushed,
        remote: (pushed > 0)
            .then(|| rewritten.iter().find(|step| step.pushed))
            .flatten()
            .and_then(|step| remote_holding(root, &step.hash)),
        dirty: dirty_files(root),
    }
}

/// What resetting the branch to `hash` takes off it.
pub fn impact_of_reset(root: &Path, hash: &str) -> Impact {
    let leaving = steps(root, Some(hash)).unwrap_or_default();
    let pushed = leaving.iter().filter(|step| step.pushed).count();
    Impact {
        commits: leaving.len(),
        pushed,
        remote: leaving
            .iter()
            .find(|step| step.pushed)
            .and_then(|step| remote_holding(root, &step.hash)),
        dirty: dirty_files(root),
    }
}

/// The branch the rebase of `base` would be onto, in words for the dialog: the nearest other
/// local branch that holds the base, or its short hash.
pub fn onto_name(root: &Path, base: Option<&str>) -> String {
    let Some(base) = base else {
        return String::new();
    };
    let current = text(root, &["symbolic-ref", "--short", "--quiet", "HEAD"]).unwrap_or_default();
    text(
        root,
        &[
            "for-each-ref",
            "--contains",
            base,
            "--format=%(refname:short)",
            "refs/heads",
        ],
    )
    .ok()
    .and_then(|names| {
        names
            .lines()
            .map(str::trim)
            .find(|name| *name != current)
            .map(str::to_owned)
    })
    .or_else(|| text(root, &["rev-parse", "--short=7", base]).ok())
    .unwrap_or_default()
}

/// A plan that replays everything from `hash` on; the caller changes the verbs.
pub fn plan_from(root: &Path, hash: &str) -> Result<Plan, String> {
    let base = parent_of(root, hash);
    let steps = steps(root, base.as_deref())?;
    if steps.is_empty() {
        return Err(t!("git.rewrite.nothing").into_owned());
    }
    Ok(Plan {
        base,
        steps,
        ..Plan::default()
    })
}

/// Take `hash` out of history.
pub fn plan_drop(root: &Path, hash: &str) -> Result<Plan, String> {
    let mut plan = plan_from(root, hash)?;
    set_verb(&mut plan, hash, Verb::Drop);
    Ok(plan)
}

/// Fold `hash` into the commit before it, which keeps its message.
pub fn plan_squash(root: &Path, hash: &str) -> Result<Plan, String> {
    let Some(previous) = parent_of(root, hash) else {
        return Err(t!("git.rewrite.no_previous").into_owned());
    };
    let mut plan = plan_from(root, &previous)?;
    set_verb(&mut plan, hash, Verb::Fixup);
    Ok(plan)
}

/// Give `hash` a new message.
pub fn plan_reword(root: &Path, hash: &str, message: &str) -> Result<Plan, String> {
    let mut plan = plan_from(root, hash)?;
    set_verb(&mut plan, hash, Verb::Reword);
    plan.messages
        .insert(full_hash(&plan, hash), message.to_owned());
    Ok(plan)
}

fn full_hash(plan: &Plan, hash: &str) -> String {
    plan.steps
        .iter()
        .find(|step| step.hash.starts_with(hash))
        .map_or_else(|| hash.to_owned(), |step| step.hash.clone())
}

fn set_verb(plan: &mut Plan, hash: &str, verb: Verb) {
    if let Some(step) = plan
        .steps
        .iter_mut()
        .find(|step| step.hash.starts_with(hash))
    {
        step.verb = verb;
    }
}

/// A message as git saves it: without the `#` comment lines, with no blank lines around.
pub fn clean_message(message: &str) -> String {
    let kept: Vec<&str> = message
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(str::trim_end)
        .collect();
    let text = kept.join("\n");
    let text = text.trim();
    if text.is_empty() {
        String::new()
    } else {
        format!("{text}\n")
    }
}

/// The lines of the todo list, and the files that hold the messages they apply.
///
/// A message goes on at the end of its group (a pick or reword and the squashes after it), as
/// `git commit --amend`, so squashing never stops to ask for a message.
fn todo(plan: &Plan, dir: &Path) -> Result<(String, Vec<(PathBuf, String)>), String> {
    let mut lines = String::new();
    let mut files = Vec::new();
    let mut open: Option<&str> = None;
    let flush = |lines: &mut String, files: &mut Vec<(PathBuf, String)>, head: Option<&str>| {
        let Some(head) = head else { return Ok(()) };
        let Some(message) = plan.messages.get(head) else {
            return Ok(());
        };
        let message = clean_message(message);
        if message.is_empty() {
            return Err(t!("git.rewrite.empty_message").into_owned());
        }
        let path = dir.join(format!("message-{}", files.len()));
        let quoted = shell_quote(&path);
        let author = if plan.reset_author {
            " --reset-author"
        } else {
            ""
        };
        let _ = writeln!(
            lines,
            "exec git commit --amend --allow-empty{author} --file {quoted}"
        );
        files.push((path, message));
        Ok(())
    };
    for step in &plan.steps {
        match step.verb {
            Verb::Drop => {
                let _ = writeln!(lines, "drop {}", step.hash);
            }
            Verb::Pick | Verb::Reword => {
                flush(&mut lines, &mut files, open.take())?;
                let _ = writeln!(lines, "pick {}", step.hash);
                open = Some(&step.hash);
            }
            Verb::Squash | Verb::Fixup => {
                if open.is_none() {
                    return Err(t!("git.rewrite.first_squash").into_owned());
                }
                let _ = writeln!(lines, "fixup {}", step.hash);
            }
        }
    }
    flush(&mut lines, &mut files, open)?;
    Ok((lines, files))
}

/// A path as one word for the shell git runs the todo lines in.
fn shell_quote(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    format!("'{}'", path.replace('\'', "'\\''"))
}

fn git_dir(root: &Path) -> Result<PathBuf, String> {
    let dir = text(root, &["rev-parse", "--absolute-git-dir"])?;
    Ok(PathBuf::from(dir))
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

/// Whether a rebase, merge, cherry-pick or revert that stopped is waiting.
fn stopped(root: &Path) -> bool {
    operation::operation(root).is_some()
}

/// A command that stopped on conflicts is not a failure: the operation is in progress.
pub(super) fn settle(root: &Path, command: std::process::Command) -> Result<(), String> {
    match run(command, &[]) {
        Ok(_) => Ok(()),
        Err(_) if stopped(root) => Ok(()),
        Err(error) => Err(error),
    }
}

fn rebase(root: &Path, plan: &Plan) -> Result<(), String> {
    if plan.steps.is_empty() {
        return Err(t!("git.rewrite.nothing").into_owned());
    }
    let dir = git_dir(root)?.join("neruvik-rebase");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let (lines, files) = todo(plan, &dir)?;
    for (path, message) in &files {
        std::fs::write(path, message).map_err(|error| error.to_string())?;
    }
    let list = dir.join("todo");
    std::fs::write(&list, lines).map_err(|error| error.to_string())?;
    if plan.backup
        && let Ok(branch) = text(root, &["symbolic-ref", "--short", "--quiet", "HEAD"])
    {
        text(
            root,
            &[
                "branch",
                &format!("neruvik-backup/{branch}-{}", now()),
                "HEAD",
            ],
        )?;
    }
    let mut command = git(root);
    command
        .env("GIT_SEQUENCE_EDITOR", format!("cp {}", shell_quote(&list)))
        .env("GIT_EDITOR", "true")
        .args(["rebase", "--interactive"]);
    if plan.autostash {
        command.arg("--autostash");
    }
    match &plan.base {
        Some(base) => command.arg(base),
        None => command.arg("--root"),
    };
    let result = settle(root, command);
    // A rebase that stopped still needs the message files for its `exec` lines.
    if !stopped(root) {
        let _ = std::fs::remove_dir_all(&dir);
    }
    result
}

fn is_merge(root: &Path, hash: &str) -> bool {
    text(
        root,
        &["rev-parse", "--verify", "--quiet", &format!("{hash}^2")],
    )
    .is_ok()
}

/// Do the job; one that stops on conflicts counts as started.
pub fn run_job(root: &Path, job: &Job) -> Result<(), String> {
    match job {
        Job::CherryPick(hash) => {
            let mut command = git(root);
            command.env("GIT_EDITOR", "true").arg("cherry-pick");
            if is_merge(root, hash) {
                command.args(["-m", "1"]);
            }
            command.arg(hash);
            settle(root, command)
        }
        Job::Revert(hash) => {
            let mut command = git(root);
            command
                .env("GIT_EDITOR", "true")
                .args(["revert", "--no-edit"]);
            if is_merge(root, hash) {
                command.args(["-m", "1"]);
            }
            command.arg(hash);
            settle(root, command)
        }
        Job::Reset { hash, mode } => text(root, &["reset", "--quiet", mode.flag(), hash]).map(drop),
        Job::Branch { hash, name } => {
            text(root, &["checkout", "--quiet", "-b", name, hash, "--"]).map(drop)
        }
        Job::Tag { hash, name } => text(root, &["tag", name, hash]).map(drop),
        Job::Rebase(plan) => rebase(root, plan),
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

    /// A repository with commits one, two, three and four, each adding a file.
    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_in(root, &["init", "--quiet", "--initial-branch=main"]);
        git_in(root, &["config", "user.name", "T"]);
        git_in(root, &["config", "user.email", "t@example.com"]);
        for name in ["one", "two", "three", "four"] {
            fs::write(root.join(format!("{name}.txt")), name).unwrap();
            git_in(root, &["add", "."]);
            git_in(root, &["commit", "--quiet", "--message", name]);
        }
        dir
    }

    fn subjects(root: &Path) -> Vec<String> {
        git_in(root, &["log", "--format=%s"])
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn hash_of(root: &Path, subject: &str) -> String {
        git_in(
            root,
            &["log", "--format=%H", "--grep", &format!("^{subject}$")],
        )
    }

    #[test]
    fn dropping_a_commit_keeps_the_others() {
        let dir = repo();
        let root = dir.path();
        let hash = hash_of(root, "two");
        run_job(root, &Job::Rebase(plan_drop(root, &hash).unwrap())).unwrap();
        assert_eq!(subjects(root), ["four", "three", "one"]);
        assert!(!root.join("two.txt").exists());
    }

    #[test]
    fn squashing_folds_a_commit_into_the_previous_one() {
        let dir = repo();
        let root = dir.path();
        let hash = hash_of(root, "three");
        run_job(root, &Job::Rebase(plan_squash(root, &hash).unwrap())).unwrap();
        assert_eq!(subjects(root), ["four", "two", "one"]);
        assert!(root.join("three.txt").exists());
    }

    #[test]
    fn the_first_commit_has_nothing_before_it_to_squash_into() {
        let dir = repo();
        let root = dir.path();
        assert!(plan_squash(root, &hash_of(root, "one")).is_err());
        // The second commit squashes into the root commit.
        run_job(
            root,
            &Job::Rebase(plan_squash(root, &hash_of(root, "two")).unwrap()),
        )
        .unwrap();
        assert_eq!(subjects(root), ["four", "three", "one"]);
    }

    #[test]
    fn rewording_changes_one_message_and_comment_lines_are_dropped() {
        let dir = repo();
        let root = dir.path();
        let hash = hash_of(root, "two");
        let plan = plan_reword(root, &hash, "Better name\n\n# ignored\nBody text").unwrap();
        run_job(root, &Job::Rebase(plan)).unwrap();
        assert_eq!(subjects(root), ["four", "three", "Better name", "one"]);
        let body = git_in(root, &["log", "-1", "--format=%b", "HEAD~2"]);
        assert_eq!(body, "Body text");
    }

    #[test]
    fn an_empty_message_is_refused_before_anything_changes() {
        let dir = repo();
        let root = dir.path();
        let before = git_in(root, &["rev-parse", "HEAD"]);
        let plan = plan_reword(root, &hash_of(root, "two"), "# only a comment").unwrap();
        assert!(run_job(root, &Job::Rebase(plan)).is_err());
        assert_eq!(git_in(root, &["rev-parse", "HEAD"]), before);
    }

    #[test]
    fn a_squash_group_takes_the_edited_message_and_a_backup_is_kept() {
        let dir = repo();
        let root = dir.path();
        let mut plan = plan_from(root, &hash_of(root, "two")).unwrap();
        plan.steps[1].verb = Verb::Squash;
        plan.steps[2].verb = Verb::Drop;
        let head = plan.steps[0].hash.clone();
        plan.messages.insert(head, "Two and three".to_owned());
        plan.backup = true;
        run_job(root, &Job::Rebase(plan)).unwrap();
        assert_eq!(subjects(root), ["Two and three", "one"]);
        let backups = git_in(root, &["branch", "--list", "neruvik-backup/*"]);
        assert!(backups.contains("neruvik-backup/main-"), "{backups}");
    }

    #[test]
    fn a_squash_with_nothing_before_it_is_refused() {
        let dir = repo();
        let root = dir.path();
        let mut plan = plan_from(root, &hash_of(root, "two")).unwrap();
        plan.steps[0].verb = Verb::Fixup;
        assert!(run_job(root, &Job::Rebase(plan)).is_err());
    }

    #[test]
    fn reset_modes_differ_in_what_they_keep() {
        for (mode, file, staged) in [
            (Mode::Soft, true, true),
            (Mode::Mixed, true, false),
            (Mode::Hard, false, false),
        ] {
            let dir = repo();
            let root = dir.path();
            let hash = hash_of(root, "three");
            run_job(root, &Job::Reset { hash, mode }).unwrap();
            assert_eq!(root.join("four.txt").exists(), file, "{mode:?}");
            let cached = git_in(root, &["diff", "--cached", "--name-only"]);
            assert_eq!(cached.contains("four.txt"), staged, "{mode:?}");
        }
    }

    #[test]
    fn cherry_pick_and_revert_add_a_commit() {
        let dir = repo();
        let root = dir.path();
        let three = hash_of(root, "three");
        run_job(root, &Job::Revert(three.clone())).unwrap();
        assert!(subjects(root)[0].starts_with("Revert"));
        assert!(!root.join("three.txt").exists());
        git_in(
            root,
            &["checkout", "--quiet", "-b", "other", &hash_of(root, "one")],
        );
        run_job(root, &Job::CherryPick(three)).unwrap();
        assert_eq!(subjects(root)[0], "three");
    }

    #[test]
    fn a_conflicting_cherry_pick_stops_instead_of_failing() {
        let dir = repo();
        let root = dir.path();
        let two = hash_of(root, "two");
        fs::write(root.join("two.txt"), "changed").unwrap();
        git_in(root, &["commit", "--quiet", "-am", "edit two"]);
        let edit = hash_of(root, "edit two");
        git_in(root, &["checkout", "--quiet", "-b", "other", &two]);
        fs::write(root.join("two.txt"), "different").unwrap();
        git_in(root, &["commit", "--quiet", "-am", "other edit"]);
        run_job(root, &Job::CherryPick(edit)).unwrap();
        assert!(operation::operation(root).is_some());
    }

    #[test]
    fn a_branch_and_a_tag_start_at_the_commit() {
        let dir = repo();
        let root = dir.path();
        let two = hash_of(root, "two");
        run_job(
            root,
            &Job::Tag {
                hash: two.clone(),
                name: "v1".to_owned(),
            },
        )
        .unwrap();
        run_job(
            root,
            &Job::Branch {
                hash: two.clone(),
                name: "feature".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(git_in(root, &["rev-parse", "v1^{commit}"]), two);
        assert_eq!(git_in(root, &["rev-parse", "HEAD"]), two);
        assert_eq!(git_in(root, &["branch", "--show-current"]), "feature");
    }

    #[test]
    fn the_impact_counts_what_a_remote_already_has() {
        let dir = repo();
        let root = dir.path();
        git_in(
            root,
            &[
                "update-ref",
                "refs/remotes/origin/main",
                &hash_of(root, "three"),
            ],
        );
        let impact = impact_of_rewrite(root, &hash_of(root, "two"));
        assert_eq!(impact.commits, 3);
        assert_eq!(impact.pushed, 2);
        assert_eq!(impact.remote.as_deref(), Some("origin/main"));
        let reset = impact_of_reset(root, &hash_of(root, "two"));
        assert_eq!((reset.commits, reset.pushed), (2, 1));
        fs::write(root.join("one.txt"), "dirty").unwrap();
        assert_eq!(impact_of_reset(root, &hash_of(root, "two")).dirty, 1);
    }

    #[test]
    fn comment_lines_and_blank_edges_are_cleaned() {
        assert_eq!(
            clean_message("\n# a\nSubject\n\nBody\n\n"),
            "Subject\n\nBody\n"
        );
        assert_eq!(clean_message("# only"), "");
    }
}
