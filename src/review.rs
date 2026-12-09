use super::{
    agent, gitlab, language, mpsc, pal, tools, workspace, App, Color32, Context, Frame, HashMap,
    Operation, Path, PathBuf, Receiver, RichText, TryRecvError, Ui, Value,
};
use serde::Deserialize;
use std::borrow::Cow;

mod assist;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Author {
    pub login: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Check {
    pub status: Option<String>,
    pub conclusion: Option<String>,
    pub state: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub author: Author,
    pub head_ref_name: String,
    pub head_ref_oid: String,
    pub is_draft: bool,
    pub review_decision: String,
    pub status_check_rollup: Vec<Check>,
    pub url: String,
    /// GitLab base, start and head commits, needed to comment on a line.
    #[serde(skip)]
    pub diff_refs: Option<(String, String, String)>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct LineComment {
    pub id: u64,
    pub body: String,
    pub path: String,
    pub line: Option<u32>,
    pub original_line: Option<u32>,
    pub user: Author,
    pub in_reply_to_id: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Note {
    pub author: Author,
    pub body: String,
    pub state: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Conversation {
    pub comments: Vec<Note>,
    pub reviews: Vec<Note>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiffLine {
    pub text: String,
    pub path: Option<String>,
    pub old: Option<u32>,
    pub new: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ci {
    Passed,
    Failed,
    Running,
    None,
}

pub fn ci(checks: &[Check]) -> Ci {
    if checks.is_empty() {
        return Ci::None;
    }
    let value = |field: &Option<String>| field.as_deref().unwrap_or_default().to_ascii_uppercase();
    if checks.iter().any(|check| {
        matches!(
            value(&check.conclusion).as_str(),
            "FAILURE" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE"
        ) || matches!(value(&check.state).as_str(), "FAILURE" | "ERROR")
    }) {
        Ci::Failed
    } else if checks.iter().any(|check| {
        (check.status.is_some() && value(&check.status) != "COMPLETED")
            || matches!(value(&check.state).as_str(), "PENDING" | "EXPECTED")
    }) {
        Ci::Running
    } else {
        Ci::Passed
    }
}

impl Ci {
    fn label(self) -> (Cow<'static, str>, Color32) {
        match self {
            Self::Passed => (t!("review.ci.passed"), pal().green),
            Self::Failed => (t!("review.ci.failed"), pal().error),
            Self::Running => (t!("review.ci.running"), pal().amber),
            Self::None => (t!("review.ci.none"), pal().muted),
        }
    }
}

fn decision(value: &str) -> Option<(Cow<'static, str>, Color32)> {
    match value {
        "APPROVED" => Some((t!("review.decision.approved"), pal().green)),
        "CHANGES_REQUESTED" => Some((t!("review.decision.changes_requested"), pal().error)),
        "REVIEW_REQUIRED" => Some((t!("review.decision.required"), pal().amber)),
        _ => None,
    }
}

pub fn parse_diff(text: &str) -> Vec<DiffLine> {
    let mut lines = Vec::new();
    let mut path: Option<String> = None;
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    for line in text.lines() {
        let mut entry = DiffLine {
            text: line.to_owned(),
            path: None,
            old: None,
            new: None,
        };
        if line.starts_with("diff --git ") {
            in_hunk = false;
            path = None;
        } else if let Some(target) = line.strip_prefix("+++ ") {
            path = target.strip_prefix("b/").map(str::to_owned);
        } else if let Some(header) = line.strip_prefix("@@ ") {
            let mut numbers = header.split_whitespace();
            let start = |part: Option<&str>| {
                part.and_then(|part| part[1..].split(',').next()?.parse::<u32>().ok())
                    .unwrap_or(1)
            };
            old = start(numbers.next());
            new = start(numbers.next());
            in_hunk = true;
        } else if in_hunk {
            entry.path.clone_from(&path);
            match line.chars().next() {
                Some('+') => {
                    entry.new = Some(new);
                    new += 1;
                }
                Some('-') => {
                    entry.old = Some(old);
                    old += 1;
                }
                Some('\\') => entry.path = None,
                _ => {
                    entry.old = Some(old);
                    entry.new = Some(new);
                    old += 1;
                    new += 1;
                }
            }
        }
        lines.push(entry);
    }
    lines
}

pub fn comments(text: &str) -> Vec<LineComment> {
    serde_json::Deserializer::from_str(text)
        .into_iter::<Vec<LineComment>>()
        .map_while(Result::ok)
        .flatten()
        .collect()
}

pub fn threads(comments: &[LineComment]) -> Vec<(&LineComment, Vec<&LineComment>)> {
    comments
        .iter()
        .filter(|comment| comment.in_reply_to_id.is_none())
        .map(|root| {
            let replies = comments
                .iter()
                .filter(|comment| comment.in_reply_to_id == Some(root.id))
                .collect();
            (root, replies)
        })
        .collect()
}

pub(crate) fn gh(root: &Path, args: &[String]) -> Result<String, String> {
    cli(root, "gh", args)
}

pub(crate) fn glab(root: &Path, args: &[String]) -> Result<String, String> {
    cli(root, "glab", args)
}

fn cli(root: &Path, program: &str, args: &[String]) -> Result<String, String> {
    let output = workspace::tool(program)
        .args(args)
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| {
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

pub fn thread_states(text: &str) -> HashMap<u64, (String, bool)> {
    let value: Value = serde_json::from_str(text).unwrap_or_default();
    value["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|thread| {
            let root = thread["comments"]["nodes"][0]["databaseId"].as_u64()?;
            let id = thread["id"].as_str()?.to_owned();
            Some((root, (id, thread["isResolved"].as_bool().unwrap_or(false))))
        })
        .collect()
}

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
    Posted(u64, String),
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Changes,
    Comments,
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
    Line {
        path: String,
        line: u32,
        side: &'static str,
    },
    Reply(u64),
}

pub struct Review {
    pull: PullRequest,
    diff: Option<Result<Vec<DiffLine>, String>>,
    comments: Vec<LineComment>,
    conversation: Conversation,
    resolved: HashMap<u64, (String, bool)>,
    page: Page,
    target: Option<Target>,
    draft: String,
    body: String,
    /// GitLab discussion ids by the id of their first note.
    discussions: HashMap<u64, String>,
    /// The agent's review, as drafts.
    assist: assist::Assist,
}

#[derive(Default)]
pub struct Panel {
    forge: Option<gitlab::Forge>,
    pulls: Option<Result<Vec<PullRequest>, String>>,
    pub review: Option<Review>,
    jobs: Vec<Receiver<(Kind, Result<String, String>)>>,
    message: Option<String>,
}

#[derive(Clone, Copy)]
enum Verdict {
    Approve,
    RequestChanges,
    Comment,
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
        std::thread::spawn(move || {
            let _ = tx.send((kind, run(&root)));
            ctx.request_repaint();
        });
        self.reviews.jobs.push(rx);
    }

    fn gh_job(&mut self, kind: Kind, args: Vec<String>, ctx: &Context) {
        self.forge_job(kind, move |root| gh(root, &args), ctx);
    }

    fn glab_job(&mut self, kind: Kind, args: Vec<String>, ctx: &Context) {
        self.forge_job(kind, move |root| glab(root, &args), ctx);
    }

    /// Run a review action on whichever forge the project uses.
    fn post(&mut self, kind: Kind, args: Vec<String>, ctx: &Context) {
        match self.forge() {
            gitlab::Forge::GitHub => self.gh_job(kind, args, ctx),
            gitlab::Forge::GitLab => self.glab_job(kind, args, ctx),
        }
    }

    fn load_pulls(&mut self, ctx: &Context) {
        self.reviews.pulls = None;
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
                "number,title,author,headRefName,headRefOid,isDraft,reviewDecision,statusCheckRollup,url",
            ]
            .map(str::to_owned)
            .to_vec(),
            ctx,
        );
    }

    fn open_review(&mut self, pull: PullRequest, ctx: &Context) {
        let number = pull.number;
        self.reviews.review = Some(Review {
            pull,
            diff: None,
            comments: Vec::new(),
            conversation: Conversation::default(),
            resolved: HashMap::new(),
            page: Page::Changes,
            target: None,
            draft: String::new(),
            body: String::new(),
            discussions: HashMap::new(),
            assist: assist::Assist::default(),
        });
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
        self.reviews.jobs.retain(|rx| match rx.try_recv() {
            Ok(result) => {
                done.push(result);
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
        });
        for (kind, result) in done {
            let review = self.reviews.review.as_mut();
            match kind {
                Kind::List => {
                    let gitlab = self.reviews.forge == Some(gitlab::Forge::GitLab);
                    self.reviews.pulls = Some(result.and_then(|text| {
                        if gitlab {
                            let (list, pipelines) = text.split_once('\0').unwrap_or((&text, ""));
                            gitlab::merge_requests(list, pipelines)
                        } else {
                            serde_json::from_str(&text).map_err(|error| {
                                t!("review.error.list", error = error).into_owned()
                            })
                        }
                    }));
                }
                Kind::Details(number) => {
                    if let (Ok(text), Some(review)) =
                        (result, review.filter(|r| r.pull.number == number))
                    {
                        if let Ok(value) = serde_json::from_str::<Value>(&text) {
                            let detail = gitlab::merge_request(&value, None);
                            review.pull.diff_refs = detail.diff_refs;
                            if !detail.status_check_rollup.is_empty() {
                                review.pull.status_check_rollup = detail.status_check_rollup;
                            }
                        }
                    }
                }
                Kind::Discussions(number) => match result {
                    Ok(text) => {
                        if let Some(review) = review.filter(|r| r.pull.number == number) {
                            let parsed = gitlab::parse_discussions(&text);
                            review.comments = parsed.comments;
                            review.resolved = parsed.resolved;
                            review.discussions = parsed.ids;
                            review.conversation = parsed.conversation;
                        }
                    }
                    Err(error) => self.reviews.message = Some(error),
                },
                Kind::Diff(number) => {
                    if let Some(review) = review.filter(|r| r.pull.number == number) {
                        review.diff = Some(result.map(|text| parse_diff(&text)));
                    }
                }
                Kind::Comments(number) => match result {
                    Ok(text) => {
                        if let Some(review) = review.filter(|r| r.pull.number == number) {
                            review.comments = comments(&text);
                        }
                    }
                    Err(error) => self.reviews.message = Some(error),
                },
                Kind::Threads(number) => {
                    if let (Ok(text), Some(review)) =
                        (result, review.filter(|r| r.pull.number == number))
                    {
                        review.resolved = thread_states(&text);
                    }
                }
                Kind::Conversation(number) => match result {
                    Ok(text) => {
                        if let Some(review) = review.filter(|r| r.pull.number == number) {
                            review.conversation = serde_json::from_str(&text).unwrap_or_default();
                        }
                    }
                    Err(error) => self.reviews.message = Some(error),
                },
                Kind::Posted(number, what) => match result {
                    Ok(_) => {
                        self.reviews.message = Some(what);
                        self.load_comments(number, ctx);
                        self.load_pulls(ctx);
                    }
                    Err(error) => self.reviews.message = Some(error),
                },
            }
        }
    }

    pub(super) fn reviews_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        self.sidebar_header(ui, "PR / MR");
        if self.reviews.pulls.is_none() && self.reviews.jobs.is_empty() {
            self.load_pulls(ctx);
        }
        let mut open = None;
        let mut refresh = false;
        Frame::new().inner_margin(12.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                let forge = self.reviews.forge.unwrap_or_default().name();
                ui.label(
                    RichText::new(t!("review.panel.open", forge = forge))
                        .size(12.0)
                        .color(pal().muted),
                );
                refresh = ui
                    .add(crate::theme::compact(t!("review.panel.refresh")))
                    .clicked();
                if !self.reviews.jobs.is_empty() {
                    ui.spinner();
                }
            });
            ui.add_space(6.0);
            match &self.reviews.pulls {
                None => {}
                Some(Err(error)) => {
                    ui.add(
                        egui::Label::new(RichText::new(error).color(pal().error).size(12.0)).wrap(),
                    );
                }
                Some(Ok(pulls)) if pulls.is_empty() => {
                    ui.label(RichText::new(t!("review.panel.empty")).color(pal().muted));
                }
                Some(Ok(pulls)) => {
                    egui::ScrollArea::vertical()
                        .id_salt("pulls")
                        .show(ui, |ui| {
                            for pull in pulls {
                                ui.add_space(4.0);
                                let sign = if self.reviews.forge == Some(gitlab::Forge::GitLab) {
                                    "!"
                                } else {
                                    "#"
                                };
                                if ui
                                    .link(
                                        RichText::new(format!(
                                            "{sign}{} {}",
                                            pull.number, pull.title
                                        ))
                                        .color(pal().ink),
                                    )
                                    .clicked()
                                {
                                    open = Some(pull.clone());
                                }
                                ui.label(
                                    RichText::new(format!(
                                        "{} · {}",
                                        pull.author.login, pull.head_ref_name
                                    ))
                                    .size(11.5)
                                    .color(pal().muted),
                                );
                                ui.horizontal_wrapped(|ui| {
                                    let (text, color) = ci(&pull.status_check_rollup).label();
                                    ui.label(RichText::new(text).size(11.5).color(color));
                                    if let Some((text, color)) = decision(&pull.review_decision) {
                                        ui.label(RichText::new(text).size(11.5).color(color));
                                    }
                                    if pull.is_draft {
                                        ui.label(
                                            RichText::new(t!("review.panel.draft"))
                                                .size(11.5)
                                                .color(pal().muted),
                                        );
                                    }
                                });
                                ui.separator();
                            }
                        });
                }
            }
            if let Some(message) = &self.reviews.message {
                ui.add(
                    egui::Label::new(RichText::new(message).size(12.0).color(pal().amber)).wrap(),
                );
            }
        });
        if refresh {
            self.load_pulls(ctx);
        }
        if let Some(pull) = open {
            self.open_review(pull, ctx);
        }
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
            tab.cursor = offset;
            self.jump = Some(offset);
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
                self.agent = true;
                if self.open_review_line(&path, line) {
                    self.send_agent(ctx);
                }
            }
        }
    }

    pub(super) fn review_window(&mut self, ctx: &Context) {
        let Some(window) = self.tool_window(tools::Tool::Review) else {
            return;
        };
        let Some(review) = &mut self.reviews.review else {
            return;
        };
        let forge = self.reviews.forge.unwrap_or_default();
        let lab = forge == gitlab::Forge::GitLab;
        let number = review.pull.number;
        let mut post: Option<Post> = None;
        let mut follow_up: Option<Vec<String>> = None;
        let mut line_action = None;
        let mut problem = None;
        let mut open_url = false;
        let mut assist_click = None;
        window.show(ctx, |ui| {
            open_url = review_header(ui, review, forge);
            ui.separator();
            let footer = review.assist.height()
                + if review.target.is_some() {
                    230.0
                } else {
                    150.0
                };
            let height = (ui.available_height() - footer).max(120.0);
            match review.page {
                Page::Changes => line_action = changes_page(ui, review, height),
                Page::Comments => {
                    if let Some((thread, resolve)) =
                        comments_page(ui, review, height, &mut line_action)
                    {
                        post = Some(resolve_post(lab, number, &thread, resolve));
                    }
                }
            }
            ui.separator();
            assist_click = assist::assist_box(ui, review);
            ui.separator();
            if review.target.is_some() {
                match comment_box(ui, review, lab) {
                    Ok(Some(comment)) => post = Some(comment),
                    Ok(None) => {}
                    Err(message) => problem = Some(message),
                }
                ui.separator();
            }
            if let Some((verdict, next)) = summary_box(ui, review, lab) {
                post = verdict;
                follow_up = next;
            }
        });
        if open_url {
            let url = review.pull.url.clone();
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
        if let Some(problem) = problem {
            self.reviews.message = Some(problem);
        }
        if let Some(action) = line_action {
            self.review_line_action(action, ctx);
        }
        if let Some(click) = assist_click {
            self.assist_click(click, ctx);
        }
        match (post, follow_up) {
            (Some((kind, args)), Some(next)) => self.forge_job(
                kind,
                move |root| {
                    let first = glab(root, &args)?;
                    // Best effort: unapproving fails when there was no approval.
                    let _ = glab(root, &next);
                    Ok(first)
                },
                ctx,
            ),
            (Some((kind, args)), None) => self.post(kind, args, ctx),
            _ => {}
        }
    }
}

