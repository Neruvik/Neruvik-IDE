use super::{
    App, Color32, Context, FontId, Key, Path, PathBuf, Receiver, RichText, Stroke, TryRecvError,
    Ui, caption, chrome, fs, guard, history, io, mpsc, name, pal, proposal, tools, workspace,
};
use std::process::{Command, Stdio};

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
    tracked: std::collections::HashSet<PathBuf>,
    pub branch: Option<String>,
    /// Tracked remote branch and how many commits HEAD is ahead of and behind it.
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub work: Vec<Change>,
    pub staged: Vec<Change>,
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
    pub(super) fn tree_mark(&self, path: &Path) -> Option<char> {
        self.mark(path)
            .or_else(|| self.tracked.contains(path).then_some('✓'))
    }

    fn change(&self, path: &Path) -> Option<&Change> {
        self.work
            .iter()
            .chain(&self.staged)
            .find(|change| change.path == path)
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
            ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D') => status.work.push(change('!')),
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

pub(crate) fn git(root: &Path) -> Command {
    let mut command = workspace::tool("git");
    command
        .current_dir(root)
        .args(["--no-pager", "--literal-pathspecs"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null());
    command
}

pub(crate) fn run(mut command: Command, accepted: &[i32]) -> Result<Vec<u8>, String> {
    let output = command
        .output()
        .map_err(|error| t!("git.error.spawn", error = error).into_owned())?;
    if output.status.success()
        || output
            .status
            .code()
            .is_some_and(|code| accepted.contains(&code))
    {
        return Ok(output.stdout);
    }
    let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Err(if message.is_empty() {
        t!("git.error.failed", status = output.status).into_owned()
    } else {
        message
    })
}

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

/// A patch made elsewhere, such as a task's branch, ready for the diff view.
pub fn patch_diff(title: &str, patch: &str) -> Diff {
    Diff::from_lines(None, title, patch.lines())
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
    use std::io::Write as _;
    let mut prefix = git(root);
    prefix.args(["rev-parse", "--show-prefix"]);
    let prefix = String::from_utf8_lossy(&run(prefix, &[])?)
        .trim()
        .to_owned();
    let mut command = git(root);
    command.args(["apply", "-R", "--whitespace=nowarn"]);
    if !prefix.is_empty() {
        command.arg(format!("--directory={prefix}"));
    }
    command
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| t!("git.error.spawn", error = error).into_owned())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(patch.as_bytes())
            .map_err(|error| error.to_string())?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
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

pub(crate) fn remote(root: &Path, args: &[&str]) -> Result<(), String> {
    let mut command = git(root);
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")
        .args(args);
    run(command, &[]).map(drop)
}

/// Push the current branch, setting `origin` as its upstream the first time.
pub fn push(root: &Path, upstream: bool) -> Result<(), String> {
    if upstream {
        remote(root, &["push"])
    } else {
        remote(root, &["push", "-u", "origin", "HEAD"])
    }
}

/// Fast-forward the current branch from its upstream; never creates a merge commit.
pub fn pull(root: &Path) -> Result<(), String> {
    remote(root, &["pull", "--ff-only"])
}

fn has_head(root: &Path) -> bool {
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

pub fn stage_all(root: &Path) -> Result<(), String> {
    let mut command = git(root);
    command.args(["add", "-A", "--", "."]);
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

pub fn unstage(root: &Path, change: &Change) -> Result<(), String> {
    let mut command = git(root);
    if has_head(root) {
        command.args(["reset", "-q", "HEAD", "--"]);
    } else {
        command.args(["rm", "--cached", "-q", "-r", "--"]);
    }
    command.args(paths(change));
    run(command, &[]).map(drop)
}

pub fn commit(root: &Path, message: &str) -> Result<(), String> {
    let mut command = git(root);
    command.args(["commit", "-q", "-m", message]);
    run(command, &[]).map(drop)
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

/// Commits of one branch, or of all branches when `branch` is `None`.
pub fn log(root: &Path, limit: usize, branch: Option<&str>) -> Result<String, String> {
    if !has_head(root) {
        return Ok(String::new());
    }
    let mut command = git(root);
    command.arg("log");
    if branch.is_none() {
        command.args(["--exclude=refs/stash", "--all"]);
    }
    command.args([
        "--topo-order",
        "--no-color",
        "--decorate=short",
        &format!("--max-count={limit}"),
        "--format=%H%x1f%P%x1f%D%x1f%an%x1f%at%x1f%s%x1e",
    ]);
    if let Some(branch) = branch {
        command.args(["--end-of-options", branch, "--"]);
    }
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
    run(command, &[]).map(|out| String::from_utf8_lossy(&out).replace("\r\n", "\n"))
}

/// A diff between the committed or staged version and the unsaved text of an open tab.
pub fn unsaved_diff(root: &Path, path: &Path, place: Place, text: &str) -> Result<Diff, String> {
    let base = base_text(root, path, place)?;
    let title = if place == Place::Head {
        t!("git.diff.head_unsaved")
    } else {
        t!("git.diff.file_unsaved")
    };
    let lines = proposal::unified(&base, text);
    Ok(Diff::from_lines(
        Some(path.to_path_buf()),
        &title,
        lines.iter().map(String::as_str),
    ))
}

pub struct Diff {
    pub path: Option<PathBuf>,
    pub title: String,
    pub lines: Vec<String>,
    pub added: usize,
    pub removed: usize,
}

impl Diff {
    fn new(path: PathBuf, title: &str, text: &str) -> Self {
        let body = text
            .lines()
            .skip_while(|line| !line.starts_with("@@") && !line.starts_with("Binary"));
        Self::from_lines(Some(path), title, body)
    }

    fn from_lines<'a>(
        path: Option<PathBuf>,
        title: &str,
        lines: impl Iterator<Item = &'a str>,
    ) -> Self {
        let lines: Vec<String> = lines.map(str::to_owned).collect();
        let count = |sign: &str, header: &str| {
            lines
                .iter()
                .filter(|line| line.starts_with(sign) && !line.starts_with(header))
                .count()
        };
        Self {
            added: count("+", "+++"),
            removed: count("-", "---"),
            path,
            title: title.to_owned(),
            lines,
        }
    }
}

enum Action {
    Refresh,
    StageAll,
    Discard(Change),
    Stage(Change),
    Unstage(Change),
    Commit(String),
    Push(bool),
    Pull,
}

#[derive(Clone, Copy, PartialEq)]
enum Done {
    Commit,
    Push,
    Pull,
}

type Reply = (
    Result<Option<Status>, String>,
    Option<String>,
    Option<Done>,
    Result<(Vec<history::Row>, Vec<String>), String>,
);

#[derive(Default)]
pub struct Panel {
    pub status: Option<Status>,
    pub loaded: bool,
    pub error: Option<String>,
    pub message: String,
    pub diff: Option<Diff>,
    pub history: Vec<history::Row>,
    pub history_error: Option<String>,
    /// How many commits the graph loads; "Wczytaj starsze" raises it.
    pub history_limit: usize,
    /// Branch shown in the graph, all branches when `None`.
    pub history_branch: Option<String>,
    pub history_search: String,
    pub branches: Vec<String>,
    job: Option<Receiver<Reply>>,
    diff_job: Option<Receiver<Result<Diff, String>>>,
    pub wanted: bool,
    focused: bool,
    confirm: Option<Change>,
    /// A commit or push the guard stopped, and why.
    guard: Option<(Action, Vec<guard::Finding>)>,
    pub(crate) reload: Vec<PathBuf>,
}

impl Panel {
    pub fn count(&self) -> usize {
        self.status.as_ref().map_or(0, Status::count)
    }

    pub fn mark(&self, path: &Path) -> Option<char> {
        self.status.as_ref()?.mark(path)
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
}

pub fn mark_color(mark: char) -> Color32 {
    match mark {
        '✓' => pal().muted,
        'M' | 'R' | 'C' | 'T' => pal().amber,
        'D' | '!' => pal().error,
        _ => pal().green,
    }
}

impl App {
    fn run_git(&mut self, action: Action, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        if self.git.job.is_some() {
            self.git.wanted |= matches!(action, Action::Refresh);
            return;
        }
        let root = workspace.root().to_path_buf();
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        let limit = self.git.history_limit.max(history::LIMIT);
        let branch = self.git.history_branch.clone();
        std::thread::spawn(move || {
            let (outcome, done) = match &action {
                Action::Refresh => (Ok(()), None),
                Action::StageAll => (stage_all(&root), None),
                Action::Discard(change) => (discard(&root, change), None),
                Action::Stage(change) => (stage(&root, change), None),
                Action::Unstage(change) => (unstage(&root, change), None),
                Action::Commit(message) => (commit(&root, message), Some(Done::Commit)),
                Action::Push(upstream) => (push(&root, *upstream), Some(Done::Push)),
                Action::Pull => (pull(&root), Some(Done::Pull)),
            };
            let done = done.filter(|_| outcome.is_ok());
            let _ = sender.send((
                status(&root),
                outcome.err(),
                done,
                history::load(&root, limit, branch.as_deref()),
            ));
            ctx.request_repaint();
        });
        self.git.job = Some(receiver);
    }

    fn open_diff(&mut self, change: &Change, place: Place, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let root = workspace.root().to_path_buf();
        let change = change.clone();
        let unsaved = (place != Place::Staged && change.mark != 'D')
            .then(|| {
                self.tabs
                    .iter()
                    .find(|tab| tab.relative == change.path && tab.dirty())
                    .map(|tab| tab.text.clone())
            })
            .flatten();
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            if let Some(text) = unsaved {
                let _ = sender.send(unsaved_diff(&root, &change.path, place, &text));
                ctx.request_repaint();
                return;
            }
            let title = if place == Place::Head {
                t!("git.diff.head")
            } else {
                t!("git.diff.file")
            };
            let result = diff(&root, &change, place)
                .map(|text| Diff::new(change.path.clone(), &title, &text));
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.git.diff_job = Some(receiver);
    }

    pub(super) fn compare_with_head(&mut self, path: &Path, ctx: &Context) {
        let Some(status) = &self.git.status else {
            return;
        };
        let change = status.change(path).cloned().unwrap_or_else(|| Change {
            path: path.to_path_buf(),
            original: None,
            mark: 'M',
        });
        self.open_diff(&change, Place::Head, ctx);
    }

    pub(super) fn poll_git(&mut self, ctx: &Context) {
        let focused = ctx.input(|input| input.focused);
        if focused && !self.git.focused && self.git.loaded {
            self.git.wanted = true;
        }
        self.git.focused = focused;
        if let Some(reply) = self.git.job.as_ref().and_then(|job| match job.try_recv() {
            Ok(reply) => Some(reply),
            Err(TryRecvError::Disconnected) => {
                Some((Ok(None), None, None, Ok((Vec::new(), Vec::new()))))
            }
            Err(TryRecvError::Empty) => None,
        }) {
            self.git.job = None;
            self.git.loaded = true;
            let (result, error, done, history) = reply;
            match history {
                Ok((rows, branches)) => {
                    self.git.history = rows;
                    self.git.branches = branches;
                    self.git.history_error = None;
                }
                Err(error) => self.git.history_error = Some(error),
            }
            match result {
                Ok(status) => {
                    if let (Some(workspace), Some(status)) = (&mut self.workspace, &status) {
                        workspace.branch.clone_from(&status.branch);
                    }
                    self.git.status = status;
                    self.git.error = error;
                }
                Err(error) => self.git.error = Some(error),
            }
            match done {
                Some(Done::Commit) => {
                    self.git.message.clear();
                    self.status = t!("git.status.committed").into_owned();
                }
                Some(Done::Push) => self.status = t!("git.status.pushed").into_owned(),
                Some(Done::Pull) => {
                    self.status = t!("git.status.pulled").into_owned();
                    let open: Vec<PathBuf> =
                        self.tabs.iter().map(|tab| tab.relative.clone()).collect();
                    self.git.reload.extend(open);
                }
                None => {}
            }
            if let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) {
                for path in std::mem::take(&mut self.git.reload) {
                    if let Some(tab) = self
                        .tabs
                        .iter_mut()
                        .find(|tab| tab.relative == path && !tab.dirty())
                    {
                        let _ = tab.reload(&root.join(&path));
                    }
                }
            }
        }
        if self.git.job.is_none() && std::mem::take(&mut self.git.wanted) {
            self.run_git(Action::Refresh, ctx);
        }
        if let Some(result) = self
            .git
            .diff_job
            .as_ref()
            .and_then(|job| job.try_recv().ok())
        {
            self.git.diff_job = None;
            match result {
                Ok(diff) => {
                    self.git.diff = Some(diff);
                    self.show_tool(tools::Tool::Diff);
                }
                Err(error) => self.status = format!("Git: {error}"),
            }
        }
    }

    pub(super) fn git_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        self.sidebar_header(ui, "Git");
        if self.workspace.is_none() {
            ui.label(t!("git.open_project"));
            return;
        }
        let Some(status) = &self.git.status else {
            if self.git.loaded {
                no_repository(ui, self.git.error.as_deref());
            } else {
                ui.spinner();
            }
            return;
        };
        let busy = self.git.busy();
        let atlas = self.icon_atlas.as_ref();
        let mut action = branch_row(ui, atlas, status, busy);
        let mut click = None;
        egui::ScrollArea::vertical()
            .id_salt("git-changes")
            .auto_shrink([false, true])
            .max_height((ui.available_height() - 110.0).max(80.0))
            .show(ui, |ui| click = change_lists(ui, atlas, status, busy));
        match click {
            Some(ChangeClick::Action(clicked)) => action = Some(clicked),
            Some(ChangeClick::Discard(change)) => self.git.confirm = Some(change),
            Some(ChangeClick::Open(change, _)) if change.mark == '!' => {
                self.open_conflict(&change.path);
            }
            Some(ChangeClick::Open(change, place)) => self.open_diff(&change, place, ctx),
            None => {}
        }
        ui.add_space(10.0);
        if let Some(commit) = self.commit_box(ui, busy) {
            action = Some(commit);
        }
        ui.add_space(4.0);
        if ui
            .add(
                egui::Button::new(t!("git.shelve_open"))
                    .min_size(egui::vec2(ui.available_width(), 26.0)),
            )
            .on_hover_text(t!("git.shelve_open.tooltip"))
            .clicked()
        {
            self.open_shelves();
        }
        if busy {
            ui.spinner();
        }
        if let Some(error) = &self.git.error {
            ui.add(
                egui::Label::new(RichText::new(error).color(pal().error).size(12.0))
                    .selectable(true)
                    .wrap(),
            );
        }
        if let Some(action) = action {
            self.git.error = None;
            self.guarded_git(action, ctx);
        }
    }

    /// Run a git action, but first show what the guard finds in a commit or push.
    fn guarded_git(&mut self, action: Action, ctx: &Context) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let patch = match &action {
            Action::Commit(_) => Some(staged_patch(&root)),
            Action::Push(_) => Some(outgoing_patch(&root)),
            _ => None,
        };
        if let Some(Ok(patch)) = patch {
            let findings = guard::scan(&patch);
            if !findings.is_empty() {
                self.git.guard = Some((action, findings));
                return;
            }
        }
        self.run_git(action, ctx);
    }

    /// The guard's findings in a commit or push, with the choice to go on or stop.
    pub(super) fn guard_window(&mut self, ctx: &Context) {
        let Some((action, findings)) = &self.git.guard else {
            return;
        };
        let (title, go) = match action {
            Action::Push(_) => (t!("git.guard.title_push"), t!("git.guard.push_anyway")),
            _ => (t!("git.guard.title_commit"), t!("git.guard.commit_anyway")),
        };
        let mut decision = None;
        egui::Window::new(title)
            .id(egui::Id::unique("guard"))
            .collapsible(false)
            .default_width(620.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(t!("git.guard.intro"));
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| guard::list(ui, findings));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(t!("git.guard.allow_hint"))
                        .size(11.5)
                        .color(pal().muted),
                );
                ui.horizontal(|ui| {
                    if ui.button(t!("common.cancel")).clicked() {
                        decision = Some(false);
                    }
                    if ui.button(RichText::new(go).color(pal().error)).clicked() {
                        decision = Some(true);
                    }
                });
            });
        match decision {
            Some(true) => {
                if let Some((action, _)) = self.git.guard.take() {
                    self.run_git(action, ctx);
                }
            }
            Some(false) => self.git.guard = None,
            None => {}
        }
    }

    /// The commit message and button; a commit once the staged changes may be committed.
    fn commit_box(&mut self, ui: &mut Ui, busy: bool) -> Option<Action> {
        let staged = self
            .git
            .status
            .as_ref()
            .is_some_and(|status| !status.staged.is_empty());
        let can_commit = staged && !busy;
        let input = ui.add(
            crate::theme::input(&mut self.git.message)
                .hint_text(t!("git.commit.hint"))
                .desired_width(f32::INFINITY),
        );
        let message = self.git.message.trim().to_owned();
        let submit = input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        ui.add_space(6.0);
        let clicked = ui
            .add_enabled(
                can_commit && !message.is_empty(),
                crate::theme::primary(
                    egui::Button::new("Commit").min_size(egui::vec2(ui.available_width(), 31.0)),
                ),
            )
            .clicked();
        ((clicked || submit) && can_commit && !message.is_empty())
            .then_some(Action::Commit(message))
    }

    pub(super) fn discard_window(&mut self, ctx: &Context) {
        let Some(change) = self.git.confirm.clone() else {
            return;
        };
        let mut decision = None;
        egui::Window::new(t!("git.discard.title"))
            .id(egui::Id::unique("discard_changes"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(t!("git.discard.body", path = change.path.display()));
                ui.horizontal(|ui| {
                    if ui
                        .button(RichText::new(t!("git.discard.confirm")).color(pal().error))
                        .clicked()
                    {
                        decision = Some(true);
                    }
                    if ui.button(t!("common.cancel")).clicked() {
                        decision = Some(false);
                    }
                });
            });
        match decision {
            Some(true) => {
                self.git.confirm = None;
                self.git.reload.push(change.path.clone());
                self.run_git(Action::Discard(change), ctx);
            }
            Some(false) => self.git.confirm = None,
            None => {}
        }
    }

    pub(super) fn diff_window(&mut self, ctx: &Context) {
        let Some(window) = self.tool_window(tools::Tool::Diff) else {
            return;
        };
        let Some(diff) = &self.git.diff else {
            return;
        };
        let mut show_file = false;
        window.show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(diff.title.as_str()).strong());
                if let Some(path) = &diff.path {
                    ui.label(RichText::new(path.display().to_string()).monospace());
                }
                ui.label(RichText::new(format!("+{}", diff.added)).color(pal().green));
                ui.label(RichText::new(format!("−{}", diff.removed)).color(pal().error));
                if diff.path.is_some() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        show_file = ui.button(t!("git.diff.open_file")).clicked();
                    });
                }
            });
            ui.separator();
            let height = ui.text_style_height(&egui::TextStyle::Monospace);
            egui::ScrollArea::both()
                .auto_shrink([false, false])
                .show_rows(ui, height, diff.lines.len(), |ui, rows| {
                    if diff.lines.is_empty() {
                        ui.label(RichText::new(t!("git.diff.empty")).color(pal().muted));
                    }
                    for line in &diff.lines[rows] {
                        let color = match line.chars().next() {
                            Some('+') => pal().green,
                            Some('-') => pal().error,
                            Some('@') => pal().accent,
                            _ => pal().ink,
                        };
                        ui.add(
                            egui::Label::new(RichText::new(line).monospace().color(color)).extend(),
                        );
                    }
                });
        });
        if let Some(path) = diff.path.clone().filter(|_| show_file) {
            self.open_tab(&path);
        }
    }
}

