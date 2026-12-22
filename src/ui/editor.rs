use super::highlight::MapRun;
pub(crate) use super::highlight::{Highlight, Source};
use super::line_rows::LineRows;
use crate::chrome::{paint_clipped, paint_icon, whole};
use crate::folding::{Block, Kind, Projection};
use crate::foldview::{Command as FoldCommand, FoldView, Settled};
use crate::undo::Snapshot;
use crate::{
    App, CCursor, CCursorRange, Color32, Context, Document, Duration, FontId, Frame, Instant, Key,
    Operation, Path, RichText, Stroke, SyntaxSet, Ui, Workspace,
    carets::{Caret, Carets},
    chrome, language, name, pal, preferences, search, suggest, tools,
};
use egui::text::CharIndex;
use std::sync::Arc;

impl App {
    pub(crate) fn selected_text(&self, ctx: &Context) -> Option<String> {
        let tab = self.active.and_then(|index| self.tabs.get(index))?;
        let id = editor_id(self.workspace.as_ref().map(Workspace::root), &tab.relative);
        let (anchor, head) = editor_selection(ctx, id, &tab.view)?;
        let (a, b) = (anchor.min(head), anchor.max(head));
        (a != b).then(|| tab.text.chars().skip(a).take(b - a).collect())
    }

    pub(crate) fn workbench(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        egui::CentralPanel::default()
            .frame(Frame::new().fill(pal().base))
            .show(root, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if self.dock.is_some() {
                    let maximized = self.dock_max;
                    self.result_panel(ui, ctx);
                    if maximized {
                        self.tool_rect = None;
                        return;
                    }
                }
                if self.tabs.is_empty() && self.tools.is_empty() && self.open_problem.is_none() {
                    self.tool_rect = None;
                    self.empty_editor(ui, ctx);
                    return;
                }
                let actions = self.editor_tabs(ui);
                self.apply_tab_actions(&actions, ctx);
                if self.tool == Some(tools::Tool::Elasticsearch) {
                    self.tool_rect = None;
                    self.elastic_workspace_ui(ui, ctx);
                    return;
                }
                if self.tool == Some(tools::Tool::Settings) {
                    self.tool_rect = None;
                    self.settings_view(ui, ctx);
                    return;
                }
                if self.tool == Some(tools::Tool::HttpHistory) {
                    self.tool_rect = None;
                    self.http_history_ui(ui, ctx);
                    return;
                }
                if self.tool == Some(tools::Tool::HttpCompare) {
                    self.tool_rect = None;
                    self.http_compare_ui(ui);
                    return;
                }
                if self.tool.is_none() && self.open_problem.is_some() {
                    self.tool_rect = None;
                    self.problem_card(ui, ctx);
                    return;
                }
                if self.tool.is_some() || self.active.is_none() {
                    let mut rect = ui.available_rect_before_wrap();
                    if self.dock.is_some() {
                        // Tool windows sit above the panels: keep clear of the dock's resize
                        // grab, which reaches a few points above its edge.
                        rect.max.y -= 6.0;
                    }
                    self.tool_rect = Some(rect);
                    if self.tool.is_none() {
                        self.tool = self.tools.last().copied();
                    }
                    return;
                }
                self.tool_rect = None;
                if let Some(index) = self.active {
                    let request = self.editor_toolbar(ui, index);
                    self.file_bar(ui, ctx, index);
                    self.code_editor(ui, ctx, index, request);
                    if self.find.open {
                        outline_match(ui, &self.tabs[index], &self.find.text);
                    }
                }
            });
    }

    /// The logo and the first step when no file or tool is open.
    fn empty_editor(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.vertical_centered(|ui| {
            ui.add_space(((ui.available_height() - 150.0) / 2.0).max(0.0));
            if let Some(logo) = &self.logo {
                ui.image((logo.id(), egui::vec2(64.0, 64.0)));
            }
            ui.add_space(14.0);
            let project = self.workspace.is_some();
            let (hint, action) = if project {
                (t!("editor.empty.open_file"), t!("editor.empty.find_file"))
            } else {
                (
                    t!("editor.empty.open_folder"),
                    t!("editor.empty.open_project"),
                )
            };
            ui.label(RichText::new(hint).size(15.0).color(pal().muted));
            ui.add_space(12.0);
            let shortcut = match (project, cfg!(target_os = "macos")) {
                (false, _) => "",
                (true, true) => "   ⌘ P",
                (true, false) => "   Ctrl P",
            };
            let button =
                egui::Button::new(RichText::new(format!("{action}{shortcut}")).color(pal().ink))
                    .fill(pal().card)
                    .stroke(Stroke::new(1.0_f32, pal().line))
                    .corner_radius(7.0)
                    .min_size(egui::vec2(160.0, 32.0));
            if ui.add(button).clicked() {
                if project {
                    self.palette.open = true;
                    self.palette.focus = true;
                } else {
                    self.pick_project(ctx);
                }
            }
        });
    }

    fn apply_tab_actions(&mut self, actions: &TabActions, ctx: &Context) {
        let &TabActions {
            select,
            close,
            search,
            tool_select,
            tool_close,
            reorder,
        } = actions;
        if search {
            self.palette.open = false;
            self.search.kind = search::Kind::Files;
            self.open_project_search(ctx, None);
        }
        if let Some((from, to)) = reorder {
            self.move_tab(from, to);
        }
        if let Some(tool) = tool_select {
            self.tool = Some(tool);
        }
        if let Some(tool) = tool_close {
            self.close_tool(tool);
        }
        if let Some(index) = select {
            self.tool = None;
            self.select(index);
            self.persist_session();
        }
        match close {
            Some(FileClose::One(index)) => self.close_tab(index),
            Some(FileClose::All) => self.close_files(0..self.tabs.len()),
            None => {}
        }
    }

    /// The run bar of files that Neruvik can execute: Elasticsearch, SQL and HTTP requests.
    fn file_bar(&mut self, ui: &mut Ui, ctx: &Context, index: usize) {
        let extension = self.tabs[index]
            .relative
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default();
        match extension {
            "es" => {
                ui.horizontal(|ui| {
                    ui.label(format!("Elasticsearch · {}", self.environment));
                    if ui
                        .add(crate::theme::primary(egui::Button::new(t!(
                            "editor.run.execute"
                        ))))
                        .clicked()
                    {
                        self.execute_elastic_tab(ctx);
                    }
                });
            }
            "sql" => self.sql_bar(ui, ctx),
            "http" => self.http_bar(ui, ctx, index),
            _ => {}
        }
    }

    /// What a choice of the editor's context menu does, other than reloading the file.
    fn editor_menu_action(&mut self, action: Option<EditorMenuAction>, ctx: &Context) {
        match action {
            Some(EditorMenuAction::InlineAgent) => self.open_inline(ctx),
            Some(EditorMenuAction::Save) => self.save(ctx),
            Some(EditorMenuAction::RunRequest) => self.execute_http_tab(ctx),
            Some(EditorMenuAction::RunAll) => self.run_all_http(ctx),
            Some(EditorMenuAction::CopyCurl) => self.copy_http_as_curl(ctx),
            Some(EditorMenuAction::ClearCookies) => self.clear_http_cookies(""),
            Some(EditorMenuAction::History) => self.open_http_history(),
            Some(EditorMenuAction::ClearHistory) => self.ask_to_clear_http_history(),
            Some(EditorMenuAction::GetToken) => {
                self.token_command(crate::http::TokenAction::Get, ctx);
            }
            Some(EditorMenuAction::RefreshToken) => {
                self.token_command(crate::http::TokenAction::Refresh, ctx);
            }
            Some(EditorMenuAction::Reload) | None => {}
        }
    }

    /// The text of the active tab with its gutter and minimap, and what follows an edit.
    fn code_editor(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        index: usize,
        mut request: Option<Operation>,
    ) {
        let id = editor_id(
            self.workspace.as_ref().map(Workspace::root),
            &self.tabs[index].relative,
        );
        refresh_folds(ctx, id, &mut self.tabs[index]);
        let jumped = self.take_jump(ctx, id, index);
        if std::mem::take(&mut self.focus_editor) {
            ctx.memory_mut(|mem| mem.request_focus(id));
        }
        let carets = self.caret_input(ctx, id, index, jumped);
        let indented = carets.changed || self.tab_key(ctx, id, index);
        let ghost = self.ghost_text(index).map(str::to_owned);
        let show_map = self.preferences.minimap && ui.available_width() > 425.0;
        let minimap = show_map.then(|| minimap_rect(ui));
        let editor_right = minimap.map_or(ui.max_rect().right(), |rect| rect.left());
        let editor_top = ui.cursor().left_top();
        let GutterLines {
            marks,
            breakpoints,
            stopped,
        } = self.gutter_lines(&self.tabs[index]);
        let diagnostics = self.editor_diagnostics(&self.tabs[index]);
        let jump_bracket = Self::bracket_jump_requested(ctx, id);
        let trace = self.can_trace(index);
        let http = crate::http::is_http_file(&self.tabs[index].relative);
        let tab = &mut self.tabs[index];
        let blame = blame_column(&self.blame, tab);
        let blocks = tab.view.blocks(&tab.text);
        let previous_cursor = tab.cursor;
        let syntax_set = file_syntax_set(&self.syntax, &tab.relative);
        let view = CodeView {
            diagnostics: &diagnostics,
            marks: &marks,
            breakpoints: &breakpoints,
            stopped,
            blame,
            blocks: &blocks,
            id,
            syntax: syntax_for(syntax_set, &tab.relative),
            syntax_set,
            theme: &self.themes.themes["base16-ocean.dark"],
            font: FontId::monospace(self.preferences.font_size),
            row_height: self.preferences.row_height(),
            line_numbers: self.preferences.line_numbers,
            highlight_current_line: self.preferences.highlight_current_line,
            wrap: self.preferences.wrap,
            trace,
            http,
            jump_bracket,
            scroll: if jumped {
                Scroll::Line
            } else if carets.reveal {
                Scroll::Caret
            } else {
                Scroll::Stay
            },
            indented,
            ghost: ghost.as_deref(),
        };
        let mut edit = Edit::default();
        ui.scope(|ui| {
            ui.set_max_width((editor_right - ui.cursor().left()).max(100.0));
            egui::ScrollArea::both()
                .id_salt(id)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(12.0);
                    ui.horizontal_top(|ui| edit = view.show_folded(ui, tab, &mut self.carets));
                });
        });
        request = edit.request.or(request);
        settle_history(ctx, id, tab, &self.carets, edit.selection);
        if edit.changed {
            tab.changes += 1;
        }
        if let Some(rect) = minimap {
            let rows = tab
                .highlight
                .as_ref()
                .map_or(&[][..], |highlight| highlight.rows.as_slice());
            let lines = DisplayLines(tab.view.projection());
            let current = lines.display(tab.cursor_position().line);
            let total = lines.count().unwrap_or_else(|| tab.line_count());
            if let Some(line) = minimap_view(ui, rect, rows, total, current) {
                tab.jump_to(language::offset(
                    &tab.text,
                    language::Position {
                        line: lines.real(line),
                        character: 0,
                    },
                ));
                self.focus_editor = true;
                ctx.request_repaint();
            }
        }
        if edit.changed {
            self.editor_changed(ctx);
        } else if jumped || previous_cursor != tab.cursor || request.is_some() {
            self.reset_suggestions();
        }
        if let Some(operation) = request {
            self.request(operation, ctx, false);
        }
        match edit.menu_action {
            Some(EditorMenuAction::Reload) => return self.revert(),
            action => self.editor_menu_action(action, ctx),
        }
        self.apply_folding(ctx, id, index, &edit);
        self.ask_for_folding(ctx, index);
        self.gutter_clicked(ctx, (id, index), &edit);
        if self.references.is_some() {
            let anchor = edit.caret.unwrap_or(editor_top + egui::vec2(36.0, 0.0));
            self.references_popup(ctx, anchor);
        } else if let Some(caret) = edit.caret.filter(|_| !self.carets.is_multi()) {
            self.language_popup(ctx, caret);
            self.code_actions_popup(ctx, caret);
        }
    }

    /// What a click in the gutter does: open the commit of a blame annotation, run the
    /// action of a mark, or set a breakpoint.
    fn gutter_clicked(&mut self, ctx: &Context, (id, index): (egui::Id, usize), edit: &Edit) {
        if let Some(hash) = &edit.blame_click {
            self.show_blamed_commit(hash, ctx);
        }
        match edit.gutter_click {
            Some((line, Some(action))) => action(self, line, ctx),
            Some((line, None)) => self.click_breakpoint(ctx, id, index, line),
            None => {}
        }
    }

    fn editor_diagnostics(&self, tab: &Document) -> Vec<DiagnosticMark> {
        self.server_diagnostics(tab)
    }

    fn server_diagnostics(&self, tab: &Document) -> Vec<DiagnosticMark> {
        let Some(workspace) = &self.workspace else {
            return Vec::new();
        };
        if tab.external() {
            return Vec::new();
        }
        let Ok(uri) = language::uri(&workspace.root().join(&tab.relative)) else {
            return Vec::new();
        };
        let mut diagnostics = self
            .diagnostics
            .for_uri(&uri)
            .chain(self.extensions.for_tab(tab))
            .peekable();
        if diagnostics.peek().is_none() {
            return Vec::new();
        }
        let lines = diagnostic_lines(&tab.text);
        diagnostics
            .filter_map(|diagnostic| DiagnosticMark::from_diagnostic(diagnostic, &lines))
            .collect()
    }

    /// Schedules a frame for when the oldest waiting folding request expires, because
    /// without other input none would come to retire it. Whether one is waiting.
    fn wake_for_folding(&self, ctx: &Context) -> bool {
        let waiting = self
            .requests
            .iter()
            .filter(|request| request.operation == Operation::FoldingRange)
            .map(|request| FOLDING_PATIENCE.saturating_sub(request.sent.elapsed()))
            .min();
        if let Some(left) = waiting {
            ctx.request_repaint_after(left);
        }
        waiting.is_some()
    }

    /// Asks the language server for the file's blocks once the text has rested.
    fn ask_for_folding(&mut self, ctx: &Context, index: usize) {
        self.requests.retain(|request| {
            request.operation != Operation::FoldingRange
                || request.sent.elapsed() < FOLDING_PATIENCE
        });
        let pending = self.wake_for_folding(ctx);
        let view = &mut self.tabs[index].view;
        if pending || !view.report_pending() {
            return;
        }
        let rest = Duration::from_millis(600);
        let idle = self.completion.last_edit.elapsed();
        if idle < rest {
            ctx.request_repaint_after(rest.saturating_sub(idle));
            return;
        }
        let wait = self.tabs[index].view.ask_wait();
        if !wait.is_zero() {
            // Asked a moment ago, for example before an error came back: wake up when
            // it may be asked again, if a server is there to ask.
            if self.folding_server_ready(index) {
                ctx.request_repaint_after(wait);
            }
            return;
        }
        if self.tabs[index].view.ask_due() {
            self.request(Operation::FoldingRange, ctx, true);
            // The request just sent may stay unanswered: wake up when it expires.
            self.wake_for_folding(ctx);
        }
    }

    /// Folds, opens or toggles what the frame's clicks and the menu asked for.
    fn apply_folding(&mut self, ctx: &Context, id: egui::Id, index: usize, edit: &Edit) {
        let tab = &mut self.tabs[index];
        let mut changed = false;
        if let Some(header) = edit.toggle {
            changed |= tab.view.toggle(&tab.text, header);
        }
        if let Some(fold) = edit.unfold {
            changed |= tab.view.unfold_index(fold);
        }
        if let Some(command) = edit.fold_command {
            changed |= self.run_fold_command(index, command);
        }
        if changed {
            self.settle_folds(ctx, id, index);
        }
    }

    /// A click on the breakpoint strip of the real `line`. A dot there that stands for
    /// breakpoints hidden in the line's fold opens the fold to show them; otherwise the
    /// click sets or clears the line's own breakpoint.
    fn click_breakpoint(&mut self, ctx: &Context, id: egui::Id, index: usize, line: usize) {
        let tab = &self.tabs[index];
        let path = tab.relative.clone();
        let breakpoints = self.debugger.lines(&path);
        let hidden = tab.view.projection().is_some_and(|projection| {
            let row = projection.display_line(line);
            breakpoints
                .iter()
                .any(|other| *other != line && projection.display_line(*other) == row)
        });
        if hidden && !breakpoints.contains(&line) {
            let tab = &mut self.tabs[index];
            if tab.view.toggle(&tab.text, line) {
                self.settle_folds(ctx, id, index);
                return;
            }
        }
        self.toggle_breakpoint(&path, line);
    }

    fn run_fold_command(&mut self, index: usize, command: FoldCommand) -> bool {
        let tab = &mut self.tabs[index];
        let line = tab.cursor_position().line;
        tab.view.run(&tab.text, line, command)
    }

    /// Folds or opens at the caret (⌘/Ctrl −, + and with Shift all of them).
    pub(crate) fn fold_command(&mut self, ctx: &Context, command: FoldCommand) {
        let Some(index) = self.active.filter(|_| self.tool.is_none()) else {
            return;
        };
        let id = editor_id(
            self.workspace.as_ref().map(Workspace::root),
            &self.tabs[index].relative,
        );
        if self.run_fold_command(index, command) {
            self.settle_folds(ctx, id, index);
        }
    }

    /// After folds changed: the display text and the editor's selection follow, a caret
    /// that was inside a block that folded goes to the end of its header, and carets that
    /// would stay hidden open their folds again.
    fn settle_folds(&mut self, ctx: &Context, id: egui::Id, index: usize) {
        let ends: Vec<usize> = self
            .carets
            .list()
            .iter()
            .flat_map(|caret| [caret.anchor, caret.head])
            .filter(|_| self.carets.is_multi())
            .collect();
        let tab = &mut self.tabs[index];
        refresh_folds(ctx, id, tab);
        tab.cursor = tab.view.to_real(tab.view.to_display(tab.cursor));
        reveal_offsets(ctx, id, tab, &ends);
        ctx.request_repaint();
    }

    /// The gutter's marks on the lines of the display text: a test's mark is only there
    /// while its line is, a breakpoint folds into the header of the block that hides it.
    fn gutter_lines(&self, tab: &Document) -> GutterLines {
        let lines = DisplayLines(tab.view.projection());
        let marks = crate::gutter::marks(self, tab)
            .into_iter()
            .filter_map(|mark| Some((lines.visible(mark.line)?, mark)))
            .collect();
        let breakpoints = self
            .debugger
            .lines(&tab.relative)
            .into_iter()
            .map(|line| lines.display(line))
            .collect();
        let stopped = self
            .workspace
            .as_ref()
            .and_then(|workspace| self.debugger.stopped_at(workspace.root(), &tab.relative))
            .map(|line| lines.display(line));
        GutterLines {
            marks,
            breakpoints,
            stopped,
        }
    }

    /// Selects the place jumped to; true when there was a jump.
    fn take_jump(&mut self, ctx: &Context, id: egui::Id, index: usize) -> bool {
        let tab = &mut self.tabs[index];
        let formatted_cursor = tab.formatted_cursor.take();
        let jump = tab.pending_destination().cloned();
        tab.pending_jump = None;
        let (start, end) = if let Some(jump) = jump {
            (jump.start, jump.end.max(jump.start))
        } else if let Some(cursor) = formatted_cursor {
            (cursor, cursor)
        } else {
            return false;
        };
        refresh_folds(ctx, id, tab);
        reveal_offsets(ctx, id, tab, &[start, end]);
        set_editor_selection(ctx, id, &tab.view, start, end);
        tab.cursor = end;
        true
    }

    pub(super) fn editor_changed(&mut self, ctx: &Context) {
        self.reset_popups();
        self.completion.last_edit = Instant::now();
        // Completion would only reach the primary caret.
        self.completion.auto = !self.carets.is_multi();
        let ghost = self.suggest.take_ghost();
        match self.active.map(|index| &self.tabs[index]) {
            Some(tab) if self.preferences.suggestions => {
                self.suggest
                    .edited(ghost, &tab.relative, &tab.text, tab.cursor);
            }
            _ => self.suggest.dismiss(),
        }
        // Typing along a suggestion, the completion list would cover it and take Tab;
        // after Tab inserted one, a list over the new code only gets in the way.
        if self.suggest.take_accepted() || self.suggest.has_ghost() {
            self.completion.auto = false;
        }
        ctx.request_repaint_after(Duration::from_millis(300));
        if self.extensions.active() {
            ctx.request_repaint();
        }
    }

    /// Hands the frame's input to the carets before the text edit sees it: editing and
    /// movement keys apply at every caret while there are several, and the caret
    /// shortcuts work with one. Starts over after a jump or in another file.
    fn caret_input(
        &mut self,
        ctx: &Context,
        id: egui::Id,
        index: usize,
        jumped: bool,
    ) -> CaretFrame {
        let tab = &mut self.tabs[index];
        let carets = &mut self.carets;
        if carets.owner.as_deref() != Some(tab.relative.as_path()) {
            // Events held back from another document's frame are that document's: an
            // undo or a cut there must not run here.
            carets.later.clear();
        }
        if jumped || carets.owner.as_deref() != Some(tab.relative.as_path()) {
            carets.reset();
            carets.owner = Some(tab.relative.clone());
        }
        carets.forget_if_edited(&tab.text);
        let mac = ctx.os() == egui::os::OperatingSystem::Mac;
        let (held, alone, other, now) = ctx.input(|input| {
            let m = input.modifiers;
            // PhpStorm clones carets after a double press of ⌥ on macOS and Ctrl elsewhere.
            let (held, alone) = if mac {
                (m.alt, !m.ctrl && !m.shift && !m.mac_cmd)
            } else {
                (m.ctrl, !m.alt && !m.shift)
            };
            let other = input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key { .. }
                        | egui::Event::Text(_)
                        | egui::Event::PointerButton { .. }
                )
            });
            (held, alone, other, input.time)
        });
        carets.tap.update(held, alone, other, now);
        if !ctx.memory(|memory| memory.has_focus(id)) {
            return CaretFrame::default();
        }
        carets.visible = tab
            .view
            .projection()
            .map(|projection| projection.visible_lines().to_vec());
        if !carets.is_multi() {
            let (anchor, head) =
                editor_selection(ctx, id, &tab.view).unwrap_or((tab.cursor, tab.cursor));
            carets.sync(anchor, head);
        }
        tab.undo.feed(now, &Snapshot::new(&tab.text, carets.list()));
        let mut events = std::mem::take(&mut carets.later);
        events.extend(ctx.input_mut(|input| std::mem::take(&mut input.events)));
        let outcome = carets.handle(
            &mut tab.text,
            events,
            mac,
            self.preferences.indent,
            &mut tab.undo,
        );
        let mut rest = outcome.rest;
        let mut later = outcome.later;
        if crate::phpdoc::is_php(&tab.relative) {
            // What was held by the carets came after all of `rest`.
            later.splice(0..0, hold_after_enter(&mut rest));
        }
        ctx.input_mut(|input| input.events = rest);
        if !later.is_empty() {
            carets.later = later;
            ctx.request_repaint();
        }

        if let Some(copied) = outcome.copy {
            ctx.copy_text(copied);
        }
        if outcome.changed || outcome.moved {
            // The carets edited the real text: the folds follow it, exactly when the
            // carets know their edits, and open where a caret now is inside one.
            let exact = carets
                .edits
                .take()
                .and_then(|edits| tab.view.follow_edits(&edits, &tab.text));
            match exact {
                Some(shift) => carry_selection(ctx, id, tab, &shift),
                None => refresh_folds(ctx, id, tab),
            }
            let ends: Vec<usize> = carets
                .list()
                .iter()
                .flat_map(|caret| [caret.anchor, caret.head])
                .collect();
            reveal_offsets(ctx, id, tab, &ends);
        }
        if let Some(primary) = carets.primary().filter(|_| outcome.moved) {
            set_editor_selection(ctx, id, &tab.view, primary.anchor, primary.head);
            tab.cursor = primary.head;
        }
        CaretFrame {
            changed: outcome.changed,
            reveal: outcome.reveal,
        }
    }

    /// Whether the keys for the jump to the matching bracket were pressed in the editor:
    /// `⌘/Ctrl Shift \` as in VS Code, `Ctrl Shift M` as in `IntelliJ`. The key is only
    /// looked at; it is taken once the jump happens, so that it is free for anything
    /// else when there is nothing to jump to.
    fn bracket_jump_requested(ctx: &Context, id: egui::Id) -> bool {
        ctx.memory(|memory| memory.has_focus(id))
            && ctx.input(|input| {
                let held = |modifiers: egui::Modifiers, key| {
                    input.modifiers.matches_logically(modifiers) && input.key_pressed(key)
                };
                held(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    Key::Backslash,
                ) || held(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, Key::M)
            })
    }

    /// Takes the keys of the jump to the matching bracket.
    fn take_bracket_jump(ctx: &Context) {
        ctx.input_mut(|input| {
            input.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                Key::Backslash,
            ) || input.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, Key::M)
        });
    }

    /// The suggestion to show after the caret of tab `index`: one asked for this very
    /// text and caret, while no completion list covers it.
    pub(crate) fn ghost_text(&self, index: usize) -> Option<&str> {
        let tab = &self.tabs[index];
        if !self.preferences.suggestions
            || !self.suggest.has_ghost()
            || self.tool.is_some()
            || self.carets.is_multi()
            || !self.completion.items.is_empty()
        {
            return None;
        }
        self.suggest
            .ghost(&suggest::Key::new(&tab.relative, &tab.text, tab.cursor))
    }

    /// Tab accepts a suggestion, or else indents; true if it changed the text.
    fn tab_key(&mut self, ctx: &Context, id: egui::Id, index: usize) -> bool {
        self.accept_ghost(ctx, id, index) || self.indent_on_tab(ctx, id, index)
    }

    /// Tab inserts the suggestion after the caret and Esc dismisses it; true if Tab did.
    fn accept_ghost(&mut self, ctx: &Context, id: egui::Id, index: usize) -> bool {
        if self.ghost_text(index).is_none() || !ctx.memory(|memory| memory.has_focus(id)) {
            return false;
        }
        let single = editor_selection(ctx, id, &self.tabs[index].view)
            .is_none_or(|(anchor, head)| anchor == head);
        if !single {
            return false;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            self.suggest.dismiss();
            return false;
        }
        // Text typed in the same frame is applied after this; Tab would come first.
        let typed = ctx.input(|input| {
            input
                .events
                .iter()
                .any(|event| matches!(event, egui::Event::Text(_) | egui::Event::Paste(_)))
        });
        if typed || !ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Tab)) {
            return false;
        }
        let tab = &mut self.tabs[index];
        let key = suggest::Key::new(&tab.relative, &tab.text, tab.cursor);
        let Some(insert) = self.suggest.accept(&key) else {
            return false;
        };
        let byte = tab
            .text
            .char_indices()
            .nth(tab.cursor)
            .map_or(tab.text.len(), |(byte, _)| byte);
        tab.text.insert_str(byte, &insert);
        tab.cursor += insert.chars().count();
        refresh_folds(ctx, id, tab);
        set_editor_selection(ctx, id, &tab.view, tab.cursor, tab.cursor);
        true
    }

    /// Tab without a selection inserts indentation in the focused editor; true if it did.
    fn indent_on_tab(&mut self, ctx: &Context, id: egui::Id, index: usize) -> bool {
        if !ctx.memory(|memory| memory.has_focus(id)) {
            return false;
        }
        let single = editor_selection(ctx, id, &self.tabs[index].view)
            .is_none_or(|(anchor, head)| anchor == head);
        if !single || !ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Tab)) {
            return false;
        }
        let tab = &mut self.tabs[index];
        let insert = preferences::indentation(
            &tab.text,
            tab.cursor,
            self.preferences.indent,
            preferences::uses_tabs(&tab.text),
        );
        let byte = tab
            .text
            .char_indices()
            .nth(tab.cursor)
            .map_or(tab.text.len(), |(byte, _)| byte);
        tab.text.insert_str(byte, &insert);
        tab.cursor += insert.chars().count();
        refresh_folds(ctx, id, tab);
        set_editor_selection(ctx, id, &tab.view, tab.cursor, tab.cursor);
        true
    }

    fn editor_tabs(&self, ui: &mut Ui) -> TabActions {
        let atlas = self.icon_atlas.as_ref();
        let mut select = None;
        let mut close = None;
        let mut search = false;
        let mut tool_select = None;
        let mut tool_close = None;
        let mut reorder = None;
        let state_id = egui::Id::unique("editor-tabs-state");
        let (offset, scrolled_to) = ui.data(|data| {
            data.get_temp::<(f32, Option<String>)>(state_id)
                .unwrap_or_default()
        });
        // The wheel scrolls the strip sideways while the pointer is over it.
        let strip = egui::Rect::from_min_size(
            ui.cursor().min,
            egui::vec2(ui.available_width(), chrome::TAB_HEIGHT),
        );
        let wheel = if ui.rect_contains_pointer(strip) {
            ui.input(|input| {
                let delta = input.smooth_scroll_delta;
                if delta.x == 0.0 { delta.y } else { 0.0 }
            })
        } else {
            0.0
        };
        let front = if self.tool.is_none() {
            self.active
                .and_then(|index| self.tabs.get(index))
                .map(|tab| format!("file:{}", tab.relative.display()))
        } else {
            self.tool.map(|tool| format!("tool:{}", tool.id()))
        };
        let mut front_rect = None;
        let mut new_offset = offset;
        let bar = Frame::new().fill(pal().side).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let mut area = egui::ScrollArea::horizontal()
                .id_salt("tabs")
                .auto_shrink([false, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
            if wheel != 0.0 {
                area = area.horizontal_scroll_offset((offset - wheel).max(0.0));
            }
            let output = area.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let mut rects = Vec::new();
                    let mut dragging = None;
                    let mut dropped = None;
                    for (index, tab) in self.tabs.iter().enumerate() {
                        let active = self.active == Some(index) && self.tool.is_none();
                        let out = file_tab(ui, atlas, tab, index, active);
                        match out.click {
                            Some(TabClick::Open) => select = Some(index),
                            Some(TabClick::Close) => close = Some(FileClose::One(index)),
                            Some(TabClick::CloseAll) => close = Some(FileClose::All),
                            None => {}
                        }
                        if active {
                            front_rect = Some(out.rect);
                        }
                        if out.dragging {
                            dragging = Some(index);
                        }
                        if out.dropped {
                            dropped = Some(index);
                        }
                        rects.push(out.rect);
                    }
                    reorder = drag_tabs(ui, &rects, dragging, dropped);
                    for &tool in &self.tools {
                        let title = self.tool_title(tool);
                        let out = tool_tab(ui, atlas, tool, &title, self.tool == Some(tool));
                        match out.click {
                            Some(TabClick::Open) => tool_select = Some(tool),
                            Some(TabClick::Close) => tool_close = Some(tool),
                            Some(TabClick::CloseAll) | None => {}
                        }
                        if self.tool == Some(tool) {
                            front_rect = Some(out.rect);
                        }
                    }
                    ui.add_space(5.0);
                    search = chrome::tab_button(ui, atlas, 9, &t!("editor.tab.find_file"), false)
                        .clicked();
                });
                // A tab that came to the front, by a click, a new file or a shortcut, is
                // brought into view: with many tabs the new one is far past the visible part.
                if front != scrolled_to
                    && let Some(rect) = front_rect
                {
                    ui.scroll_to_rect(rect, None);
                }
            });
            new_offset = output.state.unclamped_offset().x;
        });
        ui.data_mut(|data| data.insert_temp(state_id, (new_offset, front)));
        chrome::bottom_border(ui, bar.response.rect, pal().line);
        TabActions {
            select,
            close,
            search,
            tool_select,
            tool_close,
            reorder,
        }
    }

    fn editor_toolbar(&mut self, ui: &mut Ui, index: usize) -> Option<Operation> {
        let tab = &self.tabs[index];
        let changed = self.git.mark(&tab.relative).is_some_and(|mark| mark != 'U')
            || (tab.dirty() && self.git.status.is_some());
        let path = tab
            .relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("   ›   ");
        let crumbs = if tab.external() {
            t!(
                "editor.crumbs.external",
                path = crate::welcome::display_path(&tab.relative)
            )
            .into_owned()
        } else {
            self.workspace.as_ref().map_or_else(
                || path.clone(),
                |workspace| format!("{}   ›   {path}", name(workspace.root())),
            )
        };
        let atlas = self.icon_atlas.as_ref();
        let offered = Offered {
            compare: changed,
            trace: self.can_trace(index),
            blame: (!tab.external() && self.git.status.is_some()).then_some(self.blame.on),
            history: self.git.status.is_some() && !tab.external(),
        };
        let mut action = None;
        let toolbar = Frame::new()
            .inner_margin(egui::Margin::symmetric(14, 0))
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 39.0),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| action = toolbar_buttons(ui, atlas, &offered, &crumbs),
                );
            });
        chrome::bottom_border(ui, toolbar.response.rect, pal().soft_line);
        let mut request = None;
        match action {
            Some(ToolbarAction::CallHierarchy) => request = Some(Operation::CallHierarchy),
            Some(ToolbarAction::Attach) => self.attach_editor(ui.ctx(), index),
            Some(ToolbarAction::Explain) => self.explain_selection(index, ui.ctx()),
            Some(ToolbarAction::Blame) => self.toggle_blame(),
            Some(ToolbarAction::Compare) => {
                let path = self.tabs[index].relative.clone();
                self.open_compare(&path, crate::compare::Version::Head, ui.ctx());
            }
            Some(ToolbarAction::FileHistory) => {
                let path = self.tabs[index].relative.clone();
                self.open_file_history(&path);
            }
            None => {}
        }
        if self.find.open {
            self.find_bar(ui);
        }
        request
    }

    fn find_bar(&mut self, ui: &mut Ui) {
        Frame::new().inner_margin(8.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                let input = ui.add(
                    crate::theme::input(&mut self.find.text).id(egui::Id::unique("neruvik-find")),
                );
                if ui.button(t!("editor.find.next")).clicked()
                    || (input.lost_focus()
                        && ui.input_mut(|input| {
                            input.consume_key(egui::Modifiers::NONE, Key::Enter)
                        }))
                {
                    // Stay in Find: another Enter goes on to the next match.
                    self.find_next();
                    input.request_focus();
                }
                if ui.add(crate::theme::compact("×")).clicked() {
                    self.find.open = false;
                    self.focus_editor = true;
                }
            });
        });
    }

    fn language_popup(&mut self, ctx: &Context, caret: egui::Pos2) {
        if self.completion.items.is_empty() && self.hover.is_none() {
            return;
        }
        if self.completion.items.is_empty() {
            let mut visible = true;
            egui::Window::new(t!("editor.docs.title"))
                .open(&mut visible)
                .id(egui::Id::unique("language-popup"))
                .fixed_pos(caret + egui::vec2(0.0, 4.0))
                .constrain(true)
                .collapsible(false)
                .default_width(370.0)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .show(ui, |ui| {
                            if let Some(parts) = &self.hover {
                                crate::documentation::show(ui, &mut self.markdown, parts);
                            }
                        });
                });
            if !visible {
                self.reset_suggestions();
            }
            return;
        }

        self.document_selected();
        let scroll_to_selection = std::mem::take(&mut self.completion.scroll_to_selection);
        let width = 380.0_f32.min((ctx.content_rect().width() - 24.0).max(100.0));
        // Without room for both side by side the documentation goes below the list.
        let beside = ctx.content_rect().width() >= width + DOCS_WIDTH + 48.0;
        let mut choose = None;
        egui::Window::new(t!("editor.completion.title"))
            .id(egui::Id::unique("completion-popup"))
            .fixed_pos(caret + egui::vec2(0.0, 4.0))
            .constrain(true)
            .title_bar(false)
            .movable(false)
            .resizable(false)
            .frame(popup_frame())
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let documented = self
                    .completion
                    .documented
                    .as_ref()
                    .filter(|documented| !documented.parts.is_empty());
                let mut list = |ui: &mut Ui| {
                    ui.set_width(width);
                    choose = completion_list(ui, &self.completion, scroll_to_selection);
                };
                let mut docs = |ui: &mut Ui, width: f32| {
                    if let Some(documented) = documented {
                        ui.set_width(width);
                        egui::ScrollArea::vertical()
                            .id_salt(("completion-docs", self.completion.index))
                            .max_height(262.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                crate::documentation::show(
                                    ui,
                                    &mut self.markdown,
                                    &documented.parts,
                                );
                            });
                    }
                };
                if documented.is_none() {
                    list(ui);
                } else if beside {
                    ui.horizontal_top(|ui| {
                        ui.vertical(&mut list);
                        ui.separator();
                        ui.vertical(|ui| docs(ui, DOCS_WIDTH));
                    });
                } else {
                    list(ui);
                    ui.separator();
                    docs(ui, width);
                }
            });
        if let Some(index) = choose {
            self.insert_completion(index);
        }
    }

    pub(super) fn double_shift(&mut self, ctx: &Context) {
        let (shift, alone, typed) = ctx.input(|input| {
            let modifiers = input.modifiers;
            (
                modifiers.shift,
                !(modifiers.ctrl || modifiers.alt || modifiers.command || modifiers.mac_cmd),
                input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key { .. }
                            | egui::Event::Text(_)
                            | egui::Event::PointerButton { .. }
                    )
                }),
            )
        });
        if typed || !alone {
            self.shift_tap = None;
        }
        if shift && !self.shift_down && alone && !typed {
            if self
                .shift_tap
                .is_some_and(|tap| tap.elapsed() < Duration::from_millis(400))
            {
                self.shift_tap = None;
                self.search.open = false;
                self.palette.open = true;
                self.palette.focus = true;
            } else {
                self.shift_tap = Some(Instant::now());
            }
        }
        self.shift_down = shift;
    }
}

