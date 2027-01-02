//! Pull requests and merge requests: the panel that lists them, and the page on which one is read,
//! commented and judged.

use super::{
    App, Context, HashMap, Operation, Path, PathBuf, Receiver, TryRecvError, Ui, Value, agent,
    gitlab, language, mpsc, tools, workspace,
};
use crate::diff_view::Layout;
use crate::preview::{Answer, Place};
use egui_commonmark::CommonMarkCache;
use std::collections::HashSet;
use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use syntect::highlighting::Theme;
use syntect::parsing::SyntaxSet;

mod assist;
mod boxes;
mod changes;
mod files;
mod finish;
mod kept;
mod list;
mod model;
mod page;
mod parts;
mod send;
mod talk;
#[cfg(test)]
mod tests;

use files::File;
pub(crate) use files::{Changed, changed, patch_of};
use finish::{Ends, Finish};
pub use kept::{Kept, Memory, Pending, Spot};
pub use model::{
    Author, Check, Conversation, DiffLine, LineComment, Note, PullRequest, Side, comments,
    parse_diff, thread_states,
};
#[cfg(test)]
pub use model::{Ci, ci, threads};
use send::{Request, Sending};

pub(crate) fn gh(root: &Path, args: &[String]) -> Result<String, String> {
    cli(root, "gh", args, None)
}

pub(crate) fn glab(root: &Path, args: &[String]) -> Result<String, String> {
    cli(root, "glab", args, None)
}

fn cli(root: &Path, program: &str, args: &[String], input: Option<&str>) -> Result<String, String> {
    use std::process::Stdio;
    let run = || {
        let mut child = workspace::tool(program)
            .args(args)
            .current_dir(root)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            // A program that ends before it has read everything says why on its own.
            let _ = stdin.write_all(input.as_bytes());
        }
        child.wait_with_output()
    };
    let output = run().map_err(|error| {
        if program == "glab" {
            t!("review.error.glab", error = error).into_owned()
        } else {
            t!("review.error.gh", error = error).into_owned()
        }
    })?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let error = String::from_utf8_lossy(&output.stderr);
        Err(error
            .lines()
            .filter(|line| {
                !line.trim().is_empty() && !line.starts_with("hint:") && !line.starts_with("  ")
            })
            .take(3)
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

const THREADS: &str = "query($owner:String!,$repo:String!,$n:Int!){repository(owner:$owner,name:$repo){pullRequest(number:$n){reviewThreads(first:100){nodes{id isResolved comments(first:1){nodes{databaseId}}}}}}}";

pub(crate) fn remote_forge(root: &Path) -> gitlab::Forge {
    workspace::tool("git")
        .args(["remote", "get-url", "origin"])
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map_or(gitlab::Forge::GitHub, |output| {
            gitlab::Forge::from_remote(String::from_utf8_lossy(&output.stdout).trim())
        })
}

enum Kind {
    List,
    Details(u64),
    Discussions(u64),
    Threads(u64),
    Diff(u64),
    Comments(u64),
    Conversation(u64),
    /// Something small was done: what to say about it.
    Posted(u64, String),
    /// A reply to the thread with this root.
    Replied(u64, u64),
    /// The verdict, and how many of the comments went out: a forge that takes them one by one
    /// can stop halfway.
    Sent(u64, Arc<AtomicUsize>),
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Changes,
    Comments,
}

/// What a comment that is being written will be.
#[derive(Clone, Debug, PartialEq)]
enum What {
    New(Spot),
    /// One of those that wait, or of the drafts of the agent, by its place.
    Pending(usize),
    Draft(usize),
}

struct Writing {
    what: What,
    text: String,
    /// The field takes the keyboard once.
    focus: bool,
}

/// What to bring into view: a file, or a line of it.
#[derive(Clone, Copy)]
struct Jump {
    file: usize,
    item: Option<usize>,
    again: bool,
}

impl Jump {
    fn to(file: usize, item: Option<usize>) -> Self {
        Self {
            file,
            item,
            again: true,
        }
    }

    /// What was above it may have another height than was guessed, so it is done twice.
    fn again(self) -> Option<Self> {
        self.again.then_some(Self {
            again: false,
            ..self
        })
    }
}

/// What a line of the diff asks for besides a comment.
#[derive(Clone, Debug, PartialEq)]
pub enum LineAction {
    Open(String, u32),
    Trace(String, u32),
    Propose {
        path: String,
        line: u32,
        notes: Vec<String>,
    },
}

/// What the page asks of the app.
enum Act {
    /// The pull request in the browser.
    Web,
    Refresh,
    /// What is kept of the review changed.
    Keep,
    Line(LineAction),
    Place(Place),
    Reply(u64, String),
    /// A thread is settled, or open again.
    Settle(String, bool),
    Assist(assist::Click),
}

/// What the page is drawn with, and what it asks for.
struct Scene<'a> {
    syntax: &'a SyntaxSet,
    theme: &'a Theme,
    cache: &'a mut CommonMarkCache,
    root: Option<&'a Path>,
    /// The files of the project, which a comment can lead to.
    files: &'a [PathBuf],
    forge: gitlab::Forge,
    lab: bool,
    /// Something is being sent.
    busy: bool,
    error: Option<String>,
    acts: Vec<Act>,
}

