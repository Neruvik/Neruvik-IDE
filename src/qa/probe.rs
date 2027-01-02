//! What a scenario can see of the app: a plain snapshot of its state, compared with an
//! `expect` step and written into the report when one fails.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

use super::scenario::{Expect, GitExpect};
use crate::App;
use crate::ui::editor::Layout;

#[derive(Debug, Clone, Serialize)]
pub struct State {
    pub active: Option<String>,
    pub tabs: Vec<Tab>,
    /// The file in front of each pane.
    pub panes: Vec<String>,
    /// The active tab's text, with `\n` line ends.
    #[serde(skip)]
    pub text: String,
    pub cursor: Option<[usize; 2]>,
    /// The text of the line the caret is on.
    pub cursor_line: Option<String>,
    pub carets: usize,
    pub status: String,
    /// The active tab's text as the editor draws it, without folded lines.
    #[serde(skip)]
    pub shown: String,
    /// The blame of the line the caret is on, as "author hash subject".
    pub blame: Option<String>,
    /// Whether an agent request is still running.
    pub agent_busy: bool,
    /// The agent's last answer.
    pub answer: Option<String>,
    /// The gray suggestion after the caret.
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Tab {
    pub path: String,
    pub dirty: bool,
}

impl State {
    pub fn of(app: &App, ctx: &egui::Context) -> Self {
        let active = app.active.and_then(|index| app.tabs.get(index));
        // A large file has its text apart, and a caret counted in bytes.
        let large = active.and_then(|tab| tab.large.as_ref());
        let text = match (active, large) {
            (_, Some(large)) => large.text().unwrap_or_default(),
            (Some(tab), None) => &tab.text,
            (None, None) => "",
        };
        let position = active.map(|tab| match large {
            Some(large) => position(text, text[..large.caret()].chars().count()),
            None => position(text, tab.view.cursor),
        });
        Self {
            active: active.map(|tab| slashed(&tab.relative)),
            tabs: app
                .tabs
                .iter()
                .map(|tab| Tab {
                    path: slashed(&tab.relative),
                    dirty: tab.dirty(),
                })
                .collect(),
            panes: app
                .panes
                .all()
                .iter()
                .filter_map(|pane| pane.front().map(slashed))
                .collect(),
            text: text.to_owned(),
            cursor: position,
            cursor_line: active
                .and(position)
                .and_then(|[line, _]| text.split('\n').nth(line - 1).map(str::to_owned)),
            carets: active.map_or(0, |tab| tab.view.carets.len().max(1)),
            status: app.status.clone(),
            shown: active
                .and_then(|_| Layout::load(ctx))
                .map_or_else(String::new, |layout| layout.text().to_owned()),
            blame: active.zip(position).and_then(|(tab, [line, _])| {
                let commit = app.blame.for_file(&tab.relative)?.commit(line - 1)?;
                Some(format!(
                    "{} {} {}",
                    commit.author,
                    commit.short(),
                    commit.summary
                ))
            }),
            agent_busy: app.agent_job.is_some(),
            answer: app.agent_turns.last().map(|turn| turn.answer.clone()),
            suggestion: app
                .active
                .and_then(|index| app.ghost_text(index))
                .map(str::to_owned),
        }
    }

    /// Every way this state differs from `expect`, apart from the checks that need the
    /// driver: `clipboard`, `visible` and `hidden`.
    pub fn mismatches(&self, expect: &Expect, root: &Path) -> Vec<String> {
        let mut problems = Vec::new();
        let mut check = |ok: bool, problem: &dyn Fn() -> String| {
            if !ok {
                problems.push(problem());
            }
        };
        if let Some(active) = &expect.active {
            check(self.active.as_ref() == Some(active), &|| {
                format!("active tab is {:?}, expected {active:?}", self.active)
            });
        }
        if let Some(tabs) = &expect.tabs {
            let open: Vec<&str> = self.tabs.iter().map(|tab| tab.path.as_str()).collect();
            check(open == *tabs, &|| {
                format!("tabs are {open:?}, expected {tabs:?}")
            });
        }
        if let Some(panes) = &expect.panes {
            check(self.panes == *panes, &|| {
                format!("panes show {:?}, expected {panes:?}", self.panes)
            });
        }
        if let Some(text) = &expect.text {
            check(self.text == *text, &|| {
                format!("text is {:?}, expected {text:?}", self.text)
            });
        }
        if let Some(part) = &expect.text_contains {
            check(self.text.contains(part.as_str()), &|| {
                format!("text {:?} lacks {part:?}", self.text)
            });
        }
        if let Some(part) = &expect.text_lacks {
            check(!self.text.contains(part.as_str()), &|| {
                format!("text {:?} still contains {part:?}", self.text)
            });
        }
        if let Some((number, line)) = &expect.line {
            let actual = number
                .checked_sub(1)
                .and_then(|index| self.text.split('\n').nth(index));
            check(actual == Some(line.as_str()), &|| {
                format!("line {number} is {actual:?}, expected {line:?}")
            });
        }
        if let Some(cursor) = expect.cursor {
            check(self.cursor == Some(cursor), &|| {
                format!("cursor is at {:?}, expected {cursor:?}", self.cursor)
            });
        }
        if let Some(carets) = expect.carets {
            check(self.carets == carets, &|| {
                format!("{} carets, expected {carets}", self.carets)
            });
        }
        if let Some(dirty) = expect.dirty {
            let actual = self.active_tab().map(|tab| tab.dirty);
            check(actual == Some(dirty), &|| {
                format!("active tab dirty is {actual:?}, expected {dirty}")
            });
        }
        if let Some(part) = &expect.status_contains {
            check(self.status.contains(part.as_str()), &|| {
                format!("status {:?} lacks {part:?}", self.status)
            });
        }
        if let Some(part) = &expect.shown_contains {
            check(self.shown.contains(part.as_str()), &|| {
                format!("the editor shows {:?}, which lacks {part:?}", self.shown)
            });
        }
        if let Some(part) = &expect.shown_lacks {
            check(!self.shown.contains(part.as_str()), &|| {
                format!("the editor still shows {part:?}")
            });
        }
        if let Some(part) = &expect.blame_contains {
            let blame = self.blame.as_deref().unwrap_or_default();
            check(blame.contains(part.as_str()), &|| {
                format!("the blame of the caret's line is {blame:?}, which lacks {part:?}")
            });
        }
        if let Some(busy) = expect.agent_busy {
            check(self.agent_busy == busy, &|| {
                format!("agent busy is {}, expected {busy}", self.agent_busy)
            });
        }
        if let Some(part) = &expect.answer_contains {
            let answer = self.answer.as_deref().unwrap_or_default();
            check(answer.contains(part.as_str()), &|| {
                format!("the agent's answer is {answer:?}, which lacks {part:?}")
            });
        }
        if let Some(suggestion) = &expect.suggestion {
            check(self.suggestion.as_ref() == Some(suggestion), &|| {
                format!(
                    "the suggestion is {:?}, expected {suggestion:?}",
                    self.suggestion
                )
            });
        }
        for (path, text) in &expect.files {
            let actual = fs::read_to_string(root.join(native(path))).map_err(|e| e.to_string());
            check(actual.as_ref() == Ok(text), &|| {
                format!(
                    "{} on disk is {actual:?}, expected {text:?}",
                    path.display()
                )
            });
        }
        // Git starts processes, so ask only when everything else already holds.
        if let Some(git) = expect.git.as_ref().filter(|_| problems.is_empty()) {
            problems = git_mismatches(git, root);
        }
        problems
    }