/// A request to the forge CLI and what to report when it succeeds.
type Post = (Kind, Vec<String>);

/// Title, author, branch and CI, then the Changes and Comments pages; true to open the
/// pull request in the browser.
fn review_header(ui: &mut Ui, review: &mut Review, forge: gitlab::Forge) -> bool {
    let sign = if forge == gitlab::Forge::GitLab {
        "!"
    } else {
        "#"
    };
    ui.heading(format!(
        "{sign}{} {}",
        review.pull.number, review.pull.title
    ));
    let mut open_url = false;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "{} · {}",
                review.pull.author.login, review.pull.head_ref_name
            ))
            .color(pal().muted),
        );
        let (text, color) = ci(&review.pull.status_check_rollup).label();
        ui.label(RichText::new(text).color(color));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            open_url = ui
                .add(crate::theme::compact(t!(
                    "review.header.open_in",
                    forge = forge.name()
                )))
                .clicked();
        });
    });
    ui.horizontal(|ui| {
        ui.selectable_value(&mut review.page, Page::Changes, t!("review.page.changes"));
        let count = review.comments.len()
            + review.conversation.comments.len()
            + review
                .conversation
                .reviews
                .iter()
                .filter(|r| !r.body.is_empty())
                .count();
        ui.selectable_value(
            &mut review.page,
            Page::Comments,
            t!("review.page.comments", count = count),
        );
    });
    open_url
}