/// The width of the documentation shown with the completion list.
const DOCS_WIDTH: f32 = 340.0;

fn popup_frame() -> Frame {
    Frame::new()
        .fill(pal().panel)
        .corner_radius(10.0)
        .stroke(Stroke::new(1.0_f32, pal().line))
        .inner_margin(5.0)
        .shadow(egui::epaint::Shadow {
            offset: [0, 6],
            blur: 18,
            spread: 0,
            color: Color32::from_black_alpha(90),
        })
}

/// The suggestions; the one clicked is returned.
fn completion_list(ui: &mut Ui, completion: &crate::Completion, scroll: bool) -> Option<usize> {
    let mut choose = None;
    egui::ScrollArea::vertical()
        .id_salt("completion-list")
        .max_height(262.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (index, suggestion) in completion.items.iter().enumerate() {
                let selected = index == completion.index;
                let response = completion_row(ui, suggestion, selected);
                if selected && scroll {
                    ui.scroll_to_rect(response.rect, None);
                }
                if response.clicked() {
                    choose = Some(index);
                }
            }
        });
    choose
}

/// Takes out of `events` what follows an Enter, when any of it is more input. In PHP
/// that Enter may write a doc block, which becomes an undo step only after the text edit
/// has returned: input handled in the same pass would be undone together with the block.
fn hold_after_enter(events: &mut Vec<egui::Event>) -> Vec<egui::Event> {
    use egui::Event;
    let Some(enter) = events.iter().position(|event| {
        matches!(
            event,
            Event::Key {
                key: Key::Enter,
                pressed: true,
                ..
            }
        )
    }) else {
        return Vec::new();
    };
    let more = events[enter + 1..].iter().any(|event| {
        matches!(
            event,
            Event::Key { pressed: true, .. }
                | Event::Text(_)
                | Event::Paste(_)
                | Event::Cut
                | Event::Ime(_)
        )
    });
    if more {
        events.split_off(enter + 1)
    } else {
        Vec::new()
    }
}

pub(crate) fn editor_id(root: Option<&Path>, path: &Path) -> egui::Id {
    egui::Id::unique(("document", root, path))
}

fn completion_row(
    ui: &mut Ui,
    suggestion: &crate::completion::Item,
    selected: bool,
) -> egui::Response {
    let (label, detail, kind) = suggestion.presentation();
    let detail = detail.lines().next().unwrap_or_default();
    let (badge, color) = match kind {
        Some(2..=4) => ("ƒ", pal().accent),
        Some(7 | 8 | 22 | 25) => ("T", pal().amber),
        Some(5 | 6 | 10 | 12 | 21) => ("v", pal().green),
        Some(9 | 17 | 19) => ("#", pal().muted),
        Some(14 | 15) => ("·", pal().accent),
        _ => ("•", pal().muted),
    };
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
    let painter = ui.painter();
    if selected || response.hovered() {
        painter.rect_filled(rect, 6.0, if selected { pal().active } else { pal().hover });
    }
    if selected {
        painter.rect_filled(
            egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 9.0), egui::vec2(2.0, 24.0)),
            1.0,
            pal().accent,
        );
    }
    let badge_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 21.0, rect.center().y),
        egui::vec2(24.0, 24.0),
    );
    painter.rect_filled(badge_rect, 6.0, pal().card);
    painter.text(
        badge_rect.center(),
        egui::Align2::CENTER_CENTER,
        badge,
        FontId::proportional(13.0),
        color,
    );
    let text_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 42.0, rect.top()),
        egui::pos2(rect.right() - 8.0, rect.bottom()),
    );
    let text_painter = painter.with_clip_rect(text_rect);
    text_painter.text(
        egui::pos2(
            text_rect.left(),
            rect.center().y - if detail.is_empty() { 0.0 } else { 8.0 },
        ),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::monospace(13.0),
        pal().ink,
    );
    if !detail.is_empty() {
        text_painter.text(
            egui::pos2(text_rect.left(), rect.center().y + 9.0),
            egui::Align2::LEFT_CENTER,
            detail,
            FontId::proportional(11.0),
            pal().muted,
        );
    }
    response
}

fn minimap_view(
    ui: &mut Ui,
    rect: egui::Rect,
    rows: &[Vec<MapRun>],
    lines: usize,
    active: usize,
) -> Option<usize> {
    let painter = ui.painter().with_clip_rect(rect);
    let response = ui.interact(rect, ui.scope_id().with("minimap"), egui::Sense::click());
    painter.rect_filled(rect, 0.0, pal().base);
    painter.vline(
        rect.left(),
        rect.y_range(),
        Stroke::new(1.0_f32, pal().soft_line),
    );
    let spacing = ((rect.height() - 20.0).max(1.0) / lines.max(1) as f32).min(3.0);
    let stride = whole((1.0 / spacing).ceil()).max(1);
    let top = rect.top() + 10.0;
    for (line, runs) in rows.iter().enumerate().step_by(stride) {
        let y = top + line as f32 * spacing;
        let x = rect.left() + 6.0;
        for run in runs {
            let start = x + run.start as f32 * 0.46;
            let end = (x + run.end as f32 * 0.46).min(rect.right() - 5.0);
            if end > start {
                painter.hline(
                    start..=end,
                    y,
                    Stroke::new(1.0_f32, run.color.gamma_multiply(0.52)),
                );
            }
        }
    }
    let y = top + active as f32 * spacing;
    painter.hline(
        rect.left() + 2.0..=rect.right() - 2.0,
        y,
        Stroke::new(1.0_f32, pal().accent),
    );
    response
        .interact_pointer_pos()
        .filter(|_| response.clicked())
        .map(|pos| whole((pos.y - top) / spacing).min(lines.saturating_sub(1)))
}

#[derive(Clone, Copy)]
enum FileClose {
    One(usize),
    All,
}

struct TabActions {
    select: Option<usize>,
    close: Option<FileClose>,
    search: bool,
    tool_select: Option<tools::Tool>,
    tool_close: Option<tools::Tool>,
    /// A file tab dragged from one place to another.
    reorder: Option<(usize, usize)>,
}

/// What the carets did with the frame's input before the text edit ran.
#[derive(Default)]
struct CaretFrame {
    changed: bool,
    /// Scroll to the primary caret, e.g. a new occurrence or a cloned caret.
    reveal: bool,
}

/// Where the code editor scrolls this frame.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scroll {
    Stay,
    /// The cursor was moved by a jump: its line comes to the middle.
    Line,
    /// A caret was added out of view: the primary caret comes into view.
    Caret,
}

/// A server that has not answered a folding request in this time is not going to: ask again.
const FOLDING_PATIENCE: Duration = Duration::from_secs(10);

/// Space on each side of a fold's marker text.
const BADGE_PADDING: f32 = 6.0;

/// `… 3 lines`: what a fold hides.
fn lines_label(hidden: usize) -> String {
    crate::i18n::plural("editor.fold.hidden_lines", hidden)
}

/// Where the active editor's text was drawn in the last frame, so QA scenarios can point
/// at it.
#[derive(Clone)]
pub struct Layout {
    origin: egui::Pos2,
    clip: egui::Rect,
    galley: Arc<egui::Galley>,
}

impl Layout {
    fn of(output: &crate::text_edit::TextEditOutput) -> Self {
        Self {
            origin: output.galley_pos,
            clip: output.text_clip_rect,
            galley: Arc::clone(&output.galley),
        }
    }

    fn id() -> egui::Id {
        egui::Id::unique("editor-layout")
    }

    fn store(self, ctx: &Context) {
        ctx.data_mut(|data| data.insert_temp(Self::id(), self));
    }

    pub fn load(ctx: &Context) -> Option<Self> {
        ctx.data(|data| data.get_temp(Self::id()))
    }

    /// The text as drawn, without the lines hidden in folds.
    pub fn text(&self) -> &str {
        self.galley.text()
    }

    /// Outline the characters between two offsets of [`Self::text`] on one line.
    fn outline(&self, ui: &Ui, range: std::ops::Range<usize>) {
        let at = |offset| {
            self.galley
                .pos_from_cursor(CCursor::new(offset))
                .translate(self.origin.to_vec2())
        };
        ui.painter().with_clip_rect(self.clip).rect_stroke(
            at(range.start).union(at(range.end)),
            2.0,
            Stroke::new(1.0_f32, pal().accent),
            egui::StrokeKind::Outside,
        );
    }

    /// The screen position of the character at this offset of [`Self::text`].
    pub fn position(&self, offset: usize) -> egui::Pos2 {
        self.galley
            .pos_from_cursor(CCursor::new(offset))
            .translate(self.origin.to_vec2())
            .center()
    }
}

/// Outline the match at the caret. While Find has the focus, the editor draws no caret or
/// selection that would show it.
fn outline_match(ui: &Ui, tab: &Document, query: &str) {
    let found =
        !query.is_empty() && tab.text[crate::byte_at(&tab.text, tab.cursor)..].starts_with(query);
    if let Some(layout) = Layout::load(ui.ctx()).filter(|_| found) {
        let end = tab.cursor + query.chars().count();
        layout.outline(
            ui,
            tab.view.to_display(tab.cursor)..tab.view.to_display(end),
        );
    }
}

/// The tab's folds while the text edit holds the display text instead of the real one.
#[derive(Clone, Copy)]
struct Folded<'a> {
    projection: &'a Projection,
    real: &'a str,
}

/// What the code editor needs to draw one tab, borrowed from the app for a frame.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent per-frame switches of the editor"
)]
struct CodeView<'app> {
    diagnostics: &'app [DiagnosticMark],
    id: egui::Id,
    syntax: &'app syntect::parsing::SyntaxReference,
    syntax_set: &'app SyntaxSet,
    theme: &'app syntect::highlighting::Theme,
    font: FontId,
    row_height: f32,
    line_numbers: bool,
    highlight_current_line: bool,
    /// Long lines continue on the next row instead of running off the right edge.
    wrap: bool,
    /// The file is a `.http` file, whose menu has the request actions.
    http: bool,
    /// The file's server can answer a trace.
    trace: bool,
    /// The jump to the matching bracket was asked for this frame.
    jump_bracket: bool,
    scroll: Scroll,
    /// The text changed before the frame, by indentation, a line edit or the carets.
    indented: bool,
    /// The suggestion to draw after the caret, in gray.
    ghost: Option<&'app str>,
    /// Lines of test functions with their last result; a click there runs the test.
    marks: &'app [(usize, crate::gutter::GutterMark)],
    /// Lines with a breakpoint, and the line where the debugged program stopped.
    breakpoints: &'app [usize],
    stopped: Option<usize>,
    /// The blame column left of the line numbers, when it is on.
    blame: Option<BlameColumn<'app>>,
    /// The blocks of the real text that can be folded.
    blocks: &'app [Block],
}

/// What the gutter reports after a frame.
struct GutterOutput {
    /// The real line of the fold arrow that was clicked.
    toggle: Option<usize>,
    /// The line clicked, and the action of the mark on it.
    click: Option<(usize, Option<crate::gutter::Action>)>,
    /// The hash of the commit whose blame annotation was clicked.
    blamed: Option<String>,
}

/// The gutter's blame column.
#[derive(Clone, Copy)]
struct BlameColumn<'app> {
    /// The commit of each line; none while the text has unsaved changes or git has not answered.
    lines: Option<&'app crate::blame::Blame>,
}

/// The blame column of a tab, when the toggle is on. Lines of unsaved text no longer match
/// what git saw, so the column stays empty until the next save.
fn blame_column<'a>(state: &'a crate::blame::State, tab: &Document) -> Option<BlameColumn<'a>> {
    state.on.then(|| BlameColumn {
        lines: state.for_file(&tab.relative).filter(|_| !tab.dirty()),
    })
}

/// The width of the blame column: the author, how long ago, and the commit's subject.
const BLAME_WIDTH: f32 = 270.0;
const BLAME_AUTHOR: f32 = 64.0;
const BLAME_AGE: f32 = 44.0;

/// Points from the gutter's left edge to the center of a breakpoint's dot.
const BREAKPOINT_X: f32 = 15.0;
/// The middle of a mark that sits at the gutter's left edge, from that edge.
const MARK_X: f32 = 5.0;

/// The middle of a mark from the gutter's left edge: a boxed mark follows the line number.
fn mark_x(mark: &crate::gutter::GutterMark, width: f32) -> f32 {
    if mark.boxed {
        width - ARROW_WIDTH - 8.5
    } else {
        MARK_X
    }
}

/// How much wider the gutter is for the boxed marks.
const MARK_SLOT: f32 = 17.0;

/// Whether a point `x` from the gutter's left edge is on the mark.
fn on_mark(mark: &crate::gutter::GutterMark, x: f32, width: f32) -> bool {
    if mark.boxed {
        (width - ARROW_WIDTH - 17.0..width - ARROW_WIDTH).contains(&x)
    } else {
        x < 10.0
    }
}

/// Points at the gutter's right edge that a click on a header line folds or opens.
const ARROW_WIDTH: f32 = 16.0;

/// The gutter's width: line numbers, or the marks alone. Without numbers the fold arrow
/// still gets its own strip, right of the breakpoint dot.
fn gutter_width(line_numbers: bool, font_size: f32) -> f32 {
    if line_numbers {
        (font_size * 3.8).round() + 8.0
    } else {
        BREAKPOINT_X * 2.0 + ARROW_WIDTH
    }
}

#[derive(Clone, Copy)]
enum EditorMenuAction {
    InlineAgent,
    Save,
    Reload,
    RunRequest,
    RunAll,
    CopyCurl,
    ClearCookies,
    ClearHistory,
    GetToken,
    RefreshToken,
    History,
}

/// What happened in the code editor during a frame.
#[derive(Default)]
struct Edit {
    changed: bool,
    caret: Option<egui::Pos2>,
    request: Option<Operation>,
    menu_action: Option<EditorMenuAction>,
    /// The gutter was clicked on this line: on a mark, which brings its action, or
    /// elsewhere, which sets or clears a breakpoint.
    gutter_click: Option<(usize, Option<crate::gutter::Action>)>,
    /// A blame annotation was clicked: the hash of its commit.
    blame_click: Option<String>,
    /// The primary selection after the text edit ran: anchor and head.
    selection: Option<(usize, usize)>,
    /// A block's arrow in the gutter was clicked: the real line of its header.
    toggle: Option<usize>,
    /// A fold's marker was clicked: the fold to open.
    unfold: Option<usize>,
    fold_command: Option<FoldCommand>,
    /// The text edit's changes of its text, in order.
    changes: Vec<crate::folding::Change>,
}

