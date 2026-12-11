//! What a scenario can see of the app: a plain snapshot of its state, compared with an
//! `expect` step and written into the report when one fails.
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::scenario::Expect;
use crate::App;

#[derive(Debug, Clone, Serialize)]
pub struct State {
    pub active: Option<String>,
    pub tabs: Vec<Tab>,
    /// The active tab's text, with `\n` line ends.
    #[serde(skip)]
    pub text: String,
    pub cursor: Option<[usize; 2]>,
    /// The text of the line the caret is on.
    pub cursor_line: Option<String>,
    pub carets: usize,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Tab {
    pub path: String,
    pub dirty: bool,
}

impl State {
    pub fn of(app: &App) -> Self {
        let active = app.active.and_then(|index| app.tabs.get(index));
        let position = active.map(|tab| position(&tab.text, tab.cursor));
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
            text: active.map_or_else(String::new, |tab| tab.text.clone()),
            cursor: position,
            cursor_line: active
                .zip(position)
                .and_then(|(tab, [line, _])| tab.text.split('\n').nth(line - 1).map(str::to_owned)),
            carets: if app.carets.is_multi() {
                app.carets.len()
            } else {
                usize::from(active.is_some())
            },
            status: app.status.clone(),
        }
    }

    /// Every way this state differs from `expect`, apart from the checks that need the
    /// driver: `clipboard` and `visible`.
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
        for (path, text) in &expect.files {
            let actual = fs::read_to_string(root.join(native(path))).map_err(|e| e.to_string());
            check(actual.as_ref() == Ok(text), &|| {
                format!(
                    "{} on disk is {actual:?}, expected {text:?}",
                    path.display()
                )
            });
        }
        problems
    }

    fn active_tab(&self) -> Option<&Tab> {
        let active = self.active.as_ref()?;
        self.tabs.iter().find(|tab| tab.path == *active)
    }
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
