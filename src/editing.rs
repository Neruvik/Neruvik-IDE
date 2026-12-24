//! Line edits behind editor shortcuts: comments, duplicating, moving and deleting lines,
//! going to a line, and applying text edits from a language server.
//!
//! Offsets are char indices, as in the editor; a selection is an anchor and a head.
use super::{
    App, Context, FileText, Format, Key, Operation, Path, PathBuf, RichText, Value, Workspace,
    language, name, pal, tools, ui, workspace,
};
use crate::language::Range;
use std::io;

/// The text after an edit and the selection to restore.
#[derive(Debug, PartialEq)]
pub struct Edit {
    pub text: String,
    pub anchor: usize,
    pub head: usize,
}

/// The line comment marker for an editor language supported without a plugin.
pub fn comment_prefix(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?;
    if matches!(name, "Makefile" | "makefile" | "GNUmakefile") || name.starts_with(".env") {
        return Some("#");
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" | "php" | "go" | "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx"
        | "java" | "kt" | "kts" | "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "swift" | "dart"
        | "scala" | "scss" | "less" | "proto" | "jsonc" => "//",
        "sh" | "bash" | "zsh" | "fish" | "py" | "rb" | "pl" | "yaml" | "yml" | "toml" | "mk"
        | "http" | "rest" | "conf" | "r" | "ex" | "exs" | "gitignore" => "#",
        "sql" | "lua" | "hs" => "--",
        _ => return None,
    })
}

struct Block {
    lines: Vec<String>,
    first: usize,
    last: usize,
    /// (line, column) of the anchor and the head.
    anchor: (usize, usize),
    head: (usize, usize),
}

impl Block {
    /// The lines a selection touches; a selection ending at a line start leaves that line out.
    fn new(text: &str, anchor: usize, head: usize) -> Self {
        let lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        let locate = |offset: usize| {
            let mut rest = offset;
            for (index, line) in lines.iter().enumerate() {
                let length = line.chars().count();
                if rest <= length {
                    return (index, rest);
                }
                rest -= length + 1;
            }
            let last = lines.len() - 1;
            (last, lines[last].chars().count())
        };
        let (anchor, head) = (locate(anchor), locate(head));
        let (low, high) = (anchor.min(head), anchor.max(head));
        let last = if high.1 == 0 && high.0 > low.0 {
            high.0 - 1
        } else {
            high.0
        };
        Self {
            lines,
            first: low.0,
            last,
            anchor,
            head,
        }
    }

    fn offset(&self, (line, column): (usize, usize)) -> usize {
        let line = line.min(self.lines.len() - 1);
        self.lines[..line]
            .iter()
            .map(|text| text.chars().count() + 1)
            .sum::<usize>()
            + column.min(self.lines[line].chars().count())
    }

    fn finish(self, anchor: (usize, usize), head: (usize, usize)) -> Edit {
        Edit {
            anchor: self.offset(anchor),
            head: self.offset(head),
            text: self.lines.join("\n"),
        }
    }

    /// Lines that can move, leaving out the empty line after a final newline.
    fn movable(&self) -> usize {
        if self.lines.len() > 1 && self.lines.last().is_some_and(String::is_empty) {
            self.lines.len() - 1
        } else {
            self.lines.len()
        }
    }
}

fn indent(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').count()
}

