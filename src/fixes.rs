//! "Fix this" from wherever an error shows up: a failed command, the shell's screen, a
//! problem from a language server. The agent works in the Execute mode, so its changes
//! come back as a reviewable, undoable piece of work.

use crate::button::{ActionButton, IconButton};
use crate::{App, Context, Path, PathBuf, RichText, Ui, pal};

const OUTPUT_TAIL: usize = 6000;

/// Where the error came from, for the prompt and the label of the agent's turn.
pub enum Source {
    /// A command from the Commands tab that exited with an error.
    Command(String),
    /// What the interactive shell shows.
    Shell,
    /// Problems the language servers report, as `path:line: message`.
    Problems(Vec<String>),
}

impl Source {
    fn label(&self) -> String {
        match self {
            Self::Command(command) => t!("fixes.label.command", command = command).into_owned(),
            Self::Shell => t!("fixes.label.shell").into_owned(),
            Self::Problems(lines) if lines.len() == 1 => {
                t!("fixes.label.command", command = lines[0]).into_owned()
            }
            Self::Problems(lines) => t!("fixes.label.problems", count = lines.len()).into_owned(),
        }
    }
}

/// The request for the agent: what failed and the end of its output.
pub fn prompt(source: &Source, output: &str) -> String {
    let output = tail(output.trim(), OUTPUT_TAIL);
    match source {
        Source::Command(command) => format!(
            "The command `{command}`, run in the project directory, fails. Find the cause and fix the code \
so that it passes, without changing the intended behavior. Change tests or configuration only when they are clearly wrong. \
If this is a build or test command, run it again to check the fix.\n\nEnd of the output:\n```\n{output}\n```"
        ),
        Source::Shell => format!(
            "This is a terminal screen in the project directory. The last command ended with an error. Find the cause \
in the project code and fix it, without changing the intended behavior. If the error does not come from the code (e.g. a missing program, \
a misconfigured environment), do not change any files, only explain in {language} what needs to be done.\n\nScreen:\n```\n{output}\n```",
            language = crate::i18n::answer_language()
        ),
        Source::Problems(lines) => format!(
            "Language servers report these errors in the project. Fix the code so that they go away, without changing the intended \
behavior. Check the fix with a build.\n\n{}",
            lines.join("\n")
        ),
    }
}

fn tail(text: &str, limit: usize) -> &str {
    let mut start = text.len().saturating_sub(limit);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// A diagnostic as `path:line: message`, the path relative to the project.
pub fn problem_line(root: &Path, uri: &url::Url, diagnostic: &serde_json::Value) -> String {
    let path = uri
        .to_file_path()
        .ok()
        .and_then(|path| path.strip_prefix(root).ok().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from(uri.path()));
    format!(
        "{}:{}: {}",
        path.display(),
        diagnostic["range"]["start"]["line"].as_u64().unwrap_or(0) + 1,
        diagnostic["message"].as_str().unwrap_or_default()
    )
}

impl App {
    /// Hand an error to the agent; its changes come back for review in the agent panel.
    pub(super) fn fix_error(&mut self, source: &Source, output: &str, ctx: &Context) {
        let request = prompt(source, output);
        let _ = self.start_work(
            source.label(),
            &request,
            crate::agent::Followup::FailedCommand,
            ctx,
        );
    }

    /// A failed command in the Commands tab, with the button that hands it to the agent.
    pub(super) fn failed_command_bar(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(command) = self.views.failed_command.clone() else {
            return;
        };
        let mut fix = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(t!("fixes.bar.failed", command = command)).color(pal().amber));
            fix = ui
                .add_enabled(
                    self.agent_job.is_none(),
                    ActionButton::secondary(t!("fixes.bar.fix")).toolbar(),
                )
                .on_hover_text(t!("fixes.bar.fix.tooltip"))
                .clicked();
            if ui
                .add(IconButton::close(t!("fixes.bar.hide.tooltip")))
                .clicked()
            {
                self.views.failed_command = None;
            }
        });
        if fix {
            let output = self.execution.terminal.log().to_owned();
            self.fix_error(&Source::Command(command), &output, ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prompts_carry_the_command_and_the_end_of_the_output() {
        let output = format!(
            "{}\nerror[E0425]: cannot find value `x`",
            "noise\n".repeat(2000)
        );
        let text = prompt(&Source::Command("cargo test".into()), &output);
        assert!(
            text.contains("`cargo test`") && text.contains("error[E0425]"),
            "{text}"
        );
        assert!(text.len() < OUTPUT_TAIL + 1000, "{}", text.len());
        assert_eq!(Source::Command("make".into()).label(), "Fix: make");
        let problems = Source::Problems(vec!["src/a.rs:3: expected `;`".into()]);
        assert_eq!(problems.label(), "Fix: src/a.rs:3: expected `;`");
        assert!(prompt(&problems, "").contains("src/a.rs:3"));
    }

    #[test]
    fn problems_are_relative_to_the_project() {
        let root = std::env::temp_dir().join("neruvik-project");
        let uri = url::Url::from_file_path(root.join("src/main.rs")).unwrap();
        let diagnostic =
            json!({"range": {"start": {"line": 4, "character": 0}}, "message": "unused"});
        let line = problem_line(&root, &uri, &diagnostic);
        assert_eq!(
            line,
            format!("{}:5: unused", Path::new("src").join("main.rs").display())
        );
    }
}
