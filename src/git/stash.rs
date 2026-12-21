//! Stashes and comparisons with a base revision: the git commands behind the Stash and
//! Compare tabs of the Git panel.

use super::{Change, Path, PathBuf, git, run, workspace};
use std::collections::HashMap;
use std::process::Stdio;

/// The files of a stash or comparison, with the lines each added and removed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub files: Vec<Change>,
    pub stats: HashMap<PathBuf, (usize, usize)>,
}

impl Listing {
    /// Lines added and removed over all files.
    pub fn totals(&self) -> (usize, usize) {
        self.stats
            .values()
            .fold((0, 0), |(added, removed), (a, r)| (added + a, removed + r))
    }
}

/// Parse `--numstat -z`: `added<TAB>removed<TAB>path`, and for a rename an empty path followed
/// by the old and the new path. Binary files count as no lines.
pub fn parse_numstat(output: &[u8]) -> HashMap<PathBuf, (usize, usize)> {
    let mut parts = output.split(|byte| *byte == 0).map(|part| {
        String::from_utf8_lossy(part)
            .trim_start_matches('\n')
            .to_owned()
    });
    let mut stats = HashMap::new();
    while let Some(part) = parts.next() {
        let mut fields = part.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let path = if path.is_empty() {
            let (_old, Some(new)) = (parts.next(), parts.next()) else {
                break;
            };
            new
        } else {
            path.to_owned()
        };
        stats.insert(
            PathBuf::from(path),
            (added.parse().unwrap_or(0), removed.parse().unwrap_or(0)),
        );
    }
    stats
}

fn numstat(root: &Path, args: &[&str]) -> HashMap<PathBuf, (usize, usize)> {
    let mut command = git(root);
    command.args(["--no-pager"]).args(args);
    run(command, &[]).map_or_else(|_| HashMap::new(), |out| parse_numstat(&out))
}

/// A stash's files and their line counts.
pub fn stash_listing(root: &Path, index: usize) -> Result<Listing, String> {
    let name = format!("stash@{{{index}}}");
    let files = files(root, index)?;
    let mut stats = numstat(
        root,
        &["diff", "--numstat", "-z", "-M", &format!("{name}^1"), &name],
    );
    for (path, lines) in numstat(
        root,
        &["show", "--numstat", "-z", "--format=", &format!("{name}^3")],
    ) {
        stats.entry(path).or_insert(lines);
    }
    Ok(Listing { files, stats })
}

/// One side of a comparison: the working directory or something git can resolve.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Rev {
    #[default]
    Work,
    Ref(String),
}

impl Rev {
    pub fn head() -> Self {
        Self::Ref("HEAD".to_owned())
    }
}

/// What the picker shows about a revision: its short hash, subject and time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevInfo {
    pub short: String,
    pub subject: String,
    /// Seconds since the epoch.
    pub time: i64,
}

/// The short hash, subject and time of the commit `spec` names, when there is one.
pub fn rev_info(root: &Path, spec: &str) -> Option<RevInfo> {
    let mut command = git(root);
    command
        .args(["log", "-1", "--format=%h%x1f%s%x1f%ct"])
        .arg(spec)
        .arg("--");
    let output = run(command, &[]).ok()?;
    let text = String::from_utf8_lossy(&output);
    let mut fields = text.trim_end().split('\x1f');
    Some(RevInfo {
        short: fields.next().filter(|short| !short.is_empty())?.to_owned(),
        subject: fields.next()?.to_owned(),
        time: fields.next()?.parse().ok()?,
    })
}

/// The arguments that make `git diff` go from `from` to `to`, or `None` when both are the
/// working directory.
fn diff_args(from: &Rev, to: &Rev) -> Option<Vec<String>> {
    match (from, to) {
        (Rev::Ref(a), Rev::Work) => Some(vec![a.clone()]),
        (Rev::Work, Rev::Ref(b)) => Some(vec!["-R".to_owned(), b.clone()]),
        (Rev::Ref(a), Rev::Ref(b)) => Some(vec![a.clone(), b.clone()]),
        (Rev::Work, Rev::Work) => None,
    }
}