/// Comment the selected lines, or uncomment them when all of them are comments.
pub fn toggle_comment(text: &str, anchor: usize, head: usize, prefix: &str) -> Edit {
    let mut block = Block::new(text, anchor, head);
    let range = block.first..=block.last;
    let mut targets: Vec<usize> = range
        .clone()
        .filter(|&line| !block.lines[line].trim().is_empty())
        .collect();
    if targets.is_empty() {
        targets = range.collect();
    }
    let commented = targets
        .iter()
        .all(|&line| block.lines[line].trim_start().starts_with(prefix));
    // Per line: the column where text was inserted or removed, and how many chars.
    let mut changes = Vec::new();
    if commented {
        for &line in &targets {
            let text = &mut block.lines[line];
            let column = indent(text);
            let start = text
                .char_indices()
                .nth(column)
                .map_or(text.len(), |(i, _)| i);
            let mut end = start + prefix.len();
            let mut removed = prefix.chars().count();
            if text[end..].starts_with(' ') {
                end += 1;
                removed += 1;
            }
            text.replace_range(start..end, "");
            changes.push((line, column, removed, false));
        }
    } else {
        let column = targets
            .iter()
            .map(|&line| indent(&block.lines[line]))
            .min()
            .unwrap_or(0);
        let insert = format!("{prefix} ");
        for &line in &targets {
            let text = &mut block.lines[line];
            let start = text
                .char_indices()
                .nth(column)
                .map_or(text.len(), |(i, _)| i);
            text.insert_str(start, &insert);
            changes.push((line, column, insert.chars().count(), true));
        }
    }
    let shift = |(line, column): (usize, usize)| {
        let Some(&(_, at, length, added)) = changes.iter().find(|change| change.0 == line) else {
            return (line, column);
        };
        if added && column >= at {
            (line, column + length)
        } else if !added && column > at {
            (line, column - length.min(column - at))
        } else {
            (line, column)
        }
    };
    let (anchor, head) = (shift(block.anchor), shift(block.head));
    block.finish(anchor, head)
}

/// Copy the selected lines below themselves and select the copy.
pub fn duplicate_lines(text: &str, anchor: usize, head: usize) -> Edit {
    let mut block = Block::new(text, anchor, head);
    let copy: Vec<String> = block.lines[block.first..=block.last].to_vec();
    let count = copy.len();
    let at = block.last + 1;
    block.lines.splice(at..at, copy);
    let down = |(line, column): (usize, usize)| (line + count, column);
    let (anchor, head) = (down(block.anchor), down(block.head));
    block.finish(anchor, head)
}

/// Swap the selected lines with the line above or below; `None` at the edge of the file.
pub fn move_lines(text: &str, anchor: usize, head: usize, up: bool) -> Option<Edit> {
    let mut block = Block::new(text, anchor, head);
    if block.last >= block.movable() {
        return None;
    }
    if up {
        if block.first == 0 {
            return None;
        }
        let line = block.lines.remove(block.first - 1);
        block.lines.insert(block.last, line);
    } else {
        if block.last + 1 >= block.movable() {
            return None;
        }
        let line = block.lines.remove(block.last + 1);
        block.lines.insert(block.first, line);
    }
    let step = |(line, column): (usize, usize)| (if up { line - 1 } else { line + 1 }, column);
    let (anchor, head) = (step(block.anchor), step(block.head));
    Some(block.finish(anchor, head))
}

/// Remove the selected lines and keep the caret's column on the line that takes their place.
pub fn delete_lines(text: &str, anchor: usize, head: usize) -> Edit {
    let mut block = Block::new(text, anchor, head);
    let column = block.head.1;
    block.lines.drain(block.first..=block.last);
    if block.lines.is_empty() {
        block.lines.push(String::new());
    }
    let caret = (block.first.min(block.lines.len() - 1), column);
    block.finish(caret, caret)
}

/// Parse `line` or `line:column`, both counted from 1, into a zero-based position.
pub fn parse_line(input: &str) -> Option<language::Position> {
    let mut parts = input.trim().splitn(2, [':', ',']);
    let line: usize = parts.next()?.trim().parse().ok()?;
    let column: usize = match parts.next() {
        Some(column) => column.trim().parse().ok()?,
        None => 1,
    };
    (line > 0 && column > 0).then(|| language::Position {
        line: line - 1,
        character: column - 1,
    })
}

/// The char offset of a go-to-line target, whose column counts characters, not the
/// UTF-16 units a language server position uses; a column past the line's end stops at it.
pub fn goto_offset(text: &str, pos: language::Position) -> usize {
    let start: usize = text
        .split_inclusive('\n')
        .take(pos.line)
        .map(|line| line.chars().count())
        .sum();
    let length = text
        .split('\n')
        .nth(pos.line)
        .map_or(0, |line| line.chars().count());
    start + pos.character.min(length)
}

