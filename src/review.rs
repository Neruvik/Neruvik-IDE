use super::{
    App, Color32, Context, Frame, HashMap, Operation, Path, PathBuf, Receiver, RichText,
    TryRecvError, Ui, Value, agent, gitlab, language, mpsc, pal, tools, workspace,
};
use crate::button::ActionButton;
use crate::empty_state::EmptyState;
use crate::link::Link;
use crate::message::Message;
use crate::tabs;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;

mod assist;
mod model;
mod view;

#[cfg(test)]
pub use model::Ci;
use model::decision;
pub use model::{
    Author, Check, Conversation, DiffLine, LineComment, Note, PullRequest, ci, comments,
    parse_diff, thread_states, threads,
};
pub use view::LineAction;
use view::{
    Post, changes_page, comment_args, comment_box, comments_page, resolve_post, review_header,
    summary_box,
};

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
                        && let Ok(value) = serde_json::from_str::<Value>(&text)
                    {
                        let detail = gitlab::merge_request(&value, None);
                        review.pull.diff_refs = detail.diff_refs;
                        if !detail.status_check_rollup.is_empty() {
                            review.pull.status_check_rollup = detail.status_check_rollup;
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
        self.sidebar_header(ui, crate::Sidebar::Reviews, "PR / MR");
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
                        .size(text::SMALL)
                        .color(pal().muted),
                );
                refresh = ui
                    .add(ActionButton::secondary(t!("review.panel.refresh")).toolbar())
                    .clicked();
                if !self.reviews.jobs.is_empty() {
                    ui.spinner();
                }
            });
            ui.add_space(6.0);
            match &self.reviews.pulls {
                None if self.reviews.jobs.is_empty() => {}
                None => {
                    EmptyState::loading(t!("review.panel.loading")).show(ui);
                }
                Some(Err(error)) => {
                    let retry = ActionButton::secondary(t!("review.panel.retry"));
                    let failed = EmptyState::failed(t!("review.panel.failed"));
                    refresh |= failed.about(error).action(retry).show(ui);
                }
                Some(Ok(pulls)) if pulls.is_empty() => {
                    EmptyState::new(MenuIcon::GitMerge, t!("review.panel.empty")).show(ui);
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
                                let title = format!("{sign}{} {}", pull.number, pull.title);
                                if ui.add(Link::new(title)).clicked() {
                                    open = Some(pull.clone());
                                }
                                ui.label(
                                    RichText::new(format!(
                                        "{} · {}",
                                        pull.author.login, pull.head_ref_name
                                    ))
                                    .size(text::SMALL)
                                    .color(pal().muted),
                                );
                                ui.horizontal_wrapped(|ui| {
                                    let (text, color) = ci(&pull.status_check_rollup).label();
                                    ui.label(RichText::new(text).size(text::SMALL).color(color));
                                    if let Some((text, color)) = decision(&pull.review_decision) {
                                        ui.label(
                                            RichText::new(text).size(text::SMALL).color(color),
                                        );
                                    }
                                    if pull.is_draft {
                                        ui.label(
                                            RichText::new(t!("review.panel.draft"))
                                                .size(text::SMALL)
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
                Message::warning(message).show(ui);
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
            let tab;
            (open_url, tab) = review_header(ui, review, forge);
            let footer = review.assist.height()
                + if review.target.is_some() {
                    230.0
                } else {
                    150.0
                };
            let height = (ui.available_height() - footer).max(120.0);
            tabs::panel(ui, tab, |ui| match review.page {
                Page::Changes => line_action = changes_page(ui, review, height),
                Page::Comments => {
                    if let Some((thread, resolve)) =
                        comments_page(ui, review, height, &mut line_action)
                    {
                        post = Some(resolve_post(lab, number, &thread, resolve));
                    }
                }
            });
            ui.separator();
            assist_click =
                assist::assist_box(ui, &mut review.assist, matches!(review.diff, Some(Ok(_))));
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
}
