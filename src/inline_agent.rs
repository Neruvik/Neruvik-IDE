//! The agent in the editor (Ctrl+I): the selection, or the line at the cursor, is
//! rewritten as the person asks. The agent only reads; its new code comes back as a diff
//! to insert or drop, and the file changes only in the editor, as an unsaved edit.

use crate::{
    agent::{self, Access, Engine},
    execution::{self, AgentTurn},
    images, language, name, pal, proposal, ui, usage,
    workspace::{self, Job},
    App, Context, Frame, Key, RichText, Stroke,
};

/// How much of the file goes along as context.
const FILE_LIMIT: usize = 40_000;

/// The rewrite being asked for, worked on, or shown.
#[derive(Default)]
pub struct Inline {
    pub open: bool,
    pub prompt: String,
    /// The tab and the characters the rewrite replaces, with their text when asked.
    path: std::path::PathBuf,
    start: usize,
    end: usize,
    original: String,
    job: Option<Job>,
    turn: Option<AgentTurn>,
    /// The agent's new code, waiting for the person.
    pub result: Option<String>,
    pub error: Option<String>,
    focus: bool,
}

impl Inline {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Close the box; a running rewrite stops.
    pub fn close(&mut self) {
        self.job = None;
        self.turn = None;
        self.open = false;
    }
}

/// The code in the agent's answer: the first fenced block, or the whole answer.
pub fn code(answer: &str) -> String {
    let Some(open) = answer.find("```") else {
        return answer.trim_matches('\n').to_owned();
    };
    let body = &answer[open + 3..];
    // The fence's language tag ends at the first line break.
    let body = body.split_once('\n').map_or("", |(_, rest)| rest);
    let close = body.find("\n```").map_or(body.len(), |close| close + 1);
    body[..close].to_owned()
}

/// Keep the fragment's trailing line break as the original had it.
fn fit(original: &str, new: &str) -> String {
    let mut new = new.trim_end_matches('\n').to_owned();
    if original.ends_with('\n') {
        new.push('\n');
    }
    new
}

fn request(path: &str, file: &str, lines: (usize, usize), fragment: &str, ask: &str) -> String {
    let file: String = file.chars().take(FILE_LIMIT).collect();
    format!(
        "Rewrite the fragment of the file {path} (lines {}-{}) according to the instruction: {ask}\n\n\
Answer only with the new code of this fragment in a single ``` block, with no explanations before or after. \
Keep the indentation and style of the file. Do not change anything outside the fragment; you may read other project files if it helps.\n\n\
Fragment:\n```\n{fragment}\n```\n\nThe whole file for context:\n```\n{file}\n```",
        lines.0, lines.1
    )
}

impl App {
    /// Ctrl+I: the selection, or the cursor's line, and the box for the request.
    pub(super) fn open_inline(&mut self, ctx: &Context) {
        let Some(index) = self.active else {
            return;
        };
        if self.inline.busy() {
            return;
        }
        let tab = &self.tabs[index];
        let id = ui::editor::editor_id(
            self.workspace.as_ref().map(crate::Workspace::root),
            &tab.relative,
        );
        let range = crate::text_edit::TextEditState::load(ctx, id)
            .and_then(|state| state.cursor.char_range())
            .map(|range| range.sorted())
            .map(|[a, b]| (a.index, b.index));
        let (start, end) = match range {
            Some((a, b)) if a != b => (a, b),
            _ => line_at(&tab.text, tab.cursor),
        };
        self.inline = Inline {
            open: true,
            prompt: std::mem::take(&mut self.inline.prompt),
            path: tab.relative.clone(),
            original: tab.text.chars().skip(start).take(end - start).collect(),
            start,
            end,
            focus: true,
            ..Inline::default()
        };
    }

