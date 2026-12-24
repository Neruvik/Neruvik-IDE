//! Snapshots of the project around the agent's work, and patches applied to the working
//! directory or the index.

use super::{Change, Diff, Path, PathBuf, fs, git, io, run};
use crate::encoding;
use std::process::Stdio;

/// Record the project's working tree as a git tree object, without touching HEAD,
/// the index or the files. `.neruvik` and ignored files are left out.
pub fn snapshot(root: &Path) -> Result<String, String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let index = temp.path().join("index");
    let mut locate = git(root);
    locate.args(["rev-parse", "--git-path", "index"]);
    let real = String::from_utf8_lossy(&run(locate, &[])?)
        .trim()
        .to_owned();
    // Starting from the real index lets git reuse its cached file stats.
    let _ = fs::copy(root.join(real), &index);
    let with_index = |args: &[&str]| {
        let mut command = git(root);
        command.env("GIT_INDEX_FILE", &index).args(args);
        run(command, &[])
    };
    // The real index may already track `.neruvik`, so drop it from the temporary one before
    // adding, which would otherwise hash the tracked files' new contents.
    with_index(&[
        "rm",
        "-r",
        "-q",
        "-f",
        "--cached",
        "--ignore-unmatch",
        "--",
        ".neruvik",
    ])?;
    let mut ignored = git(root);
    // `git()` turns pathspec magic off, which `check-ignore` refuses and the exclude needs.
    ignored.args([
        "--no-literal-pathspecs",
        "check-ignore",
        "--quiet",
        "--no-index",
        ".neruvik",
    ]);
    let mut add = vec!["--no-literal-pathspecs", "add", "-A", "--", "."];
    // Excluding `.neruvik` keeps git from hashing its files into the object store. When it
    // is ignored, git skips it anyway and fails on a pathspec that names it.
    if run(ignored, &[]).is_err() {
        add.push(":(exclude).neruvik");
    }
    with_index(&add)?;
    let tree = with_index(&["write-tree"])?;
    Ok(String::from_utf8_lossy(&tree).trim().to_owned())
}

/// Files that differ between two snapshots, relative to the project, with git's status letter.
pub fn snapshot_changes(root: &Path, before: &str, after: &str) -> Result<Vec<Change>, String> {
    let mut command = git(root);
    command.args([
        "diff",
        "--relative",
        "--name-status",
        "--no-renames",
        "-z",
        before,
        after,
        "--",
    ]);
    let output = run(command, &[])?;
    let text = String::from_utf8_lossy(&output);
    let mut parts = text.split('\0').filter(|part| !part.is_empty());
    let mut changes = Vec::new();
    while let (Some(mark), Some(path)) = (parts.next(), parts.next()) {
        changes.push(Change {
            path: PathBuf::from(path),
            original: None,
            mark: mark.chars().next().unwrap_or('M'),
        });
    }
    Ok(changes)
}

pub fn snapshot_diff(root: &Path, before: &str, after: &str) -> Result<Diff, String> {
    let text = snapshot_patch(root, before, after)?;
    Ok(Diff::from_lines(
        None,
        &t!("git.diff.agent_changes"),
        text.lines(),
    ))
}

/// The changes between two snapshots as a patch, paths relative to the project.
pub fn snapshot_patch(root: &Path, before: &str, after: &str) -> Result<String, String> {
    let mut command = git(root);
    command.args([
        "diff",
        "--relative",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        before,
        after,
        "--",
    ]);
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// Take a patch back out of the working tree, as `git apply -R` does. Paths in the patch
/// are relative to the project, which may be a subdirectory of the repository.
pub fn revert_patch(root: &Path, patch: &str) -> Result<(), String> {
    let mut prefix = git(root);
    prefix.args(["rev-parse", "--show-prefix"]);
    let prefix = String::from_utf8_lossy(&run(prefix, &[])?)
        .trim()
        .to_owned();
    let mut args = vec!["-R".to_owned()];
    if !prefix.is_empty() {
        args.push(format!("--directory={prefix}"));
    }
    apply_patch(root, patch, &args)
}

/// What to do with one hunk of a diff of the working tree or the index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HunkAction {
    Stage,
    Unstage,
    Revert,
    /// Put the hunk into the working tree, as it is in the patch.
    Apply,
}

