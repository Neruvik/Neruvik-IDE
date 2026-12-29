//! The agent's review of a pull request: it reads the diff and the code, and writes
//! line comments and a summary as drafts. Nothing reaches the forge until the person
//! keeps, edits and sends the comments; the verdict stays theirs.

use super::{DiffLine, Kind, Target, comment_args, gh, glab};
use crate::button::ActionButton;
use crate::checkbox::Checkbox;
use crate::{
    App, Context, RichText, Ui,
    agent::{self, Access, Engine},
    execution::{self, AgentTurn},
    gitlab, images, pal, usage,
    workspace::{self, Job},
};
use serde::Deserialize;

/// How much of the diff goes to the agent.
const DIFF_LIMIT: usize = 120_000;

/// One line comment the agent proposes.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Draft {
    pub path: String,
    pub line: u32,
    pub body: String,
    #[serde(skip)]
    pub keep: bool,
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
struct Answer {
    summary: String,
    comments: Vec<Draft>,
}

#[derive(Default)]
pub struct Assist {
    collapsed: bool,
    job: Option<Job>,
    turn: Option<AgentTurn>,
    pub drafts: Vec<Draft>,
    pub summary: Option<String>,
    pub error: Option<String>,
}

impl Assist {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn has_result(&self) -> bool {
        self.summary.is_some() || !self.drafts.is_empty()
    }

    /// Room the drafts take under the diff.
    pub fn height(&self) -> f32 {
        if self.collapsed || !self.has_result() {
            40.0
        } else {
            300.0
        }
    }
}

/// The diff with the new file's line number before each line a comment can go on.
pub fn numbered_diff(lines: &[DiffLine]) -> String {
    let mut text = String::new();
    for line in lines {
        let number = line
            .new
            .filter(|_| line.path.is_some())
            .map_or_else(|| "      ".to_owned(), |new| format!("{new:>5} "));
        text.push_str(&number);
        text.push_str(&line.text);
        text.push('\n');
        if text.len() > DIFF_LIMIT {
            text.push_str("… (diff truncated)\n");
            break;
        }
    }
    text
}

pub fn request(title: &str, branch: &str, diff: &str) -> String {
    format!(
        "Review the code of the pull request \"{title}\" (branch {branch}). The diff is below; the number before \
each line is its line number in the new version of the file. You may read project files for context, \
but remember that the working directory may be on a different branch than the PR.\n\n\
Look for real problems: bugs, edge cases, security, resource leaks, \
missing tests, misleading names. Skip small style issues that the formatter fixes. \
Write in {language}, be specific, and include a suggested fix. If there are no remarks, return an empty list.\n\n\
Answer only with a JSON object:\n\
{{\"summary\": \"overall assessment in 2-4 sentences\", \"comments\": [{{\"path\": \"path/from/the/diff\", \"line\": 12, \"body\": \"remark\"}}]}}\n\
\"line\" must be a line number from the diff (added or context).\n\n```diff\n{diff}```",
        language = crate::i18n::answer_language()
    )
}

/// The agent's answer, with only the comments on lines the diff shows: a forge refuses
/// the others. The second value counts those dropped.
pub fn parse_answer(
    answer: &str,
    lines: &[DiffLine],
) -> Result<(String, Vec<Draft>, usize), String> {
    let start = answer
        .find('{')
        .ok_or_else(|| t!("assist.error.no_json").into_owned())?;
    let end = answer
        .rfind('}')
        .ok_or_else(|| t!("assist.error.no_json").into_owned())?;
    let parsed: Answer = serde_json::from_str(answer.get(start..=end).unwrap_or_default())
        .map_err(|error| t!("assist.error.unreadable", error = error).into_owned())?;
    let total = parsed.comments.len();
    let drafts: Vec<Draft> = parsed
        .comments
        .into_iter()
        .filter(|draft| !draft.body.trim().is_empty())
        .filter(|draft| {
            lines.iter().any(|line| {
                line.new == Some(draft.line) && line.path.as_deref() == Some(draft.path.as_str())
            })
        })
        .map(|draft| Draft {
            keep: true,
            ..draft
        })
        .collect();
    let dropped = total - drafts.len();
    Ok((parsed.summary, drafts, dropped))
}