fn resolve_post(lab: bool, number: u64, thread: &str, resolve: bool) -> Post {
    let done = if resolve {
        t!("review.thread.resolved").into_owned()
    } else {
        t!("review.thread.reopened").into_owned()
    };
    let args = if lab {
        gitlab::resolve(number, thread, resolve)
    } else {
        let mutation = if resolve {
            "resolveReviewThread"
        } else {
            "unresolveReviewThread"
        };
        vec![
            "api".into(),
            "graphql".into(),
            "-f".into(),
            format!(
                "query=mutation($id:ID!){{{mutation}(input:{{threadId:$id}}){{thread{{id}}}}}}"
            ),
            "-f".into(),
            format!("id={thread}"),
        ]
    };
    (Kind::Posted(number, done), args)
}

/// The draft of a line comment or a reply; the post once sent, or why it cannot be.
fn comment_box(ui: &mut Ui, review: &mut Review, lab: bool) -> Result<Option<Post>, String> {
    let Some(target) = review.target.clone() else {
        return Ok(None);
    };
    let title = match &target {
        Target::Line { path, line, .. } => {
            t!("review.comment.on_line", path = path, line = line).into_owned()
        }
        Target::Reply(_) => t!("review.comment.reply").into_owned(),
    };
    ui.label(RichText::new(title).color(pal().accent));
    ui.add(
        crate::theme::textarea(&mut review.draft)
            .desired_rows(2)
            .desired_width(f32::INFINITY),
    );
    let mut result = Ok(None);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                !review.draft.trim().is_empty(),
                crate::theme::primary(egui::Button::new(t!("review.comment.send"))),
            )
            .clicked()
        {
            result = comment_args(review, &target, &review.draft, lab).map(|args| {
                review.draft.clear();
                review.target = None;
                Some((
                    Kind::Posted(review.pull.number, t!("review.comment.added").into_owned()),
                    args,
                ))
            });
        }
        if ui.button(t!("common.cancel")).clicked() {
            review.target = None;
        }
    });
    result
}