/// The identifier around a char offset, for prefilling a rename.
pub fn word_at(text: &str, cursor: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let word = |c: &char| c.is_alphanumeric() || *c == '_' || *c == '$';
    let cursor = cursor.min(chars.len());
    let start = cursor - chars[..cursor].iter().rev().take_while(|c| word(c)).count();
    let end = cursor + chars[cursor..].iter().take_while(|c| word(c)).count();
    chars[start..end].iter().collect()
}

/// Apply language server text edits, which all refer to the original text.
pub fn apply_edits(text: &str, edits: &[(Range, String)]) -> Result<String, String> {
    let mut spans: Vec<(usize, usize, &str)> = edits
        .iter()
        .map(|(range, new)| {
            (
                language::offset(text, range.start),
                language::offset(text, range.end),
                new.as_str(),
            )
        })
        .collect();
    spans.sort_by_key(|span| (span.0, span.1));
    if spans
        .windows(2)
        .any(|pair| pair[0].1 > pair[1].0 || pair[0].0 > pair[0].1)
        || spans.last().is_some_and(|span| span.0 > span.1)
    {
        return Err(t!("editing.error.overlap").into_owned());
    }
    let byte = |chars: usize| {
        text.char_indices()
            .nth(chars)
            .map_or(text.len(), |(index, _)| index)
    };
    let mut result = text.to_owned();
    for (start, end, new) in spans.into_iter().rev() {
        result.replace_range(byte(start)..byte(end), new);
    }
    Ok(result)
}

/// A tab in the order the tab bar shows it: files first, then tool tabs.
#[derive(Clone, Copy, PartialEq)]
enum Slot {
    File(usize),
    Tool(tools::Tool),
}

enum LineAction {
    Comment,
    Duplicate,
    Delete,
    Move(bool),
}

impl App {
    /// The file and caret the editor shows now, if a file tab is in front.
    pub(super) fn here(&self) -> Option<(PathBuf, usize)> {
        if self.tool_focused().is_some() {
            return None;
        }
        let tab = self.tabs.get(self.active?)?;
        if let Some(large) = &tab.large {
            return Some((tab.relative.clone(), large.caret()));
        }
        let cursor = tab
            .pending_destination()
            .map_or(tab.view.cursor, |jump| jump.end);
        Some((tab.relative.clone(), cursor))
    }

    /// Return to the place before the last jump, or redo it.
    pub(super) fn go_back(&mut self, back: bool) {
        let here = self.here();
        let (from, to) = if back {
            (&mut self.back, &mut self.forward)
        } else {
            (&mut self.forward, &mut self.back)
        };
        let Some((path, cursor)) = from.pop() else {
            self.status = if back {
                t!("editing.status.no_earlier").into_owned()
            } else {
                t!("editing.status.no_later").into_owned()
            };
            return;
        };
        if let Some(here) = here {
            to.push(here);
        }
        if self.load_tab(&path) {
            self.status.clear();
            self.persist_session();
            if let Some(index) = self.active {
                let tab = &mut self.tabs[index];
                if let Some(large) = &mut tab.large {
                    large.go_to(cursor);
                } else {
                    tab.jump_to(cursor.min(tab.text.chars().count()));
                }
            }
            self.focus_editor = true;
        }
    }

    fn slots(&self) -> Vec<Slot> {
        self.strip(self.panes.focused())
            .into_iter()
            .map(Slot::File)
            .chain(
                self.tools_in(self.panes.focused())
                    .iter()
                    .copied()
                    .map(Slot::Tool),
            )
            .collect()
    }

    fn current_slot(&self) -> Option<Slot> {
        match (self.tool_focused(), self.active) {
            (Some(tool), _) => Some(Slot::Tool(tool)),
            (None, Some(index)) => Some(Slot::File(index)),
            (None, None) => None,
        }
    }