pub struct Review {
    pull: PullRequest,
    diff: Option<Result<Vec<DiffLine>, String>>,
    files: Vec<File>,
    comments: Vec<LineComment>,
    conversation: Conversation,
    resolved: HashMap<u64, (String, bool)>,
    /// GitLab discussion ids by the id of their first note.
    discussions: HashMap<u64, String>,
    /// The agent's review, as drafts.
    assist: assist::Assist,
    /// The comments that wait for the verdict, its text and the files that were viewed.
    kept: Kept,
    /// The pull request has commits that this diff does not.
    newer: bool,
    page: Page,
    layout: Layout,
    writing: Option<Writing>,
    replies: HashMap<u64, String>,
    /// The settled threads that are shown whole.
    unfolded: HashSet<u64>,
    /// Files whose card the person opened or folded, against what it is on its own.
    folds: HashMap<String, bool>,
    bodies: HashMap<String, Answer>,
    /// How far the lines are moved aside.
    aside: f32,
    jump: Option<Jump>,
    /// The change that was stepped to: its file and its first item.
    current: Option<(usize, usize)>,
    /// The file at the top of the page.
    top: usize,
    /// The file that was gone to, and how far the page was scrolled then: it is the one at the
    /// top, even where the page ends before it can be, until the page is scrolled again.
    held: Option<(usize, f32)>,
    finish: Option<Finish>,
    /// Asks whether the comments are to be removed.
    clearing: bool,
}

impl Review {
    fn new(pull: PullRequest, kept: Kept, layout: Layout) -> Self {
        Self {
            pull,
            diff: None,
            files: Vec::new(),
            comments: Vec::new(),
            conversation: Conversation::default(),
            resolved: HashMap::new(),
            discussions: HashMap::new(),
            assist: assist::Assist::default(),
            kept,
            newer: false,
            page: Page::Changes,
            layout,
            writing: None,
            replies: HashMap::new(),
            unfolded: HashSet::new(),
            folds: HashMap::new(),
            bodies: HashMap::new(),
            aside: 0.0,
            jump: None,
            current: None,
            top: 0,
            held: None,
            finish: None,
            clearing: false,
        }
    }

    fn set_diff(&mut self, result: Result<String, String>) {
        if let Ok(text) = &result {
            self.files = files::files(text);
        }
        self.diff = Some(result.map(|text| parse_diff(&text)));
    }

    fn viewed(&self, file: &File) -> bool {
        self.kept.viewed.get(&file.path) == Some(&file.print)
    }

    fn view(&mut self, file: &File, viewed: bool) {
        if viewed {
            let print = file.print.clone();
            self.kept.viewed.insert(file.path.clone(), print);
        } else {
            self.kept.viewed.remove(&file.path);
        }
        self.folds.remove(&file.path);
    }

    /// A file that was viewed is folded, unless the person opened it again.
    fn folded(&self, file: &File) -> bool {
        let chosen = self.folds.get(&file.path).copied();
        chosen.unwrap_or_else(|| self.viewed(file))
    }

    fn unfold(&mut self, file: &File, open: bool) {
        self.folds.insert(file.path.clone(), !open);
    }