/// The forge CLI arguments that post the draft at the target.
fn comment_args(
    review: &Review,
    target: &Target,
    body: &str,
    lab: bool,
) -> Result<Vec<String>, String> {
    let number = review.pull.number;
    if lab {
        return match target {
            Target::Line { path, line, side } => review
                .pull
                .diff_refs
                .as_ref()
                .map(|refs| gitlab::line_comment(number, refs, path, *line, side, body))
                .ok_or_else(|| t!("review.error.no_diff_refs").into_owned()),
            Target::Reply(id) => review
                .discussions
                .get(id)
                .map(|discussion| gitlab::reply(number, discussion, body))
                .ok_or_else(|| t!("review.error.no_thread").into_owned()),
        };
    }
    Ok(match target {
        Target::Line { path, line, side } => vec![
            "api".into(),
            "-X".into(),
            "POST".into(),
            format!("repos/{{owner}}/{{repo}}/pulls/{number}/comments"),
            "-f".into(),
            format!("body={body}"),
            "-f".into(),
            format!("commit_id={}", review.pull.head_ref_oid),
            "-f".into(),
            format!("path={path}"),
            "-F".into(),
            format!("line={line}"),
            "-f".into(),
            format!("side={side}"),
        ],
        Target::Reply(id) => vec![
            "api".into(),
            "-X".into(),
            "POST".into(),
            format!("repos/{{owner}}/{{repo}}/pulls/{number}/comments/{id}/replies"),
            "-f".into(),
            format!("body={body}"),
        ],
    })
}