    fn send_inline(&mut self, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| tab.relative == self.inline.path)
        else {
            return;
        };
        let engine = match agent::choose(&workspace.settings.agent) {
            Ok(engine) => engine,
            Err(error) => {
                self.inline.error = Some(error);
                return;
            }
        };
        if let Some(message) =
            usage::over_budget(&self.usage_today, workspace.settings.agent_budget)
        {
            self.inline.error = Some(message);
            return;
        }
        let first = language::position(&tab.text, self.inline.start).line + 1;
        let last = first
            + self
                .inline
                .original
                .trim_end_matches('\n')
                .matches('\n')
                .count();
        let text = request(
            &tab.relative.display().to_string(),
            &tab.text,
            (first, last),
            &self.inline.original,
            self.inline.prompt.trim(),
        );
        let command = agent::command(
            engine,
            Access::Read,
            workspace.root(),
            None,
            &workspace.trust,
        );
        self.inline.turn = Some(AgentTurn::new(
            self.inline.prompt.clone(),
            agent::Purpose::Chat,
            engine.name(),
            Access::Read,
        ));
        self.inline.job = Some(match engine {
            Engine::Claude => workspace::converse(command, images::user_message(&text, &[]), ctx),
            Engine::Codex => workspace::ask(command, text, ctx),
        });
        self.inline.result = None;
        self.inline.error = None;
    }

    /// Follow the agent; its questions are refused, since this rewrite only reads.
    pub(super) fn poll_inline(&mut self) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let Some(turn) = &mut self.inline.turn else {
            return;
        };
        let mut chunk = String::new();
        let result = execution::poll_job(&mut self.inline.job, &mut chunk);
        agent::feed(turn, &root, &chunk);
        for ask in std::mem::take(&mut turn.asks) {
            if let Some(job) = &self.inline.job {
                job.send(ask.reply(crate::permission::Answer::Deny));
            }
        }
        if turn.answered {
            if let Some(job) = &mut self.inline.job {
                job.close_input();
            }
        }
        let Some(result) = result else {
            return;
        };
        agent::finish_feed(turn, &root);
        if let Some(run) = turn.usage {
            match usage::record(&root, &run) {
                Ok(total) => self.usage_today = total,
                Err(error) => {
                    self.status = t!("app.status.usage_save_failed", error = error).into_owned();
                }
            }
        }
        let answer = std::mem::take(&mut turn.answer);
        self.inline.turn = None;
        if result.success() && !answer.trim().is_empty() {
            self.inline.result = Some(fit(&self.inline.original, &code(&answer)));
        } else {
            self.inline.error = Some(if answer.trim().is_empty() {
                t!("inline_agent.error.no_answer", result = result).into_owned()
            } else {
                answer
            });
        }
    }

    /// Put the new code in place of the fragment, if the fragment is still there.
    fn accept_inline(&mut self) {
        let Some(new) = self.inline.result.take() else {
            return;
        };
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.relative == self.inline.path)
        else {
            return;
        };
        let current: String = tab
            .text
            .chars()
            .skip(self.inline.start)
            .take(self.inline.end - self.inline.start)
            .collect();
        if current != self.inline.original {
            self.inline.error = Some(t!("inline_agent.error.changed").into_owned());
            return;
        }
        let start = crate::byte_at(&tab.text, self.inline.start);
        let end = crate::byte_at(&tab.text, self.inline.end);
        tab.text.replace_range(start..end, &new);
        tab.changes += 1;
        tab.highlight = None;
        tab.cursor = self.inline.start + new.chars().count();
        self.jump = Some(tab.cursor);
        self.status = t!("inline_agent.status.changed", name = name(&tab.relative)).into_owned();
        self.inline.open = false;
        self.inline.prompt.clear();
        self.focus_editor = true;
    }

    /// The box at the top of the editor: the request, the work, and the diff.
    pub(super) fn inline_window(&mut self, ctx: &Context) {
        if !self.inline.open {
            return;
        }
        let mut click = None;
        let mut open = true;
        egui::Window::new(t!("inline_agent.title"))
            .id(egui::Id::new("inline-agent"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(560.0)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 90.0])
            .show(ctx, |ui| click = self.inline_body(ui));
        if !open || click == Some(InlineClick::Close) {
            self.inline.close();
            self.focus_editor = true;
            return;
        }
        match click {
            Some(InlineClick::Send) => self.send_inline(ctx),
            Some(InlineClick::Accept) => self.accept_inline(),
            _ => {}
        }
    }

    fn inline_body(&mut self, ui: &mut egui::Ui) -> Option<InlineClick> {
        let mut click = None;
        let lines = self
            .inline
            .original
            .trim_end_matches('\n')
            .matches('\n')
            .count()
            + 1;
        ui.label(
            RichText::new(format!(
                "{} · {}",
                name(&self.inline.path),
                crate::i18n::plural("inline_agent.lines", lines)
            ))
            .size(11.5)
            .color(pal().muted),
        );
        let input = ui.add_enabled(
            !self.inline.busy(),
            egui::TextEdit::singleline(&mut self.inline.prompt)
                .hint_text(t!("inline_agent.prompt.hint"))
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut self.inline.focus) {
            input.request_focus();
        }
        let enter = input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        if self.inline.busy() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(t!("inline_agent.busy")).color(pal().muted));
            });
        } else if let Some(new) = &self.inline.result {
            diff_view(ui, &self.inline.original, new);
            ui.horizontal(|ui| {
                if ui
                    .add(crate::theme::primary(egui::Button::new(t!(
                        "inline_agent.insert"
                    ))))
                    .clicked()
                {
                    click = Some(InlineClick::Accept);
                }
                if ui.button(t!("inline_agent.discard")).clicked() {
                    click = Some(InlineClick::Close);
                }
                ui.label(
                    RichText::new(t!("inline_agent.enter_hint"))
                        .size(11.0)
                        .color(pal().muted),
                );
            });
        }
        if let Some(error) = &self.inline.error {
            ui.add(egui::Label::new(RichText::new(error).color(pal().amber)).wrap());
        }
        if enter && !self.inline.prompt.trim().is_empty() && !self.inline.busy() {
            click = Some(InlineClick::Send);
        }
        click
    }
}