/// The files that differ between two sides, with their line counts.
pub fn compare_listing(
    root: &Path,
    from: &Rev,
    to: &Rev,
    untracked: bool,
) -> Result<Listing, String> {
    let files = compare(root, from, to, untracked)?;
    let mut stats = diff_args(from, to).map_or_else(HashMap::new, |args| {
        let mut command = vec!["diff", "--numstat", "-z", "-M"];
        command.extend(args.iter().map(String::as_str));
        command.extend(["--", "."]);
        numstat(root, &command)
    });
    let untracked: Vec<&Change> = files
        .iter()
        .filter(|change| untracked_only(change, &stats))
        .collect();
    for change in untracked {
        let lines =
            std::fs::read_to_string(root.join(&change.path)).map_or(0, |text| text.lines().count());
        stats.insert(
            change.path.clone(),
            if change.mark == 'A' {
                (lines, 0)
            } else {
                (0, lines)
            },
        );
    }
    Ok(Listing { files, stats })
}

/// An added or deleted file git has no numbers for: one that is not tracked.
fn untracked_only(change: &Change, stats: &HashMap<PathBuf, (usize, usize)>) -> bool {
    matches!(change.mark, 'A' | 'D') && !stats.contains_key(&change.path)
}

/// Create a branch from a stash and apply it there, dropping the stash.
pub fn branch(root: &Path, index: usize, name: &str) -> Result<(), String> {
    let mut command = plain(root);
    command
        .args(["stash", "branch", name])
        .arg(format!("stash@{{{index}}}"));
    run(command, &[]).map(drop)
}

/// Git without `--literal-pathspecs`: `git stash push --include-untracked` runs `git clean` with
/// the pathspec `:/` inside, and a literal `:/` matches no file, so the untracked files would
/// be stashed but never removed.
fn plain(root: &Path) -> std::process::Command {
    let mut command = workspace::tool("git");
    command
        .current_dir(root)
        .arg("--no-pager")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null());
    command
}

/// One entry of `git stash list`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stash {
    pub index: usize,
    /// What the person typed, or git's "WIP on <branch>" when they typed nothing.
    pub message: String,
    pub branch: Option<String>,
    /// Seconds since the epoch.
    pub time: i64,
}

impl Stash {
    pub fn name(&self) -> String {
        format!("stash@{{{}}}", self.index)
    }
}

/// Split a stash subject such as `On main: fix` or `WIP on main: 1a2b3c4 fix` into the branch
/// and the message that follows it.
pub fn parse_subject(subject: &str) -> (Option<String>, String) {
    let rest = subject
        .strip_prefix("On ")
        .or_else(|| subject.strip_prefix("WIP on "));
    let Some(rest) = rest else {
        return (None, subject.to_owned());
    };
    match rest.split_once(": ") {
        Some((branch, message)) => (Some(branch.to_owned()), message.to_owned()),
        None => (None, subject.to_owned()),
    }
}

pub fn parse_list(output: &str) -> Vec<Stash> {
    output
        .split('\0')
        .filter(|entry| !entry.trim().is_empty())
        .enumerate()
        .filter_map(|(index, entry)| {
            let mut fields = entry.trim_start_matches('\n').split('\u{1f}');
            let _name = fields.next()?;
            let subject = fields.next()?;
            let time = fields.next()?.trim().parse().unwrap_or(0);
            let (branch, message) = parse_subject(subject);
            Some(Stash {
                index,
                message,
                branch,
                time,
            })
        })
        .collect()
}

pub fn list(root: &Path) -> Result<Vec<Stash>, String> {
    let mut command = git(root);
    command.args(["stash", "list", "-z", "--format=%gd%x1f%gs%x1f%ct"]);
    let output = run(command, &[])?;
    Ok(parse_list(&String::from_utf8_lossy(&output)))
}