/// The review summary and its verdict buttons; once one is clicked, the post and, on
/// GitLab, a second request to run after it.
fn summary_box(
    ui: &mut Ui,
    review: &mut Review,
    lab: bool,
) -> Option<(Option<Post>, Option<Vec<String>>)> {
    ui.label(
        RichText::new(t!("review.summary.title"))
            .color(pal().muted)
            .size(12.0),
    );
    ui.add(
        crate::theme::textarea(&mut review.body)
            .desired_rows(2)
            .desired_width(f32::INFINITY)
            .hint_text(t!("review.summary.hint")),
    );
    let has_body = !review.body.trim().is_empty();
    let mut verdict = None;
    ui.horizontal(|ui| {
        if ui
            .button(RichText::new(t!("review.verdict.approve")).color(pal().green))
            .clicked()
        {
            verdict = Some(Verdict::Approve);
        }
        if ui
            .add_enabled(
                has_body,
                egui::Button::new(t!("review.verdict.request_changes")),
            )
            .clicked()
        {
            verdict = Some(Verdict::RequestChanges);
        }
        if ui
            .add_enabled(has_body, egui::Button::new(t!("review.verdict.comment")))
            .clicked()
        {
            verdict = Some(Verdict::Comment);
        }
    });
    let verdict = verdict?;
    let body = std::mem::take(&mut review.body);
    let number = review.pull.number;
    Some(if lab {
        gitlab_verdict(number, verdict, &body)
    } else {
        (Some(github_verdict(number, verdict, body)), None)
    })
}