    fn show_slot(&mut self, slot: Slot) {
        match slot {
            Slot::File(index) => {
                self.select(index);
                self.persist_session();
            }
            Slot::Tool(tool) => self.tool = Some(tool),
        }
    }

    /// Next (`step` 1) or previous (`step` -1) tab, wrapping around.
    pub(super) fn cycle_tab(&mut self, step: isize) {
        let slots = self.slots();
        if slots.is_empty() {
            return;
        }
        let current = self
            .current_slot()
            .and_then(|slot| slots.iter().position(|other| *other == slot))
            .unwrap_or(0);
        let len = slots.len();
        let shift = step.unsigned_abs() % len;
        let next = if step >= 0 {
            (current + shift) % len
        } else {
            (current + len - shift) % len
        };
        self.show_slot(slots[next]);
    }

    /// Tab by number from 1; 9 always means the last one, as in browsers.
    pub(super) fn tab_number(&mut self, number: usize) {
        let slots = self.slots();
        let slot = if number == 9 {
            slots.last()
        } else {
            slots.get(number - 1)
        };
        if let Some(&slot) = slot {
            self.show_slot(slot);
        }
    }

    pub(super) fn close_current(&mut self) {
        match self.current_slot() {
            Some(Slot::Tool(tool)) => self.close_tool(tool),
            Some(Slot::File(index)) => self.close_tab(index),
            None => {}
        }
    }

    /// Line edits on ⌘/Ctrl+/, ⌘/Ctrl+D, ⌘/Ctrl+Shift+K and Alt+↑/↓ in the focused editor.
    pub(super) fn line_shortcuts(&mut self, ctx: &Context, index: usize) -> bool {
        // A dialog in front of the editor (the rebase list uses Alt+↑/↓) owns the keys.
        if self.git.rewrite.is_some() {
            return false;
        }
        let id = ui::editor::view_id(
            self.workspace.as_ref().map(Workspace::root),
            &self.tabs[index],
        );
        if !ctx.memory(|memory| memory.has_focus(id)) {
            return false;
        }
        let action = ctx.input_mut(|input| {
            use egui::Modifiers as M;
            if input.consume_key(M::COMMAND, Key::Slash) {
                Some(LineAction::Comment)
            } else if input.consume_key(M::COMMAND | M::SHIFT, Key::K) {
                Some(LineAction::Delete)
            } else if input.consume_key(M::COMMAND, Key::D) {
                Some(LineAction::Duplicate)
            } else if input.consume_key(M::ALT, Key::ArrowUp) {
                Some(LineAction::Move(true))
            } else if input.consume_key(M::ALT, Key::ArrowDown) {
                Some(LineAction::Move(false))
            } else {
                None
            }
        });
        let Some(action) = action else {
            return false;
        };
        let tab = &mut self.tabs[index];
        let (anchor, head) = ui::editor::editor_selection(ctx, id, &tab.view.folds)
            .unwrap_or((tab.view.cursor, tab.view.cursor));
        let edit = match action {
            LineAction::Comment => {
                let disabled = self.workspace.as_ref().map_or_else(
                    || [].as_slice(),
                    |workspace| workspace.settings.disabled_plugins.as_slice(),
                );
                if let Some(prefix) = comment_prefix(&tab.relative).or_else(|| {
                    crate::native_plugins::languages::comment_prefix(&tab.relative, disabled)
                }) {
                    Some(toggle_comment(&tab.text, anchor, head, prefix))
                } else {
                    self.status =
                        t!("editing.no_line_comment", name = name(&tab.relative)).into_owned();
                    return false;
                }
            }
            LineAction::Duplicate => Some(duplicate_lines(&tab.text, anchor, head)),
            LineAction::Delete => Some(delete_lines(&tab.text, anchor, head)),
            LineAction::Move(up) => move_lines(&tab.text, anchor, head, up),
        };
        let Some(edit) = edit.filter(|edit| edit.text != tab.text) else {
            return false;
        };
        tab.text = edit.text;
        tab.changes += 1;
        tab.view.cursor = edit.head;
        ui::editor::refresh_folds(ctx, id, tab);
        // The folds followed the text; the caret of the edit may be in one now.
        ui::editor::reveal_offsets(ctx, id, tab, &[edit.anchor, edit.head]);
        ui::editor::set_editor_selection(ctx, id, &tab.view.folds, edit.anchor, edit.head);
        true
    }

