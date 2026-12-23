use super::{
    App, Color32, Context, FontId, Key, Path, PathBuf, Receiver, RichText, Stroke, TryRecvError,
    Ui, chrome, diff_view, fs, guard, history, io, mpsc, name, pal, proposal, tools, workspace,
};
use std::process::{Command, Stdio};

pub mod branches;
mod branches_ui;
pub(crate) mod export;
mod panel;
pub(crate) use panel::ago;
mod commands;
pub mod operation;
mod push;
pub mod remote;
pub(crate) mod rewrite;
mod rewrite_ui;
mod snapshot;
pub mod stash;
mod status;

pub use commands::{
    base_text, blame, branches, commit_meta, commits_since, diff, discard, file_patch, head,
    head_patch, log, outgoing_patch, show, stage, stage_many, staged_patch, tags, unstage_many,
    version_text,
};
use commands::{has_head, logged, run_commit};
#[cfg(test)]
use remote::Failure;
pub use remote::{PullStrategy, PushOptions};
pub use snapshot::{
    HunkAction, apply_hunk, restore_snapshot, revert_patch, snapshot, snapshot_changes,
    snapshot_diff, snapshot_patch,
};
pub use status::{Change, Place, Status, status};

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

/// A patch made elsewhere, such as a task's branch, ready for the diff view.
pub fn patch_diff(title: &str, patch: &str) -> Diff {
    Diff::from_lines(None, title, patch.lines())
}

pub(crate) fn remote(root: &Path, args: &[&str]) -> Result<(), String> {
    let mut command = git(root);
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")
        .args(args);
    run(command, &[]).map(drop)
}

/// The diff of one change, ready for the diff tab.
fn shown_diff(root: &Path, change: &Change, place: Place, head: &str) -> Result<Diff, String> {
    let title = if place == Place::Head {
        t!("git.diff.head")
    } else {
        t!("git.diff.file")
    };
    diff(root, change, place).map(|text| {
        Diff::new(change.path.clone(), &title, &text).with_origin(change, place, false, head)
    })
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

/// A diff of two texts, for the diff tab.
pub fn texts_diff(path: &Path, title: &str, old: &str, new: &str) -> Diff {
    let lines = proposal::unified(old, new);
    Diff::from_lines(
        Some(path.to_path_buf()),
        title,
        lines.iter().map(String::as_str),
    )
}

/// A diff to show in the diff tab, with the changes it was made from when they come from the
/// working tree or the index.
pub struct Diff {
    pub path: Option<PathBuf>,
    pub title: String,
    pub files: Vec<diff_view::model::File>,
    pub added: usize,
    pub removed: usize,
    /// Tells two diffs apart, so what was built for one is not drawn for the next.
    pub serial: u64,
    /// The change and where it is, when hunks of it can be staged or reverted.
    pub origin: Option<(Change, Place)>,
    /// Made from the unsaved text of a tab, so it does not match the file on disk.
    pub unsaved: bool,
    /// The names of the two sides, each with a note, for the side-by-side view.
    pub labels: Option<((String, String), (String, String))>,
    /// The two sides of a comparison, shown as "base → other" before the file's name.
    pub sides: Option<(String, String)>,
    /// What the diff shows, when its changes can be moved into the working directory.
    pub source: Option<Box<Source>>,
}

/// Where a diff that can move its changes into the working directory comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A file between two sides of the Compare tab; the patch goes from the first to the second.
    Compare {
        from: stash::Rev,
        to: stash::Rev,
        change: Change,
    },
    /// A file of a stash against the commit it was made on.
    Stash { index: usize, change: Change },
}

/// One move of changes into the working directory, as it was applied.
#[derive(Clone, Debug)]
pub struct Moved {
    patch: String,
    action: HunkAction,
    source: Source,
}

impl Moved {
    /// The same patch applied the other way takes the move back.
    fn undone(&self) -> Self {
        let action = match self.action {
            HunkAction::Apply => HunkAction::Revert,
            _ => HunkAction::Apply,
        };
        Self {
            action,
            ..self.clone()
        }
    }
}

