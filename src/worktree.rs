//! Git worktrees for tasks that run side by side: each task gets its own checkout under
//! `.neruvik/worktrees` on a branch of its own, so agents never touch each other's files or
//! the person's working tree. The work comes back by a fast-forward merge or a pull request.

use crate::{
    git::{git, remote, run},
    gitlab::Forge,
    review,
};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    io::Write as _,
    path::{Path, PathBuf},
};

/// Where the checkouts live, inside the project.
pub const DIR: &str = ".neruvik/worktrees";
/// Branches of the tasks: `neruvik/<slug>`.
const BRANCH_PREFIX: &str = "neruvik/";

static MERGING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A task's checkout: its branch, the branch it goes back to, and where it started.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Place {
    pub slug: String,
    pub branch: String,
    /// The branch the project had checked out when the task started; the work is merged
    /// or proposed into it.
    pub target: String,
}

impl Place {
    /// Whether the fields have the shape `create` gives them. A board file from the project
    /// is not trusted: a slug leaves the worktree folder, a target that looks like an option
    /// reaches git as one.
    pub fn is_valid(&self) -> bool {
        !self.slug.is_empty()
            && self
                .slug
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && self.branch == format!("{BRANCH_PREFIX}{}", self.slug)
            && !self.target.is_empty()
            && !self.target.starts_with('-')
    }

    /// The top of the checkout (the repository's root in it).
    pub fn top(&self, root: &Path) -> PathBuf {
        root.join(DIR).join(&self.slug)
    }
}

/// A short ASCII name for a branch and a folder; Polish letters lose their marks.
pub fn slug(title: &str, taken: impl Fn(&str) -> bool) -> String {
    let plain: String = title
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'ą' => 'a',
            'ć' => 'c',
            'ę' => 'e',
            'ł' => 'l',
            'ń' => 'n',
            'ó' => 'o',
            'ś' => 's',
            'ź' | 'ż' => 'z',
            c if c.is_ascii_alphanumeric() => c,
            _ => '-',
        })
        .collect();
    let mut base = String::new();
    for word in plain.split('-').filter(|word| !word.is_empty()) {
        if !base.is_empty() && base.len() + word.len() >= 40 {
            break;
        }
        if !base.is_empty() {
            base.push('-');
        }
        base.push_str(&word[..word.len().min(40)]);
    }
    if base.is_empty() {
        base.push_str("zadanie");
    }
    let mut candidate = base.clone();
    let mut number = 2;
    while taken(&candidate) {
        candidate = format!("{base}-{number}");
        number += 1;
    }
    candidate
}

fn text(output: &[u8]) -> String {
    String::from_utf8_lossy(output).trim().to_owned()
}

fn git_in(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = git(dir);
    command.args(args);
    run(command, &[])
        .map(|output| text(&output))
        .map_err(|error| without_hints(&error))
}