impl CodeView<'_> {
    fn gutter_width(&self) -> f32 {
        gutter_width(self.line_numbers, self.font.size) + self.mark_slot() + self.blame_width()
    }

    /// The room for the blame column, left of the marks and line numbers.
    fn blame_width(&self) -> f32 {
        if self.blame.is_some() {
            BLAME_WIDTH
        } else {
            0.0
        }
    }

    /// The room between the line numbers and the fold arrows for the boxed marks.
    fn mark_slot(&self) -> f32 {
        if self.line_numbers && self.marks.iter().any(|(_, mark)| mark.boxed) {
            MARK_SLOT
        } else {
            0.0
        }
    }

    /// Test marks at the gutter's left edge, breakpoints and the debugger's stop next to
    /// them; the line clicked, and whether on a test's mark.
    fn gutter_marks(
        &self,
        ui: &Ui,
        gutter: egui::Rect,
        response: &egui::Response,
        (text_top, rows): (f32, &LineRows),
    ) -> Option<(usize, Option<crate::gutter::Action>)> {
        let center =
            |line: usize, x: f32| egui::pos2(gutter.left() + x, text_top + rows.first_center(line));
        for &line in self.breakpoints {
            ui.painter().circle_filled(
                center(line, BREAKPOINT_X),
                self.row_height * 0.22,
                pal().error,
            );
        }
        if let Some(line) = self.stopped {
            ui.painter().text(
                center(line, BREAKPOINT_X),
                egui::Align2::CENTER_CENTER,
                "➜",
                FontId::proportional(self.font.size * 0.9),
                pal().amber,
            );
        }
        for (line, mark) in self.marks {
            let x = mark_x(mark, gutter.width());
            if mark.boxed {
                let button =
                    egui::Rect::from_center_size(center(*line, x), egui::Vec2::splat(15.0));
                ui.painter().rect(
                    button,
                    4,
                    pal().card,
                    egui::Stroke::new(1.0, pal().line),
                    egui::StrokeKind::Inside,
                );
            }
            ui.painter().text(
                center(*line, x),
                egui::Align2::CENTER_CENTER,
                mark.glyph,
                FontId::proportional(self.font.size * if mark.boxed { 0.6 } else { 0.8 }),
                mark.color,
            );
        }
        if let Some(hover) = response.hover_pos() {
            let line = rows.line_at(hover.y - text_top);
            let tooltip = self
                .marks
                .iter()
                .find(|(at, mark)| {
                    *at == line && on_mark(mark, hover.x - gutter.left(), gutter.width())
                })
                .and_then(|(_, mark)| mark.tooltip.as_deref());
            if let Some(tooltip) = tooltip {
                response.clone().on_hover_text(tooltip);
            }
        }
        if !response.clicked() {
            return None;
        }
        let pointer = response.interact_pointer_pos()?;
        let line = rows.line_at(pointer.y - text_top);
        let action = self
            .marks
            .iter()
            .find(|(at, mark)| {
                *at == line && on_mark(mark, pointer.x - gutter.left(), gutter.width())
            })
            .map(|(_, mark)| mark.action);
        Some((line, action))
    }

    /// The blame column: a stripe in the commit's color on each line, and on the first line
    /// of a run the author, the age and the subject. The hash of the commit that was clicked.
    fn paint_blame(
        &self,
        ui: &Ui,
        column: egui::Rect,
        (text_top, rows): (f32, &LineRows),
        fold: Option<&Projection>,
    ) -> Option<String> {
        let blame = self.blame.as_ref()?.lines?;
        let viewport = ui.clip_rect();
        let font = FontId::proportional((self.font.size * 0.9).round());
        let mut clicked = None;
        for line in rows.visible(viewport.top() - text_top, viewport.bottom() - text_top) {
            let real = fold.map_or(line, |projection| projection.real_line(line));
            let Some(commit) = blame.commit(real) else {
                continue;
            };
            let (top, bottom) = rows.span(line);
            let row = egui::Rect::from_min_max(
                egui::pos2(column.left(), text_top + top),
                egui::pos2(column.right(), text_top + bottom),
            );
            ui.painter().rect_filled(
                egui::Rect::from_min_size(row.min, egui::vec2(3.0, row.height())),
                0.0,
                blame_color(commit),
            );
            if blame.starts_run(real) {
                self.paint_blame_text(ui, row, commit, &font);
            }
            let response = ui
                .interact(row, self.id.with(("blame", line)), egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_ui(|ui| blame_card(ui, commit));
            if response.clicked() {
                clicked = Some(commit.hash.clone());
            }
        }
        clicked
    }

    /// Author, age and subject in their own cells of one blame row.
    fn paint_blame_text(
        &self,
        ui: &Ui,
        row: egui::Rect,
        commit: &crate::blame::Commit,
        font: &FontId,
    ) {
        let (author, age, subject) = if commit.uncommitted() {
            (
                t!("blame.uncommitted").into_owned(),
                String::new(),
                String::new(),
            )
        } else {
            (
                commit.author.clone(),
                crate::git::ago(commit.time),
                commit.summary.clone(),
            )
        };
        let middle = row.top() + self.row_height / 2.0;
        let author_left = row.left() + 8.0;
        let age_left = author_left + BLAME_AUTHOR + 6.0;
        let subject_left = age_left + BLAME_AGE;
        for (left, right, text, color) in [
            (author_left, age_left - 6.0, author, pal().ink),
            (age_left, subject_left - 4.0, age, pal().muted),
            (subject_left, row.right() - 8.0, subject, pal().muted),
        ] {
            let clip = egui::Rect::from_min_max(
                egui::pos2(left, row.top()),
                egui::pos2(right, row.bottom()),
            );
            ui.painter().with_clip_rect(clip).text(
                egui::pos2(left, middle),
                egui::Align2::LEFT_CENTER,
                text,
                font.clone(),
                color,
            );
        }
    }

    /// Numbers of the visible lines, right-aligned in the gutter; the active one in accent.
    fn paint_line_numbers(
        &self,
        ui: &Ui,
        gutter: egui::Rect,
        (text_top, rows): (f32, &LineRows),
        active_line: usize,
        fold: Option<&Projection>,
    ) {
        let viewport = ui.clip_rect();
        for line in rows.visible(viewport.top() - text_top, viewport.bottom() - text_top) {
            ui.painter().text(
                egui::pos2(
                    gutter.right() - 18.0 - self.mark_slot(),
                    text_top + rows.first_center(line),
                ),
                egui::Align2::RIGHT_CENTER,
                fold.map_or(line, |projection| projection.real_line(line)) + 1,
                self.font.clone(),
                if line == active_line {
                    pal().accent
                } else {
                    pal().muted
                },
            );
        }
    }

    /// Draws the tab. While something is folded, the text edit gets the display text in
    /// the tab's place, and its edit is carried over to the real text afterwards.
    fn show_folded(&self, ui: &mut Ui, tab: &mut Document, carets: &mut Carets) -> Edit {
        let ctx = ui.ctx().clone();
        // Whatever changed the text since the frame began (a completion, a code action)
        // must not leave the display text behind: its edit would land in the wrong place.
        refresh_folds(&ctx, self.id, tab);
        // Cache only real coordinates, before swapping in the projected text.
        let cursor_line = (!self.indented).then(|| tab.cursor_position().line);
        let Some(display) = tab.view.display_text().map(str::to_owned) else {
            return self.show(ui, tab, carets, cursor_line, None);
        };
        let mut view = std::mem::take(&mut tab.view);
        let real = std::mem::replace(&mut tab.text, display);
        let cursor = tab.cursor;
        let selection = editor_selection(&ctx, self.id, &view);
        tab.cursor = view.to_display(cursor);
        let Some(projection) = view.projection() else {
            unreachable!("the display text came from it");
        };
        let mut edit = self.show(
            ui,
            tab,
            carets,
            cursor_line,
            Some(Folded {
                projection,
                real: &real,
            }),
        );
        let gutter_click = edit
            .gutter_click
            .map(|(line, action)| (projection.real_line(line), action));
        let shown = std::mem::replace(&mut tab.text, real);
        let widget = (tab.cursor, edit.selection);
        let settled = view.settle(&mut tab.text, &edit.changes, &shown);
        edit.gutter_click = gutter_click;
        let unfolded = matches!(settled, Settled::Unfolded { .. });
        let to_real = |display: usize| match &settled {
            Settled::Edited(held) => held.to_real(display),
            _ => view.to_real(display),
        };
        if let Settled::Unfolded { edited, at } = settled {
            // The change is dropped; the cursor stays where it was, or where the dropped
            // change was when earlier ones went through.
            if edited {
                tab.cursor = at;
                edit.selection = Some((at, at));
            } else {
                tab.cursor = cursor;
                edit.selection = selection;
            }
            edit.changed = edited || self.indented;
            ui.ctx().request_repaint();
        } else {
            tab.cursor = to_real(widget.0);
            edit.selection = widget.1.map(|(anchor, head)| match &settled {
                Settled::Edited(held) => held.selection_to_real(anchor, head),
                _ => view.selection_to_real(anchor, head),
            });
        }
        let restore = if unfolded {
            edit.selection.or(Some((cursor, cursor)))
        } else {
            edit.selection
                .filter(|_| matches!(settled, Settled::Edited(_)))
        };
        tab.view = view;
        if let Some((anchor, head)) = restore {
            set_editor_selection(&ctx, self.id, &tab.view, anchor, head);
        }
        edit
    }

    /// Scrolls so that the row at `at` comes to the middle.
    fn center_row(&self, ui: &Ui, at: egui::Pos2) {
        ui.scroll_to_rect(
            egui::Rect::from_min_size(at, egui::vec2(1.0, self.row_height)),
            Some(egui::Align::Center),
        );
    }

    /// The band behind the caret's line and its marker in the gutter.
    fn paint_active_row(
        &self,
        ui: &Ui,
        (whole, gutter): (egui::Rect, egui::Rect),
        shape: egui::layers::ShapeIdx,
        (top, bottom): (f32, f32),
    ) {
        let row = egui::Rect::from_min_max(
            egui::pos2(whole.left(), top),
            egui::pos2(ui.clip_rect().right(), bottom),
        );
        ui.painter().set(
            shape,
            egui::Shape::rect_filled(row, 0.0, pal().current_line),
        );
        ui.painter().vline(
            gutter.left() + 9.0,
            (top + 4.0)..=(top + self.row_height - 4.0),
            Stroke::new(2.0_f32, pal().accent),
        );
    }

    /// Arrows of the blocks that can fold, at the gutter's right edge: those that are
    /// folded always, the others while the pointer is over the gutter. The real line of
    /// the header whose arrow was clicked.
    fn fold_arrows(
        &self,
        ui: &Ui,
        (gutter, response): (egui::Rect, &egui::Response),
        (text_top, rows): (f32, &LineRows),
        fold: Option<&Projection>,
    ) -> Option<usize> {
        let folded: Vec<usize> = fold.map_or_else(Vec::new, |projection| {
            projection.badges().iter().map(|badge| badge.line).collect()
        });
        let real = |line: usize| fold.map_or(line, |projection| projection.real_line(line));
        let viewport = ui.clip_rect();
        let hovered = response.hovered();
        for line in rows.visible(viewport.top() - text_top, viewport.bottom() - text_top) {
            let closed = folded.contains(&line);
            // A closed fold keeps its arrow even when the blocks found now leave it out.
            let header = closed
                || self
                    .blocks
                    .binary_search_by_key(&real(line), |block| block.header)
                    .is_ok();
            if !header || !(closed || hovered) {
                continue;
            }
            let center = egui::pos2(gutter.right() - 8.0, text_top + rows.first_center(line));
            let size = 3.5;
            let points = if closed {
                vec![
                    center + egui::vec2(-size * 0.6, -size),
                    center + egui::vec2(size, 0.0),
                    center + egui::vec2(-size * 0.6, size),
                ]
            } else {
                vec![
                    center + egui::vec2(-size, -size * 0.6),
                    center + egui::vec2(size, -size * 0.6),
                    center + egui::vec2(0.0, size),
                ]
            };
            let color = if closed { pal().accent } else { pal().muted };
            ui.painter()
                .add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
        }
        let pointer = response
            .interact_pointer_pos()
            .filter(|_| response.clicked())?;
        let shown = rows.line_at(pointer.y - text_top);
        let line = real(shown);
        let header = folded.contains(&shown)
            || self
                .blocks
                .binary_search_by_key(&line, |block| block.header)
                .is_ok();
        (header && pointer.x > gutter.right() - ARROW_WIDTH).then_some(line)
    }

    /// The markers `… N linii` of the folds, on the lines they fold; the fold whose marker
    /// was clicked.
    fn paint_badges(
        &self,
        ui: &Ui,
        output: &crate::text_edit::TextEditOutput,
        projection: &Projection,
        rows: &LineRows,
    ) -> Option<usize> {
        let mut clicked = None;
        // Cursor lookup scans the galley from the first row. Skip offscreen folds
        // before that lookup, using the same wrapped lines as the gutter.
        let clip = ui.clip_rect();
        let top = output.galley_pos.y;
        let visible = rows.visible(clip.top() - top, clip.bottom() - top);
        for badge in projection.badges() {
            if !visible.contains(&badge.line) {
                continue;
            }
            let caret = output
                .galley
                .pos_from_cursor(CCursor::new(badge.at))
                .translate(output.galley_pos.to_vec2());
            let label = self.badge_galley(ui, badge.hidden);
            let left = match badge.kind {
                // The layout left a gap before the closing bracket; the marker fills it.
                Kind::Closed => caret.left() - label.size().x - BADGE_PADDING * 2.0 + 2.0,
                Kind::Plain => caret.left() + 8.0,
            };
            let rect = egui::Rect::from_min_size(
                egui::pos2(left, caret.top() + 2.0),
                egui::vec2(
                    label.size().x + BADGE_PADDING * 2.0 - 4.0,
                    self.row_height - 4.0,
                ),
            );
            let response = ui.interact(
                rect,
                egui::Id::unique((self.id, "fold-badge", badge.fold)),
                egui::Sense::click(),
            );
            let fill = if response.hovered() {
                pal().soft_line.gamma_multiply(1.6)
            } else {
                pal().soft_line
            };
            ui.painter().rect_filled(rect, 3.0, fill);
            ui.painter().galley(
                egui::pos2(
                    rect.left() + BADGE_PADDING - 2.0,
                    rect.center().y - label.size().y / 2.0,
                ),
                label,
                pal().muted,
            );
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.clicked() {
                clicked = Some(badge.fold);
            }
        }
        clicked
    }

    /// The gutter beside the laid-out text, and the band behind the caret's line: the
    /// header whose fold arrow was clicked, and the gutter's other click.
    fn paint_gutter(
        &self,
        ui: &mut Ui,
        (origin, active_row): (egui::Pos2, egui::layers::ShapeIdx),
        output: &crate::text_edit::TextEditOutput,
        rows: &LineRows,
        (active_line, fold): (usize, Option<Folded<'_>>),
    ) -> GutterOutput {
        let whole = egui::Rect::from_min_size(
            origin,
            egui::vec2(self.gutter_width(), output.galley.size().y + 8.0),
        );
        let blame_rect =
            egui::Rect::from_min_size(whole.min, egui::vec2(self.blame_width(), whole.height()));
        let gutter = egui::Rect::from_min_max(
            egui::pos2(whole.left() + self.blame_width(), whole.top()),
            whole.max,
        );
        let gutter_response = ui.allocate_rect(gutter, egui::Sense::click());
        ui.painter().vline(
            gutter.right(),
            ui.clip_rect().y_range(),
            Stroke::new(1.0_f32, pal().soft_line),
        );
        let (line_top, line_bottom) = rows.span(active_line);
        let top = output.galley_pos.y + line_top;
        if self.highlight_current_line {
            self.paint_active_row(
                ui,
                (whole, gutter),
                active_row,
                (top, output.galley_pos.y + line_bottom),
            );
        }
        if self.scroll == Scroll::Line {
            self.center_row(ui, egui::pos2(output.galley_pos.x, top));
        }
        let text_rows = (output.galley_pos.y, rows);
        let projection = fold.map(|fold| fold.projection);
        if self.line_numbers {
            self.paint_line_numbers(ui, gutter, text_rows, active_line, projection);
        }
        let toggle = self.fold_arrows(ui, (gutter, &gutter_response), text_rows, projection);
        let click = self.gutter_marks(ui, gutter, &gutter_response, text_rows);
        let blamed = self.paint_blame(ui, blame_rect, text_rows, projection);
        GutterOutput {
            toggle,
            click,
            blamed,
        }
    }

    /// Takes the caret and selection from the text edit, and draws the suggestion after
    /// a visible caret.
    fn follow_caret(
        &self,
        ui: &Ui,
        output: &crate::text_edit::TextEditOutput,
        tab: &mut Document,
        edit: &mut Edit,
    ) {
        let Some(cursor) = output.cursor_range else {
            return;
        };
        tab.cursor = cursor.primary.index.0;
        edit.selection = Some((cursor.secondary.index.0, tab.cursor));
        let scene = output
            .galley
            .pos_from_cursor(cursor.primary)
            .translate(output.galley_pos.to_vec2());
        if ui.clip_rect().intersects(scene.expand(1.0)) {
            edit.caret = Some(scene.left_bottom());
            if let Some(ghost) = self.ghost.filter(|_| output.response.has_focus()) {
                self.paint_ghost(ui, ghost, scene, output.galley_pos.x);
            }
        }
    }

    /// Draws a suggestion in gray: its first line after the caret, the others on the rows
    /// below, over the code there, which a backdrop hides while the suggestion shows.
    fn paint_ghost(&self, ui: &Ui, ghost: &str, caret: egui::Rect, text_left: f32) {
        let painter = ui.painter();
        let color = pal().muted.gamma_multiply(0.85);
        for (row, line) in ghost.split('\n').enumerate() {
            let left = if row == 0 { caret.left() } else { text_left };
            #[expect(
                clippy::cast_precision_loss,
                reason = "a suggestion has at most a few lines"
            )]
            let top = caret.top() + self.row_height * row as f32;
            let galley = painter.layout_no_wrap(line.to_owned(), self.font.clone(), color);
            if row > 0 {
                let backdrop = egui::Rect::from_min_size(
                    egui::pos2(left, top),
                    egui::vec2(
                        (ui.clip_rect().right() - left).max(galley.size().x),
                        self.row_height,
                    ),
                );
                painter.rect_filled(backdrop, 0.0, pal().base);
            }
            let y = top + (self.row_height - galley.size().y) / 2.0;
            painter.galley(egui::pos2(left, y), galley, color);
        }
    }

    /// Puts the caret at `target` and scrolls it into view.
    fn move_caret(&self, ui: &Ui, output: &crate::text_edit::TextEditOutput, target: usize) {
        let mut state =
            crate::text_edit::TextEditState::load(ui.ctx(), self.id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(target))));
        state.store(ui.ctx(), self.id);
        let caret = output
            .galley
            .pos_from_cursor(CCursor::new(target))
            .translate(output.galley_pos.to_vec2());
        ui.scroll_to_rect(caret.expand2(egui::vec2(0.0, self.row_height)), None);
        ui.ctx().request_repaint();
    }

    /// Outlines the bracket at the caret and the one it pairs with; the pair, if any.
    fn paint_brackets(
        ui: &Ui,
        output: &crate::text_edit::TextEditOutput,
        highlight: Option<&mut Highlight>,
    ) -> Option<crate::brackets::Pair> {
        let cursor = output.cursor_range.filter(|cursor| {
            output.response.has_focus() && cursor.primary.index == cursor.secondary.index
        })?;
        let pair = highlight?.bracket_pair(cursor.primary.index.0)?;
        for offset in [pair.at, pair.mate] {
            let at = output.galley.layout_from_cursor(CCursor {
                index: CharIndex(offset),
                prefer_next_row: true,
            });
            let Some(row) = output.galley.rows.get(at.row) else {
                continue;
            };
            let area = egui::Rect::from_min_max(
                egui::pos2(
                    output.galley_pos.x + row.x_offset(at.column),
                    output.galley_pos.y + row.rect().top(),
                ),
                egui::pos2(
                    output.galley_pos.x + row.x_offset(at.column.saturating_add(1)),
                    output.galley_pos.y + row.rect().bottom(),
                ),
            );
            if ui.clip_rect().intersects(area) {
                ui.painter()
                    .rect_filled(area, 2.0, pal().accent.gamma_multiply(0.22));
                ui.painter().rect_stroke(
                    area,
                    2.0,
                    Stroke::new(1.0_f32, pal().accent.gamma_multiply(0.8)),
                    egui::StrokeKind::Inside,
                );
            }
        }
        Some(pair)
    }

    fn badge_galley(&self, ui: &Ui, hidden: usize) -> Arc<egui::Galley> {
        ui.fonts_mut(|fonts| {
            fonts.layout_no_wrap(
                lines_label(hidden),
                FontId::proportional(self.font.size * 0.8),
                pal().muted,
            )
        })
    }

    /// Where the layout leaves room for the marker of each closed fold.
    fn badge_gaps(&self, ui: &Ui, projection: Option<&Projection>) -> Vec<(usize, f32)> {
        projection.map_or_else(Vec::new, |projection| {
            let mut widths = std::collections::BTreeMap::new();
            projection
                .badges()
                .iter()
                .filter(|badge| badge.kind == Kind::Closed)
                .map(|badge| {
                    let width = *widths
                        .entry(badge.hidden)
                        .or_insert_with(|| self.badge_galley(ui, badge.hidden).size().x);
                    (badge.at, width + BADGE_PADDING * 2.0)
                })
                .collect()
        })
    }

    /// What the text edit asks about pointer gestures, extra carets and Enter.
    fn pointer<'a>(
        &self,
        ui: &Ui,
        path: &Path,
        carets: &'a mut Carets,
        fold: Option<Folded<'a>>,
    ) -> crate::carets::Pointer<'a> {
        crate::carets::Pointer {
            fold: fold.map(|fold| (fold.projection, fold.real)),
            carets,
            mac: ui.ctx().os() == egui::os::OperatingSystem::Mac,
            row_height: self.row_height,
            char_width: ui.fonts_mut(|fonts| fonts.glyph_width(&self.font, ' ')),
            php: crate::phpdoc::is_php(path),
            expanded: std::cell::Cell::default(),
        }
    }

    fn show(
        &self,
        ui: &mut Ui,
        tab: &mut Document,
        carets: &mut Carets,
        cursor_line: Option<usize>,
        fold: Option<Folded<'_>>,
    ) -> Edit {
        let row_height = self.row_height;
        let width = ui.available_width();
        // The gutter is as tall as the text, which is known only once the text is laid out.
        let gutter_origin = ui.cursor().min;
        ui.add_space(self.gutter_width());
        let active_row = ui.painter().add(egui::Shape::Noop);
        ui.add_space(2.0);
        let highlight = &mut tab.highlight;
        let gaps = self.badge_gaps(ui, fold.map(|fold| fold.projection));
        let source = Source {
            syntax: self.syntax,
            syntax_set: self.syntax_set,
            theme: self.theme,
            font: &self.font,
            row_height,
            gaps: &gaps,
            wrap: f32::INFINITY,
        };
        let wrap = self.wrap;
        let mut layout = |ui: &Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
            let source = Source {
                wrap: if wrap { wrap_width } else { f32::INFINITY },
                ..source
            };
            highlight
                .get_or_insert_with(Highlight::default)
                .galley(ui, text.as_str(), &source)
        };
        let mut pointer = self.pointer(ui, &tab.relative, carets, fold);
        let selection = widget_selection(ui.ctx(), self.id);
        let mut recorder = crate::foldview::Recorder::new(&mut tab.text, selection);
        let output = crate::text_edit::TextEdit::multiline(&mut recorder)
            .id(self.id)
            .code_editor()
            .desired_rows(1)
            .desired_width((width - self.gutter_width() - 3.0).max(100.0))
            .font(self.font.clone())
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 2)))
            .layouter(&mut layout)
            .extension(&mut pointer)
            .show(ui);
        let changes = recorder.into_changes();
        Layout::of(&output).store(ui.ctx());
        if let Some(before) = pointer.expanded.take() {
            tab.undo.checkpoint(&before);
        }
        let reveal = (self.scroll == Scroll::Caret).then_some(row_height);
        let real = fold.map_or(tab.text.as_str(), |fold| fold.real);
        follow_carets(
            ui,
            carets,
            &output,
            (fold.map(|fold| fold.projection), real),
            reveal,
        );
        // A widget edit precedes the revision bump. Measure the temporary text only
        // in that frame and never store its display coordinates in the document.
        let active_line = cursor_line
            .filter(|_| !output.response.changed())
            .map_or_else(
                || language::position(&tab.text, tab.cursor).line,
                |line| DisplayLines(fold.map(|f| f.projection)).display(line),
            );
        let rows = LineRows::new(&output.galley, row_height);
        let GutterOutput {
            toggle,
            click,
            blamed,
        } = self.paint_gutter(
            ui,
            (gutter_origin, active_row),
            &output,
            &rows,
            (active_line, fold),
        );
        let mut edit = Edit {
            changed: output.response.changed() || self.indented,
            gutter_click: click.filter(|_| toggle.is_none()),
            blame_click: blamed,
            toggle,
            unfold: fold.and_then(|fold| self.paint_badges(ui, &output, fold.projection, &rows)),
            changes,
            ..Edit::default()
        };
        self.follow_caret(ui, &output, tab, &mut edit);
        let pair = Self::paint_brackets(ui, &output, tab.highlight.as_mut());
        if let Some(target) = pair
            .filter(|_| self.jump_bracket && !carets.is_multi())
            .map(bracket_target)
        {
            App::take_bracket_jump(ui.ctx());
            tab.cursor = target;
            edit.selection = Some((target, target));
            self.move_caret(ui, &output, target);
        }
        if !edit.changed {
            paint_diagnostics(
                ui,
                &output,
                self.diagnostics,
                fold.map(|fold| fold.projection),
            );
        }
        let modifiers = ui.input(|input| input.modifiers);
        if !edit.changed
            && !carets.is_multi()
            && !modifiers.alt
            && modifiers.command
            && output.response.clicked()
        {
            edit.request = Some(Operation::References);
        }
        output
            .response
            .context_menu(|ui| editor_menu(ui, self.trace, self.http, &mut edit));
        edit
    }
}

/// Where the caret goes to reach the other bracket of `pair`: after a closing bracket,
/// before an opening one, so that asking again goes back.
fn bracket_target(pair: crate::brackets::Pair) -> usize {
    if pair.mate > pair.at {
        pair.mate + 1
    } else {
        pair.mate
    }
}

struct DiagnosticMark {
    range: std::ops::Range<usize>,
    label: String,
    color: Color32,
}

fn diagnostic_lines(text: &str) -> Vec<(usize, &str)> {
    let mut start = 0;
    text.split('\n')
        .map(|line| {
            let entry = (start, line);
            start += line.chars().count() + 1;
            entry
        })
        .collect()
}

impl DiagnosticMark {
    fn from_diagnostic(
        diagnostic: crate::diagnostics::Diagnostic<'_>,
        lines: &[(usize, &str)],
    ) -> Option<Self> {
        let range = diagnostic.range()?;
        let offset = |position: language::Position| {
            let &(start, line) = lines.get(position.line)?;
            Some(
                start
                    + language::offset(
                        line,
                        language::Position {
                            line: 0,
                            character: position.character,
                        },
                    ),
            )
        };
        let start = offset(range.start)?;
        let end = offset(range.end)?;
        if end < start {
            return None;
        }
        let color = match diagnostic.value["severity"].as_u64() {
            Some(1) | None => pal().error,
            Some(2) => pal().amber,
            _ => pal().accent,
        };
        Some(Self {
            range: start..end,
            label: diagnostic.label(),
            color,
        })
    }
}

/// Draw diagnostics over the laid-out buffer without taking input from the text widget.
fn paint_diagnostics(
    ui: &Ui,
    output: &crate::text_edit::TextEditOutput,
    diagnostics: &[DiagnosticMark],
    fold: Option<&Projection>,
) {
    if diagnostics.is_empty() || output.galley.rows.is_empty() {
        return;
    }
    let mut hovered = Vec::new();
    let pointer = output.response.hover_pos();
    for diagnostic in diagnostics {
        let project = |offset| fold.map_or(offset, |projection| projection.to_display(offset));
        let start = project(diagnostic.range.start);
        let end = project(diagnostic.range.end);
        if start == end && !diagnostic.range.is_empty() {
            continue;
        }
        let first = output.galley.layout_from_cursor(CCursor {
            index: CharIndex(start),
            prefer_next_row: true,
        });
        let last = output.galley.layout_from_cursor(CCursor {
            index: CharIndex(end),
            prefer_next_row: start == end,
        });
        if first.row > last.row {
            continue;
        }
        let mut hit = false;
        for row_index in first.row..=last.row {
            let row = &output.galley.rows[row_index];
            let left_column = if row_index == first.row {
                first.column
            } else {
                CharIndex::ZERO
            };
            let right_column = if row_index == last.row {
                last.column
            } else {
                CharIndex(row.glyphs.len())
            };
            // A range ending at the start of the next row does not cover that row.
            if left_column == right_column && first.row != last.row {
                continue;
            }
            let left = output.galley_pos.x + row.x_offset(left_column);
            let right = (output.galley_pos.x + row.x_offset(right_column)).max(left + 3.0);
            let area = egui::Rect::from_min_max(
                egui::pos2(left, output.galley_pos.y + row.rect().top()),
                egui::pos2(right, output.galley_pos.y + row.rect().bottom()),
            );
            if ui.clip_rect().intersects(area) {
                let y = area.bottom() - 1.0;
                ui.painter()
                    .hline(area.x_range(), y, Stroke::new(1.0_f32, diagnostic.color));
                hit |= pointer.is_some_and(|pointer| area.contains(pointer));
            }
        }
        if hit {
            hovered.push(diagnostic.label.as_str());
        }
    }
    if !hovered.is_empty() {
        output
            .response
            .response
            .clone()
            .on_hover_text(hovered.join("\n"));
    }
}

/// The strip for the minimap at the right edge of the space left.
fn minimap_rect(ui: &Ui) -> egui::Rect {
    let rect = ui.available_rect_before_wrap();
    egui::Rect::from_min_max(
        egui::pos2(rect.right() - 62.0, rect.top()),
        rect.right_bottom(),
    )
}