/// GitLab has no review verdicts: approval is separate from the note with the summary.
fn gitlab_verdict(
    number: u64,
    verdict: Verdict,
    body: &str,
) -> (Option<Post>, Option<Vec<String>>) {
    let note = (!body.trim().is_empty()).then(|| gitlab::note(number, body));
    match verdict {
        Verdict::Approve => (
            Some((
                Kind::Posted(number, t!("review.verdict.mr_approved").into_owned()),
                gitlab::approval(number, true),
            )),
            note,
        ),
        Verdict::RequestChanges => (
            note.map(|note| {
                (
                    Kind::Posted(number, t!("review.verdict.notes_unapproved").into_owned()),
                    note,
                )
            }),
            Some(gitlab::approval(number, false)),
        ),
        Verdict::Comment => (
            note.map(|note| {
                (
                    Kind::Posted(number, t!("review.verdict.notes_sent").into_owned()),
                    note,
                )
            }),
            None,
        ),
    }
}

fn github_verdict(number: u64, verdict: Verdict, body: String) -> Post {
    let (flag, done) = match verdict {
        Verdict::Approve => ("--approve", t!("review.verdict.pr_approved").into_owned()),
        Verdict::RequestChanges => (
            "--request-changes",
            t!("review.verdict.changes_sent").into_owned(),
        ),
        Verdict::Comment => ("--comment", t!("review.verdict.notes_sent").into_owned()),
    };
    let mut args = vec![
        "pr".into(),
        "review".into(),
        number.to_string(),
        flag.into(),
    ];
    if !body.trim().is_empty() {
        args.extend(["--body".into(), body]);
    }
    (Kind::Posted(number, done), args)
}

/// What a line of the review diff asks for besides a comment.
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

fn changes_page(ui: &mut Ui, review: &mut Review, height: f32) -> Option<LineAction> {
    let mut action = None;
    let lines = match &review.diff {
        None => {
            ui.spinner();
            return None;
        }
        Some(Err(error)) => {
            ui.label(RichText::new(error).color(pal().error));
            return None;
        }
        Some(Ok(lines)) => lines,
    };
    let row = ui.text_style_height(&egui::TextStyle::Monospace) + 2.0;
    let mut target = None;
    egui::ScrollArea::both()
        .id_salt("review-diff")
        .max_height(height)
        .auto_shrink([false, false])
        .show_rows(ui, row, lines.len(), |ui, rows| {
            for line in &lines[rows] {
                let color = match line.text.chars().next() {
                    _ if line.path.is_none() && line.text.starts_with("diff --git") => pal().accent,
                    Some('+') if line.path.is_some() => pal().green,
                    Some('-') if line.path.is_some() => pal().error,
                    Some('@') => pal().muted,
                    _ if line.path.is_none() => pal().muted,
                    _ => pal().ink,
                };
                let numbers = format!(
                    "{:>5} {:>5} ",
                    line.old.map_or_default(|n| n.to_string()),
                    line.new.map_or_default(|n| n.to_string())
                );
                let comments = line.path.as_ref().map_or(0, |path| {
                    review
                        .comments
                        .iter()
                        .filter(|c| {
                            &c.path == path
                                && c.in_reply_to_id.is_none()
                                && c.line.is_some()
                                && c.line == line.new
                        })
                        .count()
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new(numbers).monospace().color(pal().muted));
                    let response = ui.add(
                        egui::Label::new(RichText::new(&line.text).monospace().color(color))
                            .extend()
                            .sense(egui::Sense::click()),
                    );
                    if comments > 0 {
                        ui.label(
                            RichText::new(crate::i18n::plural("review.diff.comments", comments))
                                .size(11.5)
                                .color(pal().accent),
                        );
                    }
                    let here = line
                        .path
                        .as_ref()
                        .and_then(|path| match (line.new, line.old) {
                            (Some(new), _) => Some(Target::Line {
                                path: path.clone(),
                                line: new,
                                side: "RIGHT",
                            }),
                            (None, Some(old)) => Some(Target::Line {
                                path: path.clone(),
                                line: old,
                                side: "LEFT",
                            }),
                            (None, None) => None,
                        });
                    if let Some(here) = here {
                        let response = response.on_hover_text(t!("review.diff.line.tooltip"));
                        if response.clicked() {
                            target = Some(here.clone());
                        }
                        if let (Some(path), Some(new)) = (&line.path, line.new) {
                            response.context_menu(|ui| {
                                if ui.button(t!("review.diff.menu.comment")).clicked() {
                                    target = Some(here.clone());
                                    ui.close_menu();
                                }
                                if ui.button(t!("review.diff.menu.open")).clicked() {
                                    action = Some(LineAction::Open(path.clone(), new));
                                    ui.close_menu();
                                }
                                if ui.button(t!("review.diff.menu.trace")).clicked() {
                                    action = Some(LineAction::Trace(path.clone(), new));
                                    ui.close_menu();
                                }
                                if ui.button(t!("review.diff.menu.propose")).clicked() {
                                    action = Some(LineAction::Propose {
                                        path: path.clone(),
                                        line: new,
                                        notes: Vec::new(),
                                    });
                                    ui.close_menu();
                                }
                            });
                        }
                    }
                });
            }
        });
    if target.is_some() {
        review.target = target;
    }
    action
}