/// Git's message without its `hint:` lines.
fn without_hints(message: &str) -> String {
    message
        .lines()
        .filter(|line| !line.starts_with("hint:"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether a branch or a checkout of that name already exists.
pub fn taken(root: &Path, slug: &str) -> bool {
    root.join(DIR).join(slug).exists()
        || git_in(
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{BRANCH_PREFIX}{slug}"),
            ],
        )
        .is_ok()
}

/// The project's path inside the repository, such as `app/`, empty at the top.
pub fn prefix(root: &Path) -> Result<String, String> {
    git_in(root, &["rev-parse", "--show-prefix"])
}

/// Make a checkout for a task on a new branch from the project's current commit.
///
/// # Errors
///
/// Fails outside a git repository, on a detached HEAD, in a repository without commits,
/// or when git cannot add the worktree.
pub fn create(root: &Path, slug: &str) -> Result<Place, String> {
    let target = git_in(root, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .map_err(|_| t!("worktree.error.needs_branch").into_owned())?;
    let base = git_in(root, &["rev-parse", "--verify", "--quiet", "HEAD"])
        .map_err(|_| t!("worktree.error.no_commit").into_owned())?;
    exclude(root)?;
    let place = Place {
        slug: slug.to_owned(),
        branch: format!("{BRANCH_PREFIX}{slug}"),
        target,
    };
    fs::create_dir_all(root.join(DIR)).map_err(|error| error.to_string())?;
    let mut command = git(root);
    command
        .args(["worktree", "add", "--quiet", "-b", &place.branch])
        .arg(place.top(root))
        .arg(&base);
    run(command, &[])?;
    Ok(place)
}

/// Keep the checkouts out of `git status` of the project, without touching its
/// `.gitignore`: the rule goes to the repository's own `info/exclude`.
fn exclude(root: &Path) -> Result<(), String> {
    let probe = format!("{DIR}/probe");
    let mut check = git(root);
    check.args(["check-ignore", "-q", "--no-index", &probe]);
    if run(check, &[]).is_ok() {
        return Ok(());
    }
    let prefix = prefix(root)?;
    let file = PathBuf::from(git_in(root, &["rev-parse", "--git-path", "info/exclude"])?);
    let file = if file.is_absolute() {
        file
    } else {
        root.join(file)
    };
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let mut exclude = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)
        .map_err(|error| error.to_string())?;
    writeln!(exclude, "\n# Neruvik: background tasks\n/{prefix}{DIR}/")
        .map_err(|error: io::Error| error.to_string())
}

/// Record everything the agent changed as one commit on the task's branch, on top of
/// where the branch forked from `target`. Returns false when nothing differs.
///
/// # Errors
///
/// Fails when git cannot stage or commit.
pub fn commit(top: &Path, target: &str, message: &str) -> Result<bool, String> {
    let fork = git_in(top, &["merge-base", "HEAD", target])?;
    git_in(top, &["reset", "--soft", "--quiet", &fork])?;
    git_in(top, &["add", "-A", "--", "."])?;
    let mut staged = git(top);
    staged.args(["diff", "--cached", "--quiet"]);
    if run(staged, &[]).is_ok() {
        return Ok(false);
    }
    git_in(top, &["commit", "--quiet", "--no-verify", "-m", message])?;
    Ok(true)
}

/// The commit that a checkout is on, as short as git writes it.
pub fn head(top: &Path) -> Result<String, String> {
    git_in(top, &["rev-parse", "--short", "HEAD"])
}

/// The task's changes as a patch: what its branch adds to `target`.
pub fn patch(root: &Path, place: &Place) -> Result<String, String> {
    let mut command = git(root);
    command.args([
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--end-of-options",
        &format!("{}...{}", place.target, place.branch),
        "--",
    ]);
    run(command, &[]).map(|output| String::from_utf8_lossy(&output).into_owned())
}

/// Put the task's commit on top of `target` and fast-forward `target` to it. Never makes
/// a merge commit; a conflict leaves both branches as they were.
///
/// # Errors
///
/// Fails on a conflict with `target`, or when the project's own changes stand in the way
/// of the fast-forward.
pub fn merge(root: &Path, place: &Place) -> Result<Merge, String> {
    // Two tasks merged at once would both rebase onto the old target and the second
    // fast-forward would fail: merges go one at a time. The lock guards no data, so a
    // panic in another merge leaves nothing inconsistent behind it.
    let _merging = MERGING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let top = place.top(root);
    if let Err(error) = git_in(&top, &["rebase", "--quiet", &place.target]) {
        return stopped_rebase(&top, &place.target, &error);
    }
    fast_forward(root, place)?;
    Ok(Merge::Done)
}

/// How a merge ended: done, or stopped on files both sides changed.
#[derive(Clone, Debug, PartialEq)]
pub enum Merge {
    Done,
    /// The rebase waits in the checkout for these files, relative to it, to be resolved.
    Conflicts(Vec<String>),
}

/// A rebase that stopped: on conflicts it stays for the person; otherwise it is undone.
fn stopped_rebase(top: &Path, target: &str, error: &str) -> Result<Merge, String> {
    let files = conflicted(top);
    if !files.is_empty() {
        return Ok(Merge::Conflicts(files));
    }
    let _ = git_in(top, &["rebase", "--abort"]);
    Err(t!(
        "worktree.error.move_changes",
        target = target,
        error = error
    )
    .into_owned())
}

/// The files with unresolved conflicts in a checkout.
pub fn conflicted(top: &Path) -> Vec<String> {
    git_in(top, &["diff", "--name-only", "--diff-filter=U"]).map_or_else(
        |_| Vec::new(),
        |names| names.lines().map(str::to_owned).collect(),
    )
}

/// After the person resolved the conflicts: the rebase goes on, and the target moves.
///
/// # Errors
///
/// Fails when files are still unresolved, or git cannot go on.
pub fn continue_merge(root: &Path, place: &Place) -> Result<Merge, String> {
    let top = place.top(root);
    // A file resolved in the editor is still marked as conflicted: without markers it
    // is taken as resolved.
    for file in conflicted(&top) {
        let resolved = fs::read_to_string(top.join(&file))
            .is_ok_and(|text| crate::conflicts::parse(&text).is_none());
        if resolved {
            git_in(&top, &["add", "--", &file])?;
        }
    }
    let left = conflicted(&top);
    if !left.is_empty() {
        return Ok(Merge::Conflicts(left));
    }
    let mut command = git(&top);
    command
        .args(["rebase", "--continue"])
        .env("GIT_EDITOR", "true");
    if let Err(error) = run(command, &[]).map_err(|error| without_hints(&error)) {
        // The next commit of the task may clash too.
        return stopped_rebase_keep(&top, &error);
    }
    // Another task may have merged meanwhile: rebase again, which is quick when not.
    merge(root, place)
}

/// Like `stopped_rebase`, but a rebase that stopped for another reason stays as well,
/// since the person has already resolved part of it.
fn stopped_rebase_keep(top: &Path, error: &str) -> Result<Merge, String> {
    let files = conflicted(top);
    if files.is_empty() {
        Err(error.to_owned())
    } else {
        Ok(Merge::Conflicts(files))
    }
}

/// Give up the merge: the task's branch is as it was before it.
///
/// # Errors
///
/// Fails when git cannot abort the rebase.
pub fn abort_merge(root: &Path, place: &Place) -> Result<(), String> {
    git_in(&place.top(root), &["rebase", "--abort"]).map(|_| ())
}

fn fast_forward(root: &Path, place: &Place) -> Result<(), String> {
    let current = git_in(root, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok();
    if current.as_deref() == Some(place.target.as_str()) {
        git_in(root, &["merge", "--ff-only", "--quiet", &place.branch]).map_err(|error| {
            t!(
                "worktree.error.fast_forward",
                target = place.target,
                error = error
            )
            .into_owned()
        })?;
    } else {
        // The target is not checked out here: move the branch itself, fast-forward only.
        git_in(
            root,
            &[
                "fetch",
                "--quiet",
                ".",
                &format!("{}:{}", place.branch, place.target),
            ],
        )?;
    }
    Ok(())
}

/// Push the task's branch and open a pull request (GitHub) or merge request (GitLab)
/// into `target`; returns its address.
///
/// # Errors
///
/// Fails when the push is refused or `gh` / `glab` cannot create the request.
pub fn propose(root: &Path, place: &Place, title: &str) -> Result<String, String> {
    let top = place.top(root);
    remote(&top, &["push", "--quiet", "-u", "origin", &place.branch])?;
    let output = match review::remote_forge(&top) {
        Forge::GitHub => review::gh(
            &top,
            &[
                "pr".into(),
                "create".into(),
                "--base".into(),
                place.target.clone(),
                "--head".into(),
                place.branch.clone(),
                "--title".into(),
                title.to_owned(),
                "--fill".into(),
            ],
        )?,
        Forge::GitLab => review::glab(
            &top,
            &[
                "mr".into(),
                "create".into(),
                "--source-branch".into(),
                place.branch.clone(),
                "--target-branch".into(),
                place.target.clone(),
                "--title".into(),
                title.to_owned(),
                "--fill".into(),
                "--yes".into(),
            ],
        )?,
    };
    Ok(output
        .lines()
        .rev()
        .find(|line| line.contains("://"))
        .map_or_else(
            || t!("worktree.proposal.created").into_owned(),
            |line| line.trim().to_owned(),
        ))
}

/// Reconnect the task checkouts after the project's data folder was renamed from `.kern`:
/// git still records their old paths, and `info/exclude` names the old folder.
///
/// # Errors
///
/// Fails when git cannot repair the worktrees or the exclude rule cannot be written.
pub fn reattach_moved(root: &Path) -> Result<(), String> {
    let Ok(entries) = fs::read_dir(root.join(DIR)) else {
        return Ok(());
    };
    let checkouts: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.join(".git").is_file())
        .collect();
    if checkouts.is_empty() {
        return Ok(());
    }
    exclude(root)?;
    let mut command = git(root);
    command.args(["worktree", "repair"]).args(&checkouts);
    run(command, &[]).map(drop)
}

/// Take the checkout away, with whatever is in it; the branch goes too unless `keep`.
///
/// # Errors
///
/// Fails when git cannot remove the worktree or the branch.
pub fn remove(root: &Path, place: &Place, keep_branch: bool) -> Result<(), String> {
    let top = place.top(root);
    if top.exists() {
        let mut command = git(root);
        command.args(["worktree", "remove", "--force"]).arg(&top);
        run(command, &[])?;
    }
    let _ = git_in(root, &["worktree", "prune"]);
    if !keep_branch {
        git_in(root, &["branch", "-D", "--quiet", &place.branch])?;
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A repository with one commit on `main`, for tests that need real git.
    pub fn repository() -> io::Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let git = |args: &[&str]| -> io::Result<()> {
            let status = std::process::Command::new("git")
                .args(["-c", "user.name=K", "-c", "user.email=k@example.invalid"])
                .args(args)
                .current_dir(root)
                .output()?
                .status;
            if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("git {args:?}: {status}")))
            }
        };
        git(&["init", "-q", "-b", "main"])?;
        git(&["config", "user.name", "K"])?;
        git(&["config", "user.email", "k@example.invalid"])?;
        // Line endings stay as written even where Git for Windows sets autocrlf.
        git(&["config", "core.autocrlf", "false"])?;
        fs::write(root.join("README.md"), "start\n")?;
        git(&["add", "."])?;
        git(&["commit", "-q", "-m", "init"])?;
        Ok(dir)
    }

    #[test]
    fn places_from_the_board_file_are_checked() {
        let place = |slug: &str, branch: &str, target: &str| Place {
            slug: slug.into(),
            branch: branch.into(),
            target: target.into(),
        };
        assert!(place("rabat-2", "neruvik/rabat-2", "main").is_valid());
        assert!(!place("", "neruvik/", "main").is_valid());
        assert!(!place("../x", "neruvik/../x", "main").is_valid());
        assert!(!place("a", "other/a", "main").is_valid());
        assert!(!place("a", "neruvik/a", "--upload-pack=x").is_valid());
        assert!(!place("a", "neruvik/a", "").is_valid());
    }

    #[test]
    fn slugs_are_short_ascii_and_unique() {
        assert_eq!(
            slug("Uwzględnij rabat w sumie!", |_| false),
            "uwzglednij-rabat-w-sumie"
        );
        assert_eq!(slug("  ", |_| false), "zadanie");
        assert_eq!(slug("Rabat", |name| name == "rabat"), "rabat-2");
        let long = slug(&"bardzo długi tytuł zadania ".repeat(5), |_| false);
        assert!(long.len() < 45, "{long}");
    }

    #[test]
    fn a_task_works_apart_and_merges_with_one_commit() -> Result<(), String> {
        let dir = repository().map_err(|error| error.to_string())?;
        let root = dir.path();
        let place = create(root, "rabat")?;
        assert_eq!(place.target, "main");
        let top = place.top(root);
        fs::write(top.join("rabat.txt"), "10%\n").map_err(|error| error.to_string())?;
        // The project's own tree does not see the task's file, nor its checkout.
        assert!(!root.join("rabat.txt").exists());
        assert_eq!(git_in(root, &["status", "--porcelain"])?, "");
        assert!(commit(&top, "main", "Rabat")?);
        // Asked again, the work stays one commit.
        fs::write(top.join("rabat.txt"), "15%\n").map_err(|error| error.to_string())?;
        assert!(commit(&top, "main", "Rabat")?);
        assert!(patch(root, &place)?.contains("+15%"));
        merge(root, &place)?;
        assert_eq!(
            fs::read_to_string(root.join("rabat.txt")).map_err(|e| e.to_string())?,
            "15%\n"
        );
        assert_eq!(git_in(root, &["rev-list", "--count", "HEAD"])?, "2");
        remove(root, &place, false)?;
        assert!(!top.exists());
        assert!(!taken(root, "rabat"));
        Ok(())
    }

    #[test]
    fn checkouts_reattach_after_the_data_folder_moves() -> Result<(), String> {
        let dir = repository().map_err(|error| error.to_string())?;
        let root = dir.path();
        let place = create(root, "rabat")?;
        let data = root.join(neruvik::DATA_DIR);
        let legacy = root.join(".kern");
        // A checkout made before the rename: git knows it under .kern.
        fs::rename(&data, &legacy).map_err(|e| e.to_string())?;
        let mut repair = git(root);
        repair
            .args(["worktree", "repair"])
            .arg(legacy.join("worktrees/rabat"));
        run(repair, &[])?;
        fs::rename(&legacy, &data).map_err(|e| e.to_string())?;
        let list = git_in(root, &["worktree", "list", "--porcelain"])?;
        assert!(list.contains(".kern/worktrees/rabat"), "{list}");

        reattach_moved(root)?;
        assert_eq!(git_in(&place.top(root), &["status", "--porcelain"])?, "");
        let list = git_in(root, &["worktree", "list", "--porcelain"])?;
        assert!(list.contains(".neruvik/worktrees/rabat"), "{list}");
        Ok(())
    }

    #[test]
    fn tasks_merged_one_after_another_both_land() -> Result<(), String> {
        let dir = repository().map_err(|error| error.to_string())?;
        let root = dir.path();
        let first = create(root, "a")?;
        let second = create(root, "b")?;
        fs::write(first.top(root).join("a.txt"), "a\n").map_err(|e| e.to_string())?;
        fs::write(second.top(root).join("b.txt"), "b\n").map_err(|e| e.to_string())?;
        assert!(commit(&first.top(root), "main", "A")?);
        assert!(commit(&second.top(root), "main", "B")?);
        merge(root, &first)?;
        // The second started before the first landed: it is put on top of it.
        merge(root, &second)?;
        assert!(root.join("a.txt").exists() && root.join("b.txt").exists());
        assert_eq!(git_in(root, &["rev-list", "--count", "HEAD"])?, "3");
        Ok(())
    }

    #[test]
    fn merges_started_together_land_one_after_another() -> Result<(), String> {
        let dir = repository().map_err(|error| error.to_string())?;
        let root = dir.path().to_path_buf();
        let mut places = Vec::new();
        for name in ["a", "b", "c"] {
            let place = create(&root, name)?;
            fs::write(place.top(&root).join(format!("{name}.txt")), name)
                .map_err(|e| e.to_string())?;
            commit(&place.top(&root), "main", name)?;
            places.push(place);
        }
        let merges: Vec<_> = places
            .into_iter()
            .map(|place| {
                let root = root.clone();
                std::thread::spawn(move || merge(&root, &place))
            })
            .collect();
        for merge in merges {
            merge.join().map_err(|_| "merge panicked".to_owned())??;
        }
        assert_eq!(git_in(&root, &["rev-list", "--count", "HEAD"])?, "4");
        Ok(())
    }

    #[test]
    fn a_conflict_waits_for_the_person_and_then_lands() -> Result<(), String> {
        let dir = repository().map_err(|error| error.to_string())?;
        let root = dir.path();
        let first = create(root, "a")?;
        let second = create(root, "b")?;
        fs::write(first.top(root).join("README.md"), "a\n").map_err(|e| e.to_string())?;
        fs::write(second.top(root).join("README.md"), "b\n").map_err(|e| e.to_string())?;
        commit(&first.top(root), "main", "A")?;
        commit(&second.top(root), "main", "B")?;
        merge(root, &first)?;
        assert_eq!(
            merge(root, &second)?,
            Merge::Conflicts(vec!["README.md".into()])
        );
        // The target is untouched while the person resolves.
        let readme = || fs::read_to_string(root.join("README.md")).map_err(|e| e.to_string());
        assert_eq!(readme()?, "a\n");
        // Still unresolved: continuing says so.
        assert_eq!(
            continue_merge(root, &second)?,
            Merge::Conflicts(vec!["README.md".into()])
        );
        // Resolved in the editor, without staging: no markers is enough.
        fs::write(second.top(root).join("README.md"), "a\nb\n").map_err(|e| e.to_string())?;
        assert_eq!(continue_merge(root, &second)?, Merge::Done);
        assert_eq!(readme()?, "a\nb\n");
        assert_eq!(git_in(root, &["rev-list", "--count", "HEAD"])?, "3");
        Ok(())
    }

    #[test]
    fn an_aborted_merge_leaves_the_branch_as_it_was() -> Result<(), String> {
        let dir = repository().map_err(|error| error.to_string())?;
        let root = dir.path();
        let first = create(root, "a")?;
        let second = create(root, "b")?;
        fs::write(first.top(root).join("README.md"), "a\n").map_err(|e| e.to_string())?;
        fs::write(second.top(root).join("README.md"), "b\n").map_err(|e| e.to_string())?;
        commit(&first.top(root), "main", "A")?;
        commit(&second.top(root), "main", "B")?;
        merge(root, &first)?;
        assert!(matches!(merge(root, &second)?, Merge::Conflicts(_)));
        abort_merge(root, &second)?;
        assert_eq!(git_in(&second.top(root), &["status", "--porcelain"])?, "");
        assert_eq!(
            fs::read_to_string(second.top(root).join("README.md")).map_err(|e| e.to_string())?,
            "b\n"
        );
        Ok(())
    }

    #[test]
    fn nothing_changed_makes_no_commit() -> Result<(), String> {
        let dir = repository().map_err(|error| error.to_string())?;
        let root = dir.path();
        let place = create(root, "nic")?;
        assert!(!commit(&place.top(root), "main", "Nic")?);
        Ok(())
    }
}