    fn writes(&self, what: &What) -> bool {
        let writing = self.writing.as_ref();
        writing.is_some_and(|writing| writing.what == *what)
    }

    fn write(&mut self, what: What, text: String) {
        self.writing = Some(Writing {
            what,
            text,
            focus: true,
        });
    }

    /// Opens the field below a line. What was typed for another line goes along.
    fn write_at(&mut self, spot: Spot) {
        let typed = self.writing.take().filter(|writing| {
            matches!(writing.what, What::New(_)) && !writing.text.trim().is_empty()
        });
        self.write(
            What::New(spot),
            typed.map_or_default(|writing| writing.text),
        );
    }

    /// The file and the item of a line of the new version.
    fn right_line(&self, path: &str, line: u32) -> Option<(usize, usize)> {
        self.place(path, Side::Right, line)
    }

    fn place(&self, path: &str, side: Side, line: u32) -> Option<(usize, usize)> {
        let file = self.files.iter().position(|file| file.path == path)?;
        Some((file, self.files[file].place(side, line)?))
    }

    fn place_of(&self, comment: &LineComment) -> Option<(usize, usize)> {
        self.place(
            &comment.path,
            comment.side.unwrap_or_default(),
            comment.line?,
        )
    }

    /// Makes a draft of the agent a comment that waits for the verdict.
    fn take_draft(&mut self, index: usize) {
        let draft = self.assist.drafts.remove(index);
        self.writing = None;
        let spot = self
            .right_line(&draft.path, draft.line)
            .and_then(|(file, item)| self.files[file].spot(item, Side::Right));
        self.kept.pending.push(Pending {
            spot: spot.unwrap_or(Spot {
                path: draft.path,
                line: draft.line,
                ..Spot::default()
            }),
            body: draft.body,
        });
    }

    /// How many comments are on lines that the changes no longer have.
    fn lost(&self) -> usize {
        let lost = |pending: &&Pending| {
            let spot = &pending.spot;
            self.place(&spot.path, spot.side, spot.line).is_none()
        };
        self.kept.pending.iter().filter(lost).count()
    }

    /// Goes to the next or the previous change, over the files that are folded.
    fn step(&mut self, by: isize) {
        let changes: Vec<(usize, usize)> = self
            .files
            .iter()
            .enumerate()
            .filter(|(_, file)| !self.folded(file))
            .flat_map(|(at, file)| file.changes().map(move |item| (at, item)))
            .collect();
        // Without one that was stepped to, the file at the top is where the person is.
        let current = self.current.filter(|(file, _)| file.abs_diff(self.top) < 2);
        let next = match (by > 0, current) {
            (true, Some(current)) => changes.iter().find(|place| **place > current),
            (true, None) => changes.iter().find(|(file, _)| *file >= self.top),
            (false, Some(current)) => changes.iter().rfind(|place| **place < current),
            (false, None) => changes.iter().rfind(|(file, _)| *file < self.top),
        };
        if let Some(&(file, item)) = next.or(self.current.as_ref()) {
            self.current = Some((file, item));
            self.jump = Some(Jump::to(file, Some(item)));
        }
    }

    /// Takes over what the list says about the pull request, unless it has other commits.
    fn follow(&mut self, pulls: &[PullRequest]) {
        let Some(pull) = pulls.iter().find(|pull| pull.number == self.pull.number) else {
            return;
        };
        self.newer = pull.head_ref_oid != self.pull.head_ref_oid;
        if !self.newer {
            let refs = self.pull.diff_refs.take();
            self.pull = pull.clone();
            self.pull.diff_refs = refs;
        }
    }
}

#[derive(Default)]
pub struct Panel {
    forge: Option<gitlab::Forge>,
    pulls: Option<Result<Vec<PullRequest>, String>>,
    pub review: Option<Review>,
    /// The reviews that have no verdict yet.
    pub(crate) memory: Memory,
    search: String,
    layout: Option<Layout>,
    jobs: Vec<(Waits, Receiver<Brought>)>,
    /// What went wrong last.
    message: Option<String>,
}

/// What a job brings: what it asked, and the answer or the error.
type Brought = (Kind, Result<String, String>);

/// What a job is for, as far as the page has to know while it runs.
#[derive(Clone, Copy, PartialEq)]
enum Waits {
    List,
    Sends,
    Reads,
}