/// The resolved mark with the button that reopens the thread, or the one that resolves it.
fn resolve_buttons(ui: &mut Ui, (thread, resolved): &(String, bool)) -> Option<(String, bool)> {
    let compact = |ui: &mut Ui, text| ui.add(crate::theme::compact(text)).clicked();
    if *resolved {
        ui.label(
            RichText::new(t!("review.comments.resolved"))
                .size(11.5)
                .color(pal().green),
        );
        compact(ui, t!("review.comments.reopen")).then(|| (thread.clone(), false))
    } else {
        compact(ui, t!("review.comments.resolve")).then(|| (thread.clone(), true))
    }
}

fn comments_page(
    ui: &mut Ui,
    review: &mut Review,
    height: f32,
    action: &mut Option<LineAction>,
) -> Option<(String, bool)> {
    let mut reply = None;
    let mut toggle = None;
    egui::ScrollArea::vertical()
        .id_salt("review-comments")
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let threads = threads(&review.comments);
            if threads.is_empty()
                && review.conversation.comments.is_empty()
                && review
                    .conversation
                    .reviews
                    .iter()
                    .all(|r| r.body.is_empty())
            {
                ui.label(RichText::new(t!("review.comments.empty")).color(pal().muted));
            }
            for (root, replies) in threads {
                Frame::new()
                    .fill(pal().card)
                    .corner_radius(8.0)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let line = root
                            .line
                            .or(root.original_line)
                            .map_or(String::new(), |n| format!(":{n}"));
                        ui.label(
                            RichText::new(format!("{}{line}", root.path))
                                .monospace()
                                .size(12.0)
                                .color(pal().accent),
                        );
                        for comment in std::iter::once(root).chain(replies.iter().copied()) {
                            ui.label(RichText::new(&comment.user.login).strong());
                            ui.add(egui::Label::new(&comment.body).wrap().selectable(true));
                        }
                        if root.line.is_none() {
                            ui.label(
                                RichText::new(t!("review.comments.outdated"))
                                    .size(11.5)
                                    .color(pal().muted),
                            );
                        }
                        ui.horizontal(|ui| {
                            if ui
                                .add(crate::theme::compact(t!("review.comments.reply")))
                                .clicked()
                            {
                                reply = Some(root.id);
                            }
                            if let Some(line) = root.line {
                                if ui
                                    .add(crate::theme::compact(t!("review.comments.fix")))
                                    .on_hover_text(t!("review.comments.fix.tooltip"))
                                    .clicked()
                                {
                                    *action = Some(LineAction::Propose {
                                        path: root.path.clone(),
                                        line,
                                        notes: std::iter::once(root)
                                            .chain(replies.iter().copied())
                                            .map(|c| format!("{}: {}", c.user.login, c.body))
                                            .collect(),
                                    });
                                }
                                if ui
                                    .add(crate::theme::compact(t!("review.comments.trace")))
                                    .clicked()
                                {
                                    *action = Some(LineAction::Trace(root.path.clone(), line));
                                }
                            }
                            if let Some(entry) = review.resolved.get(&root.id) {
                                toggle = resolve_buttons(ui, entry).or(toggle.take());
                            }
                        });
                    });
                ui.add_space(6.0);
            }
            for note in review
                .conversation
                .reviews
                .iter()
                .filter(|note| !note.body.is_empty())
                .chain(&review.conversation.comments)
            {
                ui.label(
                    RichText::new(format!(
                        "{}{}",
                        note.author.login,
                        decision(&note.state)
                            .map_or(String::new(), |(text, _)| format!(" · {text}"))
                    ))
                    .strong(),
                );
                ui.add(egui::Label::new(&note.body).wrap().selectable(true));
                ui.add_space(6.0);
            }
        });
    if let Some(id) = reply {
        review.target = Some(Target::Reply(id));
    }
    toggle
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_lines_point_at_their_symbol() {
        let text = "<?php\n    return $this->find($id);\nfn ąść() {}\n    plain line\n";
        assert_eq!(
            symbol_on_line(text, 1),
            Some("<?php\n    return $this->".chars().count())
        );
        let plain = text[..text.find("plain").unwrap()].chars().count();
        assert_eq!(symbol_on_line(text, 3), Some(plain));
        let declared = text[..text.find("ąść").unwrap()].chars().count();
        assert_eq!(symbol_on_line(text, 2), Some(declared));
        assert_eq!(symbol_on_line(text, 9), None);
        let prompt = review_prompt("PR #2 Fix", "src/a.rs", 4, &["ada: Why?".into()]);
        assert!(prompt.contains("src/a.rs") && prompt.contains("- ada: Why?"));
    }

    #[test]
    fn checks_collapse_to_one_status() {
        let check = |status: &str, conclusion: &str| Check {
            status: Some(status.into()),
            conclusion: (!conclusion.is_empty()).then(|| conclusion.into()),
            state: None,
        };
        assert_eq!(ci(&[]), Ci::None);
        assert_eq!(
            ci(&[check("COMPLETED", "SUCCESS"), check("COMPLETED", "SKIPPED")]),
            Ci::Passed
        );
        assert_eq!(
            ci(&[check("IN_PROGRESS", ""), check("COMPLETED", "SUCCESS")]),
            Ci::Running
        );
        assert_eq!(
            ci(&[check("IN_PROGRESS", ""), check("COMPLETED", "FAILURE")]),
            Ci::Failed
        );
        let status = Check {
            status: None,
            conclusion: None,
            state: Some("PENDING".into()),
        };
        assert_eq!(ci(&[status]), Ci::Running);
    }

    #[test]
    fn pull_requests_parse_from_gh() {
        let text = r#"[{"author":{"login":"wgorzawski"},"headRefName":"docs/plan","headRefOid":"649557f","isDraft":false,"number":2,"reviewDecision":"","statusCheckRollup":[{"__typename":"CheckRun","conclusion":"SUCCESS","status":"COMPLETED"}],"title":"Plan","url":"https://github.com/o/r/pull/2"}]"#;
        let pulls: Vec<PullRequest> = serde_json::from_str(text).unwrap();
        assert_eq!(pulls[0].number, 2);
        assert_eq!(pulls[0].head_ref_name, "docs/plan");
        assert_eq!(ci(&pulls[0].status_check_rollup), Ci::Passed);
    }

    #[test]
    fn diff_lines_carry_paths_and_numbers() {
        let diff = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -10,3 +10,4 @@ fn x()\n keep\n-old\n+new\n+more\n tail\n\\ No newline at end of file\n";
        let lines = parse_diff(diff);
        let find = |text: &str| lines.iter().find(|line| line.text == text).unwrap();
        assert_eq!(find("--- a/src/a.rs").path, None);
        assert_eq!(find(" keep").old, Some(10));
        assert_eq!(find(" keep").new, Some(10));
        assert_eq!(find("-old").old, Some(11));
        assert_eq!(find("-old").new, None);
        assert_eq!(find("+new").new, Some(11));
        assert_eq!(find("+more").new, Some(12));
        assert_eq!(find(" tail").old, Some(12));
        assert_eq!(find(" tail").new, Some(13));
        assert_eq!(find("+more").path.as_deref(), Some("src/a.rs"));
        assert_eq!(lines.last().unwrap().path, None);
    }

    #[test]
    fn paginated_comment_pages_are_joined() {
        let text = r#"[{"id":1,"body":"a ] b","path":"x.rs","line":3,"user":{"login":"u"}}][{"id":2,"body":"c","path":"x.rs","in_reply_to_id":1,"user":{"login":"v"}}]"#;
        let parsed = comments(text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].body, "a ] b");
        assert_eq!(parsed[1].in_reply_to_id, Some(1));
    }

    #[test]
    fn thread_states_map_root_comments() {
        let text = r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[
            {"id":"PRRT_1","isResolved":true,"comments":{"nodes":[{"databaseId":11}]}},
            {"id":"PRRT_2","isResolved":false,"comments":{"nodes":[{"databaseId":12}]}}]}}}}}"#;
        let states = thread_states(text);
        assert_eq!(states[&11], ("PRRT_1".to_owned(), true));
        assert_eq!(states[&12], ("PRRT_2".to_owned(), false));
        assert!(thread_states("{}").is_empty());
    }

    #[test]
    fn replies_group_under_their_thread() {
        let comment = |id, reply| LineComment {
            id,
            in_reply_to_id: reply,
            ..LineComment::default()
        };
        let comments = [
            comment(1, None),
            comment(2, Some(1)),
            comment(3, None),
            comment(4, Some(1)),
        ];
        let threads = threads(&comments);
        assert_eq!(threads.len(), 2);
        assert_eq!(
            threads[0].1.iter().map(|c| c.id).collect::<Vec<_>>(),
            [2, 4]
        );
        assert!(threads[1].1.is_empty());
    }
}
