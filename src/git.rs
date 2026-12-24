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
mod diff;
mod diff_sides;
mod diff_window;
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
use diff::shown_diff;
pub use diff::{Diff, Moved, Source, patch_diff, texts_diff, unsaved_diff};
#[cfg(test)]
use remote::Failure;
pub use remote::{PullStrategy, PushOptions};
pub use snapshot::{
    HunkAction, IndexEdit, apply_hunk, edit_index, restore_snapshot, revert_patch, snapshot,
    snapshot_changes, snapshot_diff, snapshot_patch,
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

pub(crate) fn remote(root: &Path, args: &[&str]) -> Result<(), String> {
    let mut command = git(root);
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")
        .args(args);
    run(command, &[]).map(drop)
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
    /// Replace lines of a file in the index, to stage or unstage one change.
    Index {
        path: PathBuf,
        edit: IndexEdit,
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
    HistoryRead,
    Vec<stash::Stash>,
    String,
    Vec<branches::Branch>,
);

/// The commits and branches git listed, and what was asked for when it did.
struct HistoryRead {
    query: history::Query,
    result: Result<(Vec<history::Row>, Vec<String>), String>,
}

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
    /// The list was emptied for another choice of commits, which are not read yet.
    pub(crate) history_loading: bool,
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
    /// The running job only reads the repository, as after files changed.
    refreshing: bool,
    /// What the person asked for during such a reading; it starts right after it.
    queued: Option<Action>,
    /// The running job pushes, so its failure may be a rejected push.
    pushing: bool,
    /// The push dialog, while it is open.
    push_dialog: Option<push::Dialog>,
    /// What hooks printed, shown until dismissed.
    hook_output: Option<String>,
    diff_job: Option<Receiver<Result<Diff, String>>>,
    /// The running `diff_job` reads the open diff again, so its tab does not come to the front.
    diff_quiet: bool,
    followed: Option<diff_sides::Followed>,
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
    /// The files have to be listed again. Those listed before stay on screen until then.
    compare_stale: bool,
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
    pub fn history_query(&self) -> history::Query {
        history::Query {
            branch: self.history_branch.clone(),
            author: self.history_author.clone(),
            period: self.history_period,
            file: self.history_file.clone(),
        }
    }

    /// Whether a git command that the person asked for is running or about to. Reading the
    /// repository again does not count: what is asked for meanwhile waits for its end.
    pub fn busy(&self) -> bool {
        self.queued.is_some() || (self.job.is_some() && !self.refreshing)
    }

    /// A rebase, merge, cherry-pick or revert is waiting for its conflicts, so history cannot be
    /// changed. A running git command does not block: the job waits for it.
    pub fn blocked(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|status| status.operation.is_some())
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
            if matches!(action, Action::Refresh) {
                self.git.wanted = true;
            } else if self.git.refreshing {
                self.git.queued.get_or_insert(action);
            }
            return;
        }
        self.git.refreshing = matches!(action, Action::Refresh);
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
        let query = self.git.history_query();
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
                Action::Index { path, edit } => (edit_index(&root, path, edit), None),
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
                HistoryRead {
                    result: history::load(&root, limit, &query.filter()),
                    query,
                },
                stash::list(&root).unwrap_or_default(),
                log,
                branches::list(&root).unwrap_or_default(),
            ));
            ctx.request_repaint();
        });
        self.git.job = Some(receiver);
    }

    /// Show `diff` in the diff tab, staying at the same change when it is the same file again.
    pub(crate) fn set_diff(&mut self, diff: Diff) {
        self.line_up_diff(&diff);
        let same = self
            .git
            .diff
            .as_ref()
            .is_some_and(|old| old.path.is_some() && old.path == diff.path);
        self.git.view.opened(same);
        self.git.diff = Some(diff);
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
                let result = unsaved_diff(&root, &change.path, place, &text).map(|diff| {
                    diff.with_origin(&change, place, true, &head)
                        .with_unsaved_texts(&root, &text)
                });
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
        self.git.diff_quiet = false;
    }

    /// Open the Git panel and a file's diff, once the status has said how the file changed.
    pub(crate) fn show_changes_diff(&mut self, path: &Path, ctx: &Context) {
        self.panels.show(super::Sidebar::Git);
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
                HistoryRead {
                    query: self.git.history_query(),
                    result: Ok((Vec::new(), Vec::new())),
                },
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
            if self.git.stashes != stashes {
                self.git.stashes = stashes;
                self.git.stash_files.clear();
            }
            self.git.branch_tab.listed(listed);
            self.git.compare_stale = true;
            self.git.stash_open = self
                .git
                .stash_open
                .filter(|index| *index < self.git.stashes.len());
            self.take_history(history);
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
                Err(error) => {
                    if let Some(workspace) = &mut self.workspace {
                        workspace.branch = None;
                    }
                    self.git.error = Some(error);
                }
            }
            self.git_done(done, ctx);
            // A move that failed leaves nothing to undo or to show again.
            self.git.moving = None;
            // What was asked for meanwhile has still to run, and these belong to it.
            let waits = self.git.queued.is_some();
            if !waits && let Some((change, place)) = self.git.reopen.take() {
                self.open_diff_with(&change, place, true, ctx);
            }
            if !waits && let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) {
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
        if self.git.job.is_none()
            && let Some(action) = self.git.queued.take()
        {
            self.run_git(action, ctx);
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
                    // A diff that was closed while it was read again stays closed.
                    if !self.git.diff_quiet {
                        self.show_tool(tools::Tool::Diff);
                        self.set_diff(diff);
                    } else if self.git.diff.is_some() {
                        self.set_diff(diff);
                    }
                }
                Err(error) => self.status = format!("Git: {error}"),
            }
        }
        self.poll_history_detail(ctx);
        self.poll_side();
    }

    /// Show the history git listed, unless the person has chosen other commits meanwhile:
    /// then those are read, and what is on screen does not change twice.
    fn take_history(&mut self, history: HistoryRead) {
        if history.query != self.git.history_query() {
            self.git.wanted = true;
            return;
        }
        self.git.history_loading = false;
        match history.result {
            Ok((rows, branches)) => self.show_history(rows, branches),
            Err(error) => self.git.history_error = Some(error),
        }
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

    /// Read every open file again once the git action is done.
    pub(crate) fn reload_open_tabs(&mut self) {
        let open: Vec<PathBuf> = self.tabs.iter().map(|tab| tab.relative.clone()).collect();
        self.git.reload.extend(open);
    }
}