    pub(super) fn open_goto(&mut self, ctx: &Context) {
        if self.active.is_none() || self.tool_focused().is_some() {
            return;
        }
        self.focus_editor = false;
        self.goto.open = true;
        self.goto.focus = true;
        self.goto.text.clear();
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::unique("neruvik-goto")));
    }

    pub(super) fn open_rename(&mut self, ctx: &Context) {
        if self.tool_focused().is_none() && !self.can_edit() {
            return;
        }
        let Some(tab) = self
            .active
            .filter(|_| self.tool_focused().is_none())
            .map(|i| &self.tabs[i])
        else {
            return;
        };
        if language::server(&tab.relative).is_none() {
            self.status = t!("editing.status.rename_needs_server").into_owned();
            return;
        }
        self.rename.text = word_at(&tab.text, tab.view.cursor);
        if self.rename.text.is_empty() {
            self.status = t!("editing.status.rename_needs_cursor").into_owned();
            return;
        }
        self.focus_editor = false;
        self.rename.open = true;
        self.rename.focus = true;
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::unique("neruvik-rename")));
    }

    /// The Go to line and Rename dialogs.
    pub(super) fn editing_dialogs(&mut self, ctx: &Context) {
        if self.goto.open {
            let lines = self.active.map_or(0, |index| self.tabs[index].line_count());
            let mut go = None;
            egui::Window::new(t!("editing.goto.title"))
                .id(egui::Id::unique("goto_line"))
                .anchor(egui::Align2::CENTER_TOP, [0.0, 98.0])
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(t!("editing.goto.prompt", lines = lines));
                    // A new window's invisible sizing pass may drop keyboard focus.
                    if self.goto.focus && !ui.is_sizing_pass() {
                        self.goto.focus = false;
                        ctx.memory_mut(|memory| {
                            memory.request_focus(egui::Id::unique("neruvik-goto"));
                        });
                    }
                    let input = ui.add(
                        crate::theme::input(&mut self.goto.text)
                            .id(egui::Id::unique("neruvik-goto"))
                            .desired_width(220.0),
                    );
                    let target = parse_line(&self.goto.text);
                    if !self.goto.text.trim().is_empty() && target.is_none() {
                        ui.label(RichText::new(t!("editing.goto.invalid")).color(pal().error));
                    }
                    if input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                        go = Some(target);
                    }
                });
            match go {
                Some(Some(position)) => {
                    self.goto.open = false;
                    if let Some(index) = self.active {
                        let here = self.here();
                        if let Some(here) = here {
                            self.back.push(here);
                            self.forward.clear();
                        }
                        let tab = &mut self.tabs[index];
                        let position = language::Position {
                            line: position.line.min(lines.saturating_sub(1)),
                            ..position
                        };
                        if let Some(large) = &mut tab.large {
                            large.go_to_line(position);
                        } else {
                            tab.jump_to(goto_offset(&tab.text, position));
                        }
                        self.focus_editor = true;
                    }
                }
                Some(None) => {
                    ctx.memory_mut(|memory| memory.request_focus(egui::Id::unique("neruvik-goto")));
                }
                None => {}
            }
        }
        if self.rename.open {
            let mut send = false;
            egui::Window::new(t!("editing.rename.title"))
                .id(egui::Id::unique("rename_symbol"))
                .anchor(egui::Align2::CENTER_TOP, [0.0, 98.0])
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(t!("editing.rename.prompt"));
                    // A new window's invisible sizing pass may drop keyboard focus.
                    if self.rename.focus && !ui.is_sizing_pass() {
                        self.rename.focus = false;
                        ctx.memory_mut(|memory| {
                            memory.request_focus(egui::Id::unique("neruvik-rename"));
                        });
                    }
                    let input = ui.add(
                        crate::theme::input(&mut self.rename.text)
                            .id(egui::Id::unique("neruvik-rename"))
                            .desired_width(280.0),
                    );
                    let enter =
                        input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
                    ui.horizontal(|ui| {
                        send = (ui
                            .add(crate::theme::primary(egui::Button::new(t!(
                                "editing.rename.button"
                            ))))
                            .clicked()
                            || enter)
                            && !self.rename.text.trim().is_empty();
                        if ui.button(t!("common.cancel")).clicked() {
                            self.rename.open = false;
                        }
                    });
                });
            if send {
                self.rename.open = false;
                self.rename_to = self.rename.text.trim().to_owned();
                self.focus_editor = true;
                self.request(Operation::Rename, ctx, false);
            }
        }
    }

    /// Apply the server's answer to a rename and say what changed.
    pub(super) fn apply_rename(&mut self, result: &Value) {
        if result.is_null() {
            self.status = t!("editing.status.rename_not_found").into_owned();
            return;
        }
        match self.apply_workspace_edit(result) {
            Ok(applied) => {
                self.status = t!(
                    "editing.status.renamed",
                    name = self.rename_to,
                    edits = crate::i18n::plural("editing.edits", applied.edits),
                    files = crate::i18n::plural("editing.in_files", applied.files)
                )
                .into_owned();
                if !applied.failed.is_empty() {
                    self.status += &t!(
                        "editing.status.rename_errors",
                        list = applied.failed.join(", ")
                    );
                }
            }
            Err(error) => {
                self.status = t!("editing.status.rename_failed", error = error).into_owned();
            }
        }
    }

    /// Apply a `WorkspaceEdit`: dirty tabs change in the editor, other files on disk.
    /// Every new text is worked out before anything changes.
    ///
    /// # Errors
    ///
    /// Fails, changing nothing, when the edit creates, moves or deletes files, reaches
    /// outside the project, does not fit a file, or is empty.
    pub(super) fn apply_workspace_edit(&mut self, result: &Value) -> Result<Applied, String> {
        self.apply_workspace_edit_from(result, EditOrigin::User)
    }

    pub(super) fn apply_server_workspace_edit(
        &mut self,
        result: &Value,
    ) -> Result<Applied, String> {
        self.apply_workspace_edit_from(result, EditOrigin::Server)
    }

    fn apply_workspace_edit_from(
        &mut self,
        result: &Value,
        origin: EditOrigin,
    ) -> Result<Applied, String> {
        let root = self
            .workspace
            .as_ref()
            .map(|w| w.root().to_path_buf())
            .ok_or_else(|| t!("editing.error.no_project").into_owned())?;
        let parse = |edits: &Value| -> Vec<(Range, String)> {
            edits
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|edit| {
                    Some((
                        serde_json::from_value(edit["range"].clone()).ok()?,
                        edit["newText"].as_str()?.to_owned(),
                    ))
                })
                .collect()
        };
        let mut files: Vec<(url::Url, Vec<(Range, String)>)> = Vec::new();
        if let Some(changes) = result["documentChanges"].as_array() {
            for change in changes {
                if change.get("kind").is_some() {
                    return Err(t!("editing.error.file_ops").into_owned());
                }
                if let Ok(uri) = serde_json::from_value(change["textDocument"]["uri"].clone()) {
                    files.push((uri, parse(&change["edits"])));
                }
            }
        } else if let Some(changes) = result["changes"].as_object() {
            for (uri, edits) in changes {
                if let Ok(uri) = url::Url::parse(uri) {
                    files.push((uri, parse(edits)));
                }
            }
        }
        let mut planned = Vec::new();
        for (uri, edits) in files.iter().filter(|(_, edits)| !edits.is_empty()) {
            let relative = uri
                .to_file_path()
                .ok()
                .and_then(|path| dunce::canonicalize(path).ok())
                .and_then(|path| path.strip_prefix(&root).ok().map(Path::to_path_buf))
                .ok_or_else(|| t!("editing.error.outside_project", uri = uri).into_owned())?;
            let open = self
                .tabs
                .iter()
                .position(|tab| tab.relative == relative && (tab.dirty() || tab.saving()));
            let (text, format) = match open {
                Some(index) => (self.tabs[index].text.clone(), Format::default()),
                None => FileText::read(&root.join(&relative))
                    .map(|file| (file.text, file.format))
                    .map_err(|error| format!("{}: {error}", relative.display()))?,
            };
            let new = apply_edits(&text, edits)
                .map_err(|error| format!("{}: {error}", relative.display()))?;
            planned.push((relative, open, new, format, edits.len()));
        }
        if planned.is_empty() {
            return Err(t!("editing.error.no_changes").into_owned());
        }
        let mut applied = Applied::default();
        for (relative, open, text, format, edits) in planned {
            if let Some(index) = open {
                let tab = &mut self.tabs[index];
                if text != tab.text {
                    tab.text = text;
                    tab.changes += 1;
                    tab.view.highlight = None;
                    tab.server_edit_requires_save |= origin == EditOrigin::Server;
                }
            } else {
                let written = format
                    .encode(&text)
                    .map_err(io::Error::other)
                    .and_then(|disk| {
                        workspace::write_atomic(&root.join(&relative), &disk).map(|()| disk)
                    });
                let disk = match written {
                    Ok(disk) => disk,
                    Err(error) => {
                        applied
                            .failed
                            .push(format!("{}: {error}", relative.display()));
                        continue;
                    }
                };
                if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.relative == relative) {
                    tab.set_disk_text(FileText { text, disk, format });
                }
            }
            applied.edits += edits;
            applied.files += 1;
        }
        if let Some(index) = self.active {
            let tab = &mut self.tabs[index];
            if tab.pending_destination().is_none() {
                tab.jump_to(tab.view.cursor.min(tab.text.chars().count()));
            }
        }
        self.git.wanted = true;
        Ok(applied)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditOrigin {
    User,
    Server,
}