static DIFF_SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Diff {
    fn new(path: PathBuf, title: &str, text: &str) -> Self {
        Self::build(Some(path), title, text)
    }

    fn from_lines<'a>(
        path: Option<PathBuf>,
        title: &str,
        lines: impl Iterator<Item = &'a str>,
    ) -> Self {
        let text: Vec<&str> = lines.collect();
        Self::build(path, title, &text.join("\n"))
    }

    fn build(path: Option<PathBuf>, title: &str, text: &str) -> Self {
        let count = |sign: &str, header: &str| {
            text.lines()
                .filter(|line| line.starts_with(sign) && !line.starts_with(header))
                .count()
        };
        Self {
            added: count("+", "+++"),
            removed: count("-", "---"),
            files: diff_view::model::parse(text),
            serial: DIFF_SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            path,
            title: title.to_owned(),
            origin: None,
            unsaved: false,
            labels: None,
            sides: None,
            source: None,
        }
    }

    /// The hunks of every file, in the order the diff view numbers them.
    pub fn hunk(&self, index: usize) -> Option<&crate::hunks::Hunk> {
        self.files.iter().flat_map(|file| &file.hunks).nth(index)
    }

    /// Remember what the diff was made from and name its two sides.
    fn with_origin(mut self, change: &Change, place: Place, unsaved: bool, head: &str) -> Self {
        let short = head.get(..7).unwrap_or(head);
        let head_side = (
            format!("HEAD \u{b7} {short}"),
            t!("diff.side.previous").into_owned(),
        );
        let work = (
            t!("diff.side.work").into_owned(),
            t!("diff.side.modified").into_owned(),
        );
        self.labels = Some(match place {
            Place::Work => (
                (
                    t!("diff.side.index").into_owned(),
                    t!("diff.side.staged").into_owned(),
                ),
                work,
            ),
            Place::Staged => (
                head_side,
                (
                    t!("diff.side.index").into_owned(),
                    t!("diff.side.staged").into_owned(),
                ),
            ),
            Place::Head => (head_side, work),
        });
        self.origin = Some((change.clone(), place));
        self.unsaved = unsaved;
        self
    }
}

enum Action {
    Refresh,
    Discard(Change),
    StageMany(Vec<Change>),
    UnstageMany(Vec<Change>),
    /// Commit the staged changes, after staging `stage`. `pull` pulls the upstream after the
    /// commit, and `push` pushes afterwards and says whether the branch already has an upstream.
    Commit {
        message: String,
        amend: bool,
        stage: Vec<Change>,
        pull: bool,
        push: Option<bool>,
    },
    Push(PushOptions),
    /// Pull the upstream, or the given remote and branch, the way the strategy says.
    Pull {
        strategy: PullStrategy,
        from: Option<(String, String)>,
    },
    /// Open the push dialog.
    OpenPush,
    StashSave {
        message: String,
        untracked: bool,
    },
    StashApply {
        index: usize,
        pop: bool,
    },
    StashDrop(usize),
    StashBranch {
        index: usize,
        name: String,
    },
    Checkout(String),
    /// A change to a branch or tag from the Branches tab.
    Branch(branches::Job),
    /// Cherry-pick, revert, reset, branch, tag or rewrite history from a commit's menu.
    Rewrite(rewrite::Job),
    /// Stage, unstage or revert one hunk of a diff.
    Hunk {
        patch: String,
        action: HunkAction,
    },
    /// Continue, skip or abort the merge, rebase, cherry-pick or revert that stopped.
    Operation(operation::Kind, operation::Step),
    /// Move changes of a diff into the working directory, or take such a move back.
    Move {
        patch: String,
        action: HunkAction,
        undo: bool,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum Done {
    Commit,
    CommitPush,
    Push,
    Pull,
    Moved,
    Undone,
    Stashed,
    Applied,
    Dropped,
    Switched,
    Operation,
    Rewrote(rewrite::Kind),
    Branch(branches::Done),
}

/// The status, the error, what finished, the history, the stashes, and what the commit, push and
/// pull commands printed (hooks included).
type Reply = (
    Result<Option<Status>, String>,
    Option<String>,
    Option<Done>,
    Result<(Vec<history::Row>, Vec<String>), String>,
    Vec<stash::Stash>,
    String,
    Vec<branches::Branch>,
);

/// An answer to a lookup the panel asks for when a stash is opened or a comparison chosen.
enum Side {
    StashFiles(usize, Result<stash::Listing, String>),
    Compare {
        from: stash::Rev,
        to: stash::Rev,
        files: Result<stash::Listing, String>,
        bases: Vec<String>,
        /// What the pickers show about each revision that names a commit.
        infos: Vec<(String, stash::RevInfo)>,
    },
}

#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches of the panel, each remembered between frames"
)]
pub struct Panel {
    pub status: Option<Status>,
    pub loaded: bool,
    pub error: Option<String>,
    pub message: String,
    pub diff: Option<Diff>,
    /// How the diff is drawn, and which change and file it is at.
    pub view: diff_view::State,
    view_ready: bool,
    /// The diff to open again once the running git action has finished.
    reopen: Option<(Change, Place)>,
    /// A file whose diff opens as soon as the status is known.
    pending_diff: Option<PathBuf>,
    /// Changes moved into the working directory from a diff, the last one at the end.
    moves: Vec<Moved>,
    /// A move or undo asked for while another git action was running; it starts after it.
    queued_move: Option<diff_view::Event>,
    /// The move or undo that is running.
    moving: Option<(Moved, bool)>,
    /// A hunk the person is asked to confirm reverting.
    confirm_hunk: Option<(String, Change)>,
    pub history: Vec<history::Row>,
    pub history_error: Option<String>,
    /// How many commits the graph loads; "Wczytaj starsze" raises it.
    pub history_limit: usize,
    /// Branch shown in the graph, all branches when `None`.
    pub history_branch: Option<String>,
    pub history_search: String,
    pub history_author: Option<String>,
    pub history_period: history::Period,
    /// The file whose commits the history lists, when it is a file's history.
    pub history_file: Option<history::FileFilter>,
    /// The people who wrote the listed commits, for the author filter.
    pub history_authors: Vec<String>,
    /// Hashes of the loaded commits that HEAD contains: the ones whose history can be rewritten.
    pub history_head_line: std::collections::HashSet<String>,
    /// What the commit menu is asking the person about, if anything.
    pub(crate) rewrite: Option<rewrite_ui::Pending>,
    /// A rewrite the person confirmed while another git command was still running.
    rewrite_queue: Option<rewrite::Job>,
    pub history_selected: Option<String>,
    pub history_detail: Option<Result<history::Detail, String>>,
    pub(crate) history_detail_job: Option<Receiver<(String, Result<history::Detail, String>)>>,
    /// The selected commit's files as a tree of folders instead of a list.
    pub history_tree: bool,
    pub branches: Vec<String>,
    /// The Branches tab of the bottom panel.
    pub(crate) branch_tab: branches_ui::State,
    job: Option<Receiver<Reply>>,
    /// The running job pushes, so its failure may be a rejected push.
    pushing: bool,
    /// The push dialog, while it is open.
    push_dialog: Option<push::Dialog>,
    /// What hooks printed, shown until dismissed.
    hook_output: Option<String>,
    diff_job: Option<Receiver<Result<Diff, String>>>,
    side_job: Option<Receiver<Side>>,
    pub wanted: bool,
    focused: bool,
    confirm: Option<Change>,
    /// A commit or push the guard stopped, and why.
    guard: Option<(Action, Vec<guard::Finding>)>,
    pub(crate) reload: Vec<PathBuf>,
    /// The files whose conflicts were settled during the operation in progress, with how many
    /// conflicts each had.
    pub(crate) settled: Vec<(PathBuf, usize)>,
    /// Until when the first conflict of the next step opens as soon as the status lists it.
    pub(crate) open_first_conflict: Option<std::time::Instant>,
    /// The person is asked to confirm aborting the operation in progress.
    confirm_abort: bool,
    tab: panel::Tab,
    /// The next commit joins the previous one.
    amend: bool,
    filter: String,
    filter_open: bool,
    /// Directories folded in the tree view, as `section/path`.
    collapsed: std::collections::HashSet<String>,
    stashes: Vec<stash::Stash>,
    stash_message: String,
    /// The stash being turned into a branch, and the name typed so far.
    stash_branch: Option<(usize, String)>,
    stash_open: Option<usize>,
    stash_files: std::collections::HashMap<usize, stash::Listing>,
    bases: Vec<String>,
    /// The base of the comparison; until the person picks one, the upstream branch or HEAD.
    compare_from: Option<stash::Rev>,
    compare_to: stash::Rev,
    compare_untracked: bool,
    compare_files: Option<Result<stash::Listing, String>>,
    compare_infos: std::collections::HashMap<String, stash::RevInfo>,
    /// What is typed in the filter of a revision picker.
    compare_filter: String,
    /// Open the menu of the second side as soon as the tab is drawn.
    compare_pick: bool,
    /// The export menu of the Changes tab.
    export: export::State,
}