    fn active_tab(&self) -> Option<&Tab> {
        let active = self.active.as_ref()?;
        self.tabs.iter().find(|tab| tab.path == *active)
    }
}

/// Run `git` in the project with a fixed identity and without the person's settings.
///
/// # Errors
///
/// Fails when `git` cannot start, and with its error output when it exits with a failure.
pub fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=Neruvik QA",
            "-c",
            "user.email=qa@neruvik.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.quotepath=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .current_dir(root)
        // Checks run beside the app's own Git commands and must not take the index lock.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "git {}: {}{}",
            args.join(" "),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn git_mismatches(expect: &GitExpect, root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let mut compare = |what: &str, args: &[&str], expected: &[String]| match git(root, args) {
        Ok(output) => {
            let mut actual: Vec<&str> = output.lines().collect();
            actual.sort_unstable();
            actual.dedup();
            if actual != expected {
                problems.push(format!("{what} is {actual:?}, expected {expected:?}"));
            }
        }
        Err(error) => problems.push(error),
    };
    if let Some(branch) = &expect.branch {
        compare(
            "the branch",
            &["branch", "--show-current"],
            std::slice::from_ref(branch),
        );
    }
    if let Some(subject) = &expect.subject {
        compare(
            "the last commit",
            &["log", "-1", "--format=%s"],
            std::slice::from_ref(subject),
        );
    }
    let mut list = |what: &str, args: &[&str], expected: &Option<Vec<String>>| {
        if let Some(expected) = expected {
            compare(what, args, expected);
        }
    };
    list(
        "staged",
        &["diff", "--cached", "--name-only"],
        &expect.staged,
    );
    list("unstaged", &["diff", "--name-only"], &expect.unstaged);
    list(
        "untracked",
        &["ls-files", "--others", "--exclude-standard"],
        &expect.untracked,
    );
    list(
        "conflicted",
        &["diff", "--name-only", "--diff-filter=U"],
        &expect.conflicted,
    );
    problems
}

/// A char offset as a 1-based line and character column.
fn position(text: &str, offset: usize) -> [usize; 2] {
    let before: String = text.chars().take(offset).collect();
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .map_or(0, |line| line.chars().count())
        + 1;
    [line, column]
}

/// The char offset of a 1-based line and character column, clamped to the line's end.
pub fn offset(text: &str, [line, column]: [usize; 2]) -> usize {
    let mut start = 0;
    for (index, content) in text.split('\n').enumerate() {
        let length = content.chars().count();
        if index + 1 == line {
            return start + column.saturating_sub(1).min(length);
        }
        start += length + 1;
    }
    text.chars().count()
}

fn slashed(path: &Path) -> String {
    let parts: Vec<_> = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    parts.join("/")
}

/// A scenario path made of `/` separated parts, as a path of this platform.
pub fn native(path: &Path) -> PathBuf {
    path.to_string_lossy().split('/').collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_characters_from_one() {
        let text = "ab\n😀c\n";
        assert_eq!(position(text, 0), [1, 1]);
        assert_eq!(position(text, 3), [2, 1]);
        assert_eq!(position(text, 4), [2, 2]);
        assert_eq!(position(text, 6), [3, 1]);
    }

    #[test]
    fn offsets_invert_positions_and_clamp_columns() {
        let text = "ab\n😀c\n";
        for offset_in in 0..=6 {
            assert_eq!(offset(text, position(text, offset_in)), offset_in);
        }
        assert_eq!(offset(text, [2, 99]), 5);
        assert_eq!(offset(text, [9, 1]), 6);
    }
}