impl Kind {
    fn waits(&self) -> Waits {
        match self {
            Self::List => Waits::List,
            Self::Posted(..) | Self::Replied(..) | Self::Sent(..) => Waits::Sends,
            _ => Waits::Reads,
        }
    }
}

impl Panel {
    fn reads_list(&self) -> bool {
        self.jobs.iter().any(|(waits, _)| *waits == Waits::List)
    }

    fn sends(&self) -> bool {
        self.jobs.iter().any(|(waits, _)| *waits == Waits::Sends)
    }
}

impl App {
    fn forge(&self) -> gitlab::Forge {
        self.reviews.forge.unwrap_or_default()
    }

    fn forge_job(
        &mut self,
        kind: Kind,
        run: impl FnOnce(&Path) -> Result<String, String> + Send + 'static,
        ctx: &Context,
    ) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.reviews.jobs.push((kind.waits(), rx));
        // In a QA run the programs are stand-ins, which only this thread knows of.
        let tools = workspace::tools_dir();
        std::thread::spawn(move || {
            workspace::set_tools_dir(tools);
            let _ = tx.send((kind, run(&root)));
            ctx.request_repaint();
        });
    }

    fn gh_job(&mut self, kind: Kind, args: Vec<String>, ctx: &Context) {
        self.forge_job(kind, move |root| gh(root, &args), ctx);
    }

    fn glab_job(&mut self, kind: Kind, args: Vec<String>, ctx: &Context) {
        self.forge_job(kind, move |root| glab(root, &args), ctx);
    }

    /// Asks whichever forge the project uses.
    fn post(&mut self, kind: Kind, request: Request, ctx: &Context) {
        let program = self.program();
        self.reviews.message = None;
        self.forge_job(kind, move |root| ask(root, program, &request), ctx);
    }

    fn program(&self) -> &'static str {
        match self.forge() {
            gitlab::Forge::GitHub => "gh",
            gitlab::Forge::GitLab => "glab",
        }
    }

    /// Reads the list again. The one that is there stays until then.
    fn load_pulls(&mut self, ctx: &Context) {
        if matches!(self.reviews.pulls, Some(Err(_))) {
            self.reviews.pulls = None;
        }
        let forge = if let Some(forge) = self.reviews.forge {
            forge
        } else {
            let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
                return;
            };
            let forge = remote_forge(&root);
            self.reviews.forge = Some(forge);
            forge
        };
        if forge == gitlab::Forge::GitLab {
            self.forge_job(
                Kind::List,
                |root| {
                    let list = glab(root, &["api".into(), gitlab::LIST.into()])?;
                    let pipelines =
                        glab(root, &["api".into(), gitlab::PIPELINES.into()]).unwrap_or_default();
                    Ok(format!("{list}\0{pipelines}"))
                },
                ctx,
            );
            return;
        }
        self.gh_job(
            Kind::List,
            [
                "pr",
                "list",
                "--state",
                "open",
                "--limit",
                "50",
                "--json",
                "number,title,author,headRefName,headRefOid,baseRefName,updatedAt,isDraft,reviewDecision,statusCheckRollup,url",
            ]
            .map(str::to_owned)
            .to_vec(),
            ctx,
        );
    }

    fn open_review(&mut self, pull: PullRequest, ctx: &Context) {
        let number = pull.number;
        if self
            .reviews
            .review
            .as_ref()
            .is_some_and(|review| review.pull.number == number)
        {
            self.show_tool(tools::Tool::Review);
            return;
        }
        let kept = self.reviews.memory.of(number);
        let layout = self.reviews.layout.unwrap_or(self.preferences.diff.layout);
        self.reviews.message = None;
        let local = self.workspace.as_ref().and_then(|w| w.branch.clone());
        if local.is_some_and(|local| local != pull.head_ref_name) {
            let branch = &pull.head_ref_name;
            self.status = t!("review.status.elsewhere", branch = branch).into_owned();
        }
        self.reviews.review = Some(Review::new(pull, kept, layout));
        self.show_tool(tools::Tool::Review);
        if self.forge() == gitlab::Forge::GitLab {
            self.glab_job(
                Kind::Details(number),
                vec!["api".into(), gitlab::mr(number)],
                ctx,
            );
            self.forge_job(
                Kind::Diff(number),
                move |root| {
                    glab(
                        root,
                        &["api".into(), "--paginate".into(), gitlab::diffs(number)],
                    )
                    .and_then(|text| gitlab::unified(&text))
                },
                ctx,
            );
            self.load_comments(number, ctx);
            return;
        }
        self.gh_job(
            Kind::Diff(number),
            vec![
                "pr".into(),
                "diff".into(),
                number.to_string(),
                "--color".into(),
                "never".into(),
            ],
            ctx,
        );
        self.load_comments(number, ctx);
    }

    fn load_comments(&mut self, number: u64, ctx: &Context) {
        if self.forge() == gitlab::Forge::GitLab {
            self.glab_job(
                Kind::Discussions(number),
                vec![
                    "api".into(),
                    "--paginate".into(),
                    gitlab::discussions(number),
                ],
                ctx,
            );
            return;
        }
        self.gh_job(
            Kind::Comments(number),
            vec![
                "api".into(),
                "--paginate".into(),
                format!("repos/{{owner}}/{{repo}}/pulls/{number}/comments"),
            ],
            ctx,
        );
        self.gh_job(
            Kind::Threads(number),
            vec![
                "api".into(),
                "graphql".into(),
                "-f".into(),
                format!("query={THREADS}"),
                "-F".into(),
                "owner={owner}".into(),
                "-F".into(),
                "repo={repo}".into(),
                "-F".into(),
                format!("n={number}"),
            ],
            ctx,
        );
        self.gh_job(
            Kind::Conversation(number),
            vec![
                "pr".into(),
                "view".into(),
                number.to_string(),
                "--json".into(),
                "comments,reviews".into(),
            ],
            ctx,
        );
    }

    pub(super) fn poll_reviews(&mut self, ctx: &Context) {
        self.poll_assist();
        let mut done = Vec::new();
        self.reviews.jobs.retain(|(_, rx)| match rx.try_recv() {
            Ok(result) => {
                done.push(result);
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
        });
        for (kind, result) in done {
            self.reviewed(kind, result, ctx);
        }
    }

    /// Takes over what a job brought.
    fn reviewed(&mut self, kind: Kind, result: Result<String, String>, ctx: &Context) {
        let review = self.reviews.review.as_mut();
        let of = |number: u64| review.filter(|review| review.pull.number == number);
        match (kind, result) {
            (Kind::List, result) => self.take_list(result),
            (Kind::Details(number), Ok(text)) => {
                if let Some(review) = of(number)
                    && let Ok(value) = serde_json::from_str::<Value>(&text)
                {
                    let detail = gitlab::merge_request(&value, None);
                    review.pull.diff_refs = detail.diff_refs;
                    if !detail.status_check_rollup.is_empty() {
                        review.pull.status_check_rollup = detail.status_check_rollup;
                    }
                }
            }
            (Kind::Discussions(number), Ok(text)) => {
                if let Some(review) = of(number) {
                    let parsed = gitlab::parse_discussions(&text);
                    review.comments = parsed.comments;
                    review.resolved = parsed.resolved;
                    review.discussions = parsed.ids;
                    review.conversation = parsed.conversation;
                }
            }
            (Kind::Diff(number), result) => {
                if let Some(review) = of(number) {
                    review.set_diff(result);
                }
            }
            (Kind::Comments(number), Ok(text)) => {
                if let Some(review) = of(number) {
                    review.comments = comments(&text);
                }
            }
            (Kind::Threads(number), Ok(text)) => {
                if let Some(review) = of(number) {
                    review.resolved = thread_states(&text);
                }
            }
            (Kind::Conversation(number), Ok(text)) => {
                if let Some(review) = of(number) {
                    review.conversation = serde_json::from_str(&text).unwrap_or_default();
                }
            }
            (Kind::Posted(number, said), Ok(_)) => {
                self.status = said;
                self.load_comments(number, ctx);
            }
            (Kind::Replied(number, root), Ok(_)) => {
                if let Some(review) = of(number) {
                    review.replies.remove(&root);
                }
                self.status = t!("review.comment.added").into_owned();
                self.load_comments(number, ctx);
            }
            (Kind::Sent(number, count), result) => {
                self.sent(number, count.load(Ordering::Acquire), result, ctx);
            }
            // Whether a thread is settled is only an addition to it.
            (Kind::Details(_) | Kind::Threads(_), Err(_)) => {}
            (_, Err(error)) => self.reviews.message = Some(error),
        }
    }

    fn take_list(&mut self, result: Result<String, String>) {
        let gitlab = self.reviews.forge == Some(gitlab::Forge::GitLab);
        let pulls: Result<Vec<PullRequest>, String> = result.and_then(|text| {
            if gitlab {
                let (list, pipelines) = text.split_once('\0').unwrap_or((&text, ""));
                return gitlab::merge_requests(list, pipelines);
            }
            serde_json::from_str(&text)
                .map_err(|error| t!("review.error.list", error = error).into_owned())
        });
        if let (Ok(pulls), Some(review)) = (&pulls, &mut self.reviews.review) {
            review.follow(pulls);
        }
        self.reviews.pulls = Some(pulls);
    }

    /// The verdict was sent, or it was not: then what did not go out is still there.
    fn sent(&mut self, number: u64, count: usize, result: Result<String, String>, ctx: &Context) {
        let mut kept = self.reviews.memory.of(number);
        kept.pending.drain(..count.min(kept.pending.len()));
        let failed = result.is_err();
        if !failed {
            kept.pending.clear();
            kept.body.clear();
        }
        self.reviews.memory.keep(number, &kept);
        let review = self.reviews.review.as_mut();
        if let Some(review) = review.filter(|review| review.pull.number == number) {
            review.kept = kept;
            review.writing = None;
            match result {
                Ok(_) => review.finish = None,
                Err(error) => match &mut review.finish {
                    Some(finish) => finish.error = Some(error),
                    None => self.reviews.message = Some(error),
                },
            }
        } else if let Err(error) = result {
            self.status = error;
        }
        if !failed {
            self.status = t!("review.finish.sent").into_owned();
            self.load_pulls(ctx);
        }
        self.persist_session();
        self.load_comments(number, ctx);
    }

    /// Open a file of the reviewed change locally, warning when another branch is checked out.
    fn open_review_line(&mut self, path: &str, line: u32) -> bool {
        let Some(review) = &self.reviews.review else {
            return false;
        };
        let branch = review.pull.head_ref_name.clone();
        let local = self.workspace.as_ref().and_then(|w| w.branch.clone());
        let path = PathBuf::from(path);
        let exists = self
            .workspace
            .as_ref()
            .is_some_and(|w| w.root().join(&path).is_file());
        if !exists {
            self.status = t!(
                "review.status.missing_file",
                path = path.display().to_string(),
                branch = branch
            )
            .into_owned();
            return false;
        }
        self.open_at(
            &path,
            language::Position {
                line: line.saturating_sub(1) as usize,
                character: 0,
            },
        );
        let Some(index) = self.active.filter(|&i| self.tabs[i].relative == path) else {
            return false;
        };
        let tab = &mut self.tabs[index];
        if let Some(offset) = symbol_on_line(&tab.text, line.saturating_sub(1) as usize) {
            tab.view.cursor = offset;
            tab.jump_to(offset);
        }
        if local.as_deref() != Some(branch.as_str()) {
            self.status = t!(
                "review.status.other_branch",
                local = local.as_deref().unwrap_or("?"),
                branch = branch
            )
            .into_owned();
        }
        true
    }

    fn review_line_action(&mut self, action: LineAction, ctx: &Context) {
        match action {
            LineAction::Open(path, line) => {
                self.open_review_line(&path, line);
            }
            LineAction::Trace(path, line) => {
                if self.open_review_line(&path, line) {
                    self.request(Operation::CallHierarchy, ctx, false);
                }
            }
            LineAction::Propose { path, line, notes } => {
                let Some(review) = &self.reviews.review else {
                    return;
                };
                let sign = if self.forge() == gitlab::Forge::GitLab {
                    "MR !"
                } else {
                    "PR #"
                };
                self.prompt = review_prompt(
                    &format!("{sign}{} {}", review.pull.number, review.pull.title),
                    &path,
                    line,
                    &notes,
                );
                let chip = agent::Chip::File(PathBuf::from(&path));
                if !self.agent_chips.contains(&chip) {
                    self.agent_chips.push(chip);
                }
                self.agent_mode = agent::Mode::Propose;
                self.panels.show(crate::tool_windows::Panel::Agent);
                if self.open_review_line(&path, line) {
                    self.send_agent(ctx);
                }
            }
        }
    }

    /// The page of the pull request that is reviewed.
    pub(super) fn review_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(mut review) = self.reviews.review.take() else {
            return;
        };
        let forge = self.forge();
        let workspace = self.workspace.as_ref();
        let mut scene = Scene {
            syntax: &self.syntax,
            theme: &self.themes.themes["base16-ocean.dark"],
            cache: &mut self.markdown,
            root: workspace.map(crate::Workspace::root),
            files: workspace.map_or(&[], |workspace| &workspace.files),
            forge,
            lab: forge == gitlab::Forge::GitLab,
            busy: self.reviews.sends(),
            error: self.reviews.message.clone(),
            acts: Vec::new(),
        };
        page::show(ui, &mut review, &mut scene);
        let (acts, busy) = (scene.acts, scene.busy);
        self.reviews.layout = Some(review.layout);
        let lost = if review.finish.is_some() {
            review.lost()
        } else {
            0
        };
        let ends = review.finish.as_mut().and_then(|finish| {
            let ends = finish.show(ctx, &mut review.kept, (forge, busy, lost))?;
            // While it is sent the dialog stays, so that what is sent stays as it is.
            if busy {
                return None;
            }
            Some((ends, finish.verdict))
        });
        let mut keep = ends.is_some();
        if let Some((Ends::Close, _)) = ends {
            review.finish = None;
        }
        if review.clearing
            && let Some(answer) = clear_dialog(ctx, review.kept.pending.len())
        {
            review.clearing = false;
            if answer == crate::dialog::Answer::Confirm {
                review.kept.pending.clear();
                review.writing = None;
                keep = true;
            }
        }
        keep |= acts.iter().any(|act| matches!(act, Act::Keep));
        if keep {
            self.reviews.memory.keep(review.pull.number, &review.kept);
        }
        self.reviews.review = Some(review);
        if keep {
            self.persist_session();
        }
        if let Some((Ends::Send, verdict)) = ends {
            self.send_review(verdict, ctx);
        }
        for act in acts {
            self.act_on_review(act, ctx);
        }
    }

    fn act_on_review(&mut self, act: Act, ctx: &Context) {
        let Some(review) = &self.reviews.review else {
            return;
        };
        let number = review.pull.number;
        let lab = self.forge() == gitlab::Forge::GitLab;
        match act {
            Act::Keep => {}
            Act::Web => {
                let url = review.pull.url.clone();
                ctx.open_url(egui::OpenUrl::new_tab(url));
            }
            Act::Refresh => self.refresh_review(ctx),
            Act::Line(action) => self.review_line_action(action, ctx),
            Act::Place(place) => {
                let at = language::Position {
                    line: place.line.saturating_sub(1),
                    character: place.column.saturating_sub(1),
                };
                self.open_at(&place.file, at);
            }
            Act::Reply(root, body) => {
                let discussions = lab.then_some(&review.discussions);
                match send::reply(number, (root, &body), discussions) {
                    Ok(request) => self.post(Kind::Replied(number, root), request, ctx),
                    Err(error) => self.reviews.message = Some(error),
                }
            }
            Act::Settle(thread, settled) => {
                let said = if settled {
                    t!("review.thread.resolved")
                } else {
                    t!("review.thread.reopened")
                };
                let request = send::settle(lab, number, (&thread, settled));
                self.post(Kind::Posted(number, said.into_owned()), request, ctx);
            }
            Act::Assist(click) => self.assist_click(click, ctx),
        }
    }

    /// Reads the pull request again, with the commits that it has now.
    fn refresh_review(&mut self, ctx: &Context) {
        let Some(review) = self.reviews.review.take() else {
            return;
        };
        let pulls = self
            .reviews
            .pulls
            .as_ref()
            .and_then(|pulls| pulls.as_ref().ok());
        let pull = pulls
            .and_then(|pulls| pulls.iter().find(|pull| pull.number == review.pull.number))
            .cloned()
            .unwrap_or(review.pull);
        self.open_review(pull, ctx);
        if let Some(opened) = &mut self.reviews.review {
            // What was typed but not added yet goes along, and what the agent wrote.
            let draft = |writing: &Writing| matches!(writing.what, What::Draft(_));
            if review.assist.busy() {
                opened.writing = review.writing.filter(|writing| !draft(writing));
            } else {
                opened.writing = review.writing;
                opened.assist = review.assist;
            }
            opened.replies = review.replies;
            opened.page = review.page;
        }
        self.load_pulls(ctx);
    }

    fn send_review(&mut self, verdict: send::Verdict, ctx: &Context) {
        let forge = self.forge();
        let Some(review) = &mut self.reviews.review else {
            return;
        };
        let sending = match forge {
            gitlab::Forge::GitHub => Ok(send::to_github(&review.pull, &review.kept, verdict)),
            gitlab::Forge::GitLab => send::to_gitlab(&review.pull, &review.kept, verdict),
        };
        let Sending {
            comments,
            requests,
            last,
        } = match sending {
            Ok(sending) => sending,
            Err(error) => {
                if let Some(finish) = &mut review.finish {
                    finish.error = Some(error);
                }
                return;
            }
        };
        let number = review.pull.number;
        if let Some(finish) = &mut review.finish {
            finish.error = None;
        }
        let program = self.program();
        let count = Arc::new(AtomicUsize::new(0));
        let done = Arc::clone(&count);
        self.forge_job(
            Kind::Sent(number, count),
            move |root| {
                for (at, request) in requests.iter().enumerate() {
                    ask(root, program, request)?;
                    done.store((at + 1).min(comments), Ordering::Release);
                }
                if let Some(last) = &last {
                    let _ = ask(root, program, last);
                }
                Ok(String::new())
            },
            ctx,
        );
    }

    /// What the tab of the review is called.
    pub(super) fn review_title(&self) -> Option<String> {
        let pull = &self.reviews.review.as_ref()?.pull;
        let sign = if self.forge() == gitlab::Forge::GitLab {
            "!"
        } else {
            "#"
        };
        Some(format!("{sign}{} {}", pull.number, pull.title))
    }
}