impl Panel {
    pub fn count(&self) -> usize {
        self.status.as_ref().map_or(0, Status::count)
    }

    pub fn mark(&self, path: &Path) -> Option<char> {
        self.status.as_ref()?.mark(path)
    }

    /// Which commits the History tab lists now.
    pub fn history_filter(&self) -> history::Filter {
        history::Filter {
            branch: self.history_branch.clone(),
            author: self.history_author.clone(),
            since: self
                .history_period
                .seconds()
                .map(|seconds| history::now() - seconds),
            file: self.history_file.clone(),
        }
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// A rebase, merge, cherry-pick or revert is waiting for its conflicts, so history cannot be
    /// changed. A running git command does not block: the job waits for it.
    pub fn blocked(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|status| status.operation.is_some())
    }

    /// Show `diff` in the diff tab, staying at the same change when it is the same file again.
    pub fn set_diff(&mut self, diff: Diff) {
        let same = self
            .diff
            .as_ref()
            .is_some_and(|old| old.path.is_some() && old.path == diff.path);
        self.view.opened(same);
        self.diff = Some(diff);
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
    pub(crate) fn git_blocked(&self) -> bool {
        self.git.blocked()
    }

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
        let strategy = self.preferences.git_pull;
        self.git.pushing = matches!(
            action,
            Action::Push(_) | Action::Commit { push: Some(_), .. }
        );
        if let Some(dialog) = &mut self.git.push_dialog
            && matches!(action, Action::Push(_) | Action::Pull { .. })
        {
            dialog.start();
        }
        let filter = self.git.history_filter();
        std::thread::spawn(move || {
            let mut log = String::new();
            let (outcome, done) = match &action {
                Action::Refresh | Action::OpenPush => (Ok(()), None),
                Action::Discard(change) => (discard(&root, change), None),
                Action::StageMany(changes) => (stage_many(&root, changes), None),
                Action::UnstageMany(changes) => (unstage_many(&root, changes), None),
                Action::Commit {
                    message,
                    amend,
                    stage,
                    pull: pull_first,
                    push: published,
                } => run_commit(
                    &root,
                    message,
                    *amend,
                    stage,
                    pull_first.then_some(strategy),
                    *published,
                    &mut log,
                ),
                Action::Push(options) => (
                    logged(remote::push_with(&root, options), &mut log),
                    Some(Done::Push),
                ),
                Action::Pull { strategy, from } => (
                    logged(remote::pull_with(&root, *strategy, from.as_ref()), &mut log),
                    Some(Done::Pull),
                ),
                Action::StashSave { message, untracked } => {
                    (stash::save(&root, message, *untracked), Some(Done::Stashed))
                }
                Action::StashApply { index, pop } => {
                    (stash::apply(&root, *index, *pop), Some(Done::Applied))
                }
                Action::StashDrop(index) => (stash::drop_stash(&root, *index), Some(Done::Dropped)),
                Action::StashBranch { index, name } => {
                    (stash::branch(&root, *index, name), Some(Done::Switched))
                }
                Action::Checkout(branch) => (stash::checkout(&root, branch), Some(Done::Switched)),
                Action::Branch(job) => (
                    branches::run_job(&root, job),
                    Some(Done::Branch(job.done())),
                ),
                Action::Rewrite(job) => (
                    rewrite::run_job(&root, job),
                    Some(Done::Rewrote(job.kind())),
                ),
                Action::Operation(kind, step) => (
                    operation::run_step(&root, *kind, *step),
                    Some(Done::Operation),
                ),
                Action::Hunk { patch, action } => (apply_hunk(&root, patch, *action), None),
                Action::Move {
                    patch,
                    action,
                    undo,
                } => (
                    apply_hunk(&root, patch, *action),
                    Some(if *undo { Done::Undone } else { Done::Moved }),
                ),
            };
            let done = done.filter(|done| outcome.is_ok() || *done == Done::Commit);
            let _ = sender.send((
                status(&root),
                outcome.err(),
                done,
                history::load(&root, limit, &filter),
                stash::list(&root).unwrap_or_default(),
                log,
                branches::list(&root).unwrap_or_default(),
            ));
            ctx.request_repaint();
        });
        self.git.job = Some(receiver);
    }