fn change_row(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    change: &Change,
    place: Place,
    busy: bool,
) -> (egui::Response, egui::Response) {
    let style = chrome::TreeStyle { atlas, depth: 0 };
    let row = style.file(ui, &change.path, &name(&change.path), false, None);
    let rect = row.rect;
    ui.painter().text(
        egui::pos2(rect.right() - 36.0, rect.center().y),
        egui::Align2::CENTER_CENTER,
        change.mark,
        FontId::monospace(11.0),
        mark_color(change.mark),
    );
    let button = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 14.0, rect.center().y),
        egui::vec2(22.0, 22.0),
    );
    let label = format!(
        "{} · {}",
        if place == Place::Work {
            t!("git.change.stage")
        } else {
            t!("git.change.unstage")
        },
        name(&change.path)
    );
    let toggle = ui.interact(
        button,
        ui.scope_id()
            .with(("git-toggle", &change.path, place == Place::Work)),
        egui::Sense::click(),
    );
    toggle.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !busy, &label));
    let ink = if toggle.hovered() && !busy {
        ui.painter().rect_filled(button, 5.0, pal().active);
        pal().accent
    } else {
        pal().muted
    };
    let center = button.center();
    let stroke = Stroke::new(1.5_f32, ink);
    ui.painter().line_segment(
        [center - egui::vec2(5.0, 0.0), center + egui::vec2(5.0, 0.0)],
        stroke,
    );
    if place == Place::Work {
        ui.painter().line_segment(
            [center - egui::vec2(0.0, 5.0), center + egui::vec2(0.0, 5.0)],
            stroke,
        );
    }
    (
        row.on_hover_text(change.path.display().to_string()),
        toggle.on_hover_text(label),
    )
}