fn ask(root: &Path, program: &str, request: &Request) -> Result<String, String> {
    cli(root, program, &request.args, request.input.as_deref())
}

fn clear_dialog(ctx: &Context, count: usize) -> Option<crate::dialog::Answer> {
    let title = t!("review.clear.title");
    crate::dialog::Confirm::new("review-clear", title, t!("review.clear.action"))
        .danger()
        .show(ctx, |ui| {
            ui.label(crate::i18n::plural("review.clear.about", count));
        })
}

/// Byte offset of the first called or declared name on a line, else its first non-blank character.
pub fn symbol_on_line(text: &str, line: usize) -> Option<usize> {
    let start = text
        .split_inclusive('\n')
        .take(line)
        .map(str::len)
        .sum::<usize>();
    let content = text[start..].lines().next()?;
    let call = regex::Regex::new(r"([\p{L}_$][\p{L}\p{N}_]*)\s*[(<]").ok()?;
    let keywords = [
        "if", "for", "while", "match", "switch", "return", "fn", "function", "catch", "new",
    ];
    let at = call
        .captures_iter(content)
        .filter_map(|caps| caps.get(1))
        .find(|name| !keywords.contains(&name.as_str().trim_start_matches('$')))
        .map(|name| name.start())
        .or_else(|| content.find(|c: char| !c.is_whitespace()))?;
    // Editor offsets count characters.
    Some(text[..start + at].chars().count())
}

pub fn review_prompt(change: &str, path: &str, line: u32, notes: &[String]) -> String {
    let mut prompt = format!(
        "Review of {change}: fix the code in {path} around line {line}. Write your answer in {}.",
        crate::i18n::answer_language()
    );
    if notes.is_empty() {
        prompt.push_str(" Suggest a fix for this spot.");
    } else {
        prompt.push_str(" Take into account the notes from the review thread:\n");
        for note in notes {
            prompt.push_str(&format!("- {note}\n"));
        }
    }
    prompt
}