    fn open_diff(&mut self, change: &Change, place: Place, ctx: &Context) {
        self.open_diff_with(change, place, false, ctx);
    }

    /// Open the diff of a change. With `fallback`, a diff that turns out empty (its last hunk was
    /// just staged) is replaced by the same file's diff in the other place.
    fn open_diff_with(&mut self, change: &Change, place: Place, fallback: bool, ctx: &Context) {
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
            let head = self::head(&root).unwrap_or_default();
            if let Some(text) = unsaved {
                let result = unsaved_diff(&root, &change.path, place, &text)
                    .map(|diff| diff.with_origin(&change, place, true, &head));
                let _ = sender.send(result);
                ctx.request_repaint();
                return;
            }
            let mut result = shown_diff(&root, &change, place, &head);
            if fallback && matches!(&result, Ok(diff) if diff.files.is_empty()) {
                let other = if place == Place::Staged {
                    Place::Work
                } else {
                    Place::Staged
                };
                let moved = Change {
                    mark: 'M',
                    ..change.clone()
                };
                if let Ok(next) = shown_diff(&root, &moved, other, &head)
                    && !next.files.is_empty()
                {
                    result = Ok(next);
                }
            }
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.git.diff_job = Some(receiver);
    }

    /// Open the Git panel and a file's diff, once the status has said how the file changed.
    pub(crate) fn show_changes_diff(&mut self, path: &Path, ctx: &Context) {
        self.sidebar = super::Sidebar::Git;
        self.git.wanted = true;
        self.git.pending_diff = Some(path.to_path_buf());
        self.open_pending_diff(ctx);
    }

    fn open_pending_diff(&mut self, ctx: &Context) {
        if !self.git.loaded || self.git.job.is_some() {
            return;
        }
        let Some(path) = self.git.pending_diff.take() else {
            return;
        };
        let Some(status) = &self.git.status else {
            return;
        };
        let found = status
            .work
            .iter()
            .find(|change| change.path == path)
            .map(|change| (change.clone(), Place::Work))
            .or_else(|| {
                status
                    .staged
                    .iter()
                    .find(|change| change.path == path)
                    .map(|change| (change.clone(), Place::Staged))
            });
        if let Some((change, place)) = found {
            self.open_diff(&change, place, ctx);
        }
    }