#[derive(Clone, Copy, PartialEq)]
enum InlineClick {
    Send,
    Accept,
    Close,
}

/// The characters of the line at `cursor`, with its line break.
fn line_at(text: &str, cursor: usize) -> (usize, usize) {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let start = chars[..cursor]
        .iter()
        .rposition(|c| *c == '\n')
        .map_or(0, |at| at + 1);
    let end = chars[cursor..]
        .iter()
        .position(|c| *c == '\n')
        .map_or(chars.len(), |at| cursor + at + 1);
    (start, end)
}

/// Old and new code, line by line.
fn diff_view(ui: &mut egui::Ui, old: &str, new: &str) {
    Frame::new()
        .fill(pal().card)
        .stroke(Stroke::new(1.0_f32, pal().line))
        .corner_radius(6.0)
        .inner_margin(6.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::both().max_height(320.0).show(ui, |ui| {
                for line in proposal::unified(old, new) {
                    let color = match line.chars().next() {
                        Some('+') => pal().green,
                        Some('-') => pal().error,
                        _ => pal().muted,
                    };
                    ui.label(RichText::new(line).monospace().size(12.0).color(color));
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_comes_out_of_the_fence() {
        assert_eq!(
            code("```rust\nlet a = 1;\nlet b = 2;\n```\n"),
            "let a = 1;\nlet b = 2;\n"
        );
        assert_eq!(code("Proszę:\n```\nx\n```\nGotowe."), "x\n");
        assert_eq!(code("let a = 1;\n"), "let a = 1;");
    }

    #[test]
    fn the_fragment_keeps_its_line_break() {
        assert_eq!(fit("a\n", "b"), "b\n");
        assert_eq!(fit("a", "b\n\n"), "b");
    }

    #[test]
    fn without_a_selection_the_line_is_taken() {
        let text = "pierwsza\ndruga\ntrzecia";
        assert_eq!(line_at(text, 11), (9, 15));
        assert_eq!(line_at(text, 20), (15, 22));
        assert_eq!(line_at("", 0), (0, 0));
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use std::{
        fs, io,
        path::Path,
        time::{Duration, Instant},
    };

    #[test]
    #[ignore = "uruchamia zainstalowanego agenta claude"]
    fn the_agent_rewrites_the_line_and_it_lands_after_accepting() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("calc.py"), "def add(a, b):\n    return a - b\n")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        app.open_tab(Path::new("calc.py"));
        app.tabs[0].cursor = 20;
        app.open_inline(&ctx);
        assert_eq!(app.inline.original, "    return a - b\n");
        app.inline.prompt = "popraw błąd: funkcja ma dodawać".into();
        app.send_inline(&ctx);
        let deadline = Instant::now() + Duration::from_secs(180);
        while app.inline.busy() && Instant::now() < deadline {
            app.poll_inline();
            std::thread::sleep(Duration::from_millis(50));
        }
        let result = app.inline.result.clone();
        assert!(
            result.as_deref().is_some_and(|code| code.contains("a + b")),
            "{result:?} {:?}",
            app.inline.error
        );
        assert!(
            app.tabs[0].text.contains("a - b"),
            "nothing changes before accepting"
        );
        app.accept_inline();
        assert_eq!(app.tabs[0].text, "def add(a, b):\n    return a + b\n");
        assert!(app.tabs[0].dirty());
        Ok(())
    }
}