/// Why the Git panel is empty: no repository, and git's error when there is one.
fn no_repository(ui: &mut Ui, error: Option<&str>) {
    ui.label(RichText::new(t!("git.no_repository")).color(pal().muted));
    if let Some(error) = error {
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(
                RichText::new(error)
                    .monospace()
                    .size(11.0)
                    .color(pal().error),
            )
            .selectable(true)
            .wrap(),
        );
    }
}

/// The current branch, with push and pull and how far it is from its upstream.
fn branch_row(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    status: &Status,
    busy: bool,
) -> Option<Action> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        chrome::paint_small_icon(ui, atlas, 2);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let push_hint = match &status.upstream {
                Some(upstream) => t!("git.push.hint", upstream = upstream).into_owned(),
                None => t!("git.push.hint_first").into_owned(),
            };
            if ui
                .add_enabled(
                    !busy && status.branch.is_some(),
                    egui::Button::new(RichText::new(format!("↑ {}", status.ahead)).size(11.5)),
                )
                .on_hover_text(t!("git.push.tooltip", hint = push_hint))
                .clicked()
            {
                action = Some(Action::Push(status.upstream.is_some()));
            }
            if ui
                .add_enabled(
                    !busy && status.upstream.is_some(),
                    egui::Button::new(RichText::new(format!("↓ {}", status.behind)).size(11.5)),
                )
                .on_hover_text(t!("git.pull.tooltip"))
                .on_disabled_hover_text(t!("git.pull.disabled"))
                .clicked()
            {
                action = Some(Action::Pull);
            }
            let detached = t!("git.detached_head");
            let branch = status.branch.as_deref().unwrap_or(&detached);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(branch)
                            .monospace()
                            .size(12.0)
                            .color(pal().ink),
                    )
                    .truncate(),
                );
            });
        });
    });
    action
}