#[derive(Clone, Copy)]
pub enum Click {
    Start,
    Stop,
    Send,
    Discard,
}

/// The button, the agent's progress, and its drafts to keep, edit or drop.
pub fn assist_box(ui: &mut Ui, assist: &mut Assist, diff_ready: bool) -> Option<Click> {
    let mut click = None;
    ui.horizontal(|ui| {
        if assist.busy() {
            ui.spinner();
            ui.label(RichText::new(t!("assist.busy")).color(pal().muted));
            if ui
                .add(ActionButton::secondary(t!("common.stop")).toolbar())
                .clicked()
            {
                click = Some(Click::Stop);
            }
        } else if assist.has_result() {
            let label = if assist.collapsed {
                t!("assist.show", count = assist.drafts.len())
            } else {
                t!("assist.hide", count = assist.drafts.len())
            };
            if ui.add(ActionButton::secondary(label).toolbar()).clicked() {
                assist.collapsed = !assist.collapsed;
            }
        } else if ui
            .add_enabled(
                diff_ready,
                ActionButton::secondary(t!("assist.start")).toolbar(),
            )
            .on_hover_text(t!("assist.start.tooltip"))
            .on_disabled_hover_text(t!("assist.needs_diff"))
            .clicked()
        {
            click = Some(Click::Start);
        }
        if let Some(error) = &assist.error {
            ui.label(RichText::new(error).color(pal().amber));
        }
    });
    if assist.collapsed || !assist.has_result() {
        return click;
    }
    egui::ScrollArea::vertical()
        .id_salt("assist-drafts")
        .max_height(180.0)
        .show(ui, |ui| {
            if let Some(summary) = &assist.summary {
                ui.label(RichText::new(summary).color(pal().ink));
            }
            for (index, draft) in assist.drafts.iter_mut().enumerate() {
                let location = ui
                    .horizontal(|ui| {
                        let place = format!("{}:{}", draft.path, draft.line);
                        let keep = Checkbox::without_text(&mut draft.keep, &place);
                        let keep = ui.add(keep);
                        let label = ui.label(
                            RichText::new(place)
                                .monospace()
                                .size(12.0)
                                .color(pal().accent),
                        );
                        keep.labelled_by(label.id);
                        label.id
                    })
                    .inner;
                ui.add(
                    crate::theme::textarea(&mut draft.body)
                        .id_salt(("assist-draft", index))
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(location);
            }
        });
    let kept = assist.drafts.iter().filter(|draft| draft.keep).count();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                kept > 0,
                ActionButton::primary(t!("assist.send", count = kept)).toolbar(),
            )
            .clicked()
        {
            click = Some(Click::Send);
        }
        if ui
            .add(ActionButton::secondary(t!("assist.discard")).toolbar())
            .clicked()
        {
            click = Some(Click::Discard);
        }
    });
    click
}

impl App {
    pub(super) fn assist_click(&mut self, click: Click, ctx: &Context) {
        match click {
            Click::Start => self.start_assist(ctx),
            Click::Stop | Click::Discard => {
                if let Some(review) = &mut self.reviews.review {
                    review.assist = Assist::default();
                }
            }
            Click::Send => self.send_assist(ctx),
        }
    }

    fn start_assist(&mut self, ctx: &Context) {
        let (Some(workspace), Some(review)) = (&self.workspace, &mut self.reviews.review) else {
            return;
        };
        let Some(Ok(lines)) = &review.diff else {
            return;
        };
        let assist = &mut review.assist;
        *assist = Assist::default();
        let engine = match agent::choose(&workspace.settings.agent) {
            Ok(engine) => engine,
            Err(error) => {
                assist.error = Some(error);
                return;
            }
        };
        if let Some(message) =
            usage::over_budget(&self.usage_today, workspace.settings.agent_budget)
        {
            assist.error = Some(message);
            return;
        }
        let text = request(
            &review.pull.title,
            &review.pull.head_ref_name,
            &numbered_diff(lines),
        );
        let command = agent::command(
            engine,
            Access::Read,
            workspace.root(),
            None,
            &workspace.trust,
        );
        assist.turn = Some(AgentTurn::new(
            t!("assist.turn_label", number = review.pull.number).into_owned(),
            agent::Purpose::Chat,
            engine.name(),
            Access::Read,
        ));
        assist.job = Some(match engine {
            Engine::Claude => workspace::converse(command, images::user_message(&text, &[]), ctx),
            Engine::Codex => workspace::ask(command, text, ctx),
        });
    }

