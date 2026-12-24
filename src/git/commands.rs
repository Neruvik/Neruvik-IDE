//! The Git commands behind staging, commits, history, and the texts and patches of files.

use super::{Change, Done, Path, Place, PullStrategy, PushOptions, git, history, remote, run};
use crate::encoding;

/// Push the current branch, setting `origin` as its upstream the first time. Returns what git
/// and the `pre-push` hook printed.
pub fn push(root: &Path, upstream: bool) -> Result<String, String> {
    remote::push_with(root, &PushOptions::simple(upstream))
}

/// Pull the upstream into the current branch the way `strategy` says.
pub fn pull(root: &Path, strategy: PullStrategy) -> Result<String, String> {
    remote::pull_with(root, strategy, None)
}

pub(super) fn has_head(root: &Path) -> bool {
    let mut command = git(root);
    command.args(["rev-parse", "--verify", "--quiet", "HEAD"]);
    run(command, &[]).is_ok()
}

fn paths(change: &Change) -> Vec<&Path> {
    std::iter::once(change.path.as_path())
        .chain(change.original.as_deref())
        .collect()
}

pub fn stage(root: &Path, change: &Change) -> Result<(), String> {
    let mut command = git(root);
    command.args(["add", "-A", "--"]).args(paths(change));
    run(command, &[]).map(drop)
}

/// Stage several changes with one git call.
pub fn stage_many(root: &Path, changes: &[Change]) -> Result<(), String> {
    if changes.is_empty() {
        return Ok(());
    }
    let mut command = git(root);
    command
        .args(["add", "-A", "--"])
        .args(changes.iter().flat_map(paths));
    run(command, &[]).map(drop)
}

/// Unstage several changes with one git call.
pub fn unstage_many(root: &Path, changes: &[Change]) -> Result<(), String> {
    if changes.is_empty() {
        return Ok(());
    }
    let mut command = git(root);
    if has_head(root) {
        command.args(["reset", "-q", "HEAD", "--"]);
    } else {
        command.args(["rm", "--cached", "-q", "-r", "--"]);
    }
    command.args(changes.iter().flat_map(paths));
    run(command, &[]).map(drop)
}

pub fn discard(root: &Path, change: &Change) -> Result<(), String> {
    if matches!(change.mark, 'U' | '!') {
        return Err(t!("git.error.discard_untracked").into_owned());
    }
    let mut command = git(root);
    command.args(["checkout", "-q", "--"]).arg(&change.path);
    run(command, &[]).map(drop)
}

/// Commit the staged changes; with `amend` they join the previous commit, which takes
/// `message` as its new message.
/// Returns what the commit hooks printed.
pub fn commit_with(root: &Path, message: &str, amend: bool) -> Result<String, String> {
    let mut command = git(root);
    command.args(["commit", "-q"]);
    if amend {
        command.arg("--amend");
    }
    command.args(["-m", message]);
    remote::run_command_logged(command)
}

/// Keep what a remote command printed, and drop it from the result.
pub(super) fn logged(result: Result<String, String>, log: &mut String) -> Result<(), String> {
    result.map(|text| *log = text)
}

/// Stage, commit and then pull and push as asked. The commit counts as done even when the pull
/// or push after it fails, so the message box empties and the error says what is left to do.
pub(super) fn run_commit(
    root: &Path,
    message: &str,
    amend: bool,
    stage: &[Change],
    pull_first: Option<PullStrategy>,
    published: Option<bool>,
    log: &mut String,
) -> (Result<(), String>, Option<Done>) {
    let committed = stage_many(root, stage).and_then(|()| commit_with(root, message, amend));
    match committed {
        Ok(text) => *log = text,
        Err(error) => return (Err(error), None),
    }
    let mut after = || -> Result<(), String> {
        if let Some(strategy) = pull_first {
            pull(root, strategy)?;
        }
        if let Some(upstream) = published {
            let text = push(root, upstream)?;
            if !log.is_empty() && !text.is_empty() {
                log.push('\n');
            }
            log.push_str(&text);
        }
        Ok(())
    };
    let outcome = after();
    let done = if published.is_some() && outcome.is_ok() {
        Done::CommitPush
    } else {
        Done::Commit
    };
    (outcome, Some(done))
}

/// The commit HEAD points at.
pub fn head(root: &Path) -> Result<String, String> {
    let mut command = git(root);
    command.args(["rev-parse", "--verify", "--quiet", "HEAD"]);
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).trim().to_owned())
}