enum ChangeClick {
    Action(Action),
    Discard(Change),
    Open(Change, Place),
}

/// Working tree changes and staged changes, each with stage or unstage buttons.
fn change_lists(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    status: &Status,
    busy: bool,
) -> Option<ChangeClick> {
    let mut click = None;
    for (title, changes, place, empty) in [
        (
            t!("git.changes.caption"),
            &status.work,
            Place::Work,
            t!("git.changes.empty"),
        ),
        (
            t!("git.staged.caption"),
            &status.staged,
            Place::Staged,
            t!("git.staged.empty"),
        ),
    ] {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            caption(ui, &format!("{title} · {}", changes.len()));
            if place == Place::Work
                && !changes.is_empty()
                && ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(RichText::new(t!("git.stage_all")).size(11.5))
                            .frame(false),
                    )
                    .clicked()
            {
                click = Some(ChangeClick::Action(Action::StageAll));
            }
        });
        if changes.is_empty() {
            ui.label(RichText::new(empty).color(pal().muted).size(12.0));
        }
        for change in changes {
            let (row, toggle) = change_row(ui, atlas, change, place, busy);
            if row.clicked() {
                click = Some(ChangeClick::Open(change.clone(), place));
            }
            if place == Place::Work && !matches!(change.mark, 'U' | '!') {
                row.context_menu(|ui| {
                    if ui.button(t!("git.discard.menu")).clicked() {
                        click = Some(ChangeClick::Discard(change.clone()));
                        ui.close();
                    }
                });
            }
            if toggle.clicked() && !busy {
                click = Some(ChangeClick::Action(if place == Place::Work {
                    Action::Stage(change.clone())
                } else {
                    Action::Unstage(change.clone())
                }));
            }
        }
    }
    click
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use std::time::{Duration, Instant};

    #[test]
    fn long_branch_leaves_room_for_both_sync_buttons() {
        let branch = "feature/".repeat(20);
        let status = Status {
            branch: Some(branch.clone()),
            ahead: 12,
            behind: 34,
            ..Status::default()
        };
        for width in [194.0, 340.0] {
            let ctx = Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 80.0),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui_quiet(input, |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        let _ = branch_row(ui, None, &status, false);
                    });
            });
            let label = |value: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == value => Some(text),
                        _ => None,
                    })
                    .expect("branch row label")
            };
            let name = label(&branch);
            assert!(name.galley.elided);
            assert_eq!(name.galley.rows.len(), 1);
            let pull = label("↓ 34");
            let push = label("↑ 12");
            assert!(name.pos.x + name.galley.size().x <= pull.pos.x);
            assert!(pull.pos.x < push.pos.x);
            assert!(push.pos.x + push.galley.size().x <= width);
        }
    }

    fn change(path: &str, mark: char) -> Change {
        Change {
            path: path.into(),
            original: None,
            mark,
        }
    }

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

    /// `git init` that keeps line endings as the test writes them, whatever the
    /// machine's `core.autocrlf` (Git for Windows sets it to true).
    fn init_repo(root: &Path, args: &[&str]) {
        git_in(root, &[&["init", "-q"], args].concat());
        git_in(root, &["config", "core.autocrlf", "false"]);
    }

    fn git_in(root: &Path, args: &[&str]) {
        let mut command = git(root);
        command
            .args([
                "-c",
                "user.name=Neruvik",
                "-c",
                "user.email=neruvik@example.invalid",
            ])
            .args(args);
        run(command, &[]).unwrap();
    }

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
        stage_all(root).unwrap();
        let status = super::status(root).unwrap().unwrap();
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
        pull(&two).unwrap();
        assert_eq!(fs::read_to_string(two.join("a.txt"))?, "2\n");

        fs::write(two.join("a.txt"), "3\n")?;
        git_in(&two, &["commit", "-q", "-am", "theirs"]);
        fs::write(one.join("a.txt"), "4\n")?;
        git_in(&one, &["commit", "-q", "-am", "mine"]);
        push(&two, true).unwrap();
        assert!(pull(&one).is_err(), "diverged branches must not merge");
        assert!(push(&one, true).is_err());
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

    fn git_output(root: &Path, args: &[&str]) -> String {
        let mut command = git(root);
        command.args(args);
        String::from_utf8_lossy(&run(command, &[]).unwrap()).into_owned()
    }

    #[test]
    fn unsaved_text_diffs_against_the_index_and_head() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        init_repo(root, &["-b", "main"]);
        fs::create_dir(root.join("src"))?;
        fs::write(root.join("src/a.rs"), "one\r\ntwo\r\n")?;
        git_in(root, &["add", "."]);
        git_in(root, &["commit", "-q", "-m", "first"]);
        fs::write(root.join("src/a.rs"), "one\nTWO\n")?;
        git_in(root, &["add", "."]);
        let path = Path::new("src/a.rs");
        assert_eq!(base_text(root, path, Place::Head).unwrap(), "one\ntwo\n");
        assert_eq!(base_text(root, path, Place::Work).unwrap(), "one\nTWO\n");
        assert_eq!(
            base_text(root, Path::new("new.rs"), Place::Head).unwrap(),
            ""
        );
        let diff = unsaved_diff(root, path, Place::Head, "one\ntwo\nthree\n").unwrap();
        assert_eq!((diff.added, diff.removed), (1, 0));
        let diff = unsaved_diff(root, path, Place::Work, "one\ntwo\nthree\n").unwrap();
        assert_eq!((diff.added, diff.removed), (2, 1));

        git_in(root, &["commit", "-q", "-m", "second"]);
        git_in(root, &["branch", "side", "HEAD~1"]);
        assert_eq!(branches(root).unwrap(), ["main", "side"]);
        let side = history::parse(&log(root, 10, Some("side")).unwrap());
        assert_eq!(side.len(), 1);
        assert_eq!(side[0].subject, "first");
        let all = history::parse(&log(root, 1, None).unwrap());
        assert_eq!(all.len(), 1);
        let (rows, _) = history::load(root, 10, Some("gone")).unwrap();
        assert_eq!(rows.len(), 2);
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
        unstage(root, &staged.staged[0]).unwrap();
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
        let commits = history::parse(&log(root, 10, None).unwrap());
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
        assert!(shown.lines[0].starts_with("@@"));

        stage(root, &modified.work[0]).unwrap();
        unstage(root, &modified.work[0]).unwrap();
        assert_eq!(status(root).unwrap().unwrap().staged, vec![]);
        assert!(commit(root, "empty").is_err());
        Ok(())
    }

    #[test]
    fn opened_project_shows_changes_in_the_tree_and_counter() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        init_repo(root, &[]);
        fs::write(root.join("kept.rs"), "fn main() {}\n")?;
        git_in(root, &["add", "kept.rs"]);
        git_in(root, &["commit", "-q", "-m", "init"]);
        fs::write(root.join("kept.rs"), "fn main() { }\n")?;
        fs::write(root.join("new.rs"), "")?;

        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !app.git.loaded && Instant::now() < deadline {
            app.poll(&ctx);
            app.poll_git(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }

        assert_eq!(app.git.count(), 3);
        assert_eq!(app.git.mark(Path::new("kept.rs")), Some('M'));
        assert_eq!(app.git.mark(Path::new("new.rs")), Some('U'));
        assert_eq!(app.git.mark(Path::new(".neruvik/config.json")), Some('U'));
        assert!(app.workspace.as_ref().unwrap().branch.is_some());
        Ok(())
    }
}
