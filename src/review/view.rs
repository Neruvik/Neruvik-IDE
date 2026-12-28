//! The review window: its header, the pages with changes and comments, and the boxes that
//! write them.

use super::{
    Frame, Kind, Page, Review, RichText, Target, Ui, Verdict, ci, decision, gitlab, pal, threads,
};
use crate::button::ActionButton;
use crate::tabs::{Tab, TabStrip};

/// A request to the forge CLI and what to report when it succeeds.
pub(super) type Post = (Kind, Vec<String>);

/// Title, author, branch and CI, then the Changes and Comments pages; true to open the
/// pull request in the browser, and the ID of the selected tab.
pub(super) fn review_header(
    ui: &mut Ui,
    review: &mut Review,
    forge: gitlab::Forge,
) -> (bool, egui::Id) {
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
                .add(
                    ActionButton::secondary(t!("review.header.open_in", forge = forge.name()))
                        .toolbar(),
                )
                .clicked();
        });
    });
    let count = review.comments.len()
        + review.conversation.comments.len()
        + review
            .conversation
            .reviews
            .iter()
            .filter(|r| !r.body.is_empty())
            .count();
    let tabs = [
        Tab::new(Page::Changes, t!("review.page.changes")),
        Tab::new(Page::Comments, t!("review.page.comments")).count(count),
    ];
    let shown = TabStrip::new(t!("review.pages"), tabs).show(ui, &mut review.page);
    (open_url, shown.selected)
}

pub(super) fn resolve_post(lab: bool, number: u64, thread: &str, resolve: bool) -> Post {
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
pub(super) fn comment_box(
    ui: &mut Ui,
    review: &mut Review,
    lab: bool,
) -> Result<Option<Post>, String> {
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
                ActionButton::primary(t!("review.comment.send")).row(),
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
        if ui
            .add(ActionButton::secondary(t!("common.cancel")).row())
            .clicked()
        {
            review.target = None;
        }
    });
    result
}

/// The forge CLI arguments that post the draft at the target.
pub(super) fn comment_args(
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
pub(super) fn summary_box(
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
            .add(ActionButton::secondary(t!("review.verdict.approve")).toolbar())
            .clicked()
        {
            verdict = Some(Verdict::Approve);
        }
        if ui
            .add_enabled(
                has_body,
                ActionButton::secondary(t!("review.verdict.request_changes")).toolbar(),
            )
            .clicked()
        {
            verdict = Some(Verdict::RequestChanges);
        }
        if ui
            .add_enabled(
                has_body,
                ActionButton::secondary(t!("review.verdict.comment")).toolbar(),
            )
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

pub(super) fn changes_page(ui: &mut Ui, review: &mut Review, height: f32) -> Option<LineAction> {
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
                                    ui.close();
                                }
                                if ui.button(t!("review.diff.menu.open")).clicked() {
                                    action = Some(LineAction::Open(path.clone(), new));
                                    ui.close();
                                }
                                if ui.button(t!("review.diff.menu.trace")).clicked() {
                                    action = Some(LineAction::Trace(path.clone(), new));
                                    ui.close();
                                }
                                if ui.button(t!("review.diff.menu.propose")).clicked() {
                                    action = Some(LineAction::Propose {
                                        path: path.clone(),
                                        line: new,
                                        notes: Vec::new(),
                                    });
                                    ui.close();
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
    let compact = |ui: &mut Ui, text| ui.add(ActionButton::secondary(text).row()).clicked();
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

pub(super) fn comments_page(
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
                                .add(ActionButton::secondary(t!("review.comments.reply")).row())
                                .clicked()
                            {
                                reply = Some(root.id);
                            }
                            if let Some(line) = root.line {
                                if ui
                                    .add(ActionButton::secondary(t!("review.comments.fix")).row())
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
                                    .add(ActionButton::secondary(t!("review.comments.trace")).row())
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