/// The editor's context menu for language, folding, agent and file actions. The call
/// hierarchy is left out where a `trace` cannot work.
fn editor_menu(ui: &mut Ui, trace: bool, http: bool, edit: &mut Edit) {
    for (operation, title) in [
        (Operation::Complete, t!("editor.menu.completions")),
        (Operation::References, t!("editor.menu.usages")),
        (Operation::Definition, t!("editor.menu.definition")),
        (Operation::Implementation, t!("editor.menu.implementation")),
        (Operation::Hover, t!("editor.menu.hover")),
        (Operation::CallHierarchy, t!("editor.menu.call_hierarchy")),
        (Operation::CodeActions, t!("editor.menu.quick_fixes")),
        (Operation::Format, t!("editor.menu.format")),
    ] {
        if operation == Operation::CallHierarchy && !trace {
            continue;
        }
        if ui.button(title).clicked() {
            edit.request = Some(operation);
            ui.close();
        }
    }
    ui.separator();
    for (command, title) in [
        (FoldCommand::Collapse, "editor.menu.fold.collapse"),
        (FoldCommand::Expand, "editor.menu.fold.expand"),
        (FoldCommand::CollapseAll, "editor.menu.fold.collapse_all"),
        (FoldCommand::ExpandAll, "editor.menu.fold.expand_all"),
    ] {
        if ui.button(t!(title)).clicked() {
            edit.fold_command = Some(command);
            ui.close();
        }
    }
    if http {
        ui.separator();
        for (action, title) in [
            (EditorMenuAction::RunRequest, t!("editor.menu.http.run")),
            (EditorMenuAction::RunAll, t!("http.bar.run_all")),
            (EditorMenuAction::CopyCurl, t!("editor.menu.http.copy_curl")),
            (EditorMenuAction::ClearCookies, t!("http.cookies.clear")),
            (EditorMenuAction::History, t!("http.history.open")),
            (EditorMenuAction::ClearHistory, t!("http.history.clear")),
            (EditorMenuAction::GetToken, t!("http.menu.get_token")),
            (
                EditorMenuAction::RefreshToken,
                t!("http.menu.refresh_token"),
            ),
        ] {
            if ui.button(title).clicked() {
                edit.menu_action = Some(action);
                ui.close();
            }
        }
    }
    ui.separator();
    for (action, title) in [
        (
            EditorMenuAction::InlineAgent,
            t!("editor.menu.inline_agent"),
        ),
        (EditorMenuAction::Save, t!("editor.menu.save_file")),
        (EditorMenuAction::Reload, t!("editor.menu.reload_file")),
    ] {
        if ui.button(title).clicked() {
            edit.menu_action = Some(action);
            ui.close();
        }
    }
}

/// After the text edit ran: a plain click leaves one caret, Alt shows the column cursor,
/// and `reveal` (a row height) scrolls to the primary caret.
fn follow_carets(
    ui: &Ui,
    carets: &mut Carets,
    output: &crate::text_edit::TextEditOutput,
    (fold, text): (Option<&Projection>, &str),
    reveal: Option<f32>,
) {
    if let Some(range) = output.cursor_range {
        let (anchor, head) = (range.secondary.index.0, range.primary.index.0);
        let (anchor, head) = fold.map_or((anchor, head), |projection| {
            projection.selection_to_real(anchor, head)
        });
        if carets.is_multi()
            && !carets.dragging()
            && carets
                .primary()
                .is_some_and(|primary| (primary.anchor, primary.head) != (anchor, head))
        {
            carets.sync(anchor, head);
        }
    }
    if !ui.input(|input| input.pointer.any_down()) {
        carets.end_gesture();
    }
    let modifiers = ui.input(|input| input.modifiers);
    if output.response.hovered() && ((modifiers.alt && !modifiers.shift) || carets.column) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    if let (Some(primary), Some(row_height)) = (carets.primary(), reveal) {
        let place = output
            .galley
            .pos_from_cursor(CCursor::new(fold.map_or(primary.head, |projection| {
                projection.to_display(primary.head)
            })))
            .translate(output.galley_pos.to_vec2());
        ui.scroll_to_rect(place.expand(row_height), None);
    }
    carets.saw(text);
}

/// Ends the frame's part of the history: the document keeps it, so the text edit's own
/// copy goes, and the focused editor's state is noted for undo and redo.
///
/// The text edit gets no undo keys while the editor is focused, but a click can focus it
/// in the middle of a frame together with Cmd+Z. Cleared after every frame, its history
/// holds nothing from an earlier one that it could put back over a text changed since.
fn settle_history(
    ctx: &Context,
    id: egui::Id,
    tab: &mut Document,
    carets: &Carets,
    selection: Option<(usize, usize)>,
) {
    if let Some(mut state) = crate::text_edit::TextEditState::load(ctx, id) {
        state.clear_undoer();
    }
    if !ctx.memory(|memory| memory.has_focus(id)) {
        return;
    }
    let state = match (carets.is_multi(), selection) {
        (true, _) => carets.list().to_vec(),
        (false, Some((anchor, head))) => vec![Caret::range(anchor, head)],
        (false, None) => return,
    };
    let time = ctx.input(|input| input.time);
    tab.undo.feed(time, &Snapshot::new(&tab.text, &state));
}

/// The gutter's marks, on lines of the display text.
struct GutterLines {
    marks: Vec<(usize, crate::gutter::GutterMark)>,
    breakpoints: Vec<usize>,
    stopped: Option<usize>,
}

/// Lines of the real text and of the display text, which leaves out the folded ones.
struct DisplayLines<'a>(Option<&'a Projection>);

impl DisplayLines<'_> {
    /// The display line of a real one; a hidden line gives its fold's header.
    fn display(&self, line: usize) -> usize {
        self.0
            .map_or(line, |projection| projection.display_line(line))
    }

    /// The display line of a real one, unless the line is hidden.
    fn visible(&self, line: usize) -> Option<usize> {
        let shown = self.display(line);
        (self.real(shown) == line).then_some(shown)
    }

    fn real(&self, line: usize) -> usize {
        self.0.map_or(line, |projection| projection.real_line(line))
    }

    fn count(&self) -> Option<usize> {
        self.0.map(Projection::line_count)
    }
}

/// The selection the text edit with this id holds, in its own text: what typing or
/// pasting in this frame would replace.
fn widget_selection(ctx: &Context, id: egui::Id) -> Option<std::ops::Range<usize>> {
    let range = crate::text_edit::TextEditState::load(ctx, id)?
        .cursor
        .char_range()?;
    let [start, end] = range.sorted_cursors();
    Some(start.index.0..end.index.0)
}

/// The selection of the editor with this id as `(anchor, head)` in characters of the real
/// text: the widget holds it in the display text, which leaves out what is folded.
pub(crate) fn editor_selection(
    ctx: &Context,
    id: egui::Id,
    view: &FoldView,
) -> Option<(usize, usize)> {
    let range = crate::text_edit::TextEditState::load(ctx, id)?
        .cursor
        .char_range()?;
    Some(view.selection_to_real(range.secondary.index.0, range.primary.index.0))
}

/// Select characters of the real text from `anchor` to `head` in the editor with this id.
pub(crate) fn set_editor_selection(
    ctx: &Context,
    id: egui::Id,
    view: &FoldView,
    anchor: usize,
    head: usize,
) {
    let mut state = crate::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(
        CCursor::new(view.to_display(anchor)),
        CCursor::new(view.to_display(head)),
    )));
    state.store(ctx, id);
}

/// Brings the document's folds up to date with its text, and the editor's selection with
/// the display text that results.
pub(crate) fn refresh_folds(ctx: &Context, id: egui::Id, tab: &mut Document) {
    if let Some(shift) = tab.view.refresh(&tab.text) {
        carry_selection(ctx, id, tab, &shift);
    }
}

/// Carries the editor's selection over to the display text after `shift`.
fn carry_selection(ctx: &Context, id: egui::Id, tab: &Document, shift: &crate::foldview::Shift) {
    let Some(mut state) = crate::text_edit::TextEditState::load(ctx, id) else {
        return;
    };
    if let Some(range) = state.cursor.char_range() {
        let (anchor, head) =
            tab.view
                .shifted_selection(shift, range.secondary.index.0, range.primary.index.0);
        state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(anchor),
            CCursor::new(head),
        )));
        state.store(ctx, id);
    }
}

/// Opens the folds that hide any of these offsets of the real text.
pub(crate) fn reveal_offsets(ctx: &Context, id: egui::Id, tab: &mut Document, offsets: &[usize]) {
    let mut opened = false;
    for &offset in offsets {
        opened |= tab.view.unfold_at(offset);
    }
    if opened {
        refresh_folds(ctx, id, tab);
    }
}

/// The syntax set of a file: its own grammar when a feature ships one, else the bundled ones.
pub(crate) fn file_syntax_set<'a>(defaults: &'a SyntaxSet, path: &Path) -> &'a SyntaxSet {
    crate::grammars::set_for(defaults, path)
}

/// The syntax for a file: by its name, its extension, or a close relative of it.
pub(crate) fn syntax_for<'set>(
    syntax: &'set SyntaxSet,
    path: &Path,
) -> &'set syntect::parsing::SyntaxReference {
    syntax
        .find_syntax_by_token(&name(path))
        .or_else(|| {
            let ext = path.extension()?.to_str()?;
            syntax.find_syntax_by_extension(ext).or_else(|| {
                syntax.find_syntax_by_extension(match ext {
                    "ts" | "tsx" | "jsx" | "mts" | "cts" | "mjs" | "cjs" => "js",
                    "vue" | "svelte" => "html",
                    _ => ext,
                })
            })
        })
        .unwrap_or_else(|| syntax.find_syntax_plain_text())
}

enum TabClick {
    Open,
    Close,
    CloseAll,
}

/// What stands before a tab's name.
enum TabGlyph {
    /// The icon of a file type, as in the project tree.
    File(crate::file_kind::FileKind),
    /// The gear of the settings.
    Gear,
    /// Nothing: the name starts at the tab's edge.
    None,
}

impl TabGlyph {
    /// Where the name starts, from the tab's left edge.
    fn inset(&self) -> f32 {
        match self {
            Self::File(_) => 44.0,
            Self::Gear => 34.0,
            Self::None => 14.0,
        }
    }
}

/// How one closable tab looks.
struct TabLook<'a> {
    label: &'a str,
    glyph: TabGlyph,
    tooltip: String,
    active: bool,
    /// Unsaved changes: an amber dot takes the place of the close button until the pointer
    /// comes over it.
    dirty: bool,
}

/// The two hit areas of a closable tab.
struct TabHit {
    open: egui::Response,
    dismiss: egui::Response,
    rect: egui::Rect,
}

impl TabHit {
    /// A click on the close button, or a middle click anywhere on the tab, closes it.
    fn closes(&self) -> bool {
        self.dismiss.clicked() || self.open.middle_clicked() || self.dismiss.middle_clicked()
    }
}

/// A closable tab, the one shape that file tabs and tool tabs (Settings, Runs…) share: the
/// name and the close button are one element, so the hover fill, the active underline and the
/// middle click act on all of it.
fn closable_tab(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    id: egui::Id,
    look: &TabLook<'_>,
) -> TabHit {
    let TabLook {
        label,
        glyph,
        active,
        ..
    } = look;
    let text_width = ui
        .painter()
        .layout_no_wrap((*label).to_owned(), FontId::proportional(13.0), pal().ink)
        .size()
        .x;
    let inset = glyph.inset();
    let width = (text_width + inset + 53.0).clamp(127.0, 245.0);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(width, chrome::TAB_HEIGHT), egui::Sense::hover());
    // A square as tall as the tab, flush with its right edge.
    let close_rect = egui::Rect::from_min_max(
        egui::pos2(rect.right() - chrome::TAB_HEIGHT, rect.top()),
        rect.max,
    );
    let open_rect =
        egui::Rect::from_min_max(rect.min, egui::pos2(close_rect.left(), rect.bottom()));
    let open = ui
        .interact(open_rect, id.with("select"), egui::Sense::click_and_drag())
        .on_hover_text(&look.tooltip);
    let dismiss = ui
        .interact(close_rect, id.with("close"), egui::Sense::click())
        .on_hover_text(t!("editor.tab.close"));
    if *active || open.hovered() || dismiss.hovered() {
        ui.painter().rect_filled(rect, 0.0, pal().card);
    }
    open.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, *active, label));
    dismiss.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, t!("editor.tab.close"))
    });
    if dismiss.hovered() {
        ui.painter().rect_filled(
            close_rect,
            0.0,
            chrome::close_fill(dismiss.is_pointer_button_down_on()),
        );
    }
    let ink = if *active { pal().ink } else { pal().muted };
    match glyph {
        TabGlyph::File(kind) => crate::file_kind::paint(
            ui,
            egui::pos2(open_rect.left() + 22.0, open_rect.center().y),
            *kind,
            if *active { 1.0 } else { 0.8 },
        ),
        TabGlyph::Gear => chrome::paint_gear(
            ui,
            egui::pos2(open_rect.left() + 21.0, open_rect.center().y),
            0.9,
            if *active { pal().accent } else { pal().muted },
        ),
        TabGlyph::None => {}
    }
    paint_clipped(ui, open_rect, inset, label, FontId::proportional(13.0), ink);
    if look.dirty && !dismiss.hovered() {
        ui.painter()
            .circle_filled(close_rect.center(), 3.0, pal().amber);
    } else {
        let glyph = if dismiss.hovered() {
            Color32::WHITE
        } else {
            pal().muted
        };
        paint_icon(ui, atlas, 11, close_rect.center(), 11.0, glyph);
    }
    ui.painter().vline(
        rect.right(),
        rect.y_range(),
        Stroke::new(1.0_f32, pal().soft_line),
    );
    if *active {
        chrome::underline(ui, rect, 9.0);
    }
    TabHit {
        open,
        dismiss,
        rect,
    }
}

/// One file tab: badge, name, the unsaved dot or the close button.
fn file_tab(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    tab: &Document,
    index: usize,
    active: bool,
) -> TabOut {
    let label = name(&tab.relative);
    let hit = closable_tab(
        ui,
        atlas,
        ui.scope_id().with(("file-tab", index)),
        &TabLook {
            label: &label,
            glyph: TabGlyph::File(crate::file_kind::FileKind::of(&tab.relative)),
            tooltip: tab.relative.display().to_string(),
            active,
            dirty: tab.dirty(),
        },
    );
    let mut action = None;
    hit.open.context_menu(|ui| {
        if ui.button(t!("editor.tab.close")).clicked() {
            action = Some(TabClick::Close);
            ui.close();
        }
        if ui.button(t!("editor.tab.close_all")).clicked() {
            action = Some(TabClick::CloseAll);
            ui.close();
        }
    });
    let click = if hit.closes() {
        Some(TabClick::Close)
    } else if hit.open.clicked() {
        Some(TabClick::Open)
    } else {
        action
    };
    TabOut::new(click, &hit)
}

/// What one tab did in a frame.
struct TabOut {
    click: Option<TabClick>,
    rect: egui::Rect,
    /// The tab is being dragged.
    dragging: bool,
    /// The drag ended on this frame.
    dropped: bool,
}

impl TabOut {
    fn new(click: Option<TabClick>, hit: &TabHit) -> Self {
        Self {
            click,
            rect: hit.rect,
            dragging: hit.open.dragged(),
            dropped: hit.open.drag_stopped(),
        }
    }
}

/// One tool tab (Settings, Runs…), drawn like a file tab.
fn tool_tab(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    tool: tools::Tool,
    title: &str,
    active: bool,
) -> TabOut {
    let hit = closable_tab(
        ui,
        atlas,
        ui.scope_id().with(("tool-tab", tool.id())),
        &TabLook {
            label: title,
            glyph: if tool == tools::Tool::Settings {
                TabGlyph::Gear
            } else {
                TabGlyph::None
            },
            tooltip: title.to_string(),
            active,
            dirty: false,
        },
    );
    let click = if hit.closes() {
        Some(TabClick::Close)
    } else if hit.open.clicked() {
        Some(TabClick::Open)
    } else {
        None
    };
    TabOut::new(click, &hit)
}

enum ToolbarAction {
    CallHierarchy,
    Attach,
    Explain,
    Compare,
    Blame,
    FileHistory,
}

/// A flat, muted text button of the editor toolbar.
fn toolbar_text(ui: &mut Ui, label: &str, hint: &str) -> bool {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).strong().color(pal().muted))
            .fill(Color32::TRANSPARENT)
            .stroke(egui::Stroke::new(1.0, pal().line))
            .corner_radius(6),
    )
    .on_hover_text(hint)
    .clicked()
}

/// The stripe color of a commit: the same commit always has the same hue.
fn blame_color(commit: &crate::blame::Commit) -> Color32 {
    if commit.uncommitted() {
        return pal().amber;
    }
    let hash = commit.hash.bytes().fold(2_166_136_261_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(16_777_619)
    });
    #[expect(
        clippy::cast_precision_loss,
        reason = "a hue out of 360 values is exact in f32"
    )]
    let hue = (hash % 360) as f32 / 360.0;
    egui::ecolor::Hsva::new(hue, 0.5, 0.85, 1.0).into()
}

/// The card of a commit, shown while the pointer rests on its lines.
fn blame_card(ui: &mut Ui, commit: &crate::blame::Commit) {
    if commit.uncommitted() {
        ui.label(RichText::new(t!("blame.uncommitted.card")).color(pal().muted));
        return;
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(commit.initials())
                .strong()
                .color(pal().accent),
        );
        ui.label(RichText::new(&commit.author).strong());
        ui.label(RichText::new(crate::commit::date(commit.time)).color(pal().muted));
        ui.label(
            RichText::new(commit.short())
                .monospace()
                .color(pal().accent),
        );
    });
    ui.label(RichText::new(&commit.summary).strong());
    ui.label(
        RichText::new(t!("blame.card.hint"))
            .small()
            .color(pal().muted),
    );
}

/// The toolbar's Blame toggle: a button that is highlighted while the annotations are on.
fn blame_toggle(ui: &mut Ui, on: bool) -> bool {
    let (ink, fill) = if on {
        (pal().accent, pal().accent.gamma_multiply(0.18))
    } else {
        (pal().muted, Color32::TRANSPARENT)
    };
    ui.add(
        egui::Button::new(
            RichText::new(t!("editor.toolbar.blame"))
                .size(12.5)
                .strong()
                .color(ink),
        )
        .fill(fill)
        .stroke(egui::Stroke::new(
            1.0,
            if on { pal().accent } else { pal().line },
        ))
        .corner_radius(6),
    )
    .on_hover_text(t!("editor.toolbar.blame.tooltip"))
    .clicked()
}

/// The toolbar actions that only some files have.
struct Offered {
    /// The file differs from the last commit.
    compare: bool,
    /// The file's server can answer a trace.
    trace: bool,
    /// The file is in a Git repository: the blame toggle, and whether it is on.
    blame: Option<bool>,
    /// The file is in a repository, so its commits can be listed.
    history: bool,
}

/// The editor toolbar, laid out right to left, ending with the file's breadcrumbs.
fn toolbar_buttons(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    offered: &Offered,
    crumbs: &str,
) -> Option<ToolbarAction> {
    let mut action = None;
    if toolbar_text(
        ui,
        &t!("editor.toolbar.to_agent"),
        &t!("editor.toolbar.to_agent.tooltip"),
    ) {
        action = Some(ToolbarAction::Attach);
    }
    if toolbar_text(
        ui,
        &t!("editor.toolbar.explain"),
        &t!("editor.toolbar.explain.tooltip"),
    ) {
        action = Some(ToolbarAction::Explain);
    }
    if offered.trace
        && toolbar_text(
            ui,
            &t!("editor.toolbar.calls"),
            &t!("editor.toolbar.calls.tooltip"),
        )
    {
        action = Some(ToolbarAction::CallHierarchy);
    }
    if offered.compare
        && chrome::icon_button(ui, atlas, 2, &t!("editor.toolbar.compare"), false).clicked()
    {
        action = Some(ToolbarAction::Compare);
    }
    if let Some(on) = offered.blame
        && blame_toggle(ui, on)
    {
        action = Some(ToolbarAction::Blame);
    }
    if offered.history
        && toolbar_text(
            ui,
            &t!("editor.toolbar.file_history"),
            &t!("editor.toolbar.file_history.tooltip"),
        )
    {
        action = Some(ToolbarAction::FileHistory);
    }
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 39.0), egui::Sense::hover());
    paint_clipped(
        ui,
        rect,
        0.0,
        crumbs,
        FontId::proportional(12.0),
        pal().muted,
    );
    response.on_hover_text(crumbs);
    action
}

#[cfg(test)]
mod completion_tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use serde_json::json;
    use std::{fs, io};

    #[test]
    fn formatting_cursor_stays_with_its_tab_on_a_switch() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        let root = dunce::canonicalize(project.path())?;
        let first = Path::new("first.txt");
        let second = Path::new("second.txt");
        fs::write(root.join(first), "first document")?;
        fs::write(root.join(second), "second document")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        app.open_tab(first);
        app.open_tab(second);
        app.select(0);
        app.tabs[0].cursor = 8;
        app.tabs[1].cursor = 2;

        app.apply_formatted_text(0, "first document\n".into());
        app.select(1);
        assert!(!app.take_jump(&ctx, editor_id(Some(&root), second), 1));
        assert_eq!(app.tabs[1].cursor, 2);

        app.select(0);
        let id = editor_id(Some(&root), first);
        assert!(app.take_jump(&ctx, id, 0));
        assert_eq!(app.tabs[0].cursor, 8);
        let state = crate::text_edit::TextEditState::load(&ctx, id).expect("editor cursor");
        assert_eq!(
            state.cursor.char_range(),
            Some(egui::text::CCursorRange::one(egui::text::CCursor::new(8)))
        );
        assert!(!app.take_jump(&ctx, id, 0));
        Ok(())
    }

    #[test]
    fn keyboard_can_choose_a_completion_beyond_the_visible_rows() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        fs::write(project.path().join("main.rs"), "sy")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(project.path(), &ctx);
        app.open_tab(Path::new("main.rs"));
        app.tabs[0].cursor = 2;
        app.completion.items = (0..12)
            .map(|index| {
                crate::completion::Item::Server(
                    json!({"label": format!("symbol{index}"), "kind": 3}),
                )
            })
            .collect();
        let editor = editor_id(
            app.workspace.as_ref().map(Workspace::root),
            Path::new("main.rs"),
        );

        for key in [Key::ArrowUp, Key::Enter] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 580.0),
                )),
                events: vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            };
            let _ = ctx.run_ui_quiet(input, |ui| {
                let ctx = &ui.ctx().clone();
                ctx.memory_mut(|memory| memory.request_focus(editor));
                app.shortcuts(ctx);
                app.language_popup(ctx, egui::pos2(200.0, 200.0));
            });
            if key == Key::ArrowUp {
                assert_eq!(app.completion.index, 11);
            }
        }

        assert_eq!(app.tabs[0].text, "symbol11");
        assert!(
            app.completion.items.is_empty(),
            "{:?}",
            app.completion.items
        );
        Ok(())
    }

    #[test]
    fn http_files_suggest_methods_headers_and_variables_without_a_server() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        let path = Path::new("api.http");
        let text = "@host = http://a.test\n\n### x\nqu";
        fs::write(project.path().join(path), text)?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(project.path(), &ctx);
        app.open_tab(path);
        app.tabs[0].cursor = text.chars().count();
        app.request_syntax_completion();
        let labels: Vec<_> = app
            .completion
            .items
            .iter()
            .map(|item| item.presentation().0)
            .collect();
        assert_eq!(labels, ["QUERY"]);
        app.insert_completion(0);
        assert_eq!(
            app.tabs[0].text,
            format!("{}QUERY ", &text[..text.len() - 2])
        );

        // A variable after `{{`, closing the braces.
        app.tabs[0].text.push_str("{{ho");
        app.tabs[0].cursor = app.tabs[0].text.chars().count();
        app.request_syntax_completion();
        assert_eq!(app.completion.items[0].presentation().0, "host");
        app.insert_completion(0);
        assert!(
            app.tabs[0].text.ends_with("QUERY {{host}}"),
            "{}",
            app.tabs[0].text
        );
        Ok(())
    }

    #[test]
    fn the_environment_selector_changes_what_a_request_resolves_to() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        let path = Path::new("api.http");
        let text = "GET {{host}}/x?u={{user}}&m={{missing}}\n";
        fs::write(project.path().join(path), text)?;
        fs::write(
            project.path().join("http-client.env.json"),
            r#"{"dev": {"host": "http://dev.test"}, "prod": {"host": "http://prod.test", "user": "p"}}"#,
        )?;
        fs::write(
            project.path().join("http-client.private.env.json"),
            r#"{"dev": {"user": "me"}}"#,
        )?;
        fs::write(project.path().join(".env"), "missing=from-dotenv\n")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(project.path(), &ctx);
        app.open_tab(path);
        let resolve = |app: &App| app.http_request(&app.tabs[0], 0, app.http.choice(path).name());
        // No environment: `host` has no value.
        assert!(resolve(&app).is_err());
        assert_eq!(crate::http::problems(&app, &app.tabs[0]).problems.len(), 2);
        app.http
            .choices
            .insert(path.into(), crate::http::Choice::Named("dev".into()));
        let (_, dev) = resolve(&app).map_err(io::Error::other)?;
        assert_eq!(dev.url, "http://dev.test/x?u=me&m=from-dotenv");
        assert_eq!(crate::http::problems(&app, &app.tabs[0]).problems.len(), 0);
        app.http
            .choices
            .insert(path.into(), crate::http::Choice::Named("prod".into()));
        let (_, prod) = resolve(&app).map_err(io::Error::other)?;
        assert_eq!(prod.url, "http://prod.test/x?u=p&m=from-dotenv");
        Ok(())
    }

    #[test]
    fn a_secret_lives_in_the_credential_store_and_resolves_by_name() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        fs::write(
            project.path().join("api.http"),
            "GET http://a.test/?k={{apikey}}\n",
        )?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(project.path(), &ctx);
        app.open_tab(Path::new("api.http"));
        // Machines without a credential store (CI) cannot run this part.
        if app
            .save_http_secret(Some("dev"), "apikey", "key-12345")
            .is_err()
        {
            return Ok(());
        }
        let resolve = |app: &App, environment| app.http_request(&app.tabs[0], 0, environment);
        let (_, request) = resolve(&app, Some("dev")).map_err(io::Error::other)?;
        assert_eq!(request.url, "http://a.test/?k=key-12345");
        assert_eq!(request.masked, ["key-12345"]);
        // Another environment has no such secret, and nothing was written to a file.
        assert!(resolve(&app, None).is_err());
        let index = fs::read_to_string(project.path().join(".neruvik/http/secrets.json"))?;
        assert!(
            index.contains("apikey") && !index.contains("key-12345"),
            "{index}"
        );
        assert!(app.save_http_secret(Some("dev"), "short", "abc").is_err());
        app.forget_http_secret(Some("dev"), "apikey")
            .map_err(io::Error::other)?;
        assert!(resolve(&app, Some("dev")).is_err());
        Ok(())
    }

    /// Serves one canned reply per connection and returns the requests it saw.
    fn serve_replies(replies: Vec<String>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in replies {
                let (mut stream, _) = listener.accept().expect("a connection");
                let mut buffer = [0_u8; 8192];
                let read = stream.read(&mut buffer).expect("a request");
                seen.push(String::from_utf8_lossy(&buffer[..read]).into_owned());
                stream.write_all(reply.as_bytes()).expect("a reply");
            }
            seen
        });
        (port, handle)
    }

    /// The demo project of the HTTP client: `.env` files, both JSON files, a login whose
    /// token two later requests reuse, all sent by the application to a local server.
    #[test]
    fn a_login_token_and_private_values_flow_through_the_application() -> io::Result<()> {
        let json = |body: &str| {
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        };
        let (port, server) = serve_replies(vec![
            json(r#"{"access_token": "tok-9f8e7d"}"#),
            json("{}"),
            json("{}"),
        ]);
        let project = tempfile::tempdir()?;
        let root = project.path();
        let text = "### Login\n# @capture token = body.$.access_token\nPOST http://127.0.0.1:{{port}}/login\nContent-Type: application/json\n\n{\"user\": \"{{user}}\", \"password\": \"{{password}}\"}\n\n### Me\nGET http://127.0.0.1:{{port}}/me\nAuthorization: Bearer {{token}}\n\n### Items\nGET http://127.0.0.1:{{port}}/items?tenant={{WHO}}\nAuthorization: Bearer {{token}}\n";
        fs::write(root.join("api.http"), text)?;
        fs::write(
            root.join("http-client.env.json"),
            format!(
                r#"{{"dev": {{"port": {port}, "user": "ann", "password": "public-placeholder"}}}}"#
            ),
        )?;
        fs::write(
            root.join("http-client.private.env.json"),
            r#"{"dev": {"password": "hunter2-real"}}"#,
        )?;
        fs::write(root.join(".env"), "WHO=base\n")?;
        fs::write(root.join(".env.local"), "WHO=local\n")?;
        fs::write(root.join(".env.dev"), "WHO=dev\n")?;
        fs::write(root.join(".env.dev.local"), "WHO=\"dev-local\"\n")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        app.open_tab(Path::new("api.http"));
        app.http
            .choices
            .insert("api.http".into(), crate::http::Choice::Named("dev".into()));
        for line in [0, 8, 12] {
            app.execute_http_at(line, &ctx);
            for _ in 0..500 {
                app.poll_http(&ctx);
                if app.http.job.is_none() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(app.http.job.is_none(), "{}", app.http.result);
            assert!(app.http.result.contains("HTTP 200"), "{}", app.http.result);
        }
        assert_eq!(app.http.captured["token"].text, "tok-9f8e7d");
        let seen = server.join().expect("the server finished");
        assert!(
            seen[0].contains("hunter2-real"),
            "private beats public: {}",
            seen[0]
        );
        assert!(seen[1].contains("Bearer tok-9f8e7d"), "{}", seen[1]);
        assert!(seen[2].contains("tenant=dev-local"), "{}", seen[2]);
        // No history entry holds the private password or the token.
        let history = root.join(".neruvik/http/history");
        // Each exchange is a folder: its HAR file, its request and its response file.
        let mut exchanges = 0;
        for entry in fs::read_dir(history)? {
            exchanges += 1;
            for file in fs::read_dir(entry?.path())? {
                let text = fs::read_to_string(file?.path())?;
                assert!(
                    !text.contains("hunter2-real") && !text.contains("tok-9f8e7d"),
                    "{text}"
                );
            }
        }
        assert_eq!(exchanges, 3);
        Ok(())
    }

    #[test]
    fn server_completions_are_appended_to_the_local_declaration() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        let path = Path::new("index.tsx");
        fs::write(project.path().join(path), "  fu")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(project.path(), &ctx);
        app.open_tab(path);
        app.tabs[0].cursor = 4;
        app.request_syntax_completion();

        let server = "typescript-language-server";
        app.requests.push(crate::Request {
            id: 1,
            server: server.into(),
            operation: Operation::Complete,
            path: path.to_path_buf(),
            changes: app.tabs[0].changes,
            cursor: app.tabs[0].cursor,
            sent: Instant::now(),
        });
        app.reply(
            server,
            1,
            &json!({"result": {"items": [{"label": "fullName"}]}}),
        );
        let labels: Vec<_> = app
            .completion
            .items
            .iter()
            .map(|item| item.presentation().0)
            .collect();
        assert_eq!(labels, ["function", "fullName"]);
        app.insert_completion(0);
        assert_eq!(app.tabs[0].text, "  function name() {}");
        assert_eq!(app.tabs[0].pending_destination(), Some(&(11..15)));
        Ok(())
    }
}