/// What a `WorkspaceEdit` changed.
#[derive(Debug, Default)]
pub(super) struct Applied {
    pub edits: usize,
    pub files: usize,
    /// Files that could not be written, with the reason.
    pub failed: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language::Position;

    fn at(text: &str, marker: &str) -> usize {
        text[..text.find(marker).unwrap()].chars().count()
    }

    #[test]
    fn comment_prefix_follows_the_language() {
        assert_eq!(comment_prefix(Path::new("src/main.rs")), Some("//"));
        assert_eq!(comment_prefix(Path::new("a/Test.php")), Some("//"));
        assert_eq!(comment_prefix(Path::new("deploy.sh")), Some("#"));
        assert_eq!(comment_prefix(Path::new("Makefile")), Some("#"));
        assert_eq!(comment_prefix(Path::new("query.sql")), Some("--"));
        assert_eq!(comment_prefix(Path::new("index.html")), None);
        assert_eq!(comment_prefix(Path::new("README")), None);
    }

    #[test]
    fn comment_toggles_at_the_common_indent() {
        let text = "fn a() {\n    let x = 1;\n\n        y();\n}";
        let start = at(text, "let");
        let end = at(text, "y()");
        let edit = toggle_comment(text, start, end, "//");
        assert_eq!(
            edit.text,
            "fn a() {\n    // let x = 1;\n\n    //     y();\n}"
        );
        assert_eq!((edit.anchor, edit.head), (start + 3, end + 6));
        let back = toggle_comment(&edit.text, edit.anchor, edit.head, "//");
        assert_eq!(back.text, text);
        assert_eq!((back.anchor, back.head), (start, end));
    }