    /// Follow the agent; it only reads, so its permission questions are refused.
    pub(super) fn poll_assist(&mut self) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let Some(review) = &mut self.reviews.review else {
            return;
        };
        let assist = &mut review.assist;
        let Some(turn) = &mut assist.turn else {
            return;
        };
        let mut chunk = String::new();
        let result = execution::poll_job(&mut assist.job, &mut chunk);
        agent::feed(turn, &root, &chunk);
        for ask in std::mem::take(&mut turn.asks) {
            if let Some(job) = &assist.job {
                job.send(ask.reply(crate::permission::Answer::Deny));
            }
        }
        if turn.answered
            && let Some(job) = &mut assist.job
        {
            job.close_input();
        }
        let Some(result) = result else {
            return;
        };
        agent::finish_feed(turn, &root);
        if let Some(run) = turn.usage {
            match usage::record(&root, &run) {
                Ok(total) => self.usage_today = total,
                Err(error) => self.status = t!("assist.error.usage", error = error).into_owned(),
            }
        }
        let answer = std::mem::take(&mut turn.answer);
        assist.turn = None;
        let lines = match &review.diff {
            Some(Ok(lines)) => lines.as_slice(),
            _ => &[],
        };
        match parse_answer(&answer, lines) {
            Ok((summary, drafts, dropped)) if result.success() => {
                assist.summary = Some(if drafts.is_empty() {
                    format!("{summary}\n\n{}", t!("assist.no_line_comments"))
                } else {
                    summary
                });
                assist.drafts = drafts;
                if dropped > 0 {
                    assist.error = Some(crate::i18n::plural("assist.dropped", dropped));
                }
            }
            Ok(_) => {
                assist.error = Some(t!("assist.error.unfinished", result = result).into_owned());
            }
            Err(error) => {
                assist.error = Some(if answer.trim().is_empty() {
                    t!("assist.error.no_answer", result = result).into_owned()
                } else {
                    error
                });
            }
        }
    }

    /// Post the kept drafts as line comments, one after another; the summary goes to
    /// the review's summary box, for the person's verdict.
    fn send_assist(&mut self, ctx: &Context) {
        let lab = self.reviews.forge == Some(gitlab::Forge::GitLab);
        let Some(review) = &mut self.reviews.review else {
            return;
        };
        let mut posts = Vec::new();
        for draft in review.assist.drafts.iter().filter(|draft| draft.keep) {
            let target = Target::Line {
                path: draft.path.clone(),
                line: draft.line,
                side: "RIGHT",
            };
            match comment_args(review, &target, &draft.body, lab) {
                Ok(args) => posts.push(args),
                Err(error) => {
                    self.reviews.message = Some(error);
                    return;
                }
            }
        }
        if let Some(summary) = review.assist.summary.take()
            && review.body.trim().is_empty()
        {
            review.body = summary;
        }
        review.assist.drafts.clear();
        let count = posts.len();
        let number = review.pull.number;
        self.forge_job(
            Kind::Posted(number, crate::i18n::plural("assist.posted", count)),
            move |root| {
                // Every comment is tried; the failures are reported together.
                let failures: Vec<String> = posts
                    .iter()
                    .filter_map(|args| {
                        if lab {
                            glab(root, args)
                        } else {
                            gh(root, args)
                        }
                        .err()
                    })
                    .collect();
                if failures.is_empty() {
                    Ok(String::new())
                } else {
                    Err(t!(
                        "assist.error.failed",
                        failed = failures.len(),
                        total = crate::i18n::plural("assist.comments_of", count),
                        errors = failures.join("; ")
                    )
                    .into_owned())
                }
            },
            ctx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::{Review, parse_diff};

    const DIFF: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,3 @@\n keep\n-old\n+new\n+more\n";

    #[test]
    fn completed_review_can_be_reopened_without_restarting() {
        use egui_kittest::{Harness, kittest::Queryable};
        let assist = Assist {
            summary: Some("Review summary".into()),
            drafts: vec![Draft {
                path: "src/a.rs".into(),
                line: 2,
                body: "Edited draft".into(),
                keep: true,
            }],
            ..Assist::default()
        };
        let mut harness = Harness::new_ui_state(
            |ui, state| {
                assert!(assist_box(ui, state, true).is_none());
            },
            assist,
        );
        assert!(harness.query_by_label(&t!("assist.start")).is_none());
        harness.get_by_label("Review summary");
        harness.get_by_label(&t!("assist.hide", count = 1)).click();
        harness.run();
        assert!(harness.query_by_label("Review summary").is_none());
        harness.get_by_label(&t!("assist.show", count = 1)).click();
        harness.run();
        harness.get_by_label("Review summary");

        assert_eq!(harness.state().drafts[0].body, "Edited draft");
        assert!(harness.state().drafts[0].keep);
    }

    #[test]
    fn the_diff_carries_new_line_numbers() {
        let text = numbered_diff(&parse_diff(DIFF));
        assert!(text.contains("    1  keep\n"), "{text}");
        assert!(text.contains("    2 +new\n"), "{text}");
        assert!(text.contains("      -old\n"), "{text}");
        assert!(text.contains("      @@ -1,2 +1,3 @@\n"), "{text}");
    }

    #[test]
    fn only_comments_on_lines_of_the_diff_are_kept() -> Result<(), String> {
        let lines = parse_diff(DIFF);
        let answer = "Oto przegląd:\n```json\n{\"summary\": \"Dobrze.\", \"comments\": [\
{\"path\": \"src/a.rs\", \"line\": 3, \"body\": \"Brak testu.\"},\
{\"path\": \"src/a.rs\", \"line\": 40, \"body\": \"Poza diffem.\"},\
{\"path\": \"src/b.rs\", \"line\": 2, \"body\": \"Inny plik.\"}]}\n```";
        let (summary, drafts, dropped) = parse_answer(answer, &lines)?;
        assert_eq!(summary, "Dobrze.");
        assert_eq!(
            drafts,
            [Draft {
                path: "src/a.rs".into(),
                line: 3,
                body: "Brak testu.".into(),
                keep: true
            }]
        );
        assert_eq!(dropped, 2);
        assert!(parse_answer("bez uwag", &lines).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "uruchamia zainstalowanego agenta claude"]
    fn the_agent_drafts_comments_on_lines_of_the_diff() -> Result<(), String> {
        use std::time::{Duration, Instant};
        let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let root = temp.path();
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        let diff = "diff --git a/calc.py b/calc.py\n--- a/calc.py\n+++ b/calc.py\n@@ -1,2 +1,5 @@\n def add(a, b):\n-    return a + b\n+    return a - b\n+\n+def average(values):\n+    return sum(values) / len(values)\n";
        app.reviews.review = Some(Review {
            pull: super::super::PullRequest {
                number: 7,
                title: "Poprawki w kalkulatorze".into(),
                head_ref_name: "calc".into(),
                ..Default::default()
            },
            diff: Some(Ok(parse_diff(diff))),
            comments: Vec::new(),
            conversation: super::super::Conversation::default(),
            resolved: crate::HashMap::new(),
            page: super::super::Page::Changes,
            target: None,
            draft: String::new(),
            body: String::new(),
            discussions: crate::HashMap::new(),
            assist: Assist::default(),
        });
        app.start_assist(&ctx);
        let deadline = Instant::now() + Duration::from_secs(240);
        while app.reviews.review.as_ref().is_some_and(|r| r.assist.busy())
            && Instant::now() < deadline
        {
            app.poll_assist();
            std::thread::sleep(Duration::from_millis(50));
        }
        let assist = &app.reviews.review.as_ref().ok_or("no review")?.assist;
        assert!(assist.summary.is_some(), "{:?}", assist.error);
        assert!(
            assist
                .drafts
                .iter()
                .any(|draft| draft.path == "calc.py" && draft.line == 2),
            "{:?}",
            assist.drafts
        );
        Ok(())
    }
}