#[cfg(test)]
mod tab_tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use egui::{Event, Modifiers, PointerButton, Pos2};

    /// One frame with a closable tab: its rect, whether it asks to close and whether a click
    /// opened it.
    fn frame(ctx: &Context, events: Vec<Event>) -> (egui::Rect, bool, bool) {
        let look = TabLook {
            label: "Settings",
            glyph: TabGlyph::Gear,
            tooltip: String::new(),
            active: false,
            dirty: false,
        };
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(800.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        let mut seen = (egui::Rect::NOTHING, false, false);
        ctx.run_ui_quiet(input, |ui| {
            let id = ui.scope_id().with("tab");
            let hit = closable_tab(ui, None, id, &look);
            seen = (
                hit.open.rect.union(hit.dismiss.rect),
                hit.closes(),
                hit.open.clicked(),
            );
        });
        seen
    }

    /// Presses and releases `button` at a place on the tab, and reports what the release did:
    /// whether the tab asks to close, and whether it was opened by a click.
    fn gesture(button: PointerButton, at: impl Fn(egui::Rect) -> Pos2) -> (bool, bool) {
        let ctx = Context::default();
        let (rect, ..) = frame(&ctx, vec![]);
        let at = at(rect);
        frame(&ctx, vec![Event::PointerMoved(at)]);
        let mut last = (rect, false, false);
        for pressed in [true, false] {
            last = frame(
                &ctx,
                vec![Event::PointerButton {
                    pos: at,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        (last.1, last.2)
    }

    #[test]
    fn a_middle_click_on_the_name_or_the_close_button_closes_the_tab() {
        let name = |rect: egui::Rect| rect.left_center() + egui::vec2(40.0, 0.0);
        let cross = |rect: egui::Rect| rect.right_center() - egui::vec2(10.0, 0.0);
        assert_eq!(gesture(PointerButton::Middle, name), (true, false));
        assert_eq!(gesture(PointerButton::Middle, cross), (true, false));
    }

    #[test]
    fn a_click_closes_the_tab_only_on_the_close_button() {
        let name = |rect: egui::Rect| rect.left_center() + egui::vec2(40.0, 0.0);
        let cross = |rect: egui::Rect| rect.right_center() - egui::vec2(10.0, 0.0);
        assert_eq!(gesture(PointerButton::Primary, name), (false, true));
        assert_eq!(gesture(PointerButton::Primary, cross), (true, false));
    }
}

#[cfg(test)]
mod caret_tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use egui::{Event, Modifiers, PointerButton, Pos2};
    use std::{fs, io};

    #[test]
    fn diagnostic_marks_use_utf16_columns_and_skip_missing_lines() {
        let lines = diagnostic_lines("first\n😀b\n");
        let value = serde_json::json!({
            "range": {
                "start": {"line": 1, "character": 2},
                "end": {"line": 1, "character": 3},
            },
        });
        let diagnostic = crate::diagnostics::Diagnostic::new(&value, "test");
        let mark = DiagnosticMark::from_diagnostic(diagnostic, &lines)
            .expect("diagnostic for the character after the emoji");
        assert_eq!(mark.range, 7..8);

        let missing = serde_json::json!({
            "range": {
                "start": {"line": 3, "character": 0},
                "end": {"line": 3, "character": 0},
            },
        });
        let diagnostic = crate::diagnostics::Diagnostic::new(&missing, "test");
        assert!(DiagnosticMark::from_diagnostic(diagnostic, &lines).is_none());
    }

    /// The app with one file open in the focused editor, driven frame by frame.
    struct Harness {
        ctx: Context,
        app: App,
        editor: egui::Id,
        time: f64,
        /// Seconds between frames.
        step: f64,
        /// Texts the app put on the clipboard, oldest first.
        copied: Vec<String>,
        project: tempfile::TempDir,
    }

    impl Harness {
        fn new(text: &str, os: egui::os::OperatingSystem) -> io::Result<Self> {
            Self::with_file(text, os, Path::new("main.rs"))
        }

        fn with_file(text: &str, os: egui::os::OperatingSystem, path: &Path) -> io::Result<Self> {
            let project = tempfile::tempdir()?;
            fs::write(project.path().join(path), text)?;
            let ctx = Context::default();
            ctx.set_os(os);
            let mut app = App::new(&ctx, None);
            app.recent_path = None;
            app.open_project(project.path(), &ctx);
            app.open_tab(path);
            let editor = editor_id(app.workspace.as_ref().map(Workspace::root), path);
            let mut harness = Self {
                ctx,
                app,
                editor,
                time: 0.0,
                step: 1.0,
                copied: Vec::new(),
                project,
            };
            harness.app.tabs[0].jump_to(0);
            harness.frame(vec![], Modifiers::NONE);
            harness.frame(vec![], Modifiers::NONE);
            // Frames slower than the editor's rest, as under a loaded test run, already
            // asked for folding ranges; tests start from a text nobody asked about.
            for tab in &mut harness.app.tabs {
                tab.view.forget_reports();
            }
            Ok(harness)
        }

        fn frame(&mut self, events: Vec<Event>, modifiers: Modifiers) {
            self.frame_focused(events, modifiers, true);
        }

        /// A frame in which the editor is only focused when `focus` is set.
        fn frame_focused(&mut self, events: Vec<Event>, modifiers: Modifiers, focus: bool) {
            self.time += self.step;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                time: Some(self.time),
                events: std::iter::once(egui::Event::ModifiersChanged(modifiers))
                    .chain(events)
                    .collect(),
                ..Default::default()
            };
            let (app, editor) = (&mut self.app, self.editor);
            let output = self.ctx.run_ui_quiet(input, |ui| {
                let ctx = &ui.ctx().clone();
                if focus && !ctx.memory(|memory| memory.has_focus(editor)) {
                    ctx.memory_mut(|memory| memory.request_focus(editor));
                }
                app.shortcuts(ctx);
                app.workbench(ui);
                app.editing_dialogs(ctx);
            });
            for command in output.platform_output.commands {
                if let egui::OutputCommand::CopyText(text) = command {
                    self.copied.push(text);
                }
            }
        }

        fn text(&self) -> &str {
            &self.app.tabs[0].text
        }

        /// Where the first line's text starts on screen, and the height of a line.
        fn origin(&self) -> (Pos2, f32) {
            let rect = self
                .ctx
                .read_response(self.editor)
                .expect("editor laid out")
                .rect;
            let row = self.app.preferences.row_height();
            (rect.left_top() + egui::vec2(4.0, row * 0.5), row)
        }

        fn char_width(&self) -> f32 {
            let font = FontId::monospace(self.app.preferences.font_size);
            self.ctx.fonts_mut(|fonts| fonts.glyph_width(&font, ' '))
        }

        fn click(&mut self, at: Pos2, modifiers: Modifiers) {
            self.frame(vec![Event::PointerMoved(at)], modifiers);
            for pressed in [true, false] {
                let event = button(PointerButton::Primary, at, pressed, modifiers);
                self.frame(vec![event], modifiers);
            }
        }

        fn drag(&mut self, kind: PointerButton, from: Pos2, to: Pos2, modifiers: Modifiers) {
            self.frame(vec![Event::PointerMoved(from)], modifiers);
            self.frame(vec![button(kind, from, true, modifiers)], modifiers);
            for step in 1..=4 {
                let pos = from + (to - from) * (step as f32 / 4.0);
                self.frame(vec![Event::PointerMoved(pos)], modifiers);
            }
            self.frame(vec![button(kind, to, false, modifiers)], modifiers);
        }
    }

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn button(button: PointerButton, pos: Pos2, pressed: bool, modifiers: Modifiers) -> Event {
        Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        }
    }

    fn type_text(harness: &mut Harness, text: &str) {
        harness.frame(vec![Event::Text(text.into())], Modifiers::NONE);
    }

    #[test]
    fn typing_a_rust_prefix_offers_a_declaration_without_a_server() -> io::Result<()> {
        let source = "fn main() {\n    // Łódź 🦀\n    \n}\n";
        let mut harness = Harness::new(source, egui::os::OperatingSystem::Nix)?;
        harness.app.failed_servers.insert("rust-analyzer".into());
        let cursor = offset_of(source, "\n}\n");
        jump(&mut harness, cursor, cursor);
        type_text(&mut harness, "le");
        harness.app.completion.last_edit = Instant::now()
            .checked_sub(Duration::from_millis(300))
            .expect("the editor's idle period");
        harness.app.poll(&harness.ctx);

        let [item] = harness.app.completion.items.as_slice() else {
            panic!("expected one declaration for the `le` prefix");
        };
        assert_eq!(item.presentation().0, "let");
        harness.frame(vec![key(Key::Tab, Modifiers::NONE)], Modifiers::NONE);
        assert_eq!(
            harness.text(),
            "fn main() {\n    // Łódź 🦀\n    let name = 0;\n}\n"
        );
        assert_eq!(
            harness.app.selected_text(&harness.ctx).as_deref(),
            Some("name")
        );
        type_text(&mut harness, "count");
        assert_eq!(
            harness.text(),
            "fn main() {\n    // Łódź 🦀\n    let count = 0;\n}\n"
        );
        Ok(())
    }

    #[test]
    fn a_declaration_is_not_offered_inside_a_block_comment() -> io::Result<()> {
        let source = "/* note\n    \n*/\n";
        let mut harness = Harness::new(source, egui::os::OperatingSystem::Nix)?;
        let cursor = offset_of(source, "\n*/");
        jump(&mut harness, cursor, cursor);
        type_text(&mut harness, "f");
        harness.app.request_syntax_completion();
        assert!(harness.app.completion.items.is_empty());
        Ok(())
    }

    #[test]
    fn configuration_files_open_with_language_and_highlighting() -> io::Result<()> {
        for (file, language, text) in [
            ("Cargo.toml", "TOML", "name = \"example\" # comment"),
            ("config.yaml", "YAML", "name: example"),
            ("config.yml", "YAML", "name: example"),
            ("config.json", "JSON", r#"{"name": "example"}"#),
        ] {
            let harness =
                Harness::with_file(text, egui::os::OperatingSystem::Nix, Path::new(file))?;
            let tab = &harness.app.tabs[0];
            assert_eq!(crate::ui::statusbar::language_name(&tab.relative), language);
            let set = file_syntax_set(&harness.app.syntax, &tab.relative);
            assert_eq!(syntax_for(set, &tab.relative).name, language);
            let runs = &tab.highlight.as_ref().expect("highlighted tab").rows[0];
            assert!(
                runs.windows(2).any(|pair| pair[0].color != pair[1].color),
                "{file}"
            );
        }
        Ok(())
    }

    #[test]
    fn first_navigation_shortcut_routes_typing_to_its_field() -> io::Result<()> {
        for (os, command) in [
            (
                egui::os::OperatingSystem::Mac,
                Modifiers::MAC_CMD | Modifiers::COMMAND,
            ),
            (
                egui::os::OperatingSystem::Nix,
                Modifiers::CTRL | Modifiers::COMMAND,
            ),
        ] {
            for (shortcut, text) in [(Key::F, "needle"), (Key::L, "2"), (Key::G, "2")] {
                if shortcut == Key::G && os == egui::os::OperatingSystem::Mac {
                    continue;
                }
                let mut harness = Harness::with_file("first\nneedle", os, Path::new("test.txt"))?;
                harness.frame(vec![key(shortcut, command)], command);
                // Cover both immediate input and typing after the dialog has settled.
                if os == egui::os::OperatingSystem::Mac {
                    for _ in 0..5 {
                        harness.frame_focused(vec![], Modifiers::NONE, false);
                    }
                }
                harness.frame_focused(vec![Event::Text(text.into())], Modifiers::NONE, false);
                assert!(!harness.app.tabs[0].dirty(), "{os:?} {shortcut:?}");
                harness.frame_focused(
                    vec![key(Key::Enter, Modifiers::NONE)],
                    Modifiers::NONE,
                    false,
                );
                harness.frame_focused(vec![], Modifiers::NONE, false);
                assert!(!harness.app.goto.open);
                assert_eq!(harness.app.tabs[0].cursor, 6, "{os:?} {shortcut:?}");
                assert_eq!(harness.text(), "first\nneedle");
            }
        }
        Ok(())
    }

    #[test]
    fn closing_files_keeps_tools_and_checks_for_new_edits_before_discard() -> io::Result<()> {
        let mut harness = Harness::new("original", egui::os::OperatingSystem::Nix)?;
        let app = &mut harness.app;
        let other = Path::new("other.txt");
        fs::write(harness.project.path().join(other), "saved")?;
        app.open_tab(other);
        app.tabs[0].text.push('!');
        app.close_tab(0);
        assert!(matches!(app.closing, crate::Closing::Files { .. }));
        assert_eq!(app.active, Some(0));
        assert_eq!(app.tabs.len(), 2);

        // Cancel the prompt, then ask to close both tabs.
        app.closing = crate::Closing::No;
        app.show_tool(tools::Tool::Settings);
        app.close_files(0..app.tabs.len());
        assert_eq!(app.tabs.len(), 2);
        app.tabs[1].text.push('?');
        app.tabs[1].changes += 1;
        app.confirm_file_close();
        assert_eq!(app.tabs.len(), 2);
        assert!(app.closing == crate::Closing::No);

        app.close_tab(0);
        app.confirm_file_close();
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].relative, other);
        assert_eq!(app.tabs[0].text, "saved?");
        app.close_files(0..app.tabs.len());
        app.confirm_file_close();
        assert!(app.tabs.is_empty());
        assert!(app.active.is_none());
        assert!(app.tools.contains(&tools::Tool::Settings));
        assert_eq!(
            fs::read_to_string(harness.project.path().join(other))?,
            "saved"
        );
        Ok(())
    }

    #[test]
    fn closing_clean_files_skips_confirmation() -> io::Result<()> {
        let mut harness = Harness::new("original", egui::os::OperatingSystem::Nix)?;
        let other = Path::new("other.txt");
        fs::write(harness.project.path().join(other), "saved")?;
        let app = &mut harness.app;
        app.open_tab(other);
        app.close_tab(0);
        assert_eq!(app.active, Some(0));
        assert_eq!(app.tabs[0].relative, other);
        app.open_tab(Path::new("main.rs"));
        app.close_files(0..app.tabs.len());
        assert!(app.tabs.is_empty());
        assert!(app.closing == crate::Closing::No);
        Ok(())
    }

    #[test]
    fn toolbar_shows_trace_only_where_it_can_work() {
        let shown = |trace| {
            let offered = Offered {
                compare: false,
                trace,
                blame: None,
                history: false,
            };
            let ctx = Context::default();
            let output = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let _ = toolbar_buttons(ui, None, &offered, "example.rs");
                    });
                });
            });
            let label = t!("editor.toolbar.calls");
            output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label)
            })
        };
        assert!(shown(true));
        assert!(!shown(false));
    }

    #[test]
    fn file_toolbar_keeps_breadcrumbs_without_code_or_usages() {
        let offered = Offered {
            compare: false,
            trace: true,
            blame: None,
            history: false,
        };
        let ctx = Context::default();
        let output = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let _ = toolbar_buttons(ui, None, &offered, "example.rs");
                });
            });
        });
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&"example.rs"));
        for removed in ["Code", "Kod", "Usages", "Użycia"] {
            assert!(!labels.contains(&removed), "{removed} still in {labels:?}");
        }
    }

    #[test]
    fn mac_and_ctrl_shortcuts_request_references() -> io::Result<()> {
        use egui::os::OperatingSystem;

        for (os, modifiers) in [
            (
                OperatingSystem::Mac,
                Modifiers::MAC_CMD | Modifiers::COMMAND,
            ),
            (OperatingSystem::Nix, Modifiers::CTRL | Modifiers::COMMAND),
        ] {
            // A plain text file lets us see when a request was made without starting a server.
            let mut harness = Harness::with_file("function_call()", os, Path::new("test.txt"))?;
            harness.step = 0.1;
            let (origin, _) = harness.origin();
            let symbol = origin + egui::vec2(harness.char_width() * 3.0, 0.0);
            harness.app.status.clear();
            harness.click(symbol, Modifiers::NONE);
            assert!(harness.app.status.is_empty(), "plain click on {os:?}");
            harness.time += 0.5;
            harness.click(symbol, modifiers);
            assert!(
                harness.app.status.contains("LSP"),
                "modified click on {os:?}"
            );
            harness.app.status.clear();
            harness.frame(vec![key(Key::B, modifiers)], modifiers);
            assert!(
                harness.app.status.contains("LSP"),
                "keyboard shortcut on {os:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn occurrences_take_typing_and_escape_leaves_one_caret() -> io::Result<()> {
        let mut harness = Harness::new("foo bar\nfoo baz\nfoo\n", egui::os::OperatingSystem::Nix)?;
        let alt = Modifiers::ALT;
        // Alt+J selects the word, then each next occurrence; egui-winit also sends "j".
        for _ in 0..3 {
            harness.frame(vec![key(Key::J, alt), Event::Text("j".into())], alt);
        }
        assert_eq!(harness.app.carets.len(), 3);
        type_text(&mut harness, "x");
        assert_eq!(harness.text(), "x bar\nx baz\nx\n");
        harness.frame(vec![key(Key::ArrowLeft, Modifiers::NONE)], Modifiers::NONE);
        type_text(&mut harness, "!");
        assert_eq!(harness.text(), "!x bar\n!x baz\n!x\n");
        harness.frame(vec![key(Key::Escape, Modifiers::NONE)], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert!(!harness.app.carets.is_multi());
        type_text(&mut harness, "?");
        assert_eq!(harness.text(), "!x bar\n!x baz\n!?x\n");
        Ok(())
    }

    #[test]
    fn mouse_adds_carets_and_columns_and_undo_brings_them_back() -> io::Result<()> {
        let mut harness = Harness::new("ab bar\ncd baz\nef\n", egui::os::OperatingSystem::Nix)?;
        let (start, row) = harness.origin();
        let none = Modifiers::NONE;
        let add = Modifiers::ALT | Modifiers::SHIFT;
        // Alt+Shift+click on the only caret keeps it single.
        harness.click(start, add);
        assert_eq!(harness.app.carets.len(), 1);
        // With the caret on the last line, Alt+Shift+click adds one on the first.
        harness.app.tabs[0].jump_to(14);
        harness.frame(vec![], none);
        harness.click(start, add);
        assert_eq!(harness.app.carets.len(), 2);
        harness.frame(vec![], none);
        type_text(&mut harness, "#");
        assert_eq!(harness.text(), "#ab bar\ncd baz\n#ef\n");
        // A plain click leaves a single caret.
        let second = start + egui::vec2(0.0, row);
        harness.click(second, none);
        assert!(!harness.app.carets.is_multi());
        // Alt+drag selects a column through three lines.
        let corner = start + egui::vec2(harness.char_width() * 2.0, row * 2.0);
        harness.drag(PointerButton::Primary, start, corner, Modifiers::ALT);
        assert_eq!(harness.app.carets.len(), 3);
        harness.frame(vec![], none);
        harness.frame(vec![key(Key::Delete, none)], none);
        assert_eq!(harness.text(), "b bar\n baz\nf\n");
        // Undo restores the text together with the three carets.
        let undo = Modifiers::COMMAND | Modifiers::CTRL;
        harness.frame(vec![key(Key::Z, undo)], undo);
        harness.frame(vec![], none);
        assert_eq!(harness.text(), "#ab bar\ncd baz\n#ef\n");
        assert_eq!(harness.app.carets.len(), 3);
        // A plain click, then a middle-button drag selects a column too.
        harness.click(second, none);
        assert!(!harness.app.carets.is_multi());
        harness.drag(PointerButton::Middle, start, corner, none);
        assert_eq!(harness.app.carets.len(), 3);
        Ok(())
    }

    #[test]
    fn caret_shortcuts_win_over_the_app_shortcuts() -> io::Result<()> {
        let mut harness = Harness::new("foo bar\nfoo baz\nfoo\n", egui::os::OperatingSystem::Nix)?;
        let dock = harness.app.dock;
        // Ctrl+Alt+Shift+J would also match ⌘/Ctrl+J, which toggles the bottom panel.
        let all = Modifiers::COMMAND | Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT;
        harness.frame(vec![key(Key::J, all)], all);
        assert_eq!(harness.app.carets.len(), 3);
        assert!(harness.app.dock == dock, "the bottom panel toggled");

        // ⌃G on macOS is the next occurrence, not go to line.
        let mut mac = Harness::new("foo bar\nfoo baz\n", egui::os::OperatingSystem::Mac)?;
        for _ in 0..2 {
            mac.frame(vec![key(Key::G, Modifiers::CTRL)], Modifiers::CTRL);
        }
        assert_eq!(mac.app.carets.len(), 2);
        assert!(!mac.app.goto.open);

        // ⌥ pressed twice and held clones the caret with ↓ instead of moving the line.
        let mut mac = Harness::new("ab\ncd\nef\n", egui::os::OperatingSystem::Mac)?;
        mac.step = 0.1;
        for held in [true, false, true] {
            let modifiers = if held {
                Modifiers::ALT
            } else {
                Modifiers::NONE
            };
            mac.frame(vec![], modifiers);
        }
        mac.frame(vec![key(Key::ArrowDown, Modifiers::ALT)], Modifiers::ALT);
        assert_eq!(mac.app.carets.len(), 2);
        assert_eq!(mac.text(), "ab\ncd\nef\n");
        Ok(())
    }

    #[test]
    fn edits_outside_the_carets_leave_one_caret() -> io::Result<()> {
        let mut harness = Harness::new("foo\nfoo\nfoo\n", egui::os::OperatingSystem::Nix)?;
        let all = Modifiers::COMMAND | Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT;
        harness.frame(vec![key(Key::J, all)], all);
        assert_eq!(harness.app.carets.len(), 3);
        // ⌘/Ctrl+D duplicates the primary caret's line only.
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        harness.frame(vec![key(Key::D, command)], command);
        harness.frame(vec![], Modifiers::NONE);
        assert!(!harness.app.carets.is_multi());
        assert_eq!(harness.text().lines().count(), 4);

        harness.frame(vec![key(Key::J, all)], all);
        assert_eq!(harness.app.carets.len(), 4);
        // Formatting or the agent rewrites the text behind the carets.
        harness.app.tabs[0].text = "fn main() {}\n".into();
        harness.frame(vec![], Modifiers::NONE);
        assert!(!harness.app.carets.is_multi());
        type_text(&mut harness, "x");
        assert_eq!(harness.text().matches('x').count(), 1);
        Ok(())
    }

    /// Undo and redo walk through the text and the caret together, one step per state
    /// that stayed put for a second, as they did when the text edit kept the history.
    #[test]
    fn undo_and_redo_step_through_typing_and_caret_moves() -> io::Result<()> {
        let mut harness = Harness::new("ab\ncd\n", egui::os::OperatingSystem::Nix)?;
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        let none = Modifiers::NONE;
        let state = |harness: &Harness| (harness.text().to_owned(), harness.app.tabs[0].cursor);
        let press = |harness: &mut Harness, key_: Key, modifiers: Modifiers| {
            harness.frame(vec![key(key_, modifiers)], modifiers);
            harness.frame(vec![], none);
            state(harness)
        };
        type_text(&mut harness, "x");
        harness.frame(vec![], none);
        type_text(&mut harness, "y");
        harness.frame(vec![], none);
        assert_eq!(state(&harness), ("xyab\ncd\n".into(), 2));
        assert_eq!(press(&mut harness, Key::ArrowRight, none).1, 3);
        // The move is a step of its own.
        assert_eq!(
            press(&mut harness, Key::Z, command),
            ("xyab\ncd\n".into(), 2)
        );
        assert_eq!(
            press(&mut harness, Key::Z, command),
            ("xab\ncd\n".into(), 1)
        );
        assert_eq!(press(&mut harness, Key::Z, command), ("ab\ncd\n".into(), 0));
        let shift = command | Modifiers::SHIFT;
        assert_eq!(press(&mut harness, Key::Z, shift), ("xab\ncd\n".into(), 1));
        assert_eq!(
            press(&mut harness, Key::Y, command),
            ("xyab\ncd\n".into(), 2)
        );
        assert_eq!(
            press(&mut harness, Key::Y, command),
            ("xyab\ncd\n".into(), 3)
        );
        assert_eq!(
            press(&mut harness, Key::Y, command),
            ("xyab\ncd\n".into(), 3)
        );
        // Typing after an undo drops what could have been redone.
        for _ in 0..4 {
            press(&mut harness, Key::Z, command);
        }
        type_text(&mut harness, "z");
        harness.frame(vec![], none);
        assert_eq!(state(&harness), ("zab\ncd\n".into(), 1));
        assert_eq!(
            press(&mut harness, Key::Y, command),
            ("zab\ncd\n".into(), 1)
        );
        Ok(())
    }

    /// Edits made outside the text edit, such as indenting with Tab or a line edit, are
    /// steps too.
    #[test]
    fn undo_reaches_edits_made_outside_the_text_edit() -> io::Result<()> {
        let mut harness = Harness::new("ab\ncd\n", egui::os::OperatingSystem::Nix)?;
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        let none = Modifiers::NONE;
        harness.frame(vec![key(Key::Tab, none)], none);
        harness.frame(vec![], none);
        let indented = harness.text().to_owned();
        assert_ne!(indented, "ab\ncd\n");
        type_text(&mut harness, "x");
        harness.frame(vec![], none);
        harness.frame(vec![key(Key::Z, command)], command);
        harness.frame(vec![], none);
        assert_eq!(harness.text(), indented);
        harness.frame(vec![key(Key::Z, command)], command);
        harness.frame(vec![], none);
        assert_eq!(harness.text(), "ab\ncd\n");
        Ok(())
    }

    /// A click that focuses the editor in the same frame as Cmd+Z, after the text changed
    /// behind the editor (formatting, the agent): the text edit must not put back the text
    /// it remembers from the last frame it was focused.
    #[test]
    fn undo_in_the_frame_that_focuses_the_editor_leaves_a_text_changed_behind_it() -> io::Result<()>
    {
        let mut harness = Harness::new("ab\ncd\n", egui::os::OperatingSystem::Nix)?;
        let (none, command) = (Modifiers::NONE, Modifiers::COMMAND | Modifiers::CTRL);
        type_text(&mut harness, "x");
        harness.frame(vec![], none);
        let (start, _) = harness.origin();
        // The editor loses focus, and something else rewrites the text.
        harness
            .ctx
            .memory_mut(|memory| memory.surrender_focus(harness.editor));
        harness.frame_focused(vec![], none, false);
        harness.app.tabs[0].text = "rewritten\n".into();
        harness.frame_focused(vec![], none, false);
        let events = vec![
            Event::PointerMoved(start),
            button(PointerButton::Primary, start, true, command),
            button(PointerButton::Primary, start, false, command),
            key(Key::Z, command),
        ];
        harness.frame_focused(events, command, false);
        harness.frame_focused(vec![], none, false);
        assert_eq!(harness.text(), "rewritten\n");
        Ok(())
    }

    const BRACES: &str = "fn a() {\n    let x = 1;\n    let y = 2;\n}\nfn b() {\n    1\n}\n";

    /// A harness whose first block is folded.
    fn folded(text: &str) -> io::Result<Harness> {
        let mut harness = Harness::new(text, egui::os::OperatingSystem::Nix)?;
        let tab = &mut harness.app.tabs[0];
        assert!(tab.view.toggle(&tab.text, 0));
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        Ok(harness)
    }

    fn display(harness: &Harness) -> Option<String> {
        harness.app.tabs[0].view.display_text().map(str::to_owned)
    }

    fn jump(harness: &mut Harness, from: usize, to: usize) {
        harness.app.tabs[0].queue_jump(from..to);
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
    }

    fn offset_of(text: &str, needle: &str) -> usize {
        let byte = text.find(needle).expect("in the text");
        text[..byte].chars().count()
    }

    #[test]
    fn enter_preserves_indentation_and_places_the_caret_after_it() -> io::Result<()> {
        for (text, start, end, expected, cursor) in [
            ("  ąbc", 3, 5, "  ą\n  ", 6),
            ("\t\tab", 3, 3, "\t\ta\n\t\tb", 6),
            ("    ", 2, 2, "  \n    ", 5),
            ("a\n", 2, 2, "a\n\n", 3),
        ] {
            let mut harness = Harness::new(text, egui::os::OperatingSystem::Nix)?;
            jump(&mut harness, start, end);
            harness.frame(vec![key(Key::Enter, Modifiers::NONE)], Modifiers::NONE);
            assert_eq!(harness.text(), expected);
            assert_eq!(harness.app.tabs[0].cursor, cursor);
        }
        Ok(())
    }

    fn php(text: &str) -> io::Result<Harness> {
        let os = egui::os::OperatingSystem::Nix;
        let mut harness = Harness::with_file(text, os, Path::new("a.php"))?;
        // No server: what is tested here works from the text alone.
        harness.app.failed_servers.insert("phpactor".into());
        Ok(harness)
    }

    fn enter(harness: &mut Harness) {
        harness.frame(vec![key(Key::Enter, Modifiers::NONE)], Modifiers::NONE);
    }

    const LOAD: &str = "<?php\n\nfunction load($id) {\n    return $id;\n}\n";

    #[test]
    fn enter_after_a_doc_opener_writes_the_block() -> io::Result<()> {
        let mut harness = php(LOAD)?;
        jump(&mut harness, 6, 6);
        type_text(&mut harness, "/**");
        enter(&mut harness);
        let written = "<?php\n/**\n * \n *\n * @param mixed $id\n * @return mixed\n */\nfunction load($id) {\n    return $id;\n}\n";
        assert_eq!(harness.text(), written);
        assert_eq!(harness.app.tabs[0].cursor, offset_of(written, "\n *\n"));
        type_text(&mut harness, "Loads.");
        assert!(harness.text().starts_with("<?php\n/**\n * Loads.\n *\n"));
        // Enter inside the block continues it.
        enter(&mut harness);
        assert!(
            harness
                .text()
                .starts_with("<?php\n/**\n * Loads.\n * \n *\n")
        );
        Ok(())
    }

    #[test]
    fn one_undo_takes_back_a_block_written_right_after_typing() -> io::Result<()> {
        let mut harness = php(LOAD)?;
        jump(&mut harness, 6, 6);
        // Faster than the history's own steps.
        harness.step = 0.05;
        type_text(&mut harness, "/**");
        enter(&mut harness);
        assert!(harness.text().contains("@param mixed $id"));
        let undo = Modifiers::COMMAND | Modifiers::CTRL;
        harness.frame(vec![key(Key::Z, undo)], undo);
        assert_eq!(
            harness.text(),
            "<?php\n/**\nfunction load($id) {\n    return $id;\n}\n"
        );
        assert_eq!(harness.app.tabs[0].cursor, 9);
        Ok(())
    }

    #[test]
    fn input_in_the_frame_of_the_block_enter_is_its_own_undo_step() -> io::Result<()> {
        let mut harness = php(LOAD)?;
        jump(&mut harness, 6, 6);
        type_text(&mut harness, "/**");
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(
            vec![key(Key::Enter, Modifiers::NONE), Event::Text("X".into())],
            Modifiers::NONE,
        );
        harness.frame(vec![], Modifiers::NONE);
        let written = "<?php\n/**\n * X\n *\n * @param mixed $id\n * @return mixed\n */\nfunction load($id) {\n    return $id;\n}\n";
        assert_eq!(harness.text(), written);
        let undo = Modifiers::COMMAND | Modifiers::CTRL;
        harness.frame(vec![key(Key::Z, undo)], undo);
        assert_eq!(harness.text(), written.replace(" * X", " * "));
        Ok(())
    }

    #[test]
    fn a_block_moves_to_the_indentation_of_the_method_below() -> io::Result<()> {
        let typed = "<?php\nclass A\n{\n\n    public function load($id) {}\n}\n";
        let mut harness = php(typed)?;
        jump(&mut harness, 16, 16);
        harness.step = 0.05;
        type_text(&mut harness, "/**");
        enter(&mut harness);
        let written = "<?php\nclass A\n{\n    /**\n     * \n     *\n     * @param mixed $id\n     * @return void\n     */\n    public function load($id) {}\n}\n";
        assert_eq!(harness.text(), written);
        assert_eq!(harness.app.tabs[0].cursor, offset_of(written, "\n     *\n"));
        // One undo puts `/**` back where it was typed.
        let undo = Modifiers::COMMAND | Modifiers::CTRL;
        harness.frame(vec![key(Key::Z, undo)], undo);
        assert_eq!(
            harness.text(),
            "<?php\nclass A\n{\n/**\n    public function load($id) {}\n}\n"
        );
        assert_eq!(harness.app.tabs[0].cursor, 19);
        Ok(())
    }

    #[test]
    fn a_block_is_written_from_a_folded_declaration() -> io::Result<()> {
        let mut harness = php("<?php\n/**\nfunction f($a) {\n    return $a;\n}\n$x;\n")?;
        let tab = &mut harness.app.tabs[0];
        assert!(tab.view.toggle(&tab.text, 2));
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        jump(&mut harness, 9, 9);
        assert!(display(&harness).is_some_and(|shown| !shown.contains("return")));
        enter(&mut harness);
        let written = "<?php\n/**\n * \n *\n * @param mixed $a\n * @return mixed\n */\nfunction f($a) {\n    return $a;\n}\n$x;\n";
        assert_eq!(harness.text(), written);
        assert_eq!(harness.app.tabs[0].cursor, offset_of(written, "\n *\n"));
        assert!(display(&harness).is_some_and(|shown| !shown.contains("return $a")));
        Ok(())
    }

    #[test]
    fn enter_stays_a_new_line_outside_php_doc_blocks() -> io::Result<()> {
        let mut harness = Harness::new("/**\nfn f() {}\n", egui::os::OperatingSystem::Nix)?;
        jump(&mut harness, 3, 3);
        enter(&mut harness);
        assert_eq!(harness.text(), "/**\n\nfn f() {}\n");

        // With a selection no block is written; the open one is only continued.
        let mut harness = php("<?php\n/**x\nfunction f($a) {}\n")?;
        jump(&mut harness, 9, 10);
        enter(&mut harness);
        assert_eq!(harness.text(), "<?php\n/**\n * \nfunction f($a) {}\n");
        Ok(())
    }

    #[test]
    fn several_carets_get_plain_new_lines() -> io::Result<()> {
        let mut harness = php("<?php\n/**\n/**\n")?;
        let (start, row) = harness.origin();
        let at = |line: f32| start + egui::vec2(harness.char_width() * 8.0, row * line);
        let (first, second) = (at(1.0), at(2.0));
        harness.click(first, Modifiers::NONE);
        harness.click(second, Modifiers::ALT | Modifiers::SHIFT);
        assert_eq!(harness.app.carets.len(), 2);
        harness.frame(vec![], Modifiers::NONE);
        enter(&mut harness);
        assert_eq!(harness.text(), "<?php\n/**\n\n/**\n\n");
        Ok(())
    }

    fn suggestion(label: &str) -> crate::completion::Item {
        crate::completion::Item::Server(serde_json::json!({"label": label}))
    }

    #[test]
    fn enter_that_writes_a_block_takes_no_suggestion() -> io::Result<()> {
        let mut harness = php(LOAD)?;
        jump(&mut harness, 6, 6);
        type_text(&mut harness, "/**");
        harness.app.completion.items = vec![suggestion("private")];
        enter(&mut harness);
        assert!(harness.text().starts_with("<?php\n/**\n * \n *\n * @param"));
        assert!(!harness.text().contains("private"));
        assert!(harness.app.completion.items.is_empty());
        Ok(())
    }

    #[test]
    fn accepting_a_tag_keeps_one_at_sign() -> io::Result<()> {
        for (typed, label, expected) in [
            ("@pa", "@param", "@param"),
            ("@", "@return", "@return"),
            ("@pa", "param", "@param"),
            ("$na", "$name", "$name"),
            ("@phpstan-ty", "@phpstan-type", "@phpstan-type"),
            (r"@ORM\Col", r"@ORM\Column", r"@ORM\Column"),
            (r"@ORM\Col", r"ORM\Column", r"@ORM\Column"),
            // Only a tag reaches back over a dash.
            ("$a-na", "name", "$a-name"),
            ("a@b-c", "cd", "a@b-cd"),
        ] {
            let text = format!("<?php\n/**\n * {typed}\n */\n");
            let mut harness = php(&text)?;
            let at = offset_of(&text, "\n */");
            jump(&mut harness, at, at);
            harness.app.completion.items = vec![suggestion(label)];
            harness.app.insert_completion(0);
            assert_eq!(harness.text(), format!("<?php\n/**\n * {expected}\n */\n"));
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn completion_is_not_asked_for_in_doc_prose() -> io::Result<()> {
        let _serial = crate::language::one_at_a_time();
        for (typed, asks) in [
            ("/**", false),
            ("/** Us", false),
            ("/** @pa", true),
            ("us", true),
        ] {
            let mut harness = php("<?php\n\n")?;
            harness.app.failed_servers.clear();
            let root = harness.project.path().to_path_buf();
            let client = crate::language::Client::start(
                &root,
                "phpactor",
                &["cat".to_owned()],
                harness.ctx.clone(),
            )?;
            harness.app.clients.insert("phpactor".into(), client);
            jump(&mut harness, 6, 6);
            type_text(&mut harness, typed);
            harness.app.completion.last_edit = Instant::now()
                .checked_sub(Duration::from_millis(300))
                .expect("the editor's idle period");
            harness.app.poll(&harness.ctx);
            // A server that has not answered initialize keeps the request waiting.
            assert_eq!(harness.app.queued.is_some(), asks, "{typed}");
            // Asking by hand works everywhere.
            harness
                .app
                .request(crate::Operation::Complete, &harness.ctx, false);
            assert!(harness.app.queued.is_some(), "{typed}");
        }
        Ok(())
    }

    /// A PHP file with a list of two suggestions from a server that resolves them.
    #[cfg(unix)]
    fn suggestions(resolves: bool) -> io::Result<Harness> {
        let mut harness = php("<?php\n\n")?;
        let root = harness.project.path().to_path_buf();
        let ctx = harness.ctx.clone();
        let cat = ["cat".to_owned()];
        let mut client = crate::language::Client::start(&root, "phpactor", &cat, ctx)?;
        client.capabilities =
            serde_json::json!({"completionProvider": {"resolveProvider": resolves}});
        harness.app.clients.insert("phpactor".into(), client);
        harness.app.completion.server = "phpactor".into();
        harness.app.completion.items = vec![suggestion("first"), suggestion("second")];
        Ok(harness)
    }

    #[cfg(unix)]
    fn documented(harness: &Harness) -> Vec<crate::documentation::Part> {
        let documented = harness.app.completion.documented.as_ref();
        documented.map_or_else(Vec::new, |documented| documented.parts.clone())
    }

    #[cfg(unix)]
    fn reply(documentation: &str) -> serde_json::Value {
        serde_json::json!({"result": {
            "label": "x",
            "documentation": {"kind": "markdown", "value": documentation},
        }})
    }

    /// The id the next request gets.
    #[cfg(unix)]
    fn next_id(harness: &Harness) -> u64 {
        harness.app.next_id
    }

    #[cfg(unix)]
    #[test]
    fn the_selected_suggestion_is_resolved() -> io::Result<()> {
        let _serial = crate::language::one_at_a_time();
        let mut harness = suggestions(true)?;
        let first = next_id(&harness);
        harness.app.document_selected();
        assert_eq!(next_id(&harness), first + 1, "asked once");
        harness.app.document_selected();
        assert_eq!(next_id(&harness), first + 1, "and not again");

        // The selection moves on before the answer.
        harness.app.completion.index = 1;
        harness.app.document_selected();
        assert!(
            !harness
                .app
                .item_resolved("phpactor", first, &reply("of the first"))
        );
        assert_eq!(documented(&harness), []);
        assert!(
            !harness
                .app
                .item_resolved("other", first + 1, &reply("of another server"))
        );
        assert!(
            harness
                .app
                .item_resolved("phpactor", first + 1, &reply("of the second"))
        );
        assert_eq!(
            documented(&harness),
            [crate::documentation::Part::Markdown("of the second".into())]
        );

        // A closed list takes no answer, and accepting does not wait for one.
        harness.app.completion.index = 0;
        harness.app.document_selected();
        harness.app.insert_completion(0);
        assert!(harness.text().contains("first"));
        assert!(
            !harness
                .app
                .item_resolved("phpactor", first + 2, &reply("too late"))
        );
        assert!(harness.app.completion.documented.is_none());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_server_without_resolve_is_not_asked() -> io::Result<()> {
        let _serial = crate::language::one_at_a_time();
        let mut harness = suggestions(false)?;
        let first = next_id(&harness);
        harness.app.document_selected();
        assert_eq!(next_id(&harness), first);
        assert_eq!(documented(&harness), []);
        // What an item carries itself is shown.
        harness.app.completion.documented = None;
        harness.app.completion.items = vec![crate::completion::Item::Server(serde_json::json!({
            "label": "a", "detail": "a(): int", "documentation": "Counts."
        }))];
        harness.app.document_selected();
        assert_eq!(
            documented(&harness),
            [
                crate::documentation::Part::Plain("a(): int".into()),
                crate::documentation::Part::Plain("Counts.".into()),
            ]
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_resolve_is_reported() -> io::Result<()> {
        let _serial = crate::language::one_at_a_time();
        for (error, shown) in [
            (
                serde_json::json!({"message": "Index is broken"}),
                "Index is broken".into(),
            ),
            (
                serde_json::json!({"code": -32603}),
                t!("app.status.server_error").into_owned(),
            ),
        ] {
            let mut harness = suggestions(true)?;
            let first = next_id(&harness);
            harness.app.document_selected();
            let message = serde_json::json!({"error": error});
            assert!(harness.app.item_resolved("phpactor", first, &message));
            assert_eq!(harness.app.status, shown);
            assert_eq!(documented(&harness), []);
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_resolve_that_cannot_be_sent_is_reported() -> io::Result<()> {
        let _serial = crate::language::one_at_a_time();
        let mut harness = suggestions(true)?;
        // A server that reads nothing, so that the queue to it fills up.
        let root = harness.project.path().to_path_buf();
        let ctx = harness.ctx.clone();
        let sleep = ["sleep".to_owned(), "60".to_owned()];
        let mut client = crate::language::Client::start(&root, "phpactor", &sleep, ctx)?;
        client.capabilities = serde_json::json!({"completionProvider": {"resolveProvider": true}});
        let large = serde_json::json!({"text": "x".repeat(1 << 18)});
        while client.send(large.clone()).is_ok() {}
        // The writer takes one more before the pipe blocks it.
        std::thread::sleep(Duration::from_millis(200));
        while client.send(large.clone()).is_ok() {}
        harness.app.clients.insert("phpactor".into(), client);
        let first = next_id(&harness);
        harness.app.document_selected();
        assert_eq!(
            harness.app.status,
            io::Error::from(io::ErrorKind::WouldBlock).to_string()
        );
        assert_eq!(next_id(&harness), first);
        assert_eq!(documented(&harness), []);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn documentation_is_drawn_beside_the_list() -> io::Result<()> {
        let _serial = crate::language::one_at_a_time();
        let mut harness = suggestions(true)?;
        let width = |harness: &Harness| {
            let popup = egui::Id::unique("completion-popup");
            let rect = harness.ctx.memory(|memory| memory.area_rect(popup));
            rect.expect("the list is open").width()
        };
        let first = next_id(&harness);
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        let alone = width(&harness);
        assert!(
            harness
                .app
                .item_resolved("phpactor", first, &reply("# Counts"))
        );
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        assert!(
            width(&harness) > alone + 300.0,
            "{alone} {}",
            width(&harness)
        );
        Ok(())
    }

    #[test]
    fn long_documentation_keeps_the_hover_panel_narrow_and_on_screen() -> io::Result<()> {
        let mut harness = php("<?php\n")?;
        let long = "word ".repeat(200);
        let markdown = format!("### Title\n\n{long}\n\n```php\n{long}\n```\n\n- **$a**: {long}");
        harness.app.hover = Some(crate::documentation::hover_parts(&serde_json::json!(
            markdown
        )));
        for _ in 0..5 {
            harness.frame(vec![], Modifiers::NONE);
        }
        let popup = egui::Id::unique("language-popup");
        let rect = harness.ctx.memory(|memory| memory.area_rect(popup));
        let rect = rect.expect("the panel is open");
        assert!(rect.width() < 450.0, "{rect:?}");
        assert!(rect.height() < 320.0, "{rect:?}");
        Ok(())
    }

    #[test]
    fn maximized_dock_hides_the_editor_until_restored() -> io::Result<()> {
        let mut harness = Harness::new("fn main() {}\n", egui::os::OperatingSystem::Nix)?;
        harness.app.dock = Some(crate::Dock::Problems);
        harness.app.dock_max = true;
        for _ in 0..2 {
            harness.frame_focused(vec![], Modifiers::NONE, false);
        }
        assert!(harness.ctx.read_response(harness.editor).is_none());

        harness.app.dock_max = false;
        harness.frame(vec![], Modifiers::NONE);
        assert!(harness.ctx.read_response(harness.editor).is_some());
        Ok(())
    }

    #[test]
    fn a_jump_made_while_the_editor_is_hidden_stays_with_its_tab() -> io::Result<()> {
        let mut harness = Harness::new("first\n", egui::os::OperatingSystem::Nix)?;
        let target = Path::new("target.txt");
        fs::write(harness.project.path().join(target), "one\ntwo\n")?;
        harness.app.dock = Some(crate::Dock::Problems);
        harness.app.dock_max = true;
        harness.app.open_at(
            target,
            crate::language::Position {
                line: 1,
                character: 1,
            },
        );
        let target = harness.app.active.expect("target opened");
        harness.frame_focused(vec![], Modifiers::NONE, false);
        harness.app.select(0);
        harness.app.dock_max = false;
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.app.tabs[0].cursor, 0);
        assert_eq!(
            harness.app.tabs[target].pending_destination(),
            Some(&(5..5))
        );

        harness.app.select(target);
        harness.frame_focused(vec![], Modifiers::NONE, false);
        assert_eq!(harness.app.tabs[target].cursor, 5);
        assert!(harness.app.tabs[target].pending_jump.is_none());
        Ok(())
    }

    #[test]
    fn back_remembers_the_pending_destination_while_the_editor_is_hidden() -> io::Result<()> {
        let mut harness = Harness::new("first\n", egui::os::OperatingSystem::Nix)?;
        let target = Path::new("target.txt");
        fs::write(harness.project.path().join(target), "second\n")?;
        let position = crate::language::Position {
            line: 0,
            character: 1,
        };
        harness.app.dock = Some(crate::Dock::Problems);
        harness.app.dock_max = true;
        harness
            .app
            .open_at_selection(Path::new("main.rs"), position, 3);
        harness.app.open_at(target, position);
        harness.app.go_back(true);
        harness.app.dock_max = false;
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.app.active, Some(0));
        assert_eq!(harness.app.tabs[0].cursor, 4);
        Ok(())
    }

    #[test]
    fn a_deferred_selection_expires_when_its_document_changes() -> io::Result<()> {
        let mut harness = Harness::new("first\n", egui::os::OperatingSystem::Nix)?;
        harness.app.dock = Some(crate::Dock::Problems);
        harness.app.dock_max = true;
        harness.app.open_at_selection(
            Path::new("main.rs"),
            crate::language::Position {
                line: 0,
                character: 1,
            },
            3,
        );
        let tab = &mut harness.app.tabs[0];
        tab.set_disk_text("new first\n".into(), false, "new first\n".into());
        assert!(tab.pending_destination().is_none());
        harness.app.dock_max = false;
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.app.tabs[0].cursor, 0);
        assert!(harness.app.tabs[0].pending_jump.is_none());
        Ok(())
    }

    #[test]
    fn workspace_edits_preserve_a_deferred_selection_when_its_text_is_unchanged() -> io::Result<()>
    {
        let mut harness = Harness::new("first\n", egui::os::OperatingSystem::Nix)?;
        let other = harness.project.path().join("other.txt");
        fs::write(&other, "second\n")?;
        let uri = url::Url::from_file_path(other).expect("absolute path");
        harness.app.dock = Some(crate::Dock::Problems);
        harness.app.dock_max = true;
        harness.app.open_at_selection(
            Path::new("main.rs"),
            crate::language::Position {
                line: 0,
                character: 1,
            },
            3,
        );
        harness.frame_focused(vec![], Modifiers::NONE, false);
        let point = serde_json::json!({"line": 0, "character": 0});
        let edit = serde_json::json!({
            "changes": {uri.as_str(): [{"range": {"start": point, "end": point}, "newText": "new "}]}
        });
        harness
            .app
            .apply_server_workspace_edit(&edit)
            .expect("workspace edit");
        assert_eq!(harness.app.tabs[0].pending_destination(), Some(&(1..4)));

        let current = url::Url::from_file_path(harness.project.path().join("main.rs"))
            .expect("absolute path");
        let end = serde_json::json!({"line": 0, "character": 5});
        let same_text = serde_json::json!({
            "changes": {current.as_str(): [{"range": {"start": point, "end": end}, "newText": "first"}]}
        });
        harness
            .app
            .apply_server_workspace_edit(&same_text)
            .expect("same-text workspace edit");
        harness.app.dock_max = false;
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.app.tabs[0].cursor, 4);
        assert_eq!(
            harness.app.selected_text(&harness.ctx).as_deref(),
            Some("irs")
        );
        Ok(())
    }

    #[test]
    fn cursor_metrics_follow_moves_and_same_length_edits() -> io::Result<()> {
        let mut harness = Harness::new("x\n🦀\n", egui::os::OperatingSystem::Nix)?;
        jump(&mut harness, 3, 3);
        let tab = &mut harness.app.tabs[0];
        let position = tab.cursor_position();
        assert_eq!((position.line, position.character), (1, 2));
        assert_eq!(tab.line_count(), 3);
        assert_eq!(tab.cached_position.get(), Some((tab.changes, 3, position)));
        assert_eq!(tab.cached_line_count.get(), Some((tab.changes, 3)));

        tab.cursor = 2;
        assert_eq!(tab.cursor_position().character, 0);
        assert_eq!(tab.line_count(), 3);
        // Keep both the cursor and the byte length fixed across a real reload.
        let file = harness.project.path().join("main.rs");
        fs::write(&file, "xy🦀z")?;
        tab.reload(&file)?;
        let position = tab.cursor_position();
        assert_eq!((position.line, position.character), (0, 2));
        assert_eq!(tab.line_count(), 1);
        Ok(())
    }

    #[test]
    fn a_fold_shows_one_line_and_typing_below_it_edits_the_real_text() -> io::Result<()> {
        let mut harness = folded(BRACES)?;
        assert_eq!(
            display(&harness).as_deref(),
            Some("fn a() {}\nfn b() {\n    1\n}\n")
        );
        let one = offset_of(BRACES, "    1") + 5;
        jump(&mut harness, one, one);
        type_text(&mut harness, "0");
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.text(), BRACES.replace("    1", "    10"));
        assert_eq!(
            display(&harness).as_deref(),
            Some("fn a() {}\nfn b() {\n    10\n}\n")
        );
        assert_eq!(harness.app.tabs[0].cursor, one + 1);
        let tab = &harness.app.tabs[0];
        assert_eq!(tab.cursor_position().line, 5);
        assert_eq!(tab.line_count(), 8);
        let shown = DisplayLines(tab.view.projection());
        assert_eq!(shown.display(tab.cursor_position().line), 2);
        assert_eq!(shown.count(), Some(5));
        Ok(())
    }

    #[test]
    fn enter_and_typing_at_the_header_stay_outside_the_fold() -> io::Result<()> {
        let mut harness = folded(BRACES)?;
        let end = offset_of(BRACES, "{\n") + 1;
        jump(&mut harness, end, end);
        type_text(&mut harness, "x");
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.text(), BRACES.replacen("fn a() {", "fn a() {x", 1));
        assert!(display(&harness).is_some(), "still folded");
        assert_eq!(harness.app.tabs[0].cursor, end + 1);
        harness.frame(vec![key(Key::Enter, Modifiers::NONE)], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.text().matches("let x = 1;").count(), 1);
        assert!(display(&harness).is_some(), "still folded");
        assert!(harness.text().starts_with("fn a() {x\n"));
        Ok(())
    }

    #[test]
    fn enter_after_a_folded_closer_uses_its_real_line_indentation() -> io::Result<()> {
        let text = "  fn a() {\n    x();\n}\nnext\n";
        let mut harness = Harness::new(text, egui::os::OperatingSystem::Nix)?;
        let view = &mut harness.app.tabs[0].view;
        view.report(text, crate::folding::from_ranges(text, &[(0, 2)]));
        assert!(view.toggle(text, 0));
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(display(&harness).as_deref(), Some("  fn a() {}\nnext\n"));
        let after_closer = offset_of(text, "}\n") + 1;
        jump(&mut harness, after_closer, after_closer);
        harness.frame(vec![key(Key::Enter, Modifiers::NONE)], Modifiers::NONE);
        assert_eq!(harness.text(), "  fn a() {\n    x();\n}\n\nnext\n");
        assert_eq!(harness.app.tabs[0].cursor, after_closer + 1);
        assert!(display(&harness).is_some());
        Ok(())
    }

    #[test]
    fn a_selection_across_a_fold_takes_the_hidden_text_with_it() -> io::Result<()> {
        let mut harness = folded(BRACES)?;
        let from = offset_of(BRACES, "a()");
        let to = offset_of(BRACES, "b()");
        jump(&mut harness, from, to);
        harness.frame(vec![key(Key::Delete, Modifiers::NONE)], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.text(), "fn b() {\n    1\n}\n");
        assert!(display(&harness).is_none());
        Ok(())
    }

    #[test]
    fn backspace_that_would_glue_a_plain_fold_opens_it() -> io::Result<()> {
        let text = "if x:\n    a\n    b\nnext\n";
        let mut harness = folded(text)?;
        assert_eq!(display(&harness).as_deref(), Some("if x:\nnext\n"));
        let next = offset_of(text, "next");
        jump(&mut harness, next, next);
        assert!(display(&harness).is_some());
        harness.frame(vec![key(Key::Backspace, Modifiers::NONE)], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.text(), text);
        assert!(display(&harness).is_none(), "the fold is open");
        Ok(())
    }

    #[test]
    fn a_jump_into_hidden_text_opens_the_fold() -> io::Result<()> {
        let mut harness = folded(BRACES)?;
        let hidden = offset_of(BRACES, "let y");
        jump(&mut harness, hidden, hidden + 3);
        assert!(display(&harness).is_none());
        assert_eq!(harness.app.tabs[0].cursor, hidden + 3);
        assert_eq!(
            super::editor_selection(&harness.ctx, harness.editor, &harness.app.tabs[0].view),
            Some((hidden, hidden + 3))
        );
        Ok(())
    }

    #[test]
    fn undo_and_redo_keep_a_fold_closed() -> io::Result<()> {
        let mut harness = folded(BRACES)?;
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        let one = offset_of(BRACES, "    1") + 5;
        jump(&mut harness, one, one);
        type_text(&mut harness, "0");
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![key(Key::Z, command)], command);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.text(), BRACES);
        assert!(display(&harness).is_some());
        harness.frame(vec![key(Key::Y, command)], command);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.text(), BRACES.replace("    1", "    10"));
        assert!(display(&harness).is_some());
        Ok(())
    }

    #[test]
    fn carets_survive_frames_while_something_is_folded() -> io::Result<()> {
        let text = "foo\nfn a() {\n    bar\n}\nfoo\n";
        let mut harness = Harness::new(text, egui::os::OperatingSystem::Nix)?;
        let tab = &mut harness.app.tabs[0];
        assert!(tab.view.toggle(&tab.text, 1));
        harness.frame(vec![], Modifiers::NONE);
        let alt = Modifiers::ALT;
        for _ in 0..2 {
            harness.frame(vec![key(Key::J, alt), Event::Text("j".into())], alt);
        }
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        assert!(
            harness.app.carets.is_multi(),
            "{:?}",
            harness.app.carets.list()
        );
        type_text(&mut harness, "!");
        harness.frame(vec![], Modifiers::NONE);
        // The typed text replaced both selected words, the one hidden-text-free line apart.
        assert_eq!(harness.text(), "!\nfn a() {\n    bar\n}\n!\n");
        assert!(display(&harness).is_some(), "still folded");
        assert!(harness.app.carets.is_multi());
        Ok(())
    }

    #[test]
    fn clicks_below_a_fold_land_in_the_real_text() -> io::Result<()> {
        let mut harness = folded(BRACES)?;
        let (origin, row) = harness.origin();
        let second = origin + egui::vec2(harness.char_width() * 3.2, row);
        harness.click(second, Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.app.tabs[0].cursor, offset_of(BRACES, "fn b") + 3);
        // Alt+Shift adds a caret there, and the first one stays where it was.
        let first = origin + egui::vec2(harness.char_width() * 2.2, 0.0);
        harness.click(first, Modifiers::NONE);
        let add = Modifiers::ALT | Modifiers::SHIFT;
        harness.click(second, add);
        harness.frame(vec![], Modifiers::NONE);
        let heads: Vec<usize> = harness.app.carets.list().iter().map(|c| c.head).collect();
        assert_eq!(heads, [2, offset_of(BRACES, "fn b") + 3]);
        type_text(&mut harness, "_");
        harness.frame(vec![], Modifiers::NONE);
        assert!(harness.text().starts_with("fn_ a() {\n"));
        assert!(harness.text().contains("fn _b()") || harness.text().contains("fn b_"));
        Ok(())
    }

    #[test]
    fn the_selection_across_a_fold_is_the_real_text() -> io::Result<()> {
        let mut harness = folded(BRACES)?;
        let from = offset_of(BRACES, "a()");
        let to = offset_of(BRACES, "b()");
        jump(&mut harness, from, to);
        let selected = harness.app.selected_text(&harness.ctx);
        let expected: String = BRACES.chars().skip(from).take(to - from).collect();
        assert_eq!(selected, Some(expected));
        Ok(())
    }

    #[test]
    fn delete_and_backspace_at_a_closed_folds_collapse_point_keep_the_text_whole() -> io::Result<()>
    {
        for (key_, caret) in [(Key::Delete, "{"), (Key::Backspace, "{")] {
            let mut harness = folded(BRACES)?;
            let at = offset_of(BRACES, caret) + 1;
            jump(&mut harness, at, at);
            harness.frame(vec![key(key_, Modifiers::NONE)], Modifiers::NONE);
            harness.frame(vec![], Modifiers::NONE);
            // Whatever it did, no line of the body was lost without being seen.
            let text = harness.text().to_owned();
            assert!(
                text.contains("let x = 1;") && text.contains("let y = 2;"),
                "{text:?}"
            );
            assert!(text.contains("fn b() {\n    1\n}\n"), "{text:?}");
            // And the next frames agree with the text.
            harness.frame(vec![], Modifiers::NONE);
            if let Some(display) = display(&harness) {
                assert!(display.lines().count() < text.lines().count());
            }
        }
        Ok(())
    }

    #[test]
    fn a_gutter_click_below_a_fold_sets_the_breakpoint_on_the_real_line() -> io::Result<()> {
        let mut harness = folded(BRACES)?;
        // A click is a press and a release within a moment.
        harness.step = 0.05;
        let (origin, row) = harness.origin();
        let at = origin + egui::vec2(-45.0, row);
        harness.click(at, Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        let lines = harness.app.debugger.lines(Path::new("main.rs"));
        assert_eq!(lines, [4]);
        Ok(())
    }

    #[test]
    fn cutting_a_selection_across_a_fold_copies_what_it_removes() -> io::Result<()> {
        let mut harness = folded(BRACES)?;
        let from = offset_of(BRACES, "a()");
        let to = offset_of(BRACES, "b()");
        jump(&mut harness, from, to);
        harness.frame(vec![Event::Cut], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        let removed: String = BRACES.chars().skip(from).take(to - from).collect();
        assert_eq!(harness.copied, [removed]);
        assert_eq!(harness.text(), "fn b() {\n    1\n}\n");
        Ok(())
    }

    #[test]
    fn the_keyboard_folds_and_opens_at_the_caret() -> io::Result<()> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        let inside = offset_of(BRACES, "let y");
        jump(&mut harness, inside, inside);
        harness.frame(vec![key(Key::Minus, command)], command);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(
            display(&harness).as_deref(),
            Some("fn a() {}\nfn b() {\n    1\n}\n")
        );
        // The caret that was inside went to the end of the header.
        assert_eq!(harness.app.tabs[0].cursor, offset_of(BRACES, "{\n") + 1);
        harness.frame(vec![key(Key::Plus, command)], command);
        harness.frame(vec![], Modifiers::NONE);
        assert!(display(&harness).is_none());
        let all = command | Modifiers::SHIFT;
        harness.frame(vec![key(Key::Minus, all)], all);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(display(&harness).as_deref(), Some("fn a() {}\nfn b() {}\n"));
        harness.frame(vec![key(Key::Plus, all)], all);
        harness.frame(vec![], Modifiers::NONE);
        assert!(display(&harness).is_none());
        assert_eq!(harness.text(), BRACES);
        Ok(())
    }

    #[test]
    fn the_gutter_arrow_and_the_marker_fold_and_open() -> io::Result<()> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        harness.step = 0.05;
        let (origin, _) = harness.origin();
        harness.click(origin + egui::vec2(-12.0, 0.0), Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert!(display(&harness).is_some(), "the arrow folded the block");
        // The marker sits where the closing bracket would have been.
        let marker = origin + egui::vec2(harness.char_width() * 8.0 + 12.0, 0.0);
        harness.click(marker, Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert!(display(&harness).is_none(), "the marker opened it");
        assert_eq!(harness.text(), BRACES);
        Ok(())
    }

    #[test]
    fn the_marker_counts_lines_in_both_languages() {
        let label = |locale, n| crate::i18n::plural_in(locale, "editor.fold.hidden_lines", n);
        assert_eq!(label("pl", 1), "… 1 linia");
        assert_eq!(label("pl", 2), "… 2 linie");
        assert_eq!(label("pl", 5), "… 5 linii");
        assert_eq!(label("pl", 12), "… 12 linii");
        assert_eq!(label("pl", 22), "… 22 linie");
        assert_eq!(label("en", 1), "… 1 line");
        assert_eq!(label("en", 3), "… 3 lines");
    }

    #[test]
    fn an_occurrence_inside_a_fold_opens_it() -> io::Result<()> {
        let text = "foo\nfn a() {\n    foo\n}\n";
        let mut harness = Harness::new(text, egui::os::OperatingSystem::Nix)?;
        let tab = &mut harness.app.tabs[0];
        assert!(tab.view.toggle(&tab.text, 1));
        harness.frame(vec![], Modifiers::NONE);
        let alt = Modifiers::ALT;
        for _ in 0..2 {
            harness.frame(vec![key(Key::J, alt), Event::Text("j".into())], alt);
        }
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.app.carets.len(), 2);
        assert!(
            display(&harness).is_none(),
            "the hidden occurrence is shown"
        );
        Ok(())
    }

    /// Review of #48: with `fn a() {}\nfn b() {}\n` on display, typing at the start of the
    /// first line, moving down and typing at the start of the next one in a single frame
    /// is two edits, one on each side of a fold, and neither may take its hidden text.
    #[test]
    fn two_edits_around_a_fold_in_one_frame_keep_the_hidden_text() -> io::Result<()> {
        let text = "fn a() {\n    x();\n}\nfn b() {\n    y();\n}\n";
        let mut harness = Harness::new(text, egui::os::OperatingSystem::Nix)?;
        let tab = &mut harness.app.tabs[0];
        assert!(tab.view.run(&tab.text, 0, FoldCommand::CollapseAll));
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(display(&harness).as_deref(), Some("fn a() {}\nfn b() {}\n"));
        jump(&mut harness, 0, 0);
        harness.frame(
            vec![
                Event::Text("X".into()),
                key(Key::ArrowDown, Modifiers::NONE),
                key(Key::Home, Modifiers::NONE),
                Event::Text("Y".into()),
            ],
            Modifiers::NONE,
        );
        // While folded, the text edit takes one such event per frame; the rest follow.
        for _ in 0..4 {
            harness.frame(vec![], Modifiers::NONE);
        }
        assert_eq!(
            harness.text(),
            "Xfn a() {\n    x();\n}\nYfn b() {\n    y();\n}\n"
        );
        assert_eq!(
            display(&harness).as_deref(),
            Some("Xfn a() {}\nYfn b() {}\n")
        );
        Ok(())
    }

    /// Review of #48: in a folded `fn a() {…}`, the caret before `}`, Shift+Right selects
    /// the bracket alone, and copying or cutting it in the next frame takes only the
    /// bracket, never the hidden body.
    #[test]
    fn copying_or_cutting_only_the_closing_bracket_keeps_the_hidden_body() -> io::Result<()> {
        let close = offset_of(BRACES, "}\nfn b");
        for event in [Event::Copy, Event::Cut] {
            let mut harness = folded(BRACES)?;
            jump(&mut harness, close, close);
            harness.frame(
                vec![key(Key::ArrowRight, Modifiers::SHIFT)],
                Modifiers::SHIFT,
            );
            harness.frame(vec![], Modifiers::NONE);
            assert_eq!(
                super::editor_selection(&harness.ctx, harness.editor, &harness.app.tabs[0].view),
                Some((close, close + 1)),
                "{event:?}: the selection is the bracket"
            );
            let cut = event == Event::Cut;
            harness.frame(vec![event], Modifiers::NONE);
            harness.frame(vec![], Modifiers::NONE);
            assert_eq!(harness.copied, ["}".to_owned()], "cut: {cut}");
            let mut expected = BRACES.to_owned();
            if cut {
                expected.remove(BRACES.find("}\nfn b").expect("bracket"));
            }
            assert_eq!(harness.text(), expected, "cut: {cut}");
        }
        Ok(())
    }

    /// Review of #48: with only the visible `}` of a fold selected, unfolding with the
    /// keyboard keeps the selection on the bracket, so a cut afterwards takes the bracket
    /// alone.
    #[test]
    fn unfolding_keeps_a_selection_of_the_closing_bracket() -> io::Result<()> {
        let mut harness = folded(BRACES)?;
        let close = offset_of(BRACES, "}\nfn b");
        jump(&mut harness, close, close + 1);
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        harness.frame(vec![key(Key::Plus, command)], command);
        harness.frame(vec![], Modifiers::NONE);
        assert!(display(&harness).is_none(), "unfolded");
        assert_eq!(
            super::editor_selection(&harness.ctx, harness.editor, &harness.app.tabs[0].view),
            Some((close, close + 1))
        );
        harness.frame(vec![Event::Cut], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.copied, ["}".to_owned()]);
        Ok(())
    }

    /// Review of #48: a fold closed before the language server reported blocks that
    /// leave its header out keeps its arrow, and the arrow still opens it.
    #[test]
    fn a_closed_fold_keeps_its_arrow_when_the_server_omits_its_block() -> io::Result<()> {
        let mut harness = folded(BRACES)?;
        let tab = &mut harness.app.tabs[0];
        let report = crate::folding::from_ranges(&tab.text, &[(4, 6)]);
        tab.view.report(&tab.text, report);
        harness.frame(vec![], Modifiers::NONE);
        harness.step = 0.05;
        let (origin, _) = harness.origin();
        harness.click(origin + egui::vec2(-12.0, 0.0), Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert!(display(&harness).is_none(), "the arrow opened the fold");
        Ok(())
    }

    /// Review of #48: with line numbers off, a click on the breakpoint dot of a foldable
    /// header sets the breakpoint and does not fold the block.
    #[test]
    fn the_breakpoint_dot_is_not_the_fold_arrow_without_line_numbers() -> io::Result<()> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        harness.app.preferences.line_numbers = false;
        harness.frame(vec![], Modifiers::NONE);
        harness.step = 0.05;
        let (origin, _) = harness.origin();
        let width = super::gutter_width(false, harness.app.preferences.font_size);
        // The origin is 4 points into the text, which starts 2 points and the item
        // spacing right of the gutter; the dot is `BREAKPOINT_X` into the gutter.
        let spacing = harness.ctx.global_style().spacing.item_spacing.x;
        let dot = origin + egui::vec2(-4.0 - 2.0 - spacing - width + super::BREAKPOINT_X, 0.0);
        harness.click(dot, Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert!(display(&harness).is_none(), "nothing folded");
        assert_eq!(harness.app.debugger.lines(Path::new("main.rs")), [0]);
        Ok(())
    }

    const REQUESTS: &str = "### One\nGET http://127.0.0.1:1/a\nAccept: x\n\n### Two\nQUERY http://127.0.0.1:1/b\n\n{}\n";

    #[test]
    fn http_files_have_their_own_grammar_and_a_play_mark_per_request() -> io::Result<()> {
        let harness = Harness::with_file(
            REQUESTS,
            egui::os::OperatingSystem::Nix,
            Path::new("api.http"),
        )?;
        let tab = &harness.app.tabs[0];
        let set = file_syntax_set(&harness.app.syntax, &tab.relative);
        assert_eq!(syntax_for(set, &tab.relative).name, "HTTP Request");
        let colors = |row: usize| -> Vec<_> {
            let runs = &tab.highlight.as_ref().expect("highlighted tab").rows[row];
            runs.iter().map(|run| run.color).collect()
        };
        // The separator, the method and URL, and a header are not all one color.
        assert!(colors(1).windows(2).any(|pair| pair[0] != pair[1]));
        assert!(colors(2).windows(2).any(|pair| pair[0] != pair[1]));
        let marks = crate::gutter::marks(&harness.app, tab);
        let lines: Vec<_> = marks.iter().map(|mark| mark.line).collect();
        assert_eq!(lines, [1, 5]);
        assert!(
            marks
                .iter()
                .all(|mark| mark.glyph == "▶" && mark.color == pal().green)
        );
        Ok(())
    }

    #[test]
    fn clicking_a_play_mark_sends_that_request() -> io::Result<()> {
        let mut harness = Harness::with_file(
            REQUESTS,
            egui::os::OperatingSystem::Nix,
            Path::new("api.http"),
        )?;
        harness.frame(vec![], Modifiers::NONE);
        harness.step = 0.05;
        let (origin, row) = harness.origin();
        let spacing = harness.ctx.global_style().spacing.item_spacing.x;
        // The mark of the second request, on line 5, after its number.
        let mark = origin + egui::vec2(-4.0 - 2.0 - spacing - 16.0 - 8.5, row * 5.0);
        harness.click(mark, Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert!(
            harness.app.http.job.is_some(),
            "{:?}",
            harness.app.http.result
        );
        assert!(
            harness.app.http.result.starts_with("Two"),
            "{}",
            harness.app.http.result
        );
        assert_eq!(
            harness.app.debugger.lines(Path::new("api.http")),
            Vec::<usize>::new()
        );
        Ok(())
    }

    #[test]
    fn a_http_file_is_formatted_without_a_language_server() -> io::Result<()> {
        let mut harness = Harness::with_file(
            "get   http://127.0.0.1:1/a  \naccept:x\n",
            egui::os::OperatingSystem::Nix,
            Path::new("api.http"),
        )?;
        harness
            .app
            .request(Operation::Format, &harness.ctx.clone(), false);
        assert_eq!(
            harness.app.tabs[0].text,
            "GET http://127.0.0.1:1/a\naccept: x\n"
        );
        Ok(())
    }

    fn editor_height(harness: &Harness) -> f32 {
        harness
            .ctx
            .read_response(harness.editor)
            .expect("editor laid out")
            .rect
            .height()
    }

    /// Issue #30: with wrapping on a long line continues on further rows; off, it keeps one.
    #[test]
    fn wrapping_continues_a_long_line_on_more_rows() -> io::Result<()> {
        let text = format!("{}\nnext\n", "word ".repeat(80));
        let mut harness = Harness::new(&text, egui::os::OperatingSystem::Nix)?;
        let row = harness.app.preferences.row_height();
        let plain = editor_height(&harness);
        assert!((plain - row * 3.0).abs() < 6.0, "three lines, one row each");
        harness.app.preferences.wrap = true;
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert!(
            editor_height(&harness) >= plain + row,
            "the long line takes more rows"
        );
        harness.app.preferences.wrap = false;
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert!((editor_height(&harness) - plain).abs() < 1.0);
        Ok(())
    }

    /// Issue #30: a click below a wrapped line's first row, in the gutter, still hits it.
    #[test]
    fn wrapped_rows_keep_the_gutter_in_step_with_the_lines() -> io::Result<()> {
        let text = format!("{}\nnext\n", "word ".repeat(80));
        let mut harness = Harness::new(&text, egui::os::OperatingSystem::Nix)?;
        harness.app.preferences.wrap = true;
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        harness.step = 0.05;
        let (origin, row) = harness.origin();
        let width = super::gutter_width(true, harness.app.preferences.font_size);
        let spacing = harness.ctx.global_style().spacing.item_spacing.x;
        // The second line starts after the long line's wrapped rows.
        let rows = (editor_height(&harness) / row).round() - 2.0;
        assert!(rows >= 2.0, "the long line wrapped");
        let dot = origin
            + egui::vec2(
                -4.0 - 2.0 - spacing - width + super::BREAKPOINT_X,
                row * rows,
            );
        harness.click(dot, Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.app.debugger.lines(Path::new("main.rs")), [1]);
        Ok(())
    }

    /// Review of #30: with wrapping on, an Alt+drag rectangle is placed by line, not by row.
    #[test]
    fn a_column_drag_after_a_wrapped_line_selects_the_lines_under_the_pointer() -> io::Result<()> {
        let long = "word ".repeat(80);
        let text = format!("{long}\nab\ncd\nef\n");
        let mut harness = Harness::new(&text, egui::os::OperatingSystem::Nix)?;
        harness.app.preferences.wrap = true;
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        harness.step = 0.05;
        let (origin, row) = harness.origin();
        let wrapped = (editor_height(&harness) / row).round() - 4.0;
        assert!(wrapped >= 2.0, "the long line wrapped");
        let start = origin + egui::vec2(0.0, row * wrapped);
        let end = start + egui::vec2(harness.char_width(), row);
        harness.drag(PointerButton::Primary, start, end, Modifiers::ALT);
        let first = long.chars().count() + 1;
        let mut heads: Vec<(usize, usize)> = harness
            .app
            .carets
            .list()
            .iter()
            .map(|caret| (caret.anchor, caret.head))
            .collect();
        heads.sort_unstable();
        assert_eq!(heads, [(first, first + 1), (first + 3, first + 4)]);
        Ok(())
    }

    /// Review of #30: the jump chord is left alone where there is no pair to jump to.
    #[test]
    fn the_jump_chord_is_not_taken_without_a_pair() -> io::Result<()> {
        let mut harness = Harness::new("f(a, (b))\n", egui::os::OperatingSystem::Nix)?;
        harness.app.tabs[0].jump_to(3);
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        let chord = Modifiers::CTRL | Modifiers::SHIFT;
        let mut seen = false;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            time: Some(harness.time + 1.0),
            events: vec![egui::Event::ModifiersChanged(chord), key(Key::M, chord)],
            ..Default::default()
        };
        let (app, editor) = (&mut harness.app, harness.editor);
        let _output = harness.ctx.run_ui_quiet(input, |ui| {
            let ctx = &ui.ctx().clone();
            ctx.memory_mut(|memory| memory.request_focus(editor));
            app.workbench(ui);
            seen = ctx.input(|input| input.key_pressed(Key::M));
        });
        assert!(seen, "the key is still there for anything else");
        Ok(())
    }

    fn jump_keys(harness: &mut Harness, key_name: Key, modifiers: Modifiers) {
        harness.frame(vec![key(key_name, modifiers)], modifiers);
        harness.frame(vec![], Modifiers::NONE);
    }

    /// Issue #30: the `VS Code` and `IntelliJ` keys move the caret across a bracket pair and back.
    #[test]
    fn the_jump_keys_move_to_the_matching_bracket_and_back() -> io::Result<()> {
        let mut harness = Harness::new("f(a, (b))\n", egui::os::OperatingSystem::Nix)?;
        harness.app.tabs[0].jump_to(1);
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.app.tabs[0].cursor, 1);
        let code = Modifiers::COMMAND | Modifiers::SHIFT;
        jump_keys(&mut harness, Key::Backslash, code);
        assert_eq!(harness.app.tabs[0].cursor, 9, "after the closing bracket");
        jump_keys(&mut harness, Key::Backslash, code);
        assert_eq!(harness.app.tabs[0].cursor, 1, "back before the opening one");
        let idea = Modifiers::CTRL | Modifiers::SHIFT;
        jump_keys(&mut harness, Key::M, idea);
        assert_eq!(harness.app.tabs[0].cursor, 9);
        Ok(())
    }

    /// Issue #30: a caret that is not next to a bracket stays where it is.
    #[test]
    fn the_jump_keys_do_nothing_away_from_brackets() -> io::Result<()> {
        let mut harness = Harness::new("f(a, (b))\n", egui::os::OperatingSystem::Nix)?;
        harness.app.tabs[0].jump_to(3);
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        jump_keys(
            &mut harness,
            Key::Backslash,
            Modifiers::COMMAND | Modifiers::SHIFT,
        );
        assert_eq!(harness.app.tabs[0].cursor, 3);
        Ok(())
    }

    /// Review of #48: a breakpoint hidden in a fold shows on the header; clicking that dot
    /// opens the fold to show it instead of adding a breakpoint on the header.
    #[test]
    fn a_click_on_a_hidden_breakpoint_opens_its_fold() -> io::Result<()> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        harness.app.toggle_breakpoint(Path::new("main.rs"), 1);
        let tab = &mut harness.app.tabs[0];
        assert!(tab.view.toggle(&tab.text, 0));
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        harness.step = 0.05;
        let (origin, _) = harness.origin();
        harness.click(origin + egui::vec2(-45.0, 0.0), Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.app.debugger.lines(Path::new("main.rs")), [1]);
        assert!(display(&harness).is_none(), "the fold opened");
        Ok(())
    }

    /// Review of #48: typing and undo in one frame of a freshly focused document undo the
    /// typing, in the order they came.
    #[test]
    fn typing_then_undo_in_one_frame_undoes_the_typing() -> io::Result<()> {
        let text = "fn a() {}\n";
        let mut harness = Harness::new(text, egui::os::OperatingSystem::Nix)?;
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        harness.frame(vec![Event::Text("x".into()), key(Key::Z, command)], command);
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        assert_eq!(harness.text(), text);
        Ok(())
    }

    /// Review of #48: with a word selected below a fold, typing and then Cut in one frame
    /// replace the word, and the cut finds nothing selected, as without a fold.
    #[test]
    fn typing_then_cut_in_one_frame_cuts_after_the_typing() -> io::Result<()> {
        let mut harness = folded(BRACES)?;
        let word = offset_of(BRACES, "b()");
        jump(&mut harness, word, word + 1);
        harness.frame(vec![Event::Text("x".into()), Event::Cut], Modifiers::NONE);
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        assert!(harness.copied.is_empty(), "{:?}", harness.copied);
        assert_eq!(harness.text(), BRACES.replace("fn b()", "fn x()"));
        Ok(())
    }

    /// Review of #48: carets that move in the frame that changed the text (an edit or an
    /// undo) move over the lines on display after the change, not the ones before it.
    #[test]
    fn an_edit_and_a_move_in_one_frame_use_the_lines_after_the_edit() -> io::Result<()> {
        let text = "p\nq\nfn a() {\n    x();\n}\nr\n";
        let mut harness = Harness::new(text, egui::os::OperatingSystem::Nix)?;
        let tab = &mut harness.app.tabs[0];
        assert!(tab.view.toggle(&tab.text, 2));
        harness.frame(vec![], Modifiers::NONE);
        jump(&mut harness, 0, 0);
        assert!(harness.app.carets.toggle_caret(2));
        // The added caret is the primary one, and the text edit shows it, as after a click.
        let view = &harness.app.tabs[0].view;
        super::set_editor_selection(&harness.ctx, harness.editor, view, 2, 2);
        harness.app.carets.saw(text);
        // A line break at both carets moves the fold two lines down; the caret on `q`
        // then steps down to the header, which is on display, not into the body.
        harness.frame(
            vec![
                Event::Paste("\n".into()),
                key(Key::ArrowDown, Modifiers::NONE),
            ],
            Modifiers::NONE,
        );
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        assert_eq!(harness.text(), "\np\n\nq\nfn a() {\n    x();\n}\nr\n");
        assert!(display(&harness).is_some(), "still folded");
        let header = offset_of(harness.text(), "fn a");
        let heads: Vec<usize> = harness.app.carets.list().iter().map(|c| c.head).collect();
        assert!(heads.contains(&header), "{heads:?}");
        Ok(())
    }

    /// Review of #48: the folding shortcuts take ⌘/Ctrl − and = only in the focused
    /// editor; elsewhere they still zoom, and ⌘/Ctrl 0 resets the zoom.
    #[test]
    fn keyboard_zoom_works_outside_the_editor() -> io::Result<()> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        harness.frame(vec![key(Key::Minus, command)], command);
        harness.frame(vec![], Modifiers::NONE);
        assert!(display(&harness).is_some(), "the editor folds");
        assert!((harness.ctx.zoom_factor() - 1.0).abs() < 1e-3);
        let editor = harness.editor;
        harness
            .ctx
            .memory_mut(|memory| memory.surrender_focus(editor));
        harness.frame_focused(vec![key(Key::Equals, command)], command, false);
        // The zoom takes effect in the next frame.
        harness.frame_focused(vec![], Modifiers::NONE, false);
        assert!((harness.ctx.zoom_factor() - 1.1).abs() < 1e-3);
        harness.frame_focused(vec![key(Key::Num0, command)], command, false);
        // The zoom takes effect in the next frame.
        harness.frame_focused(vec![], Modifiers::NONE, false);
        assert!((harness.ctx.zoom_factor() - 1.0).abs() < 1e-3);
        assert!(display(&harness).is_some(), "the folds stay");
        Ok(())
    }

    /// Review of #48: ⌘/Ctrl = opens the block at the caret and, as Shift makes `+` on
    /// many keyboards, ⌘/Ctrl ⇧ = (or a `+` typed with Shift) opens all; the labels say so.
    #[test]
    fn the_unfold_shortcuts_do_what_their_labels_say() -> io::Result<()> {
        for locale in ["en", "pl"] {
            let one = t!("editor.menu.fold.expand", locale = locale);
            let all = t!("editor.menu.fold.expand_all", locale = locale);
            assert!(one.contains("Ctrl+=)"), "{one}");
            assert!(all.contains("Ctrl+Shift+=)"), "{all}");
        }
        let text = "fn a() {\n    1\n}\nfn b() {\n    2\n}\n";
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        let mut harness = Harness::new(text, egui::os::OperatingSystem::Nix)?;
        let tab = &mut harness.app.tabs[0];
        assert!(tab.view.run(&tab.text, 0, FoldCommand::CollapseAll));
        harness.frame(vec![], Modifiers::NONE);
        jump(&mut harness, 0, 0);
        harness.frame(vec![key(Key::Equals, command)], command);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(
            display(&harness).as_deref(),
            Some("fn a() {\n    1\n}\nfn b() {}\n")
        );
        let shifted = command | Modifiers::SHIFT;
        let tab = &mut harness.app.tabs[0];
        assert!(tab.view.run(&tab.text, 0, FoldCommand::CollapseAll));
        harness.frame(vec![key(Key::Plus, shifted)], shifted);
        harness.frame(vec![], Modifiers::NONE);
        assert!(display(&harness).is_none(), "all open");
        Ok(())
    }

    /// Review of #48: deleting the folded header's line leaves the caret where
    /// `delete_lines` put it, opening what hides it, so typing goes there.
    #[test]
    fn deleting_a_folded_header_line_keeps_the_caret_of_the_edit() -> io::Result<()> {
        let text = "before\nfn f() {\n    body();\n}\nafter\n";
        let mut harness = Harness::new(text, egui::os::OperatingSystem::Nix)?;
        let tab = &mut harness.app.tabs[0];
        assert!(tab.view.toggle(&tab.text, 1));
        harness.frame(vec![], Modifiers::NONE);
        let header = offset_of(text, "fn f");
        jump(&mut harness, header, header);
        let delete = Modifiers::COMMAND | Modifiers::CTRL | Modifiers::SHIFT;
        harness.frame(vec![key(Key::K, delete)], delete);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.text(), "before\n    body();\n}\nafter\n");
        type_text(&mut harness, "Z");
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.text(), "before\nZ    body();\n}\nafter\n");
        Ok(())
    }

    fn folding_request(server: &str, sent: Instant) -> crate::Request {
        crate::Request {
            id: 7,
            operation: Operation::FoldingRange,
            path: Path::new("main.rs").to_path_buf(),
            changes: 0,
            cursor: 0,
            server: server.to_owned(),
            sent,
        }
    }

    #[cfg(unix)]
    fn folding_pending_in(app: &App) -> bool {
        app.requests
            .iter()
            .any(|request| request.operation == Operation::FoldingRange)
    }

    fn folding_pending(harness: &Harness) -> bool {
        harness
            .app
            .requests
            .iter()
            .any(|request| request.operation == Operation::FoldingRange)
    }

    /// Review of #48: a folding request of a closed tab is forgotten, so its answer
    /// cannot land in a tab opened again for the same file with a new text.
    #[test]
    fn closing_a_tab_forgets_its_folding_request() -> io::Result<()> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        harness
            .app
            .requests
            .push(folding_request("rust", Instant::now()));
        harness.app.close_tab(0);
        assert!(!folding_pending(&harness));
        Ok(())
    }

    /// Review of #48: a folding request does not wait forever for a server that never
    /// answers.
    #[test]
    fn a_folding_request_without_an_answer_expires() -> io::Result<()> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        let long_ago = Instant::now()
            .checked_sub(Duration::from_secs(60))
            .expect("a minute ago");
        harness.app.requests.push(folding_request("rust", long_ago));
        harness.app.ask_for_folding(&harness.ctx.clone(), 0);
        assert!(!folding_pending(&harness), "no answer for a minute");
        Ok(())
    }

    /// Review of #48: a folding request ends with its server: one that is forgotten takes
    /// its requests along.
    #[cfg(unix)]
    #[test]
    fn a_folding_request_ends_with_its_server() -> io::Result<()> {
        let mut harness = with_silent_server()?;
        let key = harness
            .app
            .clients
            .keys()
            .next()
            .cloned()
            .expect("the server");
        harness
            .app
            .requests
            .push(folding_request(&key, Instant::now()));
        assert!(harness.app.forget_server(&key).is_some());
        assert!(!folding_pending(&harness), "the server is gone");
        Ok(())
    }

    /// Review of #48: pasting over a selection of the closing bracket alone replaces the
    /// bracket, while Delete at the collapse point and typing in one frame leave the typed
    /// text on the header.
    #[test]
    fn a_paste_replaces_a_selected_bracket_and_typing_after_delete_stays_on_the_header()
    -> io::Result<()> {
        let close = offset_of(BRACES, "}\nfn b");
        let mut harness = folded(BRACES)?;
        jump(&mut harness, close, close + 1);
        harness.frame(vec![Event::Paste("X".into())], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.text(), BRACES.replacen("}\nfn b", "X\nfn b", 1));
        let mut harness = folded(BRACES)?;
        let header_end = offset_of(BRACES, "{\n") + 1;
        jump(&mut harness, header_end, header_end);
        harness.frame(
            vec![key(Key::Delete, Modifiers::NONE), Event::Text("X".into())],
            Modifiers::NONE,
        );
        harness.frame(vec![], Modifiers::NONE);
        let expected = BRACES
            .replacen("fn a() {\n", "fn a() {X\n", 1)
            .replacen("}\nfn b", "\nfn b", 1);
        assert_eq!(harness.text(), expected);
        Ok(())
    }

    /// Review of #48: selecting the closing bracket with Shift+Right and pasting in the
    /// same frame replaces the bracket, after the hidden text.
    #[test]
    fn selecting_the_bracket_and_pasting_in_one_frame_replaces_it() -> io::Result<()> {
        let close = offset_of(BRACES, "}\nfn b");
        let mut harness = folded(BRACES)?;
        jump(&mut harness, close, close);
        harness.frame(
            vec![
                key(Key::ArrowRight, Modifiers::SHIFT),
                Event::Paste("X".into()),
            ],
            Modifiers::SHIFT,
        );
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        assert_eq!(harness.text(), BRACES.replacen("}\nfn b", "X\nfn b", 1));
        Ok(())
    }

    /// Review of #48: with the closing bracket selected, Delete and typing in the same
    /// frame are two edits: the bracket goes, and the typed text lands where the caret
    /// then is, on the header.
    #[test]
    fn deleting_a_selected_bracket_and_typing_in_one_frame_types_on_the_header() -> io::Result<()> {
        let close = offset_of(BRACES, "}\nfn b");
        let mut harness = folded(BRACES)?;
        jump(&mut harness, close, close + 1);
        harness.frame(
            vec![key(Key::Delete, Modifiers::NONE), Event::Text("X".into())],
            Modifiers::NONE,
        );
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        let expected = BRACES
            .replacen("fn a() {\n", "fn a() {X\n", 1)
            .replacen("}\nfn b", "\nfn b", 1);
        assert_eq!(harness.text(), expected);
        Ok(())
    }

    /// The x of a click on the first row of `BRACES`, folded, that puts the caret at the
    /// real offset, looking from the left or from the right. Each try starts afresh,
    /// since a click on the fold's marker opens it.
    fn x_of(real: usize, from_right: bool) -> io::Result<Option<f32>> {
        for step in 0..160 {
            let mut harness = folded(BRACES)?;
            harness.step = 0.05;
            let (origin, _) = harness.origin();
            let step = if from_right { 159 - step } else { step };
            let x = origin.x + step as f32 * 2.0;
            harness.click(egui::pos2(x, origin.y), Modifiers::NONE);
            if display(&harness).is_some() && harness.app.tabs[0].cursor == real {
                return Ok(Some(x));
            }
        }
        Ok(None)
    }

    /// Review of #48: a drag that selects the closing bracket and a paste in the same
    /// frame replace the bracket, as with the keyboard.
    #[test]
    fn dragging_over_the_bracket_and_pasting_in_one_frame_replaces_it() -> io::Result<()> {
        let close = offset_of(BRACES, "}\nfn b");
        // A caret at the collapse point is at the end of the header in the real text.
        let header_end = offset_of(BRACES, "{\n") + 1;
        let before = x_of(header_end, false)?.expect("the collapse point");
        let after = x_of(close + 1, true)?.expect("after the bracket");
        let mut harness = folded(BRACES)?;
        harness.step = 0.05;
        let (origin, _) = harness.origin();
        let (from, to) = (egui::pos2(before, origin.y), egui::pos2(after, origin.y));
        harness.frame(vec![Event::PointerMoved(from)], Modifiers::NONE);
        harness.frame(
            vec![button(PointerButton::Primary, from, true, Modifiers::NONE)],
            Modifiers::NONE,
        );
        harness.frame(
            vec![Event::PointerMoved(to), Event::Paste("X".into())],
            Modifiers::NONE,
        );
        harness.frame(
            vec![button(PointerButton::Primary, to, false, Modifiers::NONE)],
            Modifiers::NONE,
        );
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        assert_eq!(harness.text(), BRACES.replacen("}\nfn b", "X\nfn b", 1));
        Ok(())
    }

    /// Review of #48: events held back for the next frame belong to the document they
    /// came in: an undo typed in one tab never runs in another one opened before the
    /// next frame.
    #[test]
    fn held_back_events_stay_with_their_document() -> io::Result<()> {
        let mut harness = Harness::new("a\n", egui::os::OperatingSystem::Nix)?;
        let root = harness
            .app
            .workspace
            .as_ref()
            .expect("project")
            .root()
            .to_path_buf();
        fs::write(root.join("b.rs"), "b\n")?;
        harness.app.open_tab(Path::new("b.rs"));
        let b = harness.app.active.expect("b is open");
        harness.editor = editor_id(Some(&root), Path::new("b.rs"));
        harness.frame(vec![], Modifiers::NONE);
        type_text(&mut harness, "y");
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        let typed = harness.app.tabs[b].text.clone();
        assert_ne!(typed, "b\n", "typed in b");
        harness.app.select(0);
        harness.editor = editor_id(Some(&root), Path::new("main.rs"));
        harness.frame(vec![], Modifiers::NONE);
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        harness.frame(vec![Event::Text("x".into()), key(Key::Z, command)], command);
        // Ctrl+Z waits for the next frame; the user is in `b.rs` by then.
        harness.app.select(b);
        harness.editor = editor_id(Some(&root), Path::new("b.rs"));
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        assert_eq!(
            harness.app.tabs[b].text, typed,
            "b's own history is untouched"
        );
        Ok(())
    }

    /// Review of #48: select all and copy in the same frame copy the real text, hidden
    /// bodies included, not the text on display.
    #[test]
    fn select_all_and_copy_in_one_frame_copy_the_real_text() -> io::Result<()> {
        let mut harness = folded(BRACES)?;
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        harness.frame(vec![key(Key::A, command), Event::Copy], command);
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        assert_eq!(harness.copied, [BRACES.to_owned()]);
        Ok(())
    }

    /// Review of #48: a paste at carets on the first and last lines of a file with many
    /// folds keeps every fold without looking each one up again in the whole text.
    #[test]
    fn carets_far_apart_keep_many_folds_without_relocating_them() -> io::Result<()> {
        let text: String = (0..3000)
            .map(|i| format!("fn f{i}() {{\n    {i};\n}}\n"))
            .collect();
        let text = format!("top\n{text}end");
        let mut harness = Harness::new(&text, egui::os::OperatingSystem::Nix)?;
        let tab = &mut harness.app.tabs[0];
        assert!(tab.view.run(&tab.text, 0, FoldCommand::CollapseAll));
        harness.frame(vec![], Modifiers::NONE);
        jump(&mut harness, 0, 0);
        let end = text.chars().count();
        assert!(harness.app.carets.toggle_caret(end));
        let view = &harness.app.tabs[0].view;
        super::set_editor_selection(&harness.ctx, harness.editor, view, end, end);
        harness.app.carets.saw(&text);
        let started = Instant::now();
        harness.frame(vec![Event::Paste("\n".into())], Modifiers::NONE);
        let took = started.elapsed();
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.text(), format!("\n{text}\n"));
        let shown = display(&harness).expect("still folded");
        assert_eq!(shown.matches("{}").count(), 3000, "every fold is kept");
        assert!(took < Duration::from_secs(2), "{took:?}");
        Ok(())
    }

    /// Review of #48: on macOS Ctrl+H deletes like Backspace; with only the visible `}`
    /// selected, Ctrl+H and typing in one frame are two edits, and the typed text lands on
    /// the header where the caret then is.
    #[test]
    fn ctrl_h_and_typing_in_one_frame_stay_two_edits_on_macos() -> io::Result<()> {
        let close = offset_of(BRACES, "}\nfn b");
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Mac)?;
        let tab = &mut harness.app.tabs[0];
        assert!(tab.view.toggle(&tab.text, 0));
        harness.frame(vec![], Modifiers::NONE);
        jump(&mut harness, close, close + 1);
        harness.frame(
            vec![key(Key::H, Modifiers::CTRL), Event::Text("X".into())],
            Modifiers::CTRL,
        );
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        let expected = BRACES
            .replacen("fn a() {\n", "fn a() {X\n", 1)
            .replacen("}\nfn b", "\nfn b", 1);
        assert_eq!(harness.text(), expected);
        Ok(())
    }

    /// Review of #48: an error answer to a folding request leaves the text to be asked
    /// about again; only a result, even an empty one, ends the asking.
    #[test]
    fn a_folding_error_is_asked_again() -> io::Result<()> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        let tab = &mut harness.app.tabs[0];
        tab.view.blocks(&tab.text);
        assert!(tab.view.report_pending());
        let request = folding_request("rust", Instant::now());
        let error = serde_json::json!({"id": 7, "error": {"code": -32801, "message": "busy"}});
        harness.app.folding_arrived(&request, &error);
        assert!(harness.app.tabs[0].view.report_pending(), "still to ask");
        let empty = serde_json::json!({"id": 7, "result": []});
        harness.app.folding_arrived(&request, &empty);
        assert!(!harness.app.tabs[0].view.report_pending(), "answered");
        Ok(())
    }

    /// Runs `ask_for_folding` for the first tab in a pass of a context of its own, and
    /// returns when that pass asked to be woken. The project's background work holds the
    /// harness's context and asks it for an immediate repaint whenever it finishes, which
    /// would hide the delay asked for here.
    fn folding_wake(app: &mut App) -> Duration {
        let quiet = Context::default();
        // A context's first passes ask for the next one at once; egui 0.36 needs three.
        for _ in 0..3 {
            let _ = quiet.run_ui_quiet(egui::RawInput::default(), |_| {});
        }
        let output = quiet.run_ui_quiet(egui::RawInput::default(), |ui| {
            let ctx = &ui.ctx().clone();
            app.ask_for_folding(ctx, 0);
        });
        output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
    }

    /// Review of #48: while a folding request waits, a frame is due when it expires, so
    /// it is asked again even if nothing else happens.
    #[test]
    fn a_waiting_folding_request_wakes_the_app_when_it_expires() -> io::Result<()> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        harness
            .app
            .requests
            .push(folding_request("rust", Instant::now()));
        let delay = folding_wake(&mut harness.app);
        assert!(delay <= Duration::from_secs(10), "{delay:?}");
        assert!(delay > Duration::from_secs(8), "{delay:?}");
        Ok(())
    }

    /// Review of #48: a folding request sent in this very pass also wakes the app when
    /// it expires, not only one that was already waiting. A server that never answers
    /// (`sleep`, so Unix only) stands in for a silent one.
    #[cfg(unix)]
    #[test]
    fn a_folding_request_just_sent_wakes_the_app_when_it_expires() -> io::Result<()> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        let app = &mut harness.app;
        app.custom_lsp = true;
        let root = app.workspace.as_ref().map(|w| w.root().to_path_buf());
        let root = root.expect("a project");
        let command = vec!["sleep".to_owned(), "60".to_owned()];
        if let Some(workspace) = app.workspace.as_mut() {
            workspace
                .settings
                .language_servers
                .insert("rust".to_owned(), command.clone());
        }
        let mut client =
            crate::language::Client::start(&root, "rust", &command, harness.ctx.clone())?;
        client.ready = true;
        client.capabilities = serde_json::json!({"foldingRangeProvider": true});
        app.clients.insert("rust".to_owned(), client);
        let tab = &mut app.tabs[0];
        tab.view.blocks(&tab.text);
        app.completion.last_edit = Instant::now()
            .checked_sub(Duration::from_secs(5))
            .expect("five seconds ago");
        assert!(!folding_pending_in(app), "nothing is waiting yet");
        let delay = folding_wake(app);
        assert!(folding_pending_in(app), "the request was sent");
        assert!(delay <= Duration::from_secs(10), "{delay:?}");
        assert!(delay > Duration::from_secs(8), "{delay:?}");
        app.clients.clear();
        Ok(())
    }

    #[test]
    fn line_appearance_controls_change_the_painted_band() -> io::Result<()> {
        use crate::preferences::LineSpacing;
        let mut harness = Harness::new("one\ntwo", egui::os::OperatingSystem::Nix)?;
        for (spacing, enabled) in [
            (LineSpacing::Compact, true),
            (LineSpacing::Relaxed, true),
            (LineSpacing::Relaxed, false),
        ] {
            harness.app.preferences.line_spacing = spacing;
            harness.app.preferences.highlight_current_line = enabled;
            harness.frame(vec![], Modifiers::NONE);
            let app = &mut harness.app;
            let output = harness
                .ctx
                .run_ui_quiet(egui::RawInput::default(), |ui| app.workbench(ui));
            let height = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == pal().current_line => {
                    Some(rect.rect.height())
                }
                _ => None,
            });
            assert_eq!(height, enabled.then(|| app.preferences.row_height()));
        }
        Ok(())
    }

    /// Issue #122: the code sat high in the highlight of the caret's line.
    #[test]
    fn code_is_in_the_middle_of_the_current_line() -> io::Result<()> {
        for size in [11.0, 14.0, 16.0, 20.0, 24.0] {
            let mut harness = Harness::new(");\n", egui::os::OperatingSystem::Nix)?;
            harness.app.preferences.font_size = size;
            harness.frame(vec![], Modifiers::NONE);
            let app = &mut harness.app;
            let output = harness
                .ctx
                .run_ui_quiet(egui::RawInput::default(), |ui| app.workbench(ui));
            let shapes = || output.shapes.iter().map(|clipped| &clipped.shape);
            let band = shapes()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect) if rect.fill == pal().current_line => Some(rect.rect),
                    _ => None,
                })
                .expect("the highlight of the current line");
            let code = shapes()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text().starts_with(");") => {
                        let row = &text.galley.rows[0];
                        let ink = row.visuals.mesh_bounds;
                        Some(ink.translate(text.pos.to_vec2() + row.pos.to_vec2()))
                    }
                    _ => None,
                })
                .expect("the code");
            let off = code.center().y - band.center().y;
            // Glyphs and rows sit on whole pixels, and a glyph's box has a soft edge.
            assert!(off.abs() <= 1.5, "size {size}: {off} points off the middle");
        }
        Ok(())
    }

    /// Review of #48: turning the project's language servers on or off forgets the
    /// ranges the earlier servers reported, so the next ones are asked.
    #[test]
    fn changing_the_servers_forgets_their_folding_ranges() -> io::Result<()> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        let tab = &mut harness.app.tabs[0];
        tab.view.blocks(&tab.text);
        let ranges = crate::folding::from_ranges(&tab.text, &[(4, 6)]);
        tab.view.report(&tab.text, ranges);
        assert!(!tab.view.report_pending());
        harness.app.servers_changed();
        assert!(harness.app.tabs[0].view.report_pending());
        Ok(())
    }

    /// Review of #48: a reply settles a request only when the server that was asked
    /// sends it.
    #[test]
    fn a_reply_from_another_server_does_not_settle_a_request() -> io::Result<()> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        let tab = &mut harness.app.tabs[0];
        tab.view.blocks(&tab.text);
        harness
            .app
            .requests
            .push(folding_request("rust", Instant::now()));
        let reply = serde_json::json!({"id": 7, "result": [{"startLine": 4, "endLine": 6}]});
        harness.app.reply("other", 7, &reply);
        assert!(folding_pending(&harness), "still waiting for rust");
        assert!(harness.app.tabs[0].view.report_pending());
        harness.app.reply("rust", 7, &reply);
        assert!(!folding_pending(&harness));
        assert!(!harness.app.tabs[0].view.report_pending());
        Ok(())
    }

    /// Review of #48: a server that is not told about edits answers for an old text, so
    /// it is not asked for folding ranges.
    #[test]
    fn a_server_without_edits_is_not_asked_for_folding() {
        let capabilities = serde_json::json!({"foldingRangeProvider": true});
        assert!(crate::reports_folding_with(true, &capabilities, 1));
        assert!(!crate::reports_folding_with(true, &capabilities, 0));
        assert!(!crate::reports_folding_with(false, &capabilities, 2));
        let none = serde_json::json!({"foldingRangeProvider": false});
        assert!(!crate::reports_folding_with(true, &none, 2));
    }

    /// A harness whose language server for `main.rs` is `cat`: ready, reporting folding
    /// ranges, and never answering.
    #[cfg(unix)]
    fn with_silent_server() -> io::Result<Harness> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        harness.app.completion.last_edit = Instant::now()
            .checked_sub(Duration::from_secs(5))
            .expect("a moment ago");
        let root = harness
            .app
            .workspace
            .as_ref()
            .expect("project")
            .root()
            .to_path_buf();
        let (_, default) = language::server(Path::new("main.rs")).expect("rust has a server");
        let key = harness.app.server_key(Path::new("main.rs"), default[0]);
        let mut client =
            crate::language::Client::start(&root, &key, &["cat".to_owned()], harness.ctx.clone())?;
        client.ready = true;
        client.sync_kind = 1;
        client.capabilities = serde_json::json!({"foldingRangeProvider": true});
        harness.app.clients.insert(key, client);
        Ok(harness)
    }

    /// Review of #48: when the text was asked about a moment ago (an error came back),
    /// the next question waits a while, and a frame is due when it may be asked; without
    /// a server to ask, nothing wakes the app.
    #[cfg(unix)]
    #[test]
    fn a_folding_retry_wakes_the_app_when_it_is_due() -> io::Result<()> {
        let mut alone = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        alone.app.completion.last_edit = Instant::now()
            .checked_sub(Duration::from_secs(5))
            .expect("a moment ago");
        let tab = &mut alone.app.tabs[0];
        tab.view.blocks(&tab.text);
        assert!(tab.view.ask_due());
        assert_eq!(
            folding_wake(&mut alone.app),
            Duration::MAX,
            "no server, no wakeups"
        );
        let mut harness = with_silent_server()?;
        let tab = &mut harness.app.tabs[0];
        tab.view.blocks(&tab.text);
        assert!(tab.view.ask_due(), "asked now");
        assert!(tab.view.report_pending());
        let delay = folding_wake(&mut harness.app);
        assert!(delay <= Duration::from_secs(3), "{delay:?}");
        assert!(delay > Duration::from_secs(2), "{delay:?}");
        Ok(())
    }
}