/// Apply one hunk, as git printed it: its paths are relative to the repository.
pub fn apply_hunk(root: &Path, patch: &str, action: HunkAction) -> Result<(), String> {
    let args: &[&str] = match action {
        HunkAction::Stage => &["--cached"],
        HunkAction::Unstage => &["--cached", "-R"],
        HunkAction::Revert => &["-R"],
        HunkAction::Apply => &[],
    };
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    apply_patch(root, patch, &args)
}

/// Lines of a file in the index and what replaces them.
#[derive(Clone, Debug)]
pub struct IndexEdit {
    /// The whole staged text the lines were counted in, with `\n` line endings.
    pub expected: String,
    pub lines: std::ops::Range<usize>,
    pub with: Vec<String>,
}

/// Replace lines of a file in the index and nothing else: the other lines keep their endings,
/// and the working directory is not touched. Refused when the staged text is not the expected
/// one.
pub fn edit_index(root: &Path, path: &Path, edit: &IndexEdit) -> Result<(), String> {
    let mut entry = git(root);
    entry
        .args(["ls-files", "-s", "-z", "--full-name", "--"])
        .arg(path);
    // `<mode> <object> <stage>\t<path from the top of the repository>`
    let entry = run(entry, &[])?;
    let entry = String::from_utf8(entry).map_err(|error| error.to_string())?;
    let changed = || t!("diff.index_changed").into_owned();
    let (fields, name) = entry
        .trim_end_matches('\0')
        .split_once('\t')
        .ok_or_else(changed)?;
    let mut fields = fields.split(' ');
    let (Some(mode), Some(object), Some("0")) = (fields.next(), fields.next(), fields.next())
    else {
        return Err(changed());
    };
    let mut blob = git(root);
    blob.args(["cat-file", "blob", object]);
    let (staged, encoding) = encoding::decode_version(&run(blob, &[])?, &root.join(path))
        .map_err(|_error| t!("diff.index_not_text").into_owned())?;
    let text = replace_lines(&staged, edit).ok_or_else(changed)?;
    let mut write = git(root);
    write.args(["hash-object", "-w", "--stdin"]);
    let text = encoding.encode(&text).map_err(|error| error.to_string())?;
    let object = pipe(write, &text)?;
    let object = String::from_utf8_lossy(&object).trim().to_owned();
    let mut update = git(root);
    update
        .args(["update-index", "--cacheinfo"])
        .arg(format!("{mode},{object},{name}"));
    run(update, &[]).map(drop)
}

/// `staged` with the lines of `edit` replaced, or nothing when it is not the text they were
/// counted in. New lines end like the first line of the text does.
fn replace_lines(staged: &str, edit: &IndexEdit) -> Option<String> {
    if staged.replace("\r\n", "\n") != edit.expected {
        return None;
    }
    let raw: Vec<&str> = staged.split('\n').collect();
    let end = match raw.as_slice() {
        [first, _, ..] if first.ends_with('\r') => "\r",
        _ => "",
    };
    let before = raw.get(..edit.lines.start)?;
    let after = raw.get(edit.lines.end..)?;
    let last = raw.len() - 1;
    // The last line has no ending of its own, so it gets one when others follow it now.
    let kept = |from: usize, lines: &[&str]| -> Vec<String> {
        let line = |(at, line): (usize, &&str)| match from + at {
            at if at == last => format!("{line}{end}"),
            _ => (*line).to_owned(),
        };
        lines.iter().enumerate().map(line).collect()
    };
    let mut lines = kept(0, before);
    lines.extend(edit.with.iter().map(|line| format!("{line}{end}")));
    lines.extend(kept(edit.lines.end, after));
    // A text of no lines is an empty one.
    if let Some(line) = lines.last_mut()
        && line.ends_with('\r')
    {
        line.pop();
    }
    Some(lines.join("\n"))
}

fn apply_patch(root: &Path, patch: &str, args: &[String]) -> Result<(), String> {
    // Patches are shown as UTF-8: bytes in another encoding are lost in them.
    if patch.contains(char::REPLACEMENT_CHARACTER) {
        return Err(t!("diff.patch_not_utf8").into_owned());
    }
    let mut command = git(root);
    command
        .args(["apply", "--whitespace=nowarn"])
        .args(args)
        .arg("-");
    pipe(command, patch.as_bytes()).map(drop)
}

/// Run a git command with `input` on its standard input, and give what it printed.
fn pipe(mut command: std::process::Command, input: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Write as _;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| t!("git.error.spawn", error = error).into_owned())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input).map_err(|error| error.to_string())?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