#[cfg(test)]
mod tests {
    pub(super) fn branch_filter(name: &str) -> history::Filter {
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
    fn what_is_asked_for_while_the_status_is_read_runs_after_it() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        init_repo(dir.path(), &[]);
        fs::write(dir.path().join("new.rs"), "")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(dir.path(), &ctx);
        app.run_git(Action::Refresh, &ctx);
        assert!(!app.git.busy(), "reading does not block the buttons");
        app.run_git(Action::StageMany(vec![change("new.rs", 'U')]), &ctx);
        assert!(app.git.busy());
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.git.busy() && Instant::now() < deadline {
            app.poll_git(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        let status = app.git.status.as_ref().expect("a status");
        assert_eq!(status.staged.len(), 1);
        Ok(())
    }

    #[test]
    fn compared_files_stay_listed_while_the_status_is_read_again() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        init_repo(dir.path(), &[]);
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(dir.path(), &ctx);
        app.git.compare_files = Some(Ok(stash::Listing::default()));
        app.run_git(Action::Refresh, &ctx);
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.git.job.is_some() && Instant::now() < deadline {
            app.poll_git(&ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.git.compare_files.is_some(), "a click still finds them");
        assert!(app.git.compare_stale, "and they are listed again");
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

    #[test]
    fn commits_read_for_an_earlier_choice_are_not_shown() {
        let row = |hash: &str| history::Row {
            commit: history::parse(&format!("{hash}\x1f\x1f\x1fAda\x1f1\x1fNote\x1e"))
                .pop()
                .unwrap(),
            stat: None,
            column: 0,
            top: Vec::new(),
            bottom: Vec::new(),
            width: 0,
        };
        let read = |query: &history::Query, hash: &str| HistoryRead {
            query: query.clone(),
            result: Ok((vec![row(hash)], Vec::new())),
        };
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        let project = app.git.history_query();
        app.take_history(read(&project, "old"));
        assert_eq!(app.git.history.len(), 1);

        app.open_file_history(Path::new("a.rs"));
        assert!(app.git.history.is_empty() && app.git.history_loading);
        app.git.wanted = false;
        app.take_history(read(&project, "old"));
        assert!(
            app.git.history.is_empty(),
            "these are not the file's commits"
        );
        assert!(app.git.wanted, "the file's commits are still to be read");

        let file = app.git.history_query();
        app.take_history(read(&file, "new"));
        assert_eq!(app.git.history[0].commit.hash, "new");
        assert!(!app.git.history_loading);
    }
}