/// Parse `--name-status -z`: a status letter, a path, and for renames and copies a second path.
pub fn parse_name_status(output: &[u8]) -> Vec<Change> {
    let mut parts = output
        .split(|byte| *byte == 0)
        .map(|part| String::from_utf8_lossy(part).into_owned());
    let mut changes = Vec::new();
    while let Some(status) = parts.next() {
        let Some(mark) = status.chars().next() else {
            continue;
        };
        let (original, path) = if matches!(mark, 'R' | 'C') {
            let (Some(from), Some(to)) = (parts.next(), parts.next()) else {
                break;
            };
            (Some(PathBuf::from(from)), PathBuf::from(to))
        } else {
            let Some(path) = parts.next() else { break };
            (None, PathBuf::from(path))
        };
        changes.push(Change {
            path,
            original,
            mark,
        });
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    changes
}

/// The files a stash changed. Untracked files are part of it only when the stash took them.
pub fn files(root: &Path, index: usize) -> Result<Vec<Change>, String> {
    let name = format!("stash@{{{index}}}");
    let mut command = git(root);
    command.args([
        "stash",
        "show",
        "--name-status",
        "-z",
        "--include-untracked",
    ]);
    command.arg(&name);
    // Git older than 2.32 does not know `--include-untracked`.
    let output = run(command, &[]).or_else(|_| {
        let mut command = git(root);
        command
            .args(["stash", "show", "--name-status", "-z"])
            .arg(&name);
        run(command, &[])
    })?;
    Ok(parse_name_status(&output))
}

pub fn save(root: &Path, message: &str, untracked: bool) -> Result<(), String> {
    let mut command = plain(root);
    command.args(["stash", "push"]);
    if untracked {
        command.arg("--include-untracked");
    }
    if !message.trim().is_empty() {
        command.args(["-m", message.trim()]);
    }
    run(command, &[]).map(drop)
}

pub fn apply(root: &Path, index: usize, pop: bool) -> Result<(), String> {
    let mut command = plain(root);
    command
        .args(["stash", if pop { "pop" } else { "apply" }, "--quiet"])
        .arg(format!("stash@{{{index}}}"));
    run(command, &[]).map(drop)
}

pub fn drop_stash(root: &Path, index: usize) -> Result<(), String> {
    let mut command = git(root);
    command
        .args(["stash", "drop", "--quiet"])
        .arg(format!("stash@{{{index}}}"));
    run(command, &[]).map(drop)
}

/// A stashed file against the commit the stash was made on.
pub fn file_diff(root: &Path, index: usize, change: &Change) -> Result<String, String> {
    let name = format!("stash@{{{index}}}");
    let mut command = git(root);
    command
        .args(["diff", "--no-color", "--no-ext-diff", "-M"])
        .arg(format!("{name}^1"))
        .arg(&name)
        .arg("--")
        .arg(&change.path);
    if let Some(original) = &change.original {
        command.arg(original);
    }
    let text = String::from_utf8_lossy(&run(command, &[])?).into_owned();
    if !text.is_empty() {
        return Ok(text);
    }
    // A file the stash took as untracked lives in the third parent.
    let mut command = git(root);
    command
        .args(["show", "--no-color", "--no-ext-diff", "--format="])
        .arg(format!("{name}^3"))
        .arg("--")
        .arg(&change.path);
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// Branches, remote branches and tags a comparison can start from.
pub fn bases(root: &Path) -> Result<Vec<String>, String> {
    let mut command = git(root);
    command.args([
        "for-each-ref",
        "--format=%(refname:short)",
        "refs/heads",
        "refs/remotes",
        "refs/tags",
    ]);
    let output = run(command, &[])?;
    Ok(String::from_utf8_lossy(&output)
        .lines()
        .filter(|line| !line.is_empty() && !line.ends_with("/HEAD"))
        .map(str::to_owned)
        .collect())
}

/// The files that differ between two sides. Untracked files count as added when the working
/// directory is the second side and as deleted when it is the first.
pub fn compare(root: &Path, from: &Rev, to: &Rev, untracked: bool) -> Result<Vec<Change>, String> {
    let mut changes = match diff_args(from, to) {
        Some(args) => {
            let mut command = git(root);
            command
                .args(["diff", "--name-status", "-z", "-M", "--no-ext-diff"])
                .args(args)
                .args(["--", "."]);
            parse_name_status(&run(command, &[])?)
        }
        None => Vec::new(),
    };
    if untracked && (*from == Rev::Work || *to == Rev::Work) && from != to {
        let mark = if *to == Rev::Work { 'A' } else { 'D' };
        let mut command = git(root);
        command.args([
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            ".",
        ]);
        let output = run(command, &[])?;
        for path in output.split(|byte| *byte == 0).filter(|p| !p.is_empty()) {
            changes.push(Change {
                path: PathBuf::from(String::from_utf8_lossy(path).as_ref()),
                original: None,
                mark,
            });
        }
        changes.sort_by(|a, b| a.path.cmp(&b.path));
    }
    Ok(changes)
}

/// One file between two sides.
pub fn compare_diff(root: &Path, from: &Rev, to: &Rev, change: &Change) -> Result<String, String> {
    let Some(args) = diff_args(from, to) else {
        return Ok(String::new());
    };
    let mut command = git(root);
    command
        .args(["diff", "--no-color", "--no-ext-diff", "-M"])
        .args(args)
        .arg("--")
        .arg(&change.path);
    if let Some(original) = &change.original {
        command.arg(original);
    }
    let text = run(command, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())?;
    if !text.is_empty() || !matches!(change.mark, 'A' | 'D') {
        return Ok(text);
    }
    // Nothing from git: the file is not tracked, so it is compared with an empty one.
    let mut command = git(root);
    command.args(["diff", "--no-color", "--no-index", "--"]);
    if change.mark == 'A' {
        command.arg("/dev/null").arg(&change.path);
    } else {
        command.arg(&change.path).arg("/dev/null");
    }
    run(command, &[1]).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// The patch of the listed files between two sides, as `git apply` takes it.
pub fn compare_patch(
    root: &Path,
    from: &Rev,
    to: &Rev,
    files: &[Change],
) -> Result<String, String> {
    let mut patch = String::new();
    for change in files {
        patch.push_str(&compare_diff(root, from, to, change)?);
    }
    Ok(patch)
}

pub fn checkout(root: &Path, branch: &str) -> Result<(), String> {
    let mut command = git(root);
    command.args(["checkout", "-q", branch, "--"]);
    run(command, &[]).map(drop)
}

/// The message of the commit HEAD points at, for amending it.
pub fn head_message(root: &Path) -> Result<String, String> {
    let mut command = git(root);
    command.args(["log", "-1", "--format=%B"]);
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn run_git(root: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(root)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        run_git(dir.path(), &["init", "-q", "-b", "main"]);
        run_git(dir.path(), &["config", "core.autocrlf", "false"]);
        run_git(dir.path(), &["config", "user.name", "Neruvik"]);
        run_git(
            dir.path(),
            &["config", "user.email", "neruvik@example.invalid"],
        );
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "two\n").unwrap();
        run_git(dir.path(), &["add", "."]);
        run_git(dir.path(), &["commit", "-q", "-m", "first"]);
        dir
    }

    #[test]
    fn subject_splits_into_branch_and_message() {
        assert_eq!(
            parse_subject("On main: save it"),
            (Some("main".into()), "save it".into())
        );
        assert_eq!(
            parse_subject("WIP on feature/x: 1a2b3c4 first"),
            (Some("feature/x".into()), "1a2b3c4 first".into())
        );
        assert_eq!(parse_subject("odd"), (None, "odd".into()));
    }

    #[test]
    fn name_status_handles_renames() {
        let changes = parse_name_status(b"M\0a.txt\0R100\0old.txt\0new.txt\0D\0gone.txt\0");
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0].path, Path::new("a.txt"));
        let renamed = changes
            .iter()
            .find(|change| change.mark == 'R')
            .expect("a rename");
        assert_eq!(renamed.original.as_deref(), Some(Path::new("old.txt")));
        assert_eq!(renamed.path, Path::new("new.txt"));
    }

    #[test]
    fn stash_saves_lists_applies_and_drops() {
        let dir = repo();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "changed\n").unwrap();
        std::fs::write(root.join("new.txt"), "fresh\n").unwrap();
        save(root, "my work", true).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "one\n"
        );
        let stashes = list(root).unwrap();
        assert_eq!(stashes.len(), 1);
        assert_eq!(stashes[0].message, "my work");
        assert_eq!(stashes[0].branch.as_deref(), Some("main"));
        let changed = files(root, 0).unwrap();
        let names: Vec<_> = changed
            .iter()
            .map(|c| c.path.display().to_string())
            .collect();
        assert_eq!(names, ["a.txt", "new.txt"]);
        let diff = file_diff(root, 0, &changed[0]).unwrap();
        assert!(diff.contains("+changed"), "{diff}");
        let untracked = file_diff(root, 0, &changed[1]).unwrap();
        assert!(untracked.contains("+fresh"), "{untracked}");
        apply(root, 0, false).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "changed\n"
        );
        assert_eq!(list(root).unwrap().len(), 1);
        drop_stash(root, 0).unwrap();
        assert_eq!(list(root).unwrap(), Vec::new());
    }

    #[test]
    fn compare_lists_files_against_a_base() {
        let dir = repo();
        let root = dir.path();
        run_git(root, &["tag", "v1"]);
        std::fs::write(root.join("a.txt"), "two\n").unwrap();
        std::fs::remove_file(root.join("b.txt")).unwrap();
        std::fs::write(root.join("c.txt"), "new\n").unwrap();
        assert!(bases(root).unwrap().contains(&"v1".to_owned()));
        let (v1, work) = (Rev::Ref("v1".into()), Rev::Work);
        let changes = compare(root, &v1, &work, true).unwrap();
        let marks: Vec<_> = changes
            .iter()
            .map(|c| (c.path.display().to_string(), c.mark))
            .collect();
        assert_eq!(
            marks,
            [
                ("a.txt".into(), 'M'),
                ("b.txt".into(), 'D'),
                ("c.txt".into(), 'A')
            ]
        );
        assert_eq!(compare(root, &v1, &work, false).unwrap().len(), 2);
        assert!(
            compare_diff(root, &v1, &work, &changes[0])
                .unwrap()
                .contains("+two")
        );
        assert!(
            compare_diff(root, &v1, &work, &changes[2])
                .unwrap()
                .contains("+new")
        );
    }

    #[test]
    fn compare_swaps_sides_and_compares_two_commits() {
        let dir = repo();
        let root = dir.path();
        run_git(root, &["tag", "v1"]);
        std::fs::write(root.join("a.txt"), "two\n").unwrap();
        run_git(root, &["commit", "-q", "-a", "-m", "second"]);
        std::fs::remove_file(root.join("b.txt")).unwrap();
        std::fs::write(root.join("c.txt"), "new\nlines\n").unwrap();
        let (v1, head, work) = (Rev::Ref("v1".into()), Rev::head(), Rev::Work);
        let between = compare_listing(root, &v1, &head, true).unwrap();
        assert_eq!(between.files.len(), 1);
        assert_eq!(between.stats[Path::new("a.txt")], (1, 1));
        let forward = compare_listing(root, &head, &work, true).unwrap();
        let marks: Vec<_> = forward.files.iter().map(|c| c.mark).collect();
        assert_eq!(marks, ['D', 'A']);
        assert_eq!(forward.stats[Path::new("c.txt")], (2, 0));
        let back = compare_listing(root, &work, &head, true).unwrap();
        let marks: Vec<_> = back.files.iter().map(|c| c.mark).collect();
        assert_eq!(marks, ['A', 'D']);
        assert_eq!(back.stats[Path::new("c.txt")], (0, 2));
        let untracked = &back.files[1];
        assert!(
            compare_diff(root, &work, &head, untracked)
                .unwrap()
                .contains("-new")
        );
        assert_eq!(
            compare_listing(root, &work, &work, true).unwrap(),
            Listing::default()
        );
        let info = rev_info(root, "v1").unwrap();
        assert_eq!(info.subject, "first");
        assert!(rev_info(root, "missing").is_none());
    }

    #[test]
    fn numstat_reads_counts_and_renames() {
        let stats = parse_numstat(b"3\t1\tsrc/a.rs\0-\t-\timg.png\x000\t0\t\0old.rs\0new.rs\0");
        assert_eq!(stats[Path::new("src/a.rs")], (3, 1));
        assert_eq!(stats[Path::new("img.png")], (0, 0));
        assert_eq!(stats[Path::new("new.rs")], (0, 0));
        assert_eq!(stats.len(), 3);
    }

    #[test]
    fn listings_count_lines_and_a_stash_becomes_a_branch() {
        let dir = repo();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "one\nmore\n").unwrap();
        std::fs::write(root.join("new.txt"), "x\ny\nz\n").unwrap();
        save(root, "park", true).unwrap();
        let listing = stash_listing(root, 0).unwrap();
        assert_eq!(listing.stats[Path::new("a.txt")], (1, 0));
        assert_eq!(listing.stats[Path::new("new.txt")], (3, 0));
        assert_eq!(listing.totals(), (4, 0));
        let compared = compare_listing(root, &Rev::head(), &Rev::Work, false).unwrap();
        assert_eq!(compared, Listing::default());
        branch(root, 0, "from-stash").unwrap();
        assert_eq!(list(root).unwrap(), Vec::new());
        let mut command = git(root);
        command.args(["rev-parse", "--abbrev-ref", "HEAD"]);
        assert_eq!(
            String::from_utf8_lossy(&run(command, &[]).unwrap()).trim(),
            "from-stash"
        );
    }

    #[test]
    fn head_message_and_checkout_use_the_repository() {
        let dir = repo();
        let root = dir.path();
        assert_eq!(head_message(root).unwrap(), "first");
        run_git(root, &["branch", "other"]);
        checkout(root, "other").unwrap();
        let mut command = git(root);
        command.args(["rev-parse", "--abbrev-ref", "HEAD"]);
        let branch = run(command, &[]).unwrap();
        assert_eq!(String::from_utf8_lossy(&branch).trim(), "other");
    }
}