/// How many commits HEAD has that `commit` does not.
pub fn commits_since(root: &Path, commit: &str) -> Result<usize, String> {
    let mut command = git(root);
    command.args(["rev-list", "--count", &format!("{commit}..HEAD")]);
    let output = run(command, &[])?;
    String::from_utf8_lossy(&output)
        .trim()
        .parse()
        .map_err(|error| format!("{error}"))
}

/// Changes not yet committed, staged or not, as a patch against HEAD.
pub fn head_patch(root: &Path) -> Result<String, String> {
    let mut command = git(root);
    command.args(["diff", "--no-color", "--no-ext-diff", "--no-textconv"]);
    if has_head(root) {
        command.arg("HEAD");
    }
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// What the next commit would record, as a patch.
pub fn staged_patch(root: &Path) -> Result<String, String> {
    let mut command = git(root);
    command.args([
        "diff",
        "--cached",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
    ]);
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// The commits a push would send: those on no remote branch yet, newest 200.
pub fn outgoing_patch(root: &Path) -> Result<String, String> {
    if !has_head(root) {
        return Ok(String::new());
    }
    let mut command = git(root);
    command.args([
        "log",
        "--patch",
        "--format=",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--max-count=200",
        "HEAD",
        "--not",
        "--remotes",
    ]);
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// Local and remote branch names, without the symbolic `origin/HEAD`.
pub fn branches(root: &Path) -> Result<Vec<String>, String> {
    let mut command = git(root);
    command.args([
        "for-each-ref",
        "--format=%(refname)",
        "refs/heads",
        "refs/remotes",
    ]);
    let output = run(command, &[])?;
    Ok(String::from_utf8_lossy(&output)
        .lines()
        .filter(|name| !name.ends_with("/HEAD"))
        .filter_map(|name| {
            name.strip_prefix("refs/heads/")
                .or_else(|| name.strip_prefix("refs/remotes/"))
        })
        .map(str::to_owned)
        .collect())
}

/// Commits that pass the filter: one branch or all of them, one author, a period and, for a
/// file's history, the commits that touched it with their line counts (`--numstat`).
pub fn log(root: &Path, limit: usize, filter: &history::Filter) -> Result<String, String> {
    if !has_head(root) {
        return Ok(String::new());
    }
    let mut command = git(root);
    command.arg("log");
    if filter.branch.is_none() && filter.file.is_none() {
        command.args(["--exclude=refs/stash", "--all"]);
    }
    command.args(["--no-color", "--decorate=short"]);
    command.arg(format!("--max-count={limit}"));
    if let Some(author) = &filter.author {
        command.args(["--fixed-strings", "--author"]).arg(author);
    }
    if let Some(since) = filter.since {
        command.arg(format!("--since=@{since}"));
    }
    if let Some(file) = &filter.file {
        command.args([
            "--numstat",
            "--format=%x1e%H%x1f%P%x1f%D%x1f%an%x1f%at%x1f%s",
        ]);
        if file.follow {
            command.arg("--follow");
        }
    } else {
        command.args([
            "--topo-order",
            "--format=%H%x1f%P%x1f%D%x1f%an%x1f%at%x1f%s%x1e",
        ]);
    }
    command.arg("--end-of-options");
    if let Some(branch) = &filter.branch {
        command.arg(branch);
    }
    command.arg("--");
    if let Some(file) = &filter.file {
        command.arg(&file.path);
    }
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// The author, message and times of a commit, without its patch.
pub fn commit_meta(root: &Path, hash: &str) -> Result<String, String> {
    let mut command = git(root);
    command
        .args([
            "show",
            "-s",
            "--no-color",
            "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%D%x1f%s%x1f%b",
            "--end-of-options",
        ])
        .arg(hash);
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// What one commit did to a file (and its name before a rename), as a patch.
pub fn file_patch(root: &Path, hash: &str, paths: &[&Path]) -> Result<String, String> {
    let mut command = git(root);
    command
        .args([
            "show",
            "--format=",
            "--patch",
            "-M",
            "--diff-merges=first-parent",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--end-of-options",
        ])
        .arg(hash)
        .arg("--")
        .args(paths);
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())
}

pub fn show(root: &Path, hash: &str) -> Result<(String, String), String> {
    let mut meta = git(root);
    meta.args([
        "show",
        "-s",
        "--no-color",
        "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%D%x1f%s%x1f%b",
        "--end-of-options",
    ])
    .arg(hash);
    let meta = run(meta, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())?;
    let mut patch = git(root);
    patch
        .args([
            "show",
            "--format=",
            "--patch",
            "-M",
            "--diff-merges=first-parent",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--end-of-options",
        ])
        .arg(hash);
    let patch = run(patch, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())?;
    Ok((meta, patch))
}

pub fn diff(root: &Path, change: &Change, place: Place) -> Result<String, String> {
    let mut command = git(root);
    command.args(["diff", "--no-color", "--no-ext-diff", "--no-textconv"]);
    if change.mark == 'U' {
        command
            .args(["--no-index", "--", "/dev/null"])
            .arg(&change.path);
        return run(command, &[1]).map(|out| String::from_utf8_lossy(&out).into_owned());
    }
    match place {
        Place::Work => {}
        Place::Staged => {
            command.args(["--cached", "-M"]);
        }
        Place::Head => {
            command.args(["-M", "HEAD"]);
        }
    }
    command.arg("--").args(paths(change));
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// `git blame --porcelain` of a file as it is on disk: the commit of each of its lines.
pub fn blame(root: &Path, path: &Path) -> Result<String, String> {
    let mut command = git(root);
    command.args(["blame", "--porcelain", "--"]).arg(path);
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// The text of a version of `file` with `\n` line endings. What is not text has replacement
/// characters in it.
pub(super) fn shown_text(blob: &[u8], file: &Path) -> String {
    encoding::decode_version(blob, file)
        .map_or_else(
            |_| String::from_utf8_lossy(blob).into_owned(),
            |(text, _)| text,
        )
        .replace("\r\n", "\n")
}

/// File contents in the index (`Place::Work`) or in HEAD (`Place::Head`), empty when the file is new there.
pub fn base_text(root: &Path, path: &Path, place: Place) -> Result<String, String> {
    let relative = path.to_string_lossy().replace('\\', "/");
    let spec = match place {
        Place::Head => format!("HEAD:./{relative}"),
        Place::Work | Place::Staged => format!(":./{relative}"),
    };
    let mut exists = git(root);
    exists.args(["cat-file", "-e", "--end-of-options", &spec]);
    if run(exists, &[]).is_err() {
        return Ok(String::new());
    }
    let mut command = git(root);
    command.args(["cat-file", "blob", "--end-of-options", &spec]);
    run(command, &[]).map(|out| shown_text(&out, &root.join(path)))
}

/// File contents in any version, empty when the file does not exist there.
pub fn version_text(root: &Path, path: &Path, spec: &str) -> Result<String, String> {
    let relative = path.to_string_lossy().replace('\\', "/");
    let spec = format!("{spec}:./{relative}");
    let mut exists = git(root);
    exists.args(["cat-file", "-e", "--end-of-options", &spec]);
    if run(exists, &[]).is_err() {
        return Ok(String::new());
    }
    let mut command = git(root);
    command.args(["cat-file", "blob", "--end-of-options", &spec]);
    run(command, &[]).map(|out| shown_text(&out, &root.join(path)))
}

/// Tag names.
pub fn tags(root: &Path) -> Vec<String> {
    let mut command = git(root);
    command.args(["for-each-ref", "--format=%(refname:short)", "refs/tags"]);
    run(command, &[]).map_or_default(|out| {
        String::from_utf8_lossy(&out)
            .lines()
            .map(str::to_owned)
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::{change, git_in, git_output, init_repo};
    use crate::git::{Diff, Failure, PathBuf, fs, io, stash, status};

    #[test]
    fn stage_all_and_discard_use_the_real_repository() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        init_repo(root, &[]);
        git_in(root, &["config", "user.email", "neruvik@example.com"]);
        git_in(root, &["config", "user.name", "Neruvik"]);
        fs::write(root.join("a.rs"), "one\n")?;
        git_in(root, &["add", "a.rs"]);
        git_in(root, &["commit", "-q", "-m", "init"]);
        fs::write(root.join("a.rs"), "two\n")?;
        fs::write(root.join("new.rs"), "x\n")?;
        let status = status(root).unwrap().unwrap();
        let untracked = status
            .work
            .iter()
            .find(|c| c.path == Path::new("new.rs"))
            .unwrap();
        assert!(discard(root, untracked).is_err());
        let modified = status
            .work
            .iter()
            .find(|c| c.path == Path::new("a.rs"))
            .unwrap();
        discard(root, modified).unwrap();
        assert_eq!(fs::read_to_string(root.join("a.rs"))?, "one\n");
        stage_many(root, &status.work).unwrap();
        let status = crate::git::status(root).unwrap().unwrap();
        assert!(status.work.is_empty(), "{:?}", status.work);
        assert_eq!(status.staged.len(), 1);
        assert!(root.join("new.rs").exists());
        Ok(())
    }

    #[test]
    fn push_sets_upstream_and_pull_fast_forwards() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let (origin, one, two) = (
            temp.path().join("origin.git"),
            temp.path().join("one"),
            temp.path().join("two"),
        );
        for dir in [&origin, &one] {
            fs::create_dir(dir)?;
        }
        git_in(&origin, &["init", "-q", "--bare", "-b", "main"]);
        init_repo(&one, &["-b", "main"]);
        git_in(&one, &["remote", "add", "origin", origin.to_str().unwrap()]);
        fs::write(one.join("a.txt"), "1\n")?;
        git_in(&one, &["add", "."]);
        git_in(&one, &["commit", "-q", "-m", "first"]);
        let before = status(&one).unwrap().unwrap();
        assert_eq!(before.upstream, None);
        push(&one, false).unwrap();
        let pushed = status(&one).unwrap().unwrap();
        assert_eq!(pushed.upstream.as_deref(), Some("origin/main"));
        assert_eq!((pushed.ahead, pushed.behind), (0, 0));

        git_in(
            temp.path(),
            &[
                "clone",
                "-q",
                "-c",
                "core.autocrlf=false",
                origin.to_str().unwrap(),
                "two",
            ],
        );
        fs::write(one.join("a.txt"), "2\n")?;
        git_in(&one, &["commit", "-q", "-am", "second"]);
        assert_eq!(status(&one).unwrap().unwrap().ahead, 1);
        push(&one, true).unwrap();
        pull(&two, PullStrategy::FastForwardOnly).unwrap();
        assert_eq!(fs::read_to_string(two.join("a.txt"))?, "2\n");

        fs::write(two.join("a.txt"), "3\n")?;
        git_in(&two, &["commit", "-q", "-am", "theirs"]);
        fs::write(one.join("a.txt"), "4\n")?;
        git_in(&one, &["commit", "-q", "-am", "mine"]);
        push(&two, true).unwrap();
        assert!(
            pull(&one, PullStrategy::FastForwardOnly).is_err(),
            "diverged branches must not merge"
        );
        assert!(push(&one, true).is_err());
        Ok(())
    }

    /// `origin` (bare) and two clones with one shared commit on `main`.
    fn two_clones(temp: &Path) -> io::Result<(PathBuf, PathBuf)> {
        let (origin, one, two) = (temp.join("origin.git"), temp.join("one"), temp.join("two"));
        fs::create_dir(&origin)?;
        git_in(&origin, &["init", "-q", "--bare", "-b", "main"]);
        fs::create_dir(&one)?;
        init_repo(&one, &["-b", "main"]);
        git_in(&one, &["remote", "add", "origin", origin.to_str().unwrap()]);
        fs::write(one.join("a.txt"), "1\n")?;
        git_in(&one, &["add", "."]);
        git_in(&one, &["commit", "-q", "-m", "first"]);
        push(&one, false).unwrap();
        git_in(
            temp,
            &[
                "clone",
                "-q",
                "-c",
                "core.autocrlf=false",
                origin.to_str().unwrap(),
                "two",
            ],
        );
        // A rebase makes commits, so both clones need an identity of their own.
        for clone in [&one, &two] {
            git_in(clone, &["config", "user.name", "Neruvik"]);
            git_in(clone, &["config", "user.email", "neruvik@example.invalid"]);
        }
        Ok((one, two))
    }

    /// A commit on each side that touches different files, so the histories diverge cleanly.
    fn diverge(one: &Path, two: &Path) -> io::Result<()> {
        fs::write(two.join("theirs.txt"), "t\n")?;
        git_in(two, &["add", "."]);
        git_in(two, &["commit", "-q", "-m", "theirs"]);
        push(two, true).unwrap();
        fs::write(one.join("mine.txt"), "m\n")?;
        git_in(one, &["add", "."]);
        git_in(one, &["commit", "-q", "-m", "mine"]);
        Ok(())
    }

    #[test]
    fn a_rejected_push_can_be_fixed_by_rebasing_or_merging() -> io::Result<()> {
        for strategy in [PullStrategy::Rebase, PullStrategy::Merge] {
            let temp = tempfile::tempdir()?;
            let (one, two) = two_clones(temp.path())?;
            diverge(&one, &two)?;
            let message = push(&one, true).unwrap_err();
            let Failure::Rejected { reason, .. } = remote::classify(&message) else {
                panic!("not a rejection: {message}");
            };
            assert_eq!(reason, remote::Rejection::Behind);
            let from = ("origin".to_owned(), "main".to_owned());
            remote::pull_with(&one, strategy, Some(&from)).unwrap();
            push(&one, true).unwrap();
            let status = status(&one).unwrap().unwrap();
            assert_eq!((status.ahead, status.behind), (0, 0), "{strategy:?}");
            let merges = head_is_merge(&one);
            assert_eq!(merges, strategy == PullStrategy::Merge, "{strategy:?}");
        }
        Ok(())
    }

    fn head_is_merge(root: &Path) -> bool {
        let mut command = git(root);
        command.args(["rev-list", "--merges", "-n1", "HEAD"]);
        !run(command, &[]).unwrap().is_empty()
    }

    #[test]
    fn fast_forward_only_refuses_diverged_branches_and_lease_protects_the_remote() -> io::Result<()>
    {
        let temp = tempfile::tempdir()?;
        let (one, two) = two_clones(temp.path())?;
        diverge(&one, &two)?;
        // The remote branch moved and was never fetched: the lease is taken on the old
        // remote-tracking state, so the push is refused instead of overwriting their commit.
        let lease = PushOptions {
            target: Some(("origin".into(), "main".into())),
            set_upstream: false,
            tags: false,
            force_with_lease: true,
        };
        let message = remote::push_with(&one, &lease).unwrap_err();
        assert!(
            matches!(
                remote::classify(&message),
                Failure::Rejected {
                    reason: remote::Rejection::Stale,
                    ..
                }
            ),
            "{message}"
        );
        // Pulling fetches, so the diverged branch is now refused by the strategy itself.
        assert!(pull(&one, PullStrategy::FastForwardOnly).is_err());
        // After a rebase the lease lets the branch through.
        pull(&one, PullStrategy::Rebase).unwrap();
        remote::push_with(&one, &lease).unwrap();
        assert_eq!(status(&one).unwrap().unwrap().ahead, 0);
        Ok(())
    }

    #[test]
    fn a_push_lists_its_commits_sends_tags_and_reports_the_hook() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let (one, _two) = two_clones(temp.path())?;
        fs::write(one.join("b.txt"), "b\n")?;
        git_in(&one, &["add", "."]);
        git_in(&one, &["commit", "-q", "-m", "second"]);
        git_in(&one, &["tag", "v1"]);
        let list = remote::outgoing(&one, "origin", "main").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].subject, "second");
        // A branch the remote lacks would receive every commit no branch of the remote has.
        assert_eq!(remote::outgoing(&one, "origin", "topic").unwrap().len(), 1);
        assert_eq!(remote::installed_hooks(&one, &["pre-push"]).len(), 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let hook = one.join(".git/hooks/pre-push");
            fs::create_dir_all(one.join(".git/hooks"))?;
            fs::write(&hook, "#!/bin/sh\necho checked by the hook >&2\n")?;
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
            assert_eq!(remote::installed_hooks(&one, &["pre-push"]), ["pre-push"]);
        }
        let options = PushOptions {
            target: Some(("origin".into(), "main".into())),
            set_upstream: true,
            tags: true,
            force_with_lease: false,
        };
        let log = remote::push_with(&one, &options).unwrap();
        let _ = &log;
        #[cfg(unix)]
        assert!(log.contains("checked by the hook"), "{log}");
        assert_eq!(remote::outgoing(&one, "origin", "main").unwrap().len(), 0);
        let mut tags = git(&one);
        tags.args(["ls-remote", "--tags", "origin"]);
        assert!(String::from_utf8_lossy(&run(tags, &[]).unwrap()).contains("refs/tags/v1"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let hook = one.join(".git/hooks/pre-push");
            fs::write(&hook, "#!/bin/sh\necho nope >&2\nexit 1\n")?;
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
            fs::write(one.join("c.txt"), "c\n")?;
            git_in(&one, &["add", "."]);
            git_in(&one, &["commit", "-q", "-m", "third"]);
            let error = remote::push_with(&one, &options).unwrap_err();
            assert!(error.contains("nope"), "{error}");
            assert!(matches!(remote::classify(&error), Failure::Other(_)));
        }
        Ok(())
    }

    #[test]
    fn amend_rewrites_the_previous_commit_and_batches_stage_and_unstage() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        init_repo(root, &[]);
        git_in(root, &["config", "user.name", "Neruvik"]);
        git_in(root, &["config", "user.email", "neruvik@example.invalid"]);
        fs::write(root.join("a.txt"), "one\n")?;
        fs::write(root.join("b.txt"), "two\n")?;
        let all = status(root).unwrap().unwrap().work;
        stage_many(root, &all).unwrap();
        assert_eq!(status(root).unwrap().unwrap().staged.len(), 2);
        unstage_many(root, &all[..1]).unwrap();
        assert_eq!(status(root).unwrap().unwrap().staged.len(), 1);
        commit_with(root, "First", false).unwrap();
        fs::write(root.join("b.txt"), "three\n")?;
        let work = status(root).unwrap().unwrap().work;
        stage_many(root, &work).unwrap();
        commit_with(root, "Reworded", true).unwrap();
        assert_eq!(
            git_output(root, &["rev-list", "--count", "HEAD"]).trim(),
            "1"
        );
        assert_eq!(stash::head_message(root).unwrap(), "Reworded");
        assert_eq!(
            git_output(root, &["show", "HEAD:b.txt"]).trim(),
            "three",
            "the amended commit holds the staged change"
        );
        Ok(())
    }

    #[test]
    fn stage_unstage_commit_and_diff_use_the_real_repository() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        assert!(status(root).is_err());
        init_repo(root, &[]);
        fs::write(root.join("a.txt"), "one\n")?;
        let first = status(root).unwrap().unwrap();
        assert_eq!(first.work, vec![change("a.txt", 'U')]);
        assert_eq!(first.tree_mark(Path::new("a.txt")), Some('U'));
        assert!(
            diff(root, &first.work[0], Place::Work)
                .unwrap()
                .contains("+one")
        );

        stage(root, &first.work[0]).unwrap();
        let staged = status(root).unwrap().unwrap();
        assert_eq!(staged.staged, vec![change("a.txt", 'A')]);
        assert_eq!(staged.tree_mark(Path::new("a.txt")), Some('A'));
        unstage_many(root, &staged.staged).unwrap();
        let unstaged = status(root).unwrap().unwrap();
        assert_eq!(unstaged.work, first.work);
        assert_eq!(unstaged.tree_mark(Path::new("a.txt")), Some('U'));

        stage(root, &first.work[0]).unwrap();
        git_in(root, &["commit", "-q", "-m", "init"]);
        let clean = status(root).unwrap().unwrap();
        assert_eq!(clean.tree_mark(Path::new("a.txt")), Some('✓'));
        assert_eq!(clean.mark(Path::new("a.txt")), None);
        assert_eq!(clean.count(), 0);
        assert_eq!(clean.tree_mark(Path::new("unknown.txt")), None);
        fs::write(root.join("a.txt"), "two\n")?;
        let modified = status(root).unwrap().unwrap();
        assert_eq!(modified.work, vec![change("a.txt", 'M')]);
        assert_eq!(modified.tree_mark(Path::new("a.txt")), Some('M'));
        let text = diff(root, &modified.work[0], Place::Head).unwrap();
        let shown = Diff::new("a.txt".into(), "", &text);
        let commits = history::parse(&log(root, 10, &history::Filter::default()).unwrap());
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].subject, "init");
        let (meta, patch) = show(root, &commits[0].hash).unwrap();
        let shown_commit = crate::commit::Commit::parse(&meta, &patch).unwrap();
        assert_eq!(shown_commit.subject, "init");
        assert_eq!(shown_commit.files.len(), 1);
        assert_eq!(shown_commit.files[0].status, 'A');
        assert_eq!(
            (shown_commit.files[0].added, shown_commit.files[0].removed),
            (1, 0)
        );
        assert_eq!((shown.added, shown.removed), (1, 1));
        assert_eq!(shown.files[0].hunks.len(), 1);

        stage(root, &modified.work[0]).unwrap();
        unstage_many(root, &modified.work).unwrap();
        assert_eq!(status(root).unwrap().unwrap().staged, vec![]);
        assert!(commit_with(root, "empty", false).is_err());
        Ok(())
    }
}