    #[test]
    fn mixed_selection_is_commented_and_caret_line_alone_toggles() {
        let text = "# a\nb\n";
        assert_eq!(toggle_comment(text, 0, 5, "#").text, "# # a\n# b\n");
        let edit = toggle_comment("x = 1\n", 2, 2, "#");
        assert_eq!(edit.text, "# x = 1\n");
        assert_eq!(edit.head, 4);
        assert_eq!(toggle_comment("  --x", 5, 5, "--").text, "  x");
    }

    #[test]
    fn selection_ending_at_a_line_start_leaves_that_line_out() {
        let text = "a\nb\nc";
        let edit = toggle_comment(text, 0, 4, "//");
        assert_eq!(edit.text, "// a\n// b\nc");
    }

    #[test]
    fn duplicate_selects_the_copy() {
        let edit = duplicate_lines("a\nbc\nd", 3, 3);
        assert_eq!(edit.text, "a\nbc\nbc\nd");
        assert_eq!(edit.head, 6);
        let block = duplicate_lines("a\nb\nc", 0, 3);
        assert_eq!(block.text, "a\nb\na\nb\nc");
        assert_eq!((block.anchor, block.head), (4, 7));
    }

    #[test]
    fn lines_move_and_stop_at_the_edges() {
        let text = "a\nb\nc\n";
        let down = move_lines(text, 0, 0, false).unwrap();
        assert_eq!(down.text, "b\na\nc\n");
        assert_eq!(down.head, 2);
        let up = move_lines(text, 4, 4, true).unwrap();
        assert_eq!(up.text, "a\nc\nb\n");
        assert_eq!(up.head, 2);
        assert!(move_lines(text, 0, 0, true).is_none());
        assert!(move_lines(text, 4, 4, false).is_none());
        assert!(move_lines(text, 6, 6, true).is_none());
        let block = move_lines(text, 2, 5, true).unwrap();
        assert_eq!(block.text, "b\nc\na\n");
        assert_eq!((block.anchor, block.head), (0, 3));
    }

