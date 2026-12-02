use super::*;
use serde::Deserialize;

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
    fn label(self) -> (&'static str, Color32) {
        match self {
            Self::Passed => ("Kontrole przeszły", pal().green),
            Self::Failed => ("CI: błąd", pal().error),
            Self::Running => ("CI: w toku", pal().amber),
            Self::None => ("Bez kontroli", pal().muted),
        }
    }
}

fn decision(value: &str) -> Option<(&'static str, Color32)> {
    match value {
        "APPROVED" => Some(("Zatwierdzony", pal().green)),
        "CHANGES_REQUESTED" => Some(("Prośba o zmiany", pal().error)),
        "REVIEW_REQUIRED" => Some(("Czeka na przegląd", pal().amber)),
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

fn gh(root: &Path, args: &[String]) -> Result<String, String> {
    cli(root, "gh", args)
}

fn glab(root: &Path, args: &[String]) -> Result<String, String> {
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
                format!("Nie można uruchomić glab: {error}. Zainstaluj GitLab CLI i zaloguj się (glab auth login).")
            } else {
                format!("Nie można uruchomić gh: {error}. Zainstaluj GitHub CLI i zaloguj się (gh auth login).")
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

fn remote_forge(root: &Path) -> gitlab::Forge {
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
        let forge = match self.reviews.forge {
            Some(forge) => forge,
            None => {
                let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
                    return;
                };
                let forge = remote_forge(&root);
                self.reviews.forge = Some(forge);
                forge
            }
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
                            serde_json::from_str(&text)
                                .map_err(|error| format!("Lista PR: {error}"))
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
                    RichText::new(format!("{forge} · otwarte"))
                        .size(12.0)
                        .color(pal().muted),
                );
                refresh = ui.small_button("Odśwież").clicked();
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
                    ui.label(RichText::new("Brak otwartych PR / MR.").color(pal().muted));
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
                                            RichText::new("Szkic").size(11.5).color(pal().muted),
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
            self.status = format!(
                "{} nie istnieje w projekcie. Przełącz się na gałąź {branch}.",
                path.display()
            );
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
            self.status = format!(
                "Uwaga: lokalnie jest gałąź {}, a zmiana pochodzi z {branch}; kod może się różnić.",
                local.as_deref().unwrap_or("?")
            );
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
        let mut post: Option<(Kind, Vec<String>)> = None;
        let mut follow_up: Option<Vec<String>> = None;
        let mut line_action = None;
        let mut problem = None;
        let mut open_url = false;
        let number = review.pull.number;
        window.show(ctx, |ui| {
            let sign = if lab { "!" } else { "#" };
            ui.heading(format!("{sign}{} {}", number, review.pull.title));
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
                        .small_button(format!("Otwórz w {}", forge.name()))
                        .clicked();
                });
            });
            ui.horizontal(|ui| {
                ui.selectable_value(&mut review.page, Page::Changes, "Zmiany");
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
                    format!("Komentarze · {count}"),
                );
            });
            ui.separator();
            let footer = if review.target.is_some() {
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
                        let done = if resolve {
                            "Wątek rozwiązany."
                        } else {
                            "Wątek otwarty ponownie."
                        };
                        let args = if lab {
                            gitlab::resolve(number, &thread, resolve)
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
                                format!("query=mutation($id:ID!){{{mutation}(input:{{threadId:$id}}){{thread{{id}}}}}}"),
                                "-f".into(),
                                format!("id={thread}"),
                            ]
                        };
                        post = Some((Kind::Posted(number, done.into()), args));
                    }
                }
            }
            ui.separator();
            if let Some(target) = review.target.clone() {
                let title = match &target {
                    Target::Line { path, line, .. } => format!("Komentarz do {path}:{line}"),
                    Target::Reply(_) => "Odpowiedź w wątku".into(),
                };
                ui.label(RichText::new(title).color(pal().accent));
                ui.add(
                    egui::TextEdit::multiline(&mut review.draft)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !review.draft.trim().is_empty(),
                            egui::Button::new("Wyślij komentarz"),
                        )
                        .clicked()
                    {
                        let body = std::mem::take(&mut review.draft);
                        let args = match &target {
                            Target::Line { path, line, side } if lab => {
                                match &review.pull.diff_refs {
                                    Some(refs) => Some(gitlab::line_comment(
                                        number, refs, path, *line, side, &body,
                                    )),
                                    None => {
                                        problem = Some(
                                            "GitLab nie zwrócił jeszcze wersji diffu (diff_refs). Spróbuj ponownie za chwilę.",
                                        );
                                        review.draft = body.clone();
                                        None
                                    }
                                }
                            }
                            Target::Reply(id) if lab => {
                                review.discussions.get(id).map(|discussion| {
                                    gitlab::reply(number, discussion, &body)
                                })
                            }
                            _ => Some(match &target {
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
                                format!(
                                    "repos/{{owner}}/{{repo}}/pulls/{number}/comments/{id}/replies"
                                ),
                                "-f".into(),
                                format!("body={body}"),
                            ],
                        }),
                        };
                        if let Some(args) = args {
                            post = Some((Kind::Posted(number, "Komentarz dodany.".into()), args));
                            review.target = None;
                        }
                    }
                    if ui.button("Anuluj").clicked() {
                        review.target = None;
                    }
                });
                ui.separator();
            }
            ui.label(
                RichText::new("Podsumowanie przeglądu")
                    .color(pal().muted)
                    .size(12.0),
            );
            ui.add(
                egui::TextEdit::multiline(&mut review.body)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .hint_text("Wymagane przy prośbie o zmiany i uwagach"),
            );
            ui.horizontal(|ui| {
                let has_body = !review.body.trim().is_empty();
                let mut verdict = None;
                if ui
                    .button(RichText::new("Zatwierdź").color(pal().green))
                    .clicked()
                {
                    verdict = Some(Verdict::Approve);
                }
                if ui
                    .add_enabled(has_body, egui::Button::new("Poproś o zmiany"))
                    .clicked()
                {
                    verdict = Some(Verdict::RequestChanges);
                }
                if ui
                    .add_enabled(has_body, egui::Button::new("Prześlij uwagi"))
                    .clicked()
                {
                    verdict = Some(Verdict::Comment);
                }
                if let (Some(verdict), true) = (verdict, lab) {
                    let body = std::mem::take(&mut review.body);
                    let note = (!body.trim().is_empty()).then(|| gitlab::note(number, &body));
                    match verdict {
                        Verdict::Approve => {
                            post = Some((
                                Kind::Posted(number, "MR zatwierdzony.".into()),
                                gitlab::approval(number, true),
                            ));
                            follow_up = note;
                        }
                        Verdict::RequestChanges => {
                            post = note.map(|note| {
                                (
                                    Kind::Posted(
                                        number,
                                        "Uwagi przesłane, zatwierdzenie wycofane.".into(),
                                    ),
                                    note,
                                )
                            });
                            follow_up = Some(gitlab::approval(number, false));
                        }
                        Verdict::Comment => {
                            post = note
                                .map(|note| (Kind::Posted(number, "Uwagi przesłane.".into()), note));
                        }
                    }
                } else if let Some(verdict) = verdict {
                    let (flag, done) = match verdict {
                        Verdict::Approve => ("--approve", "PR zatwierdzony."),
                        Verdict::RequestChanges => {
                            ("--request-changes", "Wysłano prośbę o zmiany.")
                        }
                        Verdict::Comment => ("--comment", "Uwagi przesłane."),
                    };
                    let mut args = vec![
                        "pr".into(),
                        "review".into(),
                        number.to_string(),
                        flag.into(),
                    ];
                    let body = std::mem::take(&mut review.body);
                    if !body.trim().is_empty() {
                        args.extend(["--body".into(), body]);
                    }
                    post = Some((Kind::Posted(number, done.into()), args));
                }
            });
        });
        if open_url {
            let url = review.pull.url.clone();
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
        if let Some(problem) = problem {
            self.reviews.message = Some(problem.into());
        }
        if let Some(action) = line_action {
            self.review_line_action(action, ctx);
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
                    line.old.map(|n| n.to_string()).unwrap_or_default(),
                    line.new.map(|n| n.to_string()).unwrap_or_default()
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
                            RichText::new(format!("{comments} kom."))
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
                        let response = response.on_hover_text(
                            "Kliknij, aby skomentować; prawy przycisk: edytor, ślad, agent",
                        );
                        if response.clicked() {
                            target = Some(here.clone());
                        }
                        if let (Some(path), Some(new)) = (&line.path, line.new) {
                            response.context_menu(|ui| {
                                if ui.button("Skomentuj wiersz").clicked() {
                                    target = Some(here.clone());
                                    ui.close_menu();
                                }
                                if ui.button("Otwórz w edytorze").clicked() {
                                    action = Some(LineAction::Open(path.clone(), new));
                                    ui.close_menu();
                                }
                                if ui.button("Ślad wykonania").clicked() {
                                    action = Some(LineAction::Trace(path.clone(), new));
                                    ui.close_menu();
                                }
                                if ui.button("Zaproponuj zmianę z agentem").clicked() {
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
                ui.label(
                    RichText::new(
                        "Brak komentarzy. Kliknij wiersz w zakładce Zmiany, aby dodać komentarz.",
                    )
                    .color(pal().muted),
                );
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
                                RichText::new("Nieaktualny: kod zmienił się od komentarza")
                                    .size(11.5)
                                    .color(pal().muted),
                            );
                        }
                        ui.horizontal(|ui| {
                            if ui.small_button("Odpowiedz").clicked() {
                                reply = Some(root.id);
                            }
                            if let Some(line) = root.line {
                                if ui
                                    .small_button("Popraw z agentem")
                                    .on_hover_text(
                                        "Agent przygotuje propozycję zmiany, która uwzględnia ten wątek",
                                    )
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
                                if ui.small_button("Ślad").clicked() {
                                    *action = Some(LineAction::Trace(root.path.clone(), line));
                                }
                            }
                            if let Some((thread, resolved)) = review.resolved.get(&root.id) {
                                if *resolved {
                                    ui.label(
                                        RichText::new("Rozwiązany").size(11.5).color(pal().green),
                                    );
                                    if ui.small_button("Otwórz ponownie").clicked() {
                                        toggle = Some((thread.clone(), false));
                                    }
                                } else if ui.small_button("Rozwiąż").clicked() {
                                    toggle = Some((thread.clone(), true));
                                }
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
    let mut prompt = format!("Przegląd {change}: popraw kod w {path} w okolicy wiersza {line}.");
    if notes.is_empty() {
        prompt.push_str(" Zaproponuj poprawkę tego miejsca.");
    } else {
        prompt.push_str(" Uwzględnij uwagi z wątku przeglądu:\n");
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