    pub(crate) fn stage_changes(&mut self, changes: Vec<Change>, ctx: &Context) {
        self.run_git(Action::StageMany(changes), ctx);
    }

    /// Say what a finished git action did, and refresh what it changed.
    fn git_done(&mut self, done: Option<Done>, ctx: &Context) {
        match done {
            Some(Done::Commit | Done::CommitPush) => {
                self.git.message.clear();
                self.git.amend = false;
                self.status = if done == Some(Done::CommitPush) {
                    t!("git.status.committed_pushed").into_owned()
                } else {
                    t!("git.status.committed").into_owned()
                };
            }
            Some(Done::Push) => self.status = t!("git.status.pushed").into_owned(),
            Some(Done::Stashed) => {
                self.git.stash_message.clear();
                self.status = t!("git.status.stashed").into_owned();
                self.reload_open_tabs();
            }
            Some(Done::Applied) => {
                self.status = t!("git.status.stash_applied").into_owned();
                self.reload_open_tabs();
            }
            Some(Done::Dropped) => self.status = t!("git.status.stash_dropped").into_owned(),
            Some(Done::Switched) => {
                self.status = t!("git.status.switched").into_owned();
                self.reload_open_tabs();
            }
            Some(Done::Operation) => self.operation_done(ctx),
            Some(Done::Rewrote(kind)) => self.rewrite_done(kind),
            Some(Done::Branch(kind)) => self.branch_done(kind),
            Some(Done::Pull) => {
                self.status = t!("git.status.pulled").into_owned();
                self.reload_open_tabs();
            }
            Some(done @ (Done::Moved | Done::Undone)) => {
                self.finish_move(done == Done::Undone, ctx);
            }
            None => {}
        }
    }