/// Put the listed files back as they were in the `before` snapshot.
pub fn restore_snapshot(root: &Path, before: &str, changes: &[Change]) -> Result<(), String> {
    for change in changes {
        if change.mark == 'A' {
            match fs::remove_file(root.join(&change.path)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("{}: {error}", change.path.display())),
            }
        } else {
            let mut command = git(root);
            command
                .args(["restore", "--worktree", "--source", before, "--"])
                .arg(&change.path);
            run(command, &[])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::{change, diff_cached, git_in, git_output, init_repo};
    use crate::git::{Place, diff, stash, status};

    /// Two hunks far apart, a file whose last line has no newline, and a project one folder
    /// below the repository's root.
    #[test]
    fn one_hunk_is_staged_unstaged_and_reverted_alone() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let repo = temp.path();
        init_repo(repo, &[]);
        let root = repo.join("app");
        fs::create_dir(&root)?;
        let original: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        fs::write(root.join("a.txt"), format!("{original}last"))?;
        git_in(repo, &["add", "-A"]);
        git_in(repo, &["commit", "-q", "-m", "init"]);
        let edited = original
            .replace("line 2\n", "line two\n")
            .replace("line 29\n", "line 29 changed\n");
        fs::write(root.join("a.txt"), format!("{edited}last\nmore"))?;
        let file = change("a.txt", 'M');
        let diff = Diff::new(
            "a.txt".into(),
            "",
            &diff(&root, &file, Place::Work).unwrap(),
        );
        assert_eq!(diff.files[0].hunks.len(), 2);
        let second = diff.hunk(1).unwrap().patch();
        apply_hunk(&root, &second, HunkAction::Stage).unwrap();
        let staged = diff_cached(&root);
        assert!(staged.contains("+line 29 changed") && !staged.contains("line two"));
        apply_hunk(&root, &second, HunkAction::Unstage).unwrap();
        assert_eq!(diff_cached(&root), "");
        let first = diff.hunk(0).unwrap().patch();
        apply_hunk(&root, &first, HunkAction::Revert).unwrap();
        let text = fs::read_to_string(root.join("a.txt"))?;
        assert!(text.contains("line 2\n") && text.contains("line 29 changed"));
        assert!(apply_hunk(&root, &first, HunkAction::Revert).is_err());
        Ok(())
    }

    #[test]
    fn lines_are_replaced_in_the_index_and_nowhere_else() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let repo = temp.path();
        init_repo(repo, &[]);
        let root = repo.join("app");
        fs::create_dir(&root)?;
        fs::write(root.join("a.txt"), "one\ntwo\nthree\n")?;
        git_in(repo, &["add", "-A"]);
        git_in(repo, &["commit", "-q", "-m", "init"]);
        fs::write(root.join("a.txt"), "ONE\ntwo\nTHREE\n")?;
        let edit = IndexEdit {
            expected: "one\ntwo\nthree\n".into(),
            lines: 2..3,
            with: vec!["THREE".into()],
        };
        edit_index(&root, Path::new("a.txt"), &edit).unwrap();
        let staged = git_output(&root, &["show", ":./a.txt"]);
        assert_eq!(staged, "one\ntwo\nTHREE\n");
        assert_eq!(fs::read_to_string(root.join("a.txt"))?, "ONE\ntwo\nTHREE\n");
        // The staged text is another one now.
        assert!(edit_index(&root, Path::new("a.txt"), &edit).is_err());
        assert!(edit_index(&root, Path::new("none.txt"), &edit).is_err());
        Ok(())
    }

    #[test]
    fn a_change_is_staged_in_the_encoding_of_the_file() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        init_repo(root, &[]);
        let path = Path::new("a.txt");
        // Alone, the staged "my\u{161}" could be Windows-1250 as well.
        fs::write(root.join(path), b"my\xb9\n")?;
        git_in(root, &["add", "-A"]);
        fs::write(root.join(path), b"my\xb9\n\xbeena \xf8eka\n")?;
        assert_eq!(
            crate::git::base_text(root, path, crate::git::Place::Work).as_deref(),
            Ok("myš\n")
        );
        let edit = IndexEdit {
            expected: "myš\n".into(),
            lines: 1..1,
            with: vec!["žena".into()],
        };
        edit_index(root, path, &edit).unwrap();
        let mut staged = git(root);
        staged.args(["cat-file", "blob", ":./a.txt"]);
        let staged = run(staged, &[]).unwrap();
        assert!(staged.starts_with(b"my\xb9\n\xbeena"), "{staged:?}");

        // A patch is UTF-8 and would put other characters in their place.
        let patch = "--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-my\u{fffd}\n+x\n";
        assert!(apply_hunk(root, patch, HunkAction::Apply).is_err());
        Ok(())
    }

    #[test]
    fn replaced_lines_end_like_the_rest_of_the_text() {
        let replaced = |staged: &str, lines, with: &[&str]| {
            let edit = IndexEdit {
                expected: staged.replace("\r\n", "\n"),
                lines,
                with: with.iter().map(|line| (*line).to_owned()).collect(),
            };
            replace_lines(staged, &edit).unwrap()
        };
        assert_eq!(replaced("a\r\nb\r\n", 1..2, &["B"]), "a\r\nB\r\n");
        assert_eq!(replaced("a\r\nb", 2..2, &["c"]), "a\r\nb\r\nc");
        assert_eq!(replaced("a\r\nb", 1..2, &[]), "a");
        assert_eq!(replaced("a\nb", 1..2, &["b", ""]), "a\nb\n");
        assert_eq!(replaced("a\r\nb\nc\r\n", 2..3, &["C"]), "a\r\nb\nC\r\n");
        assert_eq!(replaced("a", 0..1, &[]), "");
    }

    #[test]
    fn chosen_lines_move_between_the_commit_and_the_working_tree() -> io::Result<()> {
        use std::collections::HashSet;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        init_repo(root, &[]);
        fs::write(root.join("a.txt"), "one\ntwo\nthree\nfour\nfive\n")?;
        git_in(root, &["add", "-A"]);
        git_in(root, &["commit", "-q", "-m", "init"]);
        fs::write(root.join("a.txt"), "one\nTWO\nthree\nFOUR\nfive\nsix\n")?;
        let file = change("a.txt", 'M');
        let text =
            stash::compare_diff(root, &stash::Rev::head(), &stash::Rev::Work, &file).unwrap();
        let diff = Diff::new("a.txt".into(), "", &text);
        let hunk = diff.hunk(0).unwrap();
        // Take only the removal of "two" and the line "TWO" back to the commit's version.
        let chosen: HashSet<_> = [(false, 2), (true, 2)].into_iter().collect();
        let patch = crate::hunks::pick_patch(&[(hunk, chosen)], true).unwrap();
        apply_hunk(root, &patch, HunkAction::Revert).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("a.txt"))?,
            "one\ntwo\nthree\nFOUR\nfive\nsix\n"
        );
        // Undoing puts the change back.
        apply_hunk(root, &patch, HunkAction::Apply).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("a.txt"))?,
            "one\nTWO\nthree\nFOUR\nfive\nsix\n"
        );
        // Moving a whole change that was left alone, forward: the stash-like direction.
        apply_hunk(root, &diff.hunk(0).unwrap().patch(), HunkAction::Revert).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("a.txt"))?,
            "one\ntwo\nthree\nfour\nfive\n"
        );
        let chosen: HashSet<_> = [(false, 4), (true, 4)].into_iter().collect();
        let patch = crate::hunks::pick_patch(&[(hunk, chosen)], false).unwrap();
        apply_hunk(root, &patch, HunkAction::Apply).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("a.txt"))?,
            "one\ntwo\nthree\nFOUR\nfive\n"
        );
        Ok(())
    }

    #[test]
    fn snapshots_show_and_undo_the_agents_work() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        init_repo(root, &[]);
        fs::write(root.join(".gitignore"), "target/\n")?;
        fs::write(root.join("a.rs"), "one\n")?;
        fs::write(root.join("gone.rs"), "bye\n")?;
        git_in(root, &["add", "."]);
        git_in(root, &["commit", "-q", "-m", "init"]);
        fs::write(root.join("draft.rs"), "user's untracked work\n")?;
        fs::create_dir_all(root.join(".neruvik"))?;
        let before = snapshot(root).unwrap();

        fs::write(root.join("a.rs"), "two\n")?;
        fs::remove_file(root.join("gone.rs"))?;
        fs::write(root.join("new.rs"), "x\n")?;
        fs::create_dir(root.join("target"))?;
        fs::write(root.join("target/out"), "build\n")?;
        fs::write(root.join(".neruvik/session.json"), "{}")?;
        let after = snapshot(root).unwrap();
        let changes = snapshot_changes(root, &before, &after).unwrap();
        let marks: Vec<_> = changes
            .iter()
            .map(|c| (c.mark, c.path.display().to_string()))
            .collect();
        assert_eq!(
            marks,
            [
                ('M', "a.rs".to_owned()),
                ('D', "gone.rs".to_owned()),
                ('A', "new.rs".to_owned())
            ]
        );
        let diff = snapshot_diff(root, &before, &after).unwrap();
        assert_eq!((diff.added, diff.removed), (2, 2));
        // Nothing reached the real index or HEAD.
        assert_eq!(status(root).unwrap().unwrap().staged, vec![]);

        restore_snapshot(root, &before, &changes).unwrap();
        assert_eq!(fs::read_to_string(root.join("a.rs"))?, "one\n");
        assert_eq!(fs::read_to_string(root.join("gone.rs"))?, "bye\n");
        assert!(!root.join("new.rs").exists());
        assert!(root.join("draft.rs").exists());
        assert!(root.join("target/out").exists());
        Ok(())
    }

    #[test]
    fn snapshot_never_writes_neruvik_contents_to_the_object_store() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        init_repo(root, &[]);
        fs::write(root.join("a.rs"), "one\n")?;
        fs::create_dir_all(root.join(".neruvik"))?;
        let secret = "TOKEN=hunter2-snapshot-test\n";
        fs::write(root.join(".neruvik/config.json"), secret)?;
        let hashed = git_output(root, &["hash-object", "--", ".neruvik/config.json"]);
        let hash = hashed.trim();

        let tree = snapshot(root).unwrap();

        // The snapshot is written, and it holds the project but not `.neruvik`.
        let listing = git_output(root, &["ls-tree", "-r", "--name-only", &tree]);
        assert_eq!(listing.trim(), "a.rs");
        let mut probe = git(root);
        probe.args(["cat-file", "-e", hash]);
        assert!(
            run(probe, &[]).is_err(),
            "`.neruvik` content was hashed into the object store"
        );
        Ok(())
    }

    #[test]
    fn snapshot_works_when_neruvik_is_ignored_and_keeps_its_contents_out() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        init_repo(root, &[]);
        fs::write(root.join("a.rs"), "one\n")?;
        fs::create_dir_all(root.join(".neruvik"))?;
        fs::write(root.join(".neruvik/config.json"), "{}\n")?;
        // Tracked first and ignored later: git still updates such a file on `add`.
        git_in(root, &["add", "."]);
        git_in(root, &["commit", "-q", "-m", "init"]);
        fs::write(root.join(".gitignore"), ".neruvik/\n")?;
        fs::write(root.join(".neruvik/config.json"), "TOKEN=hunter2-ignored\n")?;
        let hashed = git_output(root, &["hash-object", "--", ".neruvik/config.json"]);

        let tree = snapshot(root).unwrap();

        let listing = git_output(root, &["ls-tree", "-r", "--name-only", &tree]);
        assert_eq!(listing.trim(), ".gitignore\na.rs");
        let mut probe = git(root);
        probe.args(["cat-file", "-e", hashed.trim()]);
        assert!(
            !probe.output()?.status.success(),
            "the contents were stored"
        );
        Ok(())
    }

    #[test]
    fn snapshot_drops_a_tracked_neruvik_file_that_differs_everywhere() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        init_repo(root, &[]);
        fs::create_dir_all(root.join(".neruvik"))?;
        let config = root.join(".neruvik/config.json");
        fs::write(&config, "A\n")?;
        git_in(root, &["add", "."]);
        git_in(root, &["commit", "-q", "-m", "init"]);
        fs::write(&config, "B\n")?;
        git_in(root, &["add", ".neruvik/config.json"]);
        fs::write(&config, "C-worktree-only\n")?;
        let worktree_hash = git_output(root, &["hash-object", "--", ".neruvik/config.json"]);

        let tree = snapshot(root).unwrap();

        let listing = git_output(root, &["ls-tree", "-r", "--name-only", &tree]);
        assert_eq!(listing.trim(), "");
        let mut probe = git(root);
        probe.args(["cat-file", "-e", worktree_hash.trim()]);
        assert!(run(probe, &[]).is_err());
        // The real index and the file are untouched.
        let staged = git_output(root, &["show", ":.neruvik/config.json"]);
        assert_eq!(staged, "B\n");
        assert_eq!(fs::read_to_string(&config)?, "C-worktree-only\n");
        Ok(())
    }
}