    #[test]
    fn delete_keeps_the_column_and_the_trailing_newline() {
        let edit = delete_lines("abc\ndef\ng\n", 6, 6);
        assert_eq!(edit.text, "abc\ng\n");
        assert_eq!(edit.head, 5);
        assert_eq!(delete_lines("only", 2, 2).text, "");
        let last = delete_lines("a\nb", 3, 3);
        assert_eq!(last.text, "a");
        assert_eq!(last.head, 1);
    }

    #[test]
    fn line_numbers_are_parsed_from_one() {
        assert_eq!(
            parse_line(" 12 "),
            Some(Position {
                line: 11,
                character: 0
            })
        );
        assert_eq!(
            parse_line("3:5"),
            Some(Position {
                line: 2,
                character: 4
            })
        );
        assert_eq!(parse_line("0"), None);
        assert_eq!(parse_line("x"), None);
    }

    #[test]
    fn goto_column_counts_characters() {
        let text = "a\n😀b😀c\nend";
        let target = |line, character| goto_offset(text, Position { line, character });
        assert_eq!(target(1, 2), at(text, "😀c"));
        assert_eq!(target(1, 3), at(text, "c"));
        assert_eq!(target(1, 99), at(text, "\nend"));
        assert_eq!(target(2, 0), at(text, "end"));
        assert_eq!(target(0, 0), 0);
    }

    #[test]
    fn word_at_finds_identifiers() {
        let text = "let $total_sum = a;";
        assert_eq!(word_at(text, at(text, "_sum")), "$total_sum");
        assert_eq!(word_at(text, text.chars().count()), "");
    }

    #[test]
    fn edits_apply_from_the_end_and_reject_overlaps() {
        let range = |line, start, end| Range {
            start: Position {
                line,
                character: start,
            },
            end: Position {
                line,
                character: end,
            },
        };
        let text = "fn żółw() {}\nżółw();\n";
        let edits = vec![
            (range(1, 0, 4), "kot".to_owned()),
            (range(0, 3, 7), "kot".to_owned()),
        ];
        assert_eq!(apply_edits(text, &edits).unwrap(), "fn kot() {}\nkot();\n");
        let overlap = vec![
            (range(0, 0, 5), "a".to_owned()),
            (range(0, 3, 7), "b".to_owned()),
        ];
        assert!(apply_edits(text, &overlap).is_err());
    }
}