    pub(super) fn poll_git(&mut self, ctx: &Context) {
        let focused = ctx.input(|input| input.focused);
        if focused && !self.git.focused && self.git.loaded {
            self.git.wanted = true;
        }
        self.git.focused = focused;
        if let Some(reply) = self.git.job.as_ref().and_then(|job| match job.try_recv() {
            Ok(reply) => Some(reply),
            Err(TryRecvError::Disconnected) => Some((
                Ok(None),
                None,
                None,
                Ok((Vec::new(), Vec::new())),
                Vec::new(),
                String::new(),
                Vec::new(),
            )),
            Err(TryRecvError::Empty) => None,
        }) {
            self.git.job = None;
            self.git.loaded = true;
            let (result, error, done, history, stashes, log, listed) = reply;
            let pushed = std::mem::take(&mut self.git.pushing);
            let committed = matches!(done, Some(Done::Commit | Done::CommitPush));
            let error = self.route_remote_result(pushed, committed, error, log);
            self.git.stashes = stashes;
            self.git.branch_tab.listed(listed);
            self.git.stash_files.clear();
            self.git.compare_files = None;
            self.git.stash_open = self
                .git
                .stash_open
                .filter(|index| *index < self.git.stashes.len());
            match history {
                Ok((rows, branches)) => self.show_history(rows, branches),
                Err(error) => self.git.history_error = Some(error),
            }
            match result {
                Ok(status) => {
                    if let (Some(workspace), Some(status)) = (&mut self.workspace, &status) {
                        workspace.branch.clone_from(&status.branch);
                    }
                    if status.as_ref().is_none_or(|status| {
                        status.operation.is_none() && status.conflicts.is_empty()
                    }) {
                        self.git.settled.clear();
                    }
                    self.git.status = status;
                    self.git.error = error;
                }
                Err(error) => self.git.error = Some(error),
            }
            self.git_done(done, ctx);
            // A move that failed leaves nothing to undo or to show again.
            self.git.moving = None;
            if let Some((change, place)) = self.git.reopen.take() {
                self.open_diff_with(&change, place, true, ctx);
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
        if self.git.job.is_none()
            && let Some(event) = self.git.queued_move.take()
        {
            self.move_event(&event, ctx);
        }
        if self.git.job.is_none() && std::mem::take(&mut self.git.wanted) {
            self.run_git(Action::Refresh, ctx);
        }
        self.open_pending_diff(ctx);
        self.open_first_conflict();
        if let Some(result) = self
            .git
            .diff_job
            .as_ref()
            .and_then(|job| job.try_recv().ok())
        {
            self.git.diff_job = None;
            match result {
                Ok(diff) => {
                    self.git.set_diff(diff);
                    self.show_tool(tools::Tool::Diff);
                }
                Err(error) => self.status = format!("Git: {error}"),
            }
        }
        self.poll_history_detail(ctx);
        self.poll_side();
    }

    /// Take a freshly loaded history; the author filter offers the authors it holds.
    fn show_history(&mut self, rows: Vec<history::Row>, branches: Vec<String>) {
        if self.git.history_author.is_none() && self.git.history_file.is_none() {
            let mut seen = std::collections::HashSet::new();
            self.git.history_authors = rows
                .iter()
                .map(|row| row.commit.author.clone())
                .filter(|name| seen.insert(name.clone()))
                .collect();
        }
        self.git.history_head_line = history::head_line(&rows);
        self.git.history = rows;
        self.git.branches = branches;
        self.git.history_error = None;
    }

    /// Run a git action, but first show what the guard finds in a commit or push.
    fn guarded_git(&mut self, action: Action, ctx: &Context) {
        if matches!(action, Action::OpenPush) {
            self.open_push_dialog();
            return;
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let patch = match &action {
            Action::Commit { stage, .. } if !stage.is_empty() => Some(head_patch(&root)),
            Action::Commit { .. } => Some(staged_patch(&root)),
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
        let Some(window) = self.tool_window_with(tools::Tool::Diff, 0.0) else {
            return;
        };
        if self.git.diff.is_none() {
            return;
        }
        self.init_diff_look();
        self.git.view.look.layout = self.preferences.diff.layout;
        let caps = self.diff_caps();
        let mut events = Vec::new();
        window.show(ctx, |ui| {
            if let Some(diff) = &self.git.diff {
                events = self.git.view.show(ui, diff, caps);
            }
        });
        self.diff_events(events, ctx);
    }

    /// Take the look from the project when it keeps one, and from the preferences otherwise.
    fn init_diff_look(&mut self) {
        if self.git.view_ready {
            return;
        }
        self.git.view_ready = true;
        let project = self.workspace.as_ref().and_then(|w| w.settings.diff);
        self.git.view.look = project.unwrap_or(self.preferences.diff);
        self.git.view.keep = project.is_some();
    }

    /// Changed files in the order of the Changes list, for "File 3 / 8".
    fn diff_files(&self) -> Vec<(Change, Place)> {
        let Some(status) = &self.git.status else {
            return Vec::new();
        };
        let staged = status
            .staged
            .iter()
            .cloned()
            .map(|change| (change, Place::Staged));
        let work = status
            .changed()
            .into_iter()
            .chain(status.untracked())
            .map(|change| (change, Place::Work));
        staged.chain(work).collect()
    }

    /// What the open diff lets the person do with its hunks and its file.
    fn diff_caps(&self) -> diff_view::Caps {
        if let Some(diff) = self
            .git
            .diff
            .as_ref()
            .filter(|diff| diff.origin.is_none() && diff.sides.is_some())
        {
            return diff_view::Caps {
                file: self.compare_position(diff.path.as_deref()),
                move_changes: self.move_kind(),
                can_undo: !self.git.moves.is_empty(),
                ..diff_view::Caps::default()
            };
        }
        let Some((change, place, unsaved)) = self.git.diff.as_ref().and_then(|diff| {
            diff.origin
                .as_ref()
                .map(|(change, place)| (change.clone(), *place, diff.unsaved))
        }) else {
            return diff_view::Caps {
                move_changes: self.move_kind(),
                can_undo: !self.git.moves.is_empty(),
                ..diff_view::Caps::default()
            };
        };
        // A diff of unsaved text does not match the file on disk, so its hunks and file cannot be
        // staged or reverted; moving between files still works.
        let plain =
            !unsaved && change.original.is_none() && matches!(change.mark, 'M' | 'D' | 'T' | 'A');
        let tracked = plain && change.mark != 'A';
        let files = self.diff_files();
        let at = files
            .iter()
            .position(|(other, there)| other.path == change.path && *there == place);
        diff_view::Caps {
            move_changes: None,
            can_undo: false,
            stage_hunk: place == Place::Work && plain,
            unstage_hunk: place == Place::Staged && plain,
            revert_hunk: place == Place::Work && tracked,
            stage_file: match place {
                _ if unsaved => None,
                Place::Work => Some(false),
                Place::Staged => Some(true),
                Place::Head => None,
            },
            revert_file: place == Place::Work && tracked,
            file: at.map(|at| (at, files.len())),
        }
    }

    fn diff_events(&mut self, events: Vec<diff_view::Event>, ctx: &Context) {
        use diff_view::Event;
        for event in events {
            let Some((change, place)) = self.git.diff.as_ref().and_then(|diff| diff.origin.clone())
            else {
                match event {
                    Event::OpenFile => {
                        if let Some(path) =
                            self.git.diff.as_ref().and_then(|diff| diff.path.clone())
                        {
                            self.open_tab(&path);
                        }
                    }
                    Event::File(step) => self.compare_step(step, false, ctx),
                    Event::Neighbor(step) => self.compare_step(step, true, ctx),
                    Event::MoveHunk(_) | Event::MoveLines(_) | Event::MoveUndo => {
                        self.move_event(&event, ctx);
                    }
                    _ => {}
                }
                continue;
            };
            match event {
                Event::StageHunk(index) | Event::UnstageHunk(index) => {
                    let action = if matches!(event, Event::StageHunk(_)) {
                        HunkAction::Stage
                    } else {
                        HunkAction::Unstage
                    };
                    if let Some(patch) = self
                        .git
                        .diff
                        .as_ref()
                        .and_then(|diff| diff.hunk(index))
                        .map(crate::hunks::Hunk::patch)
                    {
                        self.git.reopen = Some((change, place));
                        self.run_git(Action::Hunk { patch, action }, ctx);
                    }
                }
                Event::RevertHunk(index) => {
                    self.git.confirm_hunk = self
                        .git
                        .diff
                        .as_ref()
                        .and_then(|diff| diff.hunk(index))
                        .map(|hunk| (hunk.patch(), change));
                }
                Event::StageFile => {
                    self.git.reopen = Some((change.clone(), place));
                    self.run_git(Action::StageMany(vec![change]), ctx);
                }
                Event::UnstageFile => {
                    self.git.reopen = Some((change.clone(), place));
                    self.run_git(Action::UnstageMany(vec![change]), ctx);
                }
                Event::RevertFile => self.git.confirm = Some(change),
                Event::OpenFile => self.open_tab(&change.path),
                Event::File(step) | Event::Neighbor(step) => {
                    let files = self.diff_files();
                    let at = files
                        .iter()
                        .position(|(other, there)| other.path == change.path && *there == place);
                    if let Some(next) = at
                        .and_then(|at| at.checked_add_signed(step))
                        .and_then(|next| files.get(next))
                    {
                        let (next, there) = next.clone();
                        if matches!(event, Event::Neighbor(_)) {
                            self.git.view.arrive = Some(step < 0);
                        }
                        self.open_diff(&next, there, ctx);
                    }
                }
                Event::Look { keep } => self.remember_look(keep),
                Event::MoveHunk(_)
                | Event::MoveLines(_)
                | Event::MoveSelected
                | Event::MoveUndo => {}
            }
        }
    }

    /// Read every open file again once the git action is done.
    pub(crate) fn reload_open_tabs(&mut self) {
        let open: Vec<PathBuf> = self.tabs.iter().map(|tab| tab.relative.clone()).collect();
        self.git.reload.extend(open);
    }

    /// Where the open diff can move its changes: into the working directory, or from a stash.
    fn move_kind(&self) -> Option<diff_view::Move> {
        let diff = self.git.diff.as_ref().filter(|diff| !diff.unsaved)?;
        match diff.source.as_deref()? {
            Source::Compare { from, to, change } => {
                if change.original.is_some() || !matches!(change.mark, 'M' | 'A' | 'D' | 'T') {
                    return None;
                }
                match (from, to) {
                    (stash::Rev::Ref(_), stash::Rev::Work) => {
                        Some(diff_view::Move::ToWork { work_left: false })
                    }
                    (stash::Rev::Work, stash::Rev::Ref(_)) => {
                        Some(diff_view::Move::ToWork { work_left: true })
                    }
                    _ => None,
                }
            }
            Source::Stash { .. } => Some(diff_view::Move::Apply),
        }
    }

    /// Move a hunk or lines of the open diff into the working directory, or take the last move
    /// back.
    fn move_event(&mut self, event: &diff_view::Event, ctx: &Context) {
        use diff_view::Event;
        if self.git.job.is_some() {
            self.git.queued_move.get_or_insert_with(|| event.clone());
            return;
        }
        let Some(kind) = self.move_kind() else { return };
        if matches!(*event, Event::MoveUndo) {
            if let Some(last) = self.git.moves.last() {
                let undo = last.undone();
                self.start_move(undo, true, ctx);
            }
            return;
        }
        let Some(diff) = &self.git.diff else { return };
        let Some(source) = diff.source.as_deref().cloned() else {
            return;
        };
        // A patch from the commit to the working directory goes into the working directory by
        // being taken back out of it.
        let reverse = matches!(kind, diff_view::Move::ToWork { work_left: false });
        let patch = match event {
            Event::MoveHunk(index) => diff.hunk(*index).map(crate::hunks::Hunk::patch),
            Event::MoveLines(lines) => {
                let mut picked: Vec<(&crate::hunks::Hunk, std::collections::HashSet<_>)> =
                    Vec::new();
                for (index, added, number) in lines {
                    let Some(hunk) = diff.hunk(*index) else {
                        continue;
                    };
                    match picked
                        .iter_mut()
                        .find(|(other, _)| std::ptr::eq(*other, hunk))
                    {
                        Some((_, chosen)) => {
                            chosen.insert((*added, *number));
                        }
                        None => picked.push((hunk, [(*added, *number)].into_iter().collect())),
                    }
                }
                crate::hunks::pick_patch(&picked, reverse)
            }
            _ => None,
        };
        let Some(patch) = patch else { return };
        let action = if reverse {
            HunkAction::Revert
        } else {
            HunkAction::Apply
        };
        self.start_move(
            Moved {
                patch,
                action,
                source,
            },
            false,
            ctx,
        );
    }

    fn start_move(&mut self, moved: Moved, undo: bool, ctx: &Context) {
        let path = match &moved.source {
            Source::Compare { change, .. } | Source::Stash { change, .. } => change.path.clone(),
        };
        if self
            .tabs
            .iter()
            .any(|tab| tab.relative == path && tab.dirty())
        {
            self.status = t!("diff.move_unsaved", path = path.display()).into_owned();
            return;
        }
        self.git.reload.push(path);
        self.git.moving = Some((moved.clone(), undo));
        self.run_git(
            Action::Move {
                patch: moved.patch,
                action: moved.action,
                undo,
            },
            ctx,
        );
    }

    /// A move or an undo went through: keep it for undoing, and show the diff again.
    fn finish_move(&mut self, undone: bool, ctx: &Context) {
        let Some((moved, _)) = self.git.moving.take() else {
            return;
        };
        if undone {
            self.git.moves.pop();
            self.status = t!("diff.move_undone").into_owned();
        } else {
            self.status = t!("diff.moved").into_owned();
            self.git.moves.push(moved.undone().undone());
        }
        match moved.source {
            Source::Compare { change, .. } => self.open_compare_diff(change, ctx),
            Source::Stash { index, change } => self.open_stash_diff(index, change, ctx),
        }
    }

    /// Keep how the diff is drawn: in the project when it asks to, and otherwise as the default.
    fn remember_look(&mut self, keep: Option<bool>) {
        let look = self.git.view.look;
        // Inline or side by side is the same everywhere and for every project.
        if look.layout != self.preferences.diff.layout {
            self.preferences.diff.layout = look.layout;
            self.save_preferences();
        }
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        match keep {
            Some(true) => workspace.settings.diff = Some(look),
            Some(false) => {
                workspace.settings.diff = None;
                self.git.view.look = self.preferences.diff;
            }
            None if self.git.view.keep => workspace.settings.diff = Some(look),
            None => {
                self.preferences.diff = look;
                self.save_preferences();
                return;
            }
        }
        let path = workspace.root().join(".neruvik/config.json");
        if let Err(error) = workspace::write_json(&path, &workspace.settings) {
            self.status = format!("Git: {error}");
        }
    }

    pub(super) fn hunk_window(&mut self, ctx: &Context) {
        let Some((_, change)) = self.git.confirm_hunk.clone() else {
            return;
        };
        let mut decision = None;
        egui::Window::new(t!("diff.revert_title"))
            .id(egui::Id::unique("revert_hunk"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(t!("diff.revert_body", path = change.path.display()));
                ui.horizontal(|ui| {
                    if ui
                        .button(RichText::new(t!("diff.revert_confirm")).color(pal().error))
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
                if let Some((patch, change)) = self.git.confirm_hunk.take() {
                    self.git.reload.push(change.path.clone());
                    self.git.reopen = Some((change, Place::Work));
                    self.run_git(
                        Action::Hunk {
                            patch,
                            action: HunkAction::Revert,
                        },
                        ctx,
                    );
                }
            }
            Some(false) => self.git.confirm_hunk = None,
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    fn branch_filter(name: &str) -> history::Filter {
        history::Filter {
            branch: Some(name.to_owned()),
            ..history::Filter::default()
        }
    }

    use super::*;
    use std::time::{Duration, Instant};

    pub(super) fn change(path: &str, mark: char) -> Change {
        Change {
            path: path.into(),
            original: None,
            mark,
        }
    }

    /// `git init` that keeps line endings as the test writes them, whatever the
    /// machine's `core.autocrlf` (Git for Windows sets it to true).
    pub(super) fn init_repo(root: &Path, args: &[&str]) {
        git_in(root, &[&["init", "-q"], args].concat());
        git_in(root, &["config", "core.autocrlf", "false"]);
    }

    pub(super) fn git_in(root: &Path, args: &[&str]) {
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

    pub(super) fn diff_cached(root: &Path) -> String {
        let mut command = git(root);
        command.args(["diff", "--cached", "--no-color"]);
        String::from_utf8_lossy(&run(command, &[]).unwrap()).into_owned()
    }

    pub(super) fn git_output(root: &Path, args: &[&str]) -> String {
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
        let side = history::parse(&log(root, 10, &branch_filter("side")).unwrap());
        assert_eq!(side.len(), 1);
        assert_eq!(side[0].subject, "first");
        let all = history::parse(&log(root, 1, &history::Filter::default()).unwrap());
        assert_eq!(all.len(), 1);
        let (rows, _) = history::load(root, 10, &branch_filter("gone")).unwrap();
        assert_eq!(rows.len(), 2);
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