/// The gap a dragged tab would drop into, drawn as a line, and the move once it is dropped.
/// Near an edge of the strip the drag scrolls it. Returns `(from, to)` on a drop.
fn drag_tabs(
    ui: &Ui,
    rects: &[egui::Rect],
    dragging: Option<usize>,
    dropped: Option<usize>,
) -> Option<(usize, usize)> {
    let from = dragging.or(dropped)?;
    let pointer = ui.input(|input| input.pointer.interact_pos())?;
    let gap = rects
        .iter()
        .filter(|rect| rect.center().x < pointer.x)
        .count();
    let to = if gap > from { gap - 1 } else { gap };
    if dropped.is_some() {
        return (to != from).then_some((from, to));
    }
    let x = if gap == 0 {
        rects.first().map(egui::Rect::left)
    } else {
        rects.get(gap - 1).map(egui::Rect::right)
    }?;
    if to != from {
        ui.painter()
            .vline(x, rects[0].y_range(), Stroke::new(2.0_f32, pal().accent));
    }
    let view = ui.clip_rect();
    if pointer.x < view.left() + 32.0 {
        ui.scroll_with_delta(egui::vec2(16.0, 0.0));
    } else if pointer.x > view.right() - 32.0 {
        ui.scroll_with_delta(egui::vec2(-16.0, 0.0));
    }
    ui.ctx().request_repaint();
    None
}
