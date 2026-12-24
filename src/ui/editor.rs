mod replace;
mod view;
mod view_state;

pub(crate) use replace::replace_text;
pub use view::Layout;
use view::{
    Access, DiagnosticMark, DisplayLines, EditorMenuAction, EditorView, Menu, Scroll, blame_column,
    diagnostic_lines,
};
pub(crate) use view::{Edit, Look, Margin, TEXT_TOP, outline_match};
use view_state::Arrival;
pub(crate) use view_state::{Place, ViewState, carried};

use super::highlight::MapRun;
pub(crate) use super::highlight::{Highlight, Source};
use super::panes::{PaneButton, pane_buttons};
use crate::chrome::{paint_clipped, paint_icon, whole};
use crate::foldview::{Command as FoldCommand, FoldView};
use crate::panes::{Direction, PaneId};
use crate::undo::Snapshot;
use crate::{
    App, CCursor, CCursorRange, Color32, Context, Document, Duration, FontId, Frame, Instant, Key,
    Operation, Path, RichText, Stroke, SyntaxSet, Ui, Workspace,
    carets::{Caret, Carets},
    chrome, language, name, pal, preferences, search, suggest, tools,
};
use neruvik_editor::gutter::{self, ColorRole, Icon, Mark};

/// The space between the top of the scrolled area and the first line.
const SPACE_ABOVE: f32 = 12.0;

impl App {
    pub(crate) fn selected_text(&self, ctx: &Context) -> Option<String> {
        let tab = self.active.and_then(|index| self.tabs.get(index))?;
        if let Some(large) = &tab.large {
            return large.selected_text();
        }
        let id = view_id(self.workspace.as_ref().map(Workspace::root), tab);
        let (anchor, head) = editor_selection(ctx, id, &tab.view.folds)?;
        let (a, b) = (anchor.min(head), anchor.max(head));
        (a != b).then(|| tab.text.chars().skip(a).take(b - a).collect())
    }

    pub(crate) fn workbench(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        egui::CentralPanel::default()
            .frame(Frame::new().fill(pal().base))
            .show(root, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if !self.preferences.wide_bottom_panel && self.bottom_panels(ui) {
                    self.tool_rect = None;
                    return;
                }
                if self.tabs.is_empty() && self.tools.is_empty() && self.open_problem.is_none() {
                    self.tool_rect = None;
                    self.empty_editor(ui, ctx);
                    return;
                }
                self.sync_panes();
                if self.panes_shown() {
                    self.tool_rect = None;
                    self.panes_ui(ui, ctx);
                    return;
                }
                // A message takes the room of all the panes.
                let actions = self.editor_tabs(ui, self.panes.focused());
                self.tool_ui(ui, ctx);
                self.apply_tab_actions(&actions, ctx);
            });
    }

    /// The tool in front, or why a file did not open.
    pub(super) fn tool_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        self.tool_rect = None;
        match self.tool {
            Some(tools::Tool::Elasticsearch) => self.elastic_workspace_ui(ui, ctx),
            Some(tools::Tool::Agent) => {
                Frame::new().fill(pal().agent).show(ui, |ui| {
                    self.agent_panel(ui, ctx);
                });
            }
            Some(tools::Tool::Settings) => self.settings_view(ui, ctx),
            Some(tools::Tool::HttpHistory) => self.http_history_ui(ui, ctx),
            Some(tools::Tool::Compare) => self.compare_ui(ui, ctx),
            Some(tools::Tool::Diff) if self.git.diff.is_some() => self.diff_ui(ui, ctx),
            Some(tools::Tool::HttpCompare) => self.http_compare_ui(ui),
            None if self.open_problem.is_some() => self.problem_card(ui, ctx),
            _ => {
                let mut rect = ui.available_rect_before_wrap();
                if self.panels.is_open(crate::tool_windows::Edge::Bottom) {
                    // Tool windows sit above the panels: keep clear of the dock's resize
                    // grab, which reaches a few points above its edge.
                    rect.max.y -= 6.0;
                }
                self.tool_rect = Some(rect);
                if self.tool.is_none() {
                    self.tool = self.tools.last().copied();
                }
            }
        }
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

    /// Does what was clicked in the tabs of the pane with the focus. The frame was drawn
    /// before it, so another one follows.
    pub(super) fn apply_tab_actions(&mut self, actions: &TabActions, ctx: &Context) {
        if *actions == TabActions::default() {
            return;
        }
        ctx.request_repaint();
        let &TabActions {
            select,
            close,
            search,
            tool_select,
            tool_close,
            reorder,
            split,
            preview_beside,
            close_pane,
            drag: _,
            tool_drag: _,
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
            if self.tool_focused().is_some() {
                self.tool = None;
            }
            self.select(index);
            self.persist_session();
        }
        match close {
            Some(FileClose::One(index)) => self.close_tab(index),
            Some(FileClose::All) => self.close_files(0..self.tabs.len()),
            None => {}
        }
        if let Some((index, direction)) = split {
            if let Some(index) = index {
                self.select(index);
            }
            self.split_pane(direction);
        }
        if let Some(index) = preview_beside {
            self.preview_beside(index, self.panes.focused());
        }
        if close_pane {
            self.close_pane(self.panes.focused());
        }
    }

    /// The run bar of files that Neruvik can execute: Elasticsearch, SQL and HTTP requests.
    pub(super) fn file_bar(&mut self, ui: &mut Ui, ctx: &Context, index: usize) {
        let extension = self.tabs[index]
            .relative
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default();
        match extension {
            "es" if self.preferences.elasticsearch_enabled => {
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
            Some(
                EditorMenuAction::Reload | EditorMenuAction::SaveCopy | EditorMenuAction::OpenQuery,
            )
            | None => {}
        }
    }

    /// The text of a pane's tab with its gutter and minimap, and what follows an edit.
    pub(super) fn code_editor(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        (index, pane): (usize, PaneId),
        request: Option<Operation>,
    ) {
        let ready = self.prepare_editor(ctx, index, Place::Tab(pane));
        let show_map = self.preferences.minimap && ui.available_width() > 425.0;
        let minimap = show_map.then(|| minimap_rect(ui));
        let editor_right = minimap.map_or(ui.max_rect().right(), |rect| rect.left());
        let editor_top = ui.cursor().left_top();
        let look = Look {
            font: FontId::monospace(self.preferences.font_size),
            row_height: self.preferences.row_height(),
            margin: if self.preferences.line_numbers {
                Margin::Numbers
            } else {
                Margin::Marks
            },
            // Only where typing goes.
            current_line: self.preferences.highlight_current_line && pane == self.panes.focused(),
            wrap: self.preferences.wrap,
            decorations: &[],
            blanks: false,
        };
        let mut edit = Edit::default();
        ui.scope(|ui| {
            ui.set_max_width((editor_right - ui.cursor().left()).max(100.0));
            let mut area = egui::ScrollArea::both()
                .id_salt(ready.id)
                .auto_shrink([false, false]);
            if let Some(offset) = self.tabs[index].view.scroll_to.take() {
                area = area.vertical_scroll_offset(offset);
            }
            let shown = area.show(ui, |ui| {
                ui.add_space(SPACE_ABOVE);
                ui.horizontal_top(|ui| edit = self.draw_editor(ui, index, &ready, &look));
            });
            self.tabs[index].view.scrolled = shown.state.clamped_offset().y;
        });
        if let Some(rect) = minimap {
            self.minimap(ui, rect, index);
        }
        edit.request = edit.request.or(request);
        self.finish_editor(ctx, index, &ready, &edit, editor_top);
    }

    /// The map of the tab's text; a click goes to the line there.
    fn minimap(&mut self, ui: &mut Ui, rect: egui::Rect, index: usize) {
        let tab = &mut self.tabs[index];
        let rows = tab
            .view
            .highlight
            .as_ref()
            .map_or(&[][..], |highlight| highlight.rows.as_slice());
        let lines = DisplayLines(tab.view.folds.projection());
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
            ui.ctx().request_repaint();
        }
    }

    /// Makes `place` the document's current view, with its caret and folds brought up to date
    /// with the text; the id of its editor.
    fn enter_view(&mut self, ctx: &Context, index: usize, place: Place, beside: bool) -> egui::Id {
        let root = self.workspace.as_ref().map(Workspace::root);
        let tab = &mut self.tabs[index];
        let arrival = tab.view.show_in(place, &tab.text);
        let id = view_id(root, tab);
        refresh_folds(ctx, id, tab);
        // A view that was on screen all along keeps its selection while the text is the same.
        let kept = arrival == Arrival::Stayed || (beside && arrival == Arrival::Back);
        if !kept {
            let cursor = tab.view.cursor;
            reveal_offsets(ctx, id, tab, &[cursor]);
            set_editor_selection(ctx, id, &tab.view.folds, cursor, cursor);
        }
        id
    }

    /// The first part of a frame of the document's view in `place`: jumps and the keys that
    /// come before the text edit. Follow with [`Self::draw_editor`] and
    /// [`Self::finish_editor`].
    ///
    /// Several views can be drawn in a frame, of one document or of several, each from this
    /// to `finish_editor` before the next begins. The first is the one that commands act on:
    /// the current view of the active document. Another one becomes it by taking the keyboard.
    pub(crate) fn prepare_editor(&mut self, ctx: &Context, index: usize, place: Place) -> Ready {
        let pass = ctx.cumulative_pass_nr();
        let beside = (self.front_pass == Some(pass)).then(|| {
            let current = self.tabs[index].view.place;
            // The pane of the current view may have closed: this one takes its place.
            if self.has_place(index, current) {
                current
            } else {
                place
            }
        });
        if beside.is_none() {
            self.front_pass = Some(pass);
            self.tabs[index].view.leave_for(place);
        }
        let id = self.enter_view(ctx, index, place, beside.is_some());
        // A jump and the focus are for the view that commands act on.
        let jumped = beside.is_none() && self.take_jump(ctx, id, index);
        if beside.is_none() && std::mem::take(&mut self.focus_editor) {
            ctx.memory_mut(|mem| mem.request_focus(id));
        }
        let carets = self.caret_input(ctx, id, index, jumped);
        let indented = carets.changed || self.tab_key(ctx, id, index);
        let tab = &self.tabs[index];
        Ready {
            id,
            beside,
            ghost: self
                .ghost_text(index)
                .filter(|_| beside.is_none())
                .map(str::to_owned),
            marks: match place {
                Place::Tab(_) => self.gutter_marks(tab),
                Place::Compare => Vec::new(),
            },
            diagnostics: self.editor_diagnostics(tab),
            jump_bracket: Self::bracket_jump_requested(ctx, id),
            menu: Menu {
                trace: self.can_trace(index),
                service: crate::query_files::extension(&tab.relative),
                folds: matches!(place, Place::Tab(_)),
            },
            previous_cursor: tab.view.cursor,
            scroll: if jumped {
                Scroll::Line
            } else if carets.reveal {
                Scroll::Caret
            } else {
                Scroll::Stay
            },
            indented,
        }
    }

    /// Draws the view [`Self::prepare_editor`] made ready, from the top left corner of `ui`,
    /// which lays out from left to right.
    pub(crate) fn draw_editor(
        &mut self,
        ui: &mut Ui,
        index: usize,
        ready: &Ready,
        look: &Look<'_>,
    ) -> Edit {
        let tab = &mut self.tabs[index];
        let blame =
            blame_column(&self.blame, tab).filter(|_| !matches!(look.margin, Margin::Beside(..)));
        let blocks = tab.view.folds.blocks(&tab.text);
        let syntax_set = file_syntax_set(&self.syntax, &tab.relative);
        let view = EditorView {
            diagnostics: &ready.diagnostics,
            marks: &ready.marks,
            blame,
            blocks: &blocks,
            id: ready.id,
            syntax: syntax_for(syntax_set, &tab.relative),
            syntax_set,
            theme: &self.themes.themes[CODE_THEME],
            look,
            menu: ready.menu,
            jump_bracket: ready.jump_bracket,
            scroll: ready.scroll,
            indented: ready.indented,
            ghost: ready.ghost.as_deref(),
            access: if ready.beside.is_some() {
                Access::Beside
            } else {
                Access::Front
            },
        };
        edit_in(ui, &view, tab)
    }

    /// The first part of a frame of a document that no tab has, such as the result of a merge:
    /// the keys that come before the text edit. Follow with [`Self::draw_apart`].
    pub(crate) fn prepare_apart(&self, ctx: &Context, id: egui::Id, tab: &mut Document) -> Ready {
        refresh_folds(ctx, id, tab);
        let indent = self.preferences.indent;
        let previous_cursor = tab.view.cursor;
        let mut carets = std::mem::take(&mut tab.view.carets);
        let frame = carets_take_input(ctx, id, tab, &mut carets, (false, indent));
        tab.view.carets = carets;
        let indented = frame.changed || indent_on_tab(ctx, id, tab, indent);
        Ready {
            id,
            beside: None,
            scroll: if frame.reveal {
                Scroll::Caret
            } else {
                Scroll::Stay
            },
            indented,
            jump_bracket: Self::bracket_jump_requested(ctx, id),
            menu: Menu::default(),
            ghost: None,
            marks: Vec::new(),
            diagnostics: Vec::new(),
            previous_cursor,
        }
    }

    /// Draws the document [`Self::prepare_apart`] made ready, from the top left corner of `ui`,
    /// which lays out from left to right. It is edited like that of a tab, without what needs
    /// the file or its language server.
    pub(crate) fn draw_apart(
        &self,
        ui: &mut Ui,
        tab: &mut Document,
        ready: &Ready,
        look: &Look<'_>,
    ) -> Edit {
        let syntax_set = file_syntax_set(&self.syntax, &tab.relative);
        let view = EditorView {
            diagnostics: &ready.diagnostics,
            marks: &ready.marks,
            blame: None,
            blocks: &[],
            id: ready.id,
            syntax: syntax_for(syntax_set, &tab.relative),
            syntax_set,
            theme: &self.themes.themes[CODE_THEME],
            look,
            menu: ready.menu,
            jump_bracket: ready.jump_bracket,
            scroll: ready.scroll,
            indented: ready.indented,
            ghost: None,
            access: Access::Apart,
        };
        edit_in(ui, &view, tab)
    }

    /// Draws a document that is only read, from the top left corner of `ui`, which lays out
    /// from left to right. Its text can be selected and copied.
    pub(crate) fn draw_reader(
        &self,
        ui: &mut Ui,
        id: egui::Id,
        tab: &mut Document,
        marks: &[Mark],
        look: &Look<'_>,
    ) -> Edit {
        let syntax_set = file_syntax_set(&self.syntax, &tab.relative);
        let view = EditorView {
            diagnostics: &[],
            marks,
            blame: None,
            blocks: &[],
            id,
            syntax: syntax_for(syntax_set, &tab.relative),
            syntax_set,
            theme: &self.themes.themes[CODE_THEME],
            look,
            menu: Menu::default(),
            jump_bracket: false,
            scroll: Scroll::Stay,
            indented: false,
            ghost: None,
            access: Access::Read,
        };
        // The text edit would copy the text on screen, without the lines in folds.
        let copies = ui.memory(|memory| memory.has_focus(id))
            && ui.input_mut(|input| {
                let before = input.events.len();
                input
                    .events
                    .retain(|event| !matches!(event, egui::Event::Copy | egui::Event::Cut));
                input.events.len() != before
            });
        let edit = view.show_folded(ui, tab, &mut Carets::default());
        if let Some((anchor, head)) = edit.selection.filter(|(a, b)| copies && a != b) {
            let (start, end) = (anchor.min(head), anchor.max(head));
            let copied = tab.text.chars().skip(start).take(end - start).collect();
            ui.ctx().copy_text(copied);
        }
        edit
    }

    /// Does what was asked for in the view while it was drawn, and shows what belongs at its
    /// caret, or at `corner` while that is out of view.
    pub(crate) fn finish_editor(
        &mut self,
        ctx: &Context,
        index: usize,
        ready: &Ready,
        edit: &Edit,
        corner: egui::Pos2,
    ) {
        if let Some(front) = ready.beside {
            let asked = edit.asks();
            if asked {
                ctx.memory_mut(|memory| memory.request_focus(ready.id));
            }
            if !asked && !ctx.memory(|memory| memory.has_focus(ready.id)) {
                self.enter_view(ctx, index, front, true);
                return;
            }
            self.bring_to_front(index, front);
            // The next frame draws it as the one that commands act on.
            ctx.request_repaint();
        }
        let moved =
            ready.scroll == Scroll::Line || ready.previous_cursor != self.tabs[index].view.cursor;
        if edit.changed {
            self.editor_changed(ctx);
        } else if moved || edit.request.is_some() {
            self.reset_suggestions();
        }
        if let Some(operation) = edit.request {
            self.request(operation, ctx, false);
        }
        match edit.menu_action {
            Some(EditorMenuAction::Reload) => return self.revert(),
            Some(EditorMenuAction::SaveCopy) => return self.query_file_dialog(ctx, index, true),
            Some(EditorMenuAction::OpenQuery) => return self.query_file_dialog(ctx, index, false),
            action => self.editor_menu_action(action, ctx),
        }
        if matches!(self.tabs[index].view.place, Place::Tab(_)) {
            self.apply_folding(ctx, ready.id, index, edit);
            self.ask_for_folding(ctx, index);
            self.gutter_clicked(ctx, (ready.id, index), edit);
        }
        if self.references.is_some() {
            let anchor = edit.caret.unwrap_or(corner + egui::vec2(36.0, 0.0));
            self.references_popup(ctx, anchor);
        } else if let Some(caret) = edit
            .caret
            .filter(|_| !self.tabs[index].view.carets.is_multi())
        {
            self.language_popup(ctx, index, caret);
            self.code_actions_popup(ctx, caret);
        }
    }

    /// Makes the current view of a tab, drawn beside the view in `front` or beside another
    /// document, the one that commands act on.
    fn bring_to_front(&mut self, index: usize, front: Place) {
        let pane = match self.tabs[index].view.place {
            Place::Tab(pane) => Some(pane),
            Place::Compare => self.panes.tools(),
        };
        if let Some(pane) = pane.filter(|pane| *pane != self.panes.focused()) {
            self.panes.focus(pane);
            self.find.open = false;
        }
        if self.active == Some(index) {
            let view = &mut self.tabs[index].view;
            if let Some(keys) = view.leave_aside(front) {
                view.carets.take_keys(keys);
            }
            self.reset_suggestions();
        } else {
            self.activate(index);
        }
    }

    /// Whether the active document's editor is on screen, in its tab or in a comparison.
    pub(crate) fn editor_shown(&self) -> bool {
        match self.tool_focused() {
            None => !self.panes.previewing(),
            Some(tools::Tool::Compare) => self.compared_tab().is_some(),
            Some(tools::Tool::Diff) => self.diff_edits(),
            Some(_) => false,
        }
    }

    /// What a click in the gutter does: open the commit of a blame annotation, run the
    /// action of a mark, or set a breakpoint.
    fn gutter_clicked(&mut self, ctx: &Context, (id, index): (egui::Id, usize), edit: &Edit) {
        match edit.gutter {
            Some(gutter::Event::Action { line, action }) => {
                crate::gutter::run(self, action, line, ctx);
            }
            Some(gutter::Event::Line { line }) => self.click_breakpoint(ctx, id, index, line),
            Some(gutter::Event::Annotation { line }) => {
                let hash = self
                    .blame
                    .for_file(&self.tabs[index].relative)
                    .and_then(|blame| blame.commit(line))
                    .map(|commit| commit.hash.clone());
                if let Some(hash) = hash {
                    self.show_blamed_commit(&hash, ctx);
                }
            }
            // Folding follows with the other fold commands of the frame.
            Some(gutter::Event::Fold { .. }) | None => {}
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
        let view = &mut self.tabs[index].view.folds;
        if pending || !view.report_pending() {
            return;
        }
        let rest = Duration::from_millis(600);
        let idle = self.last_edit.elapsed();
        if idle < rest {
            ctx.request_repaint_after(rest.saturating_sub(idle));
            return;
        }
        let wait = self.tabs[index].view.folds.ask_wait();
        if !wait.is_zero() {
            // Asked a moment ago, for example before an error came back: wake up when
            // it may be asked again, if a server is there to ask.
            if self.folding_server_ready(index) {
                ctx.request_repaint_after(wait);
            }
            return;
        }
        if self.tabs[index].view.folds.ask_due() {
            self.request(Operation::FoldingRange, ctx, true);
            // The request just sent may stay unanswered: wake up when it expires.
            self.wake_for_folding(ctx);
        }
    }

    /// Folds, opens or toggles what the frame's clicks and the menu asked for.
    fn apply_folding(&mut self, ctx: &Context, id: egui::Id, index: usize, edit: &Edit) {
        let tab = &mut self.tabs[index];
        let mut changed = false;
        if let Some(gutter::Event::Fold { line }) = edit.gutter {
            changed |= tab.view.folds.toggle(&tab.text, line);
        }
        if let Some(fold) = edit.unfold {
            changed |= tab.view.folds.unfold_index(fold);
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
        let hidden = tab.view.folds.projection().is_some_and(|projection| {
            let row = projection.display_line(line);
            breakpoints
                .iter()
                .any(|other| *other != line && projection.display_line(*other) == row)
        });
        if hidden && !breakpoints.contains(&line) {
            let tab = &mut self.tabs[index];
            if tab.view.folds.toggle(&tab.text, line) {
                self.settle_folds(ctx, id, index);
                return;
            }
        }
        self.toggle_breakpoint(&path, line);
    }

    fn run_fold_command(&mut self, index: usize, command: FoldCommand) -> bool {
        let tab = &mut self.tabs[index];
        let line = tab.cursor_position().line;
        tab.view.folds.run(&tab.text, line, command)
    }

    /// Folds or opens at the caret (⌘/Ctrl −, + and with Shift all of them).
    pub(crate) fn fold_command(&mut self, ctx: &Context, command: FoldCommand) {
        let Some(index) = self.active.filter(|_| self.tool_focused().is_none()) else {
            return;
        };
        let id = view_id(
            self.workspace.as_ref().map(Workspace::root),
            &self.tabs[index],
        );
        if self.run_fold_command(index, command) {
            self.settle_folds(ctx, id, index);
        }
    }

    /// After folds changed: the display text and the editor's selection follow, a caret
    /// that was inside a block that folded goes to the end of its header, and carets that
    /// would stay hidden open their folds again.
    fn settle_folds(&mut self, ctx: &Context, id: egui::Id, index: usize) {
        let tab = &mut self.tabs[index];
        let carets = &tab.view.carets;
        let ends: Vec<usize> = carets
            .list()
            .iter()
            .flat_map(|caret| [caret.anchor, caret.head])
            .filter(|_| carets.is_multi())
            .collect();
        refresh_folds(ctx, id, tab);
        tab.view.cursor = tab
            .view
            .folds
            .to_real(tab.view.folds.to_display(tab.view.cursor));
        reveal_offsets(ctx, id, tab, &ends);
        ctx.request_repaint();
    }

    /// The gutter's marks on the lines of the display text: a test's mark is only there
    /// while its line is, a breakpoint folds into the header of the block that hides it.
    fn gutter_marks(&self, tab: &Document) -> Vec<Mark> {
        let lines = DisplayLines(tab.view.folds.projection());
        let beside_number = |line, icon, role| Mark {
            line: lines.display(line),
            icon,
            role,
            place: gutter::Place::Line,
            tooltip: None,
            action: None,
        };
        let breakpoints = self
            .debugger
            .lines(&tab.relative)
            .into_iter()
            .map(|line| beside_number(line, Icon::Dot, ColorRole::Error));
        let stopped = self
            .workspace
            .as_ref()
            .and_then(|workspace| self.debugger.stopped_at(workspace.root(), &tab.relative))
            .map(|line| beside_number(line, Icon::Glyph("➜"), ColorRole::Warning));
        let provided = crate::gutter::marks(self, tab)
            .into_iter()
            .filter_map(|mark| {
                let line = lines.visible(mark.line)?;
                Some(Mark { line, ..mark })
            });
        breakpoints.chain(stopped).chain(provided).collect()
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
        set_editor_selection(ctx, id, &tab.view.folds, start, end);
        tab.view.cursor = end;
        true
    }

    pub(super) fn editor_changed(&mut self, ctx: &Context) {
        self.reset_popups();
        self.last_edit = Instant::now();
        let ghost = self.suggest.take_ghost();
        match self.active.map(|index| &self.tabs[index]) {
            Some(tab) if self.preferences.suggestions => {
                self.suggest
                    .edited(ghost, &tab.relative, &tab.text, tab.view.cursor);
            }
            _ => self.suggest.dismiss(),
        }
        // Typing along a suggestion, the completion list would cover it and take Tab;
        // after Tab inserted one, a list over the new code only gets in the way.
        let suggested = self.suggest.take_accepted() || self.suggest.has_ghost();
        if let Some(view) = self.editor_view_mut() {
            // Completion would only reach the primary caret.
            view.completion.auto = !suggested && !view.carets.is_multi();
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
        // The carets change the document they are kept in.
        let mut carets = std::mem::take(&mut tab.view.carets);
        let frame = carets_take_input(ctx, id, tab, &mut carets, (jumped, self.preferences.indent));
        tab.view.carets = carets;
        frame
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
            || !self.editor_shown()
            || tab.view.carets.is_multi()
            || !tab.view.completion.items.is_empty()
        {
            return None;
        }
        self.suggest.ghost(&suggest::Key::new(
            &tab.relative,
            &tab.text,
            tab.view.cursor,
        ))
    }

    /// Tab accepts a suggestion, or else indents; true if it changed the text.
    fn tab_key(&mut self, ctx: &Context, id: egui::Id, index: usize) -> bool {
        self.accept_ghost(ctx, id, index)
            || indent_on_tab(ctx, id, &mut self.tabs[index], self.preferences.indent)
    }

    /// Tab inserts the suggestion after the caret and Esc dismisses it; true if Tab did.
    fn accept_ghost(&mut self, ctx: &Context, id: egui::Id, index: usize) -> bool {
        if self.ghost_text(index).is_none() || !ctx.memory(|memory| memory.has_focus(id)) {
            return false;
        }
        let single = editor_selection(ctx, id, &self.tabs[index].view.folds)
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
        let key = suggest::Key::new(&tab.relative, &tab.text, tab.view.cursor);
        let Some(insert) = self.suggest.accept(&key) else {
            return false;
        };
        let byte = tab
            .text
            .char_indices()
            .nth(tab.view.cursor)
            .map_or(tab.text.len(), |(byte, _)| byte);
        tab.text.insert_str(byte, &insert);
        tab.view.cursor += insert.chars().count();
        refresh_folds(ctx, id, tab);
        set_editor_selection(ctx, id, &tab.view.folds, tab.view.cursor, tab.view.cursor);
        true
    }

    /// The tabs of a pane: its files and tools, and in the pane with the focus the buttons
    /// that split it.
    pub(super) fn editor_tabs(&self, ui: &mut Ui, pane: PaneId) -> TabActions {
        let atlas = self.icon_atlas.as_ref();
        let focused = pane == self.panes.focused();
        let shown = self
            .panes
            .get(pane)
            .and_then(|pane| self.tab_of(pane.front()?))
            .filter(|_| self.tool_in(pane).is_none());
        let mut actions = TabActions::default();
        let state_id = egui::Id::unique(("editor-tabs-state", pane));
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
        let front = match self.tool_in(pane) {
            None => shown.map(|index| format!("file:{}", self.tabs[index].relative.display())),
            Some(tool) => Some(format!("tool:{}", tool.id())),
        };
        let mut front_rect = None;
        let mut new_offset = offset;
        let bar = Frame::new().fill(pal().side).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let mut strip = ui.available_rect_before_wrap();
            if focused && self.panes_shown() {
                let (rest, clicked) = pane_buttons(ui, strip, self.panes.is_split());
                strip = rest;
                match clicked {
                    Some(PaneButton::Split(direction)) => actions.split = Some((None, direction)),
                    Some(PaneButton::Close) => actions.close_pane = true,
                    None => {}
                }
            }
            let mut area = egui::ScrollArea::horizontal()
                .max_width(strip.width())
                .id_salt("tabs")
                .auto_shrink([false, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
            if wheel != 0.0 {
                area = area.horizontal_scroll_offset((offset - wheel).max(0.0));
            }
            let output = area.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    front_rect = self.file_tabs(ui, pane, shown, &mut actions);
                    front_rect = self.tool_tabs(ui, pane, &mut actions).or(front_rect);
                    ui.add_space(5.0);
                    actions.search =
                        chrome::tab_button(ui, atlas, 9, &t!("editor.tab.find_file"), false)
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
        actions
    }

    /// The tabs of a pane's files, with the `shown` one marked; where that one is.
    fn file_tabs(
        &self,
        ui: &mut Ui,
        pane: PaneId,
        shown: Option<usize>,
        actions: &mut TabActions,
    ) -> Option<egui::Rect> {
        let atlas = self.icon_atlas.as_ref();
        let files = self.strip(pane);
        let focused = pane == self.panes.focused();
        let mut front = None;
        let mut rects = Vec::new();
        let mut dragging = None;
        let mut dropped = None;
        for (at, &index) in files.iter().enumerate() {
            let state = match (shown == Some(index), focused) {
                (true, true) => TabState::Active,
                (true, false) => TabState::Beside,
                (false, _) => TabState::Behind,
            };
            let tab = &self.tabs[index];
            let out = file_tab(ui, atlas, tab, index, state);
            let place = tab_rect_id(pane, &tab.relative);
            ui.data_mut(|data| data.insert_temp(place, out.rect));
            match out.click {
                Some(TabClick::Open) => actions.select = Some(index),
                Some(TabClick::Close) => actions.close = Some(FileClose::One(index)),
                Some(TabClick::CloseAll) => actions.close = Some(FileClose::All),
                Some(TabClick::Split(direction)) => actions.split = Some((Some(index), direction)),
                None => {}
            }
            if state != TabState::Behind {
                front = Some(out.rect);
            }
            if out.dragging {
                dragging = Some(at);
            }
            if out.dropped {
                dropped = Some(at);
            }
            rects.push(out.rect);
        }
        let held = dragging.map(|at| (files[at], false));
        actions.drag = held.or(dropped.map(|at| (files[at], true)));
        // Away from its strip a tab goes to another pane, or splits one.
        let away = self.panes_shown()
            && !ui
                .input(|input| input.pointer.interact_pos())
                .zip(rects.first())
                .is_some_and(|(pointer, tab)| self.over_strip(pane, tab.y_range(), pointer));
        if away {
            return front;
        }
        actions.reorder =
            drag_tabs(ui, &rects, dragging, dropped).map(|(from, to)| (files[from], files[to]));
        front
    }

    /// The tabs of the open tools; where the one in front is.
    fn tool_tabs(&self, ui: &mut Ui, pane: PaneId, actions: &mut TabActions) -> Option<egui::Rect> {
        let mut front = None;
        for &tool in self.tools_in(pane) {
            let title = self.tool_title(tool);
            let active = self.tool == Some(tool);
            let state = match (active, pane == self.panes.focused()) {
                (true, true) => TabState::Active,
                (true, false) => TabState::Beside,
                (false, _) => TabState::Behind,
            };
            let out = tool_tab(ui, self.icon_atlas.as_ref(), tool, &title, state);
            let place = tool_tab_rect_id(tool);
            ui.data_mut(|data| data.insert_temp(place, out.rect));
            match out.click {
                Some(TabClick::Open) => actions.tool_select = Some(tool),
                Some(TabClick::Close) => actions.tool_close = Some(tool),
                Some(TabClick::Split(direction)) => {
                    actions.tool_select = Some(tool);
                    actions.split = Some((None, direction));
                }
                Some(TabClick::CloseAll) | None => {}
            }
            if out.dragging || out.dropped {
                actions.tool_drag = Some((tool, out.dropped));
            }
            if active {
                front = Some(out.rect);
            }
        }
        front
    }

    pub(super) fn editor_toolbar(
        &mut self,
        ui: &mut Ui,
        (index, pane): (usize, PaneId),
        actions: &mut TabActions,
    ) -> Option<Operation> {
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
            access: if tab.editable() {
                Access::Front
            } else {
                Access::Read
            },
            compare: changed && tab.editable(),
            trace: tab.editable() && self.can_trace(index),
            blame: (!tab.external() && tab.editable() && self.git.status.is_some())
                .then_some(self.blame.on),
            history: self.git.status.is_some() && !tab.external(),
            preview: (crate::preview::offered(&tab.relative) && tab.editable()).then(|| {
                let pane = self.panes.get(pane);
                pane.is_some_and(|pane| pane.previews(&tab.relative))
            }),
        };
        let mut action = None;
        let (bar, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 39.0), egui::Sense::hover());
        let mut inside = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(bar.shrink2(egui::vec2(14.0, 0.0)))
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        inside.set_clip_rect(bar.intersect(ui.clip_rect()));
        action = toolbar_buttons(
            &mut inside,
            atlas,
            &offered,
            &crumbs,
            &self.preferences.quick_agent,
        )
        .or(action);
        chrome::bottom_border(ui, bar, pal().soft_line);
        if action.is_some() {
            self.focus_pane(pane);
        }
        let mut request = None;
        match action {
            Some(ToolbarAction::CallHierarchy) => request = Some(Operation::CallHierarchy),
            Some(ToolbarAction::Attach) => self.attach_editor(ui.ctx(), index),
            Some(ToolbarAction::Explain(once)) => {
                self.explain_selection(index, ui.ctx(), once.as_ref());
            }
            Some(ToolbarAction::Blame) => self.toggle_blame(),
            Some(ToolbarAction::Compare) => {
                let path = self.tabs[index].relative.clone();
                self.open_compare(&path, crate::compare::Version::Head);
            }
            Some(ToolbarAction::FileHistory) => {
                let path = self.tabs[index].relative.clone();
                self.open_file_history(&path);
            }
            Some(ToolbarAction::Preview) => self.toggle_preview(index, pane),
            Some(ToolbarAction::PreviewBeside) => actions.preview_beside = Some(index),
            None => {}
        }
        if self.find.open && pane == self.panes.focused() {
            self.find_bar(ui);
        }
        request
    }

    pub(crate) fn find_bar(&mut self, ui: &mut Ui) {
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

    fn language_popup(&mut self, ctx: &Context, index: usize, caret: egui::Pos2) {
        let view = &self.tabs[index].view;
        if view.completion.items.is_empty() {
            let Some(parts) = &view.hover else {
                return;
            };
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
                            crate::documentation::show(ui, &mut self.markdown, parts);
                        });
                });
            if !visible {
                self.reset_suggestions();
            }
            return;
        }

        self.document_selected();
        let completion = &mut self.tabs[index].view.completion;
        let scroll_to_selection = std::mem::take(&mut completion.scroll_to_selection);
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
                let documented = completion
                    .documented
                    .as_ref()
                    .filter(|documented| !documented.parts.is_empty());
                let mut list = |ui: &mut Ui| {
                    ui.set_width(width);
                    choose = completion_list(ui, completion, scroll_to_selection);
                };
                let mut docs = |ui: &mut Ui, width: f32| {
                    if let Some(documented) = documented {
                        ui.set_width(width);
                        egui::ScrollArea::vertical()
                            .id_salt(("completion-docs", completion.index))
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

/// The id of the document's editor in the place it is shown in.
pub(crate) fn view_id(root: Option<&Path>, tab: &Document) -> egui::Id {
    let id = editor_id(root, &tab.relative);
    match tab.view.place {
        Place::Tab(PaneId::FIRST) => id,
        Place::Tab(pane) => id.with(pane),
        Place::Compare => id.with("compare"),
    }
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileClose {
    One(usize),
    All,
}

/// What was clicked in the tabs of a pane.
#[derive(Default, PartialEq)]
pub(crate) struct TabActions {
    select: Option<usize>,
    pub(crate) close: Option<FileClose>,
    search: bool,
    tool_select: Option<tools::Tool>,
    tool_close: Option<tools::Tool>,
    /// A file tab dragged from one place to another.
    reorder: Option<(usize, usize)>,
    /// Split the pane, with this tab in front if one was picked.
    split: Option<(Option<usize>, Direction)>,
    /// Show this file rendered beside its text.
    preview_beside: Option<usize>,
    close_pane: bool,
    /// A file tab held by the pointer, and whether it was let go in this frame.
    pub(super) drag: Option<(usize, bool)>,
    /// The same for the tab of a tool.
    pub(super) tool_drag: Option<(tools::Tool, bool)>,
}

/// The colors of code, which the app's palette then adapts.
const CODE_THEME: &str = "base16-ocean.dark";

/// A view of a document before it is drawn: what the frame's input did, and what to show.
pub(crate) struct Ready {
    id: egui::Id,
    /// The view is drawn beside the one that commands act on: the place its document was
    /// shown in before, to go back to.
    beside: Option<Place>,
    scroll: Scroll,
    /// The text changed already, by indentation or the carets.
    indented: bool,
    jump_bracket: bool,
    menu: Menu,
    ghost: Option<String>,
    marks: Vec<Mark>,
    diagnostics: Vec<DiagnosticMark>,
    previous_cursor: usize,
}

/// What the carets did with the frame's input before the text edit ran.
#[derive(Default)]
struct CaretFrame {
    changed: bool,
    /// Scroll to the primary caret, e.g. a new occurrence or a cloned caret.
    reveal: bool,
}

/// Draws a view of a document that can be edited, and keeps its history.
fn edit_in(ui: &mut Ui, view: &EditorView<'_>, tab: &mut Document) -> Edit {
    let mut carets = std::mem::take(&mut tab.view.carets);
    let edit = view.show_folded(ui, tab, &mut carets);
    settle_history(ui.ctx(), view.id, tab, &carets, edit.selection);
    tab.view.carets = carets;
    if edit.changed {
        tab.changes += 1;
    }
    edit
}

/// What the carets of a view do with the frame's input, as [`App::caret_input`] says.
fn carets_take_input(
    ctx: &Context,
    id: egui::Id,
    tab: &mut Document,
    carets: &mut Carets,
    (jumped, indent): (bool, usize),
) -> CaretFrame {
    if carets.owner != Some(id) {
        // Events held back from another document's frame are that document's: an
        // undo or a cut there must not run here.
        carets.later.clear();
    }
    if jumped || carets.owner != Some(id) {
        carets.reset();
        carets.owner = Some(id);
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
                egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::PointerButton { .. }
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
        .folds
        .projection()
        .map(|projection| projection.visible_lines().to_vec());
    if !carets.is_multi() {
        let (anchor, head) = editor_selection(ctx, id, &tab.view.folds)
            .unwrap_or((tab.view.cursor, tab.view.cursor));
        carets.sync(anchor, head);
    }
    tab.undo.feed(now, &Snapshot::new(&tab.text, carets.list()));
    let mut events = std::mem::take(&mut carets.later);
    events.extend(ctx.input_mut(|input| std::mem::take(&mut input.events)));
    let outcome = carets.handle(&mut tab.text, events, mac, indent, &mut tab.undo);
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
            .and_then(|edits| tab.view.folds.follow_edits(&edits, &tab.text));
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
        set_editor_selection(ctx, id, &tab.view.folds, primary.anchor, primary.head);
        tab.view.cursor = primary.head;
    }
    CaretFrame {
        changed: outcome.changed,
        reveal: outcome.reveal,
    }
}

/// A server that has not answered a folding request in this time is not going to: ask again.
const FOLDING_PATIENCE: Duration = Duration::from_secs(10);

/// The strip for the minimap at the right edge of the space left.
fn minimap_rect(ui: &Ui) -> egui::Rect {
    let rect = ui.available_rect_before_wrap();
    egui::Rect::from_min_max(
        egui::pos2(rect.right() - 62.0, rect.top()),
        rect.right_bottom(),
    )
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

/// Tab without a selection inserts indentation in the focused editor; true if it did.
fn indent_on_tab(ctx: &Context, id: egui::Id, tab: &mut Document, indent: usize) -> bool {
    if !ctx.memory(|memory| memory.has_focus(id)) {
        return false;
    }
    let single =
        editor_selection(ctx, id, &tab.view.folds).is_none_or(|(anchor, head)| anchor == head);
    if !single || !ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Tab)) {
        return false;
    }
    let insert = preferences::indentation(
        &tab.text,
        tab.view.cursor,
        indent,
        preferences::uses_tabs(&tab.text),
    );
    let byte = tab
        .text
        .char_indices()
        .nth(tab.view.cursor)
        .map_or(tab.text.len(), |(byte, _)| byte);
    tab.text.insert_str(byte, &insert);
    tab.view.cursor += insert.chars().count();
    refresh_folds(ctx, id, tab);
    set_editor_selection(ctx, id, &tab.view.folds, tab.view.cursor, tab.view.cursor);
    true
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
    if let Some(shift) = tab.view.folds.refresh(&tab.text) {
        carry_selection(ctx, id, tab, &shift);
    }
}

/// Folds exactly these runs of whole lines of a document in this view. A caret inside one goes
/// to the line that stands for it.
pub(crate) fn fold_lines(ctx: &Context, id: egui::Id, tab: &mut Document, runs: &[(usize, usize)]) {
    tab.view.folds.fold_lines(&tab.text, runs);
    refresh_folds(ctx, id, tab);
    let shown = tab.view.folds.to_display(tab.view.cursor);
    tab.view.cursor = tab.view.folds.to_real(shown);
}

/// Carries the editor's selection over to the display text after `shift`.
fn carry_selection(ctx: &Context, id: egui::Id, tab: &Document, shift: &crate::foldview::Shift) {
    let Some(mut state) = crate::text_edit::TextEditState::load(ctx, id) else {
        return;
    };
    if let Some(range) = state.cursor.char_range() {
        let (anchor, head) =
            tab.view
                .folds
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
        opened |= tab.view.folds.unfold_at(offset);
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
    Split(Direction),
}

/// Whether a tab is the one its pane shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TabState {
    Behind,
    /// In front of a pane without the focus.
    Beside,
    Active,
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
    state: TabState,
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
        state,
        ..
    } = look;
    let active = &(*state != TabState::Behind);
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
    match state {
        TabState::Active => chrome::underline(ui, rect, 9.0, pal().accent),
        TabState::Beside => {
            chrome::underline(ui, rect, 9.0, pal().muted.gamma_multiply(0.45));
        }
        TabState::Behind => {}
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
    state: TabState,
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
            state,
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
        ui.separator();
        action = split_entries(ui).or(action.take());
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
            // Escape ends a drag too, without a drop.
            dropped: hit.open.drag_stopped()
                && hit.open.ctx.input(|input| input.pointer.any_released()),
        }
    }
}

/// One tool tab (Settings, Runs…), drawn like a file tab.
fn tool_tab(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    tool: tools::Tool,
    title: &str,
    state: TabState,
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
            state,
            dirty: false,
        },
    );
    let mut picked = None;
    hit.open.context_menu(|ui| {
        if ui.button(t!("editor.tab.close")).clicked() {
            picked = Some(TabClick::Close);
            ui.close();
        }
        ui.separator();
        picked = split_entries(ui).or(picked.take());
    });
    let click = if hit.closes() {
        Some(TabClick::Close)
    } else if hit.open.clicked() {
        Some(TabClick::Open)
    } else {
        picked
    };
    TabOut::new(click, &hit)
}

/// The entries of a tab's menu that split its pane.
fn split_entries(ui: &mut Ui) -> Option<TabClick> {
    let mut picked = None;
    for (direction, label) in [
        (Direction::Right, t!("panes.split_right")),
        (Direction::Down, t!("panes.split_down")),
    ] {
        if ui.button(label).clicked() {
            picked = Some(TabClick::Split(direction));
            ui.close();
        }
    }
    picked
}

/// Where the tab of a tool was last drawn.
pub(crate) fn tool_tab_rect_id(tool: tools::Tool) -> egui::Id {
    egui::Id::unique(("tool-tab-rect", tool.id()))
}

enum ToolbarAction {
    CallHierarchy,
    Attach,
    Explain(Option<crate::agent::QuickSettings>),
    Compare,
    Blame,
    FileHistory,
    Preview,
    PreviewBeside,
}

/// Whether the toolbar has room for one more button with this label: those that do not fit in a
/// narrow pane are left out.
fn toolbar_room(ui: &Ui, label: &str) -> bool {
    let font = FontId::proportional(12.5);
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    text.size().x + 2.0 * ui.spacing().button_padding.x + 4.0 <= ui.available_width()
}

/// A flat, muted text button of the editor toolbar.
fn toolbar_text(ui: &mut Ui, label: &str, hint: &str) -> bool {
    toolbar_response(ui, label, hint).is_some_and(|button| button.clicked())
}

fn toolbar_response(ui: &mut Ui, label: &str, hint: &str) -> Option<egui::Response> {
    if !toolbar_room(ui, label) {
        return None;
    }
    Some(
        ui.add(
            egui::Button::new(RichText::new(label).size(12.5).strong().color(pal().muted))
                .fill(Color32::TRANSPARENT)
                .stroke(egui::Stroke::new(1.0, pal().line))
                .corner_radius(6),
        )
        .on_hover_text(hint),
    )
}

/// A toggle of the toolbar: a button that is highlighted while what it shows is on.
fn toolbar_toggle(ui: &mut Ui, on: bool, label: &str, hint: &str) -> bool {
    if !toolbar_room(ui, label) {
        return false;
    }
    let (ink, fill, line) = if on {
        (
            pal().accent,
            pal().accent.gamma_multiply(0.18),
            pal().accent,
        )
    } else {
        (pal().muted, Color32::TRANSPARENT, pal().line)
    };
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).strong().color(ink))
            .fill(fill)
            .stroke(egui::Stroke::new(1.0, line))
            .corner_radius(6),
    )
    .on_hover_text(hint)
    .clicked()
}

/// The toolbar actions that only some files have.
struct Offered {
    access: Access,
    /// The file differs from the last commit.
    compare: bool,
    /// The file's server can answer a trace.
    trace: bool,
    /// The file is in a Git repository: the blame toggle, and whether it is on.
    blame: Option<bool>,
    /// The file is in a repository, so its commits can be listed.
    history: bool,
    /// The file can be shown rendered, and whether it is.
    preview: Option<bool>,
}

/// The editor toolbar, laid out right to left, ending with the file's breadcrumbs.
fn toolbar_buttons(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    offered: &Offered,
    crumbs: &str,
    quick: &crate::agent::QuickSettings,
) -> Option<ToolbarAction> {
    let mut action = None;
    if let Some(on) = offered.preview {
        if toolbar_text(
            ui,
            &t!("editor.toolbar.preview_beside"),
            &t!("editor.toolbar.preview_beside.tooltip"),
        ) {
            action = Some(ToolbarAction::PreviewBeside);
        }
        if toolbar_toggle(
            ui,
            on,
            &t!("editor.toolbar.preview"),
            &t!("editor.toolbar.preview.tooltip"),
        ) {
            action = Some(ToolbarAction::Preview);
        }
    }
    if offered.access != Access::Read
        && toolbar_text(
            ui,
            &t!("editor.toolbar.to_agent"),
            &t!("editor.toolbar.to_agent.tooltip"),
        )
    {
        action = Some(ToolbarAction::Attach);
    }
    if offered.access != Access::Read
        && let Some(button) = toolbar_response(
            ui,
            &t!("editor.toolbar.explain"),
            &t!("editor.toolbar.explain.tooltip"),
        )
    {
        if let Some(once) = quick.explain_menu(&button) {
            action = Some(ToolbarAction::Explain(Some(once)));
        } else if button.clicked() {
            action = Some(ToolbarAction::Explain(None));
        }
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
        && toolbar_toggle(
            ui,
            on,
            &t!("editor.toolbar.blame"),
            &t!("editor.toolbar.blame.tooltip"),
        )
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
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().max(0.0), 39.0),
        egui::Sense::hover(),
    );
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
        app.tabs[0].view.cursor = 8;
        app.tabs[1].view.cursor = 2;

        app.apply_formatted_text(0, "first document\n".into());
        app.select(1);
        assert!(!app.take_jump(&ctx, editor_id(Some(&root), second), 1));
        assert_eq!(app.tabs[1].view.cursor, 2);

        app.select(0);
        let id = editor_id(Some(&root), first);
        assert!(app.take_jump(&ctx, id, 0));
        assert_eq!(app.tabs[0].view.cursor, 8);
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
        app.tabs[0].view.cursor = 2;
        app.tabs[0].view.completion.items = (0..12)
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
                app.language_popup(ctx, 0, egui::pos2(200.0, 200.0));
            });
            if key == Key::ArrowUp {
                assert_eq!(app.tabs[0].view.completion.index, 11);
            }
        }

        assert_eq!(app.tabs[0].text, "symbol11");
        assert!(
            app.tabs[0].view.completion.items.is_empty(),
            "{:?}",
            app.tabs[0].view.completion.items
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
        app.tabs[0].view.cursor = text.chars().count();
        app.request_syntax_completion();
        let labels: Vec<_> = app.tabs[0]
            .view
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
        app.tabs[0].view.cursor = app.tabs[0].text.chars().count();
        app.request_syntax_completion();
        assert_eq!(
            app.tabs[0].view.completion.items[0].presentation().0,
            "host"
        );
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
        app.tabs[0].view.cursor = 4;
        app.request_syntax_completion();

        let server = "typescript-language-server";
        app.requests.push(crate::Request {
            id: 1,
            server: server.into(),
            operation: Operation::Complete,
            path: path.to_path_buf(),
            place: Place::default(),
            changes: app.tabs[0].changes,
            cursor: app.tabs[0].view.cursor,
            sent: Instant::now(),
        });
        app.reply(
            server,
            1,
            &json!({"result": {"items": [{"label": "fullName"}]}}),
        );
        let labels: Vec<_> = app.tabs[0]
            .view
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
            state: TabState::Behind,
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
    use super::view::line_column;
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
                tab.view.folds.forget_reports();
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

    /// The width of the gutter of a file without buttons or blame.
    fn gutter_width(line_numbers: bool, font_size: f32) -> f32 {
        let columns = vec![line_column(line_numbers, font_size), gutter::Column::Folds];
        gutter::Columns::new(gutter::Side::Left, columns).width()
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
        harness.app.last_edit = Instant::now()
            .checked_sub(Duration::from_millis(300))
            .expect("the editor's idle period");
        harness.app.poll(&harness.ctx);

        let [item] = harness.app.tabs[0].view.completion.items.as_slice() else {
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
        assert!(harness.app.tabs[0].view.completion.items.is_empty());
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
            let runs = &tab.view.highlight.as_ref().expect("highlighted tab").rows[0];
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
                assert_eq!(harness.app.tabs[0].view.cursor, 6, "{os:?} {shortcut:?}");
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
                access: Access::Front,
                compare: false,
                trace,
                blame: None,
                history: false,
                preview: None,
            };
            let ctx = Context::default();
            let output = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let _ = toolbar_buttons(
                            ui,
                            None,
                            &offered,
                            "example.rs",
                            &crate::agent::QuickSettings::default(),
                        );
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
            access: Access::Front,
            compare: false,
            trace: true,
            blame: None,
            history: false,
            preview: None,
        };
        let ctx = Context::default();
        let output = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let _ = toolbar_buttons(
                        ui,
                        None,
                        &offered,
                        "example.rs",
                        &crate::agent::QuickSettings::default(),
                    );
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
        assert_eq!(harness.app.tabs[0].view.carets.len(), 3);
        type_text(&mut harness, "x");
        assert_eq!(harness.text(), "x bar\nx baz\nx\n");
        harness.frame(vec![key(Key::ArrowLeft, Modifiers::NONE)], Modifiers::NONE);
        type_text(&mut harness, "!");
        assert_eq!(harness.text(), "!x bar\n!x baz\n!x\n");
        harness.frame(vec![key(Key::Escape, Modifiers::NONE)], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert!(!harness.app.tabs[0].view.carets.is_multi());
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
        assert_eq!(harness.app.tabs[0].view.carets.len(), 1);
        // With the caret on the last line, Alt+Shift+click adds one on the first.
        harness.app.tabs[0].jump_to(14);
        harness.frame(vec![], none);
        harness.click(start, add);
        assert_eq!(harness.app.tabs[0].view.carets.len(), 2);
        harness.frame(vec![], none);
        type_text(&mut harness, "#");
        assert_eq!(harness.text(), "#ab bar\ncd baz\n#ef\n");
        // A plain click leaves a single caret.
        let second = start + egui::vec2(0.0, row);
        harness.click(second, none);
        assert!(!harness.app.tabs[0].view.carets.is_multi());
        // Alt+drag selects a column through three lines.
        let corner = start + egui::vec2(harness.char_width() * 2.0, row * 2.0);
        harness.drag(PointerButton::Primary, start, corner, Modifiers::ALT);
        assert_eq!(harness.app.tabs[0].view.carets.len(), 3);
        harness.frame(vec![], none);
        harness.frame(vec![key(Key::Delete, none)], none);
        assert_eq!(harness.text(), "b bar\n baz\nf\n");
        // Undo restores the text together with the three carets.
        let undo = Modifiers::COMMAND | Modifiers::CTRL;
        harness.frame(vec![key(Key::Z, undo)], undo);
        harness.frame(vec![], none);
        assert_eq!(harness.text(), "#ab bar\ncd baz\n#ef\n");
        assert_eq!(harness.app.tabs[0].view.carets.len(), 3);
        // A plain click, then a middle-button drag selects a column too.
        harness.click(second, none);
        assert!(!harness.app.tabs[0].view.carets.is_multi());
        harness.drag(PointerButton::Middle, start, corner, none);
        assert_eq!(harness.app.tabs[0].view.carets.len(), 3);
        Ok(())
    }

    #[test]
    fn caret_shortcuts_win_over_the_app_shortcuts() -> io::Result<()> {
        let mut harness = Harness::new("foo bar\nfoo baz\nfoo\n", egui::os::OperatingSystem::Nix)?;
        let bottom = crate::tool_windows::Edge::Bottom;
        let open = harness.app.panels.is_open(bottom);
        // Ctrl+Alt+Shift+J would also match ⌘/Ctrl+J, which toggles the bottom panel.
        let all = Modifiers::COMMAND | Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT;
        harness.frame(vec![key(Key::J, all)], all);
        assert_eq!(harness.app.tabs[0].view.carets.len(), 3);
        assert!(
            harness.app.panels.is_open(bottom) == open,
            "the bottom panel toggled"
        );

        // ⌃G on macOS is the next occurrence, not go to line.
        let mut mac = Harness::new("foo bar\nfoo baz\n", egui::os::OperatingSystem::Mac)?;
        for _ in 0..2 {
            mac.frame(vec![key(Key::G, Modifiers::CTRL)], Modifiers::CTRL);
        }
        assert_eq!(mac.app.tabs[0].view.carets.len(), 2);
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
        assert_eq!(mac.app.tabs[0].view.carets.len(), 2);
        assert_eq!(mac.text(), "ab\ncd\nef\n");
        Ok(())
    }

    #[test]
    fn edits_outside_the_carets_leave_one_caret() -> io::Result<()> {
        let mut harness = Harness::new("foo\nfoo\nfoo\n", egui::os::OperatingSystem::Nix)?;
        let all = Modifiers::COMMAND | Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT;
        harness.frame(vec![key(Key::J, all)], all);
        assert_eq!(harness.app.tabs[0].view.carets.len(), 3);
        // ⌘/Ctrl+D duplicates the primary caret's line only.
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        harness.frame(vec![key(Key::D, command)], command);
        harness.frame(vec![], Modifiers::NONE);
        assert!(!harness.app.tabs[0].view.carets.is_multi());
        assert_eq!(harness.text().lines().count(), 4);

        harness.frame(vec![key(Key::J, all)], all);
        assert_eq!(harness.app.tabs[0].view.carets.len(), 4);
        // Formatting or the agent rewrites the text behind the carets.
        harness.app.tabs[0].text = "fn main() {}\n".into();
        harness.frame(vec![], Modifiers::NONE);
        assert!(!harness.app.tabs[0].view.carets.is_multi());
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
        let state =
            |harness: &Harness| (harness.text().to_owned(), harness.app.tabs[0].view.cursor);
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
        assert!(tab.view.folds.toggle(&tab.text, 0));
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        Ok(harness)
    }

    fn display(harness: &Harness) -> Option<String> {
        harness.app.tabs[0]
            .view
            .folds
            .display_text()
            .map(str::to_owned)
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
            assert_eq!(harness.app.tabs[0].view.cursor, cursor);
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
        assert_eq!(
            harness.app.tabs[0].view.cursor,
            offset_of(written, "\n *\n")
        );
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
        assert_eq!(harness.app.tabs[0].view.cursor, 9);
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
        assert_eq!(
            harness.app.tabs[0].view.cursor,
            offset_of(written, "\n     *\n")
        );
        // One undo puts `/**` back where it was typed.
        let undo = Modifiers::COMMAND | Modifiers::CTRL;
        harness.frame(vec![key(Key::Z, undo)], undo);
        assert_eq!(
            harness.text(),
            "<?php\nclass A\n{\n/**\n    public function load($id) {}\n}\n"
        );
        assert_eq!(harness.app.tabs[0].view.cursor, 19);
        Ok(())
    }

    #[test]
    fn a_block_is_written_from_a_folded_declaration() -> io::Result<()> {
        let mut harness = php("<?php\n/**\nfunction f($a) {\n    return $a;\n}\n$x;\n")?;
        let tab = &mut harness.app.tabs[0];
        assert!(tab.view.folds.toggle(&tab.text, 2));
        harness.frame(vec![], Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        jump(&mut harness, 9, 9);
        assert!(display(&harness).is_some_and(|shown| !shown.contains("return")));
        enter(&mut harness);
        let written = "<?php\n/**\n * \n *\n * @param mixed $a\n * @return mixed\n */\nfunction f($a) {\n    return $a;\n}\n$x;\n";
        assert_eq!(harness.text(), written);
        assert_eq!(
            harness.app.tabs[0].view.cursor,
            offset_of(written, "\n *\n")
        );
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
        assert_eq!(harness.app.tabs[0].view.carets.len(), 2);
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
        harness.app.tabs[0].view.completion.items = vec![suggestion("private")];
        enter(&mut harness);
        assert!(harness.text().starts_with("<?php\n/**\n * \n *\n * @param"));
        assert!(!harness.text().contains("private"));
        assert!(harness.app.tabs[0].view.completion.items.is_empty());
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
            harness.app.tabs[0].view.completion.items = vec![suggestion(label)];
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
            harness.app.last_edit = Instant::now()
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
        harness.app.tabs[0].view.completion.server = "phpactor".into();
        harness.app.tabs[0].view.completion.items = vec![suggestion("first"), suggestion("second")];
        Ok(harness)
    }

    #[cfg(unix)]
    fn documented(harness: &Harness) -> Vec<crate::documentation::Part> {
        let documented = harness.app.tabs[0].view.completion.documented.as_ref();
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
        harness.app.tabs[0].view.completion.index = 1;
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
        harness.app.tabs[0].view.completion.index = 0;
        harness.app.document_selected();
        harness.app.insert_completion(0);
        assert!(harness.text().contains("first"));
        assert!(
            !harness
                .app
                .item_resolved("phpactor", first + 2, &reply("too late"))
        );
        assert!(harness.app.tabs[0].view.completion.documented.is_none());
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
        harness.app.tabs[0].view.completion.documented = None;
        harness.app.tabs[0].view.completion.items =
            vec![crate::completion::Item::Server(serde_json::json!({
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
        harness.app.tabs[0].view.hover = Some(crate::documentation::hover_parts(
            &serde_json::json!(markdown),
        ));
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
        harness.app.panels.show(crate::Dock::Problems);
        harness.app.panels.maximized = true;
        for _ in 0..2 {
            harness.frame_focused(vec![], Modifiers::NONE, false);
        }
        assert!(harness.ctx.read_response(harness.editor).is_none());

        harness.app.panels.maximized = false;
        harness.frame(vec![], Modifiers::NONE);
        assert!(harness.ctx.read_response(harness.editor).is_some());
        Ok(())
    }

    #[test]
    fn a_jump_made_while_the_editor_is_hidden_stays_with_its_tab() -> io::Result<()> {
        let mut harness = Harness::new("first\n", egui::os::OperatingSystem::Nix)?;
        let target = Path::new("target.txt");
        fs::write(harness.project.path().join(target), "one\ntwo\n")?;
        harness.app.panels.show(crate::Dock::Problems);
        harness.app.panels.maximized = true;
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
        harness.app.panels.maximized = false;
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.app.tabs[0].view.cursor, 0);
        assert_eq!(
            harness.app.tabs[target].pending_destination(),
            Some(&(5..5))
        );

        harness.app.select(target);
        harness.frame_focused(vec![], Modifiers::NONE, false);
        assert_eq!(harness.app.tabs[target].view.cursor, 5);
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
        harness.app.panels.show(crate::Dock::Problems);
        harness.app.panels.maximized = true;
        harness
            .app
            .open_at_selection(Path::new("main.rs"), position, 3);
        harness.app.open_at(target, position);
        harness.app.go_back(true);
        harness.app.panels.maximized = false;
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.app.active, Some(0));
        assert_eq!(harness.app.tabs[0].view.cursor, 4);
        Ok(())
    }

    #[test]
    fn a_deferred_selection_expires_when_its_document_changes() -> io::Result<()> {
        let mut harness = Harness::new("first\n", egui::os::OperatingSystem::Nix)?;
        harness.app.panels.show(crate::Dock::Problems);
        harness.app.panels.maximized = true;
        harness.app.open_at_selection(
            Path::new("main.rs"),
            crate::language::Position {
                line: 0,
                character: 1,
            },
            3,
        );
        let tab = &mut harness.app.tabs[0];
        tab.set_disk_text("new first\n".into());
        assert!(tab.pending_destination().is_none());
        harness.app.panels.maximized = false;
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.app.tabs[0].view.cursor, 0);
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
        harness.app.panels.show(crate::Dock::Problems);
        harness.app.panels.maximized = true;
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
        harness.app.panels.maximized = false;
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.app.tabs[0].view.cursor, 4);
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

        tab.view.cursor = 2;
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
        assert_eq!(harness.app.tabs[0].view.cursor, one + 1);
        let tab = &harness.app.tabs[0];
        assert_eq!(tab.cursor_position().line, 5);
        assert_eq!(tab.line_count(), 8);
        let shown = DisplayLines(tab.view.folds.projection());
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
        assert_eq!(harness.app.tabs[0].view.cursor, end + 1);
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
        let view = &mut harness.app.tabs[0].view.folds;
        view.report(text, crate::folding::from_ranges(text, &[(0, 2)]));
        assert!(view.toggle(text, 0));
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(display(&harness).as_deref(), Some("  fn a() {}\nnext\n"));
        let after_closer = offset_of(text, "}\n") + 1;
        jump(&mut harness, after_closer, after_closer);
        harness.frame(vec![key(Key::Enter, Modifiers::NONE)], Modifiers::NONE);
        assert_eq!(harness.text(), "  fn a() {\n    x();\n}\n\nnext\n");
        assert_eq!(harness.app.tabs[0].view.cursor, after_closer + 1);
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
        assert_eq!(harness.app.tabs[0].view.cursor, hidden + 3);
        assert_eq!(
            super::editor_selection(
                &harness.ctx,
                harness.editor,
                &harness.app.tabs[0].view.folds
            ),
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
        assert!(tab.view.folds.toggle(&tab.text, 1));
        harness.frame(vec![], Modifiers::NONE);
        let alt = Modifiers::ALT;
        for _ in 0..2 {
            harness.frame(vec![key(Key::J, alt), Event::Text("j".into())], alt);
        }
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        assert!(
            harness.app.tabs[0].view.carets.is_multi(),
            "{:?}",
            harness.app.tabs[0].view.carets.list()
        );
        type_text(&mut harness, "!");
        harness.frame(vec![], Modifiers::NONE);
        // The typed text replaced both selected words, the one hidden-text-free line apart.
        assert_eq!(harness.text(), "!\nfn a() {\n    bar\n}\n!\n");
        assert!(display(&harness).is_some(), "still folded");
        assert!(harness.app.tabs[0].view.carets.is_multi());
        Ok(())
    }

    #[test]
    fn clicks_below_a_fold_land_in_the_real_text() -> io::Result<()> {
        let mut harness = folded(BRACES)?;
        let (origin, row) = harness.origin();
        let second = origin + egui::vec2(harness.char_width() * 3.2, row);
        harness.click(second, Modifiers::NONE);
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(
            harness.app.tabs[0].view.cursor,
            offset_of(BRACES, "fn b") + 3
        );
        // Alt+Shift adds a caret there, and the first one stays where it was.
        let first = origin + egui::vec2(harness.char_width() * 2.2, 0.0);
        harness.click(first, Modifiers::NONE);
        let add = Modifiers::ALT | Modifiers::SHIFT;
        harness.click(second, add);
        harness.frame(vec![], Modifiers::NONE);
        let heads: Vec<usize> = harness.app.tabs[0]
            .view
            .carets
            .list()
            .iter()
            .map(|c| c.head)
            .collect();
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
        assert_eq!(
            harness.app.tabs[0].view.cursor,
            offset_of(BRACES, "{\n") + 1
        );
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
        assert!(tab.view.folds.toggle(&tab.text, 1));
        harness.frame(vec![], Modifiers::NONE);
        let alt = Modifiers::ALT;
        for _ in 0..2 {
            harness.frame(vec![key(Key::J, alt), Event::Text("j".into())], alt);
        }
        harness.frame(vec![], Modifiers::NONE);
        assert_eq!(harness.app.tabs[0].view.carets.len(), 2);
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
        assert!(tab.view.folds.run(&tab.text, 0, FoldCommand::CollapseAll));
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
                super::editor_selection(
                    &harness.ctx,
                    harness.editor,
                    &harness.app.tabs[0].view.folds
                ),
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
            super::editor_selection(
                &harness.ctx,
                harness.editor,
                &harness.app.tabs[0].view.folds
            ),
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
        tab.view.folds.report(&tab.text, report);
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
        let width = gutter_width(false, harness.app.preferences.font_size);
        // The origin is 4 points into the text, which starts 2 points and the item
        // spacing right of the gutter; the dot is `LINE_MARK` into the gutter.
        let spacing = harness.ctx.global_style().spacing.item_spacing.x;
        let dot = origin + egui::vec2(-4.0 - 2.0 - spacing - width + gutter::LINE_MARK, 0.0);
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
            let runs = &tab.view.highlight.as_ref().expect("highlighted tab").rows[row];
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
                .all(|mark| mark.icon == Icon::Glyph("▶") && mark.role == ColorRole::Success)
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
        let width = gutter_width(true, harness.app.preferences.font_size);
        let spacing = harness.ctx.global_style().spacing.item_spacing.x;
        // The second line starts after the long line's wrapped rows.
        let rows = (editor_height(&harness) / row).round() - 2.0;
        assert!(rows >= 2.0, "the long line wrapped");
        let dot = origin + egui::vec2(-4.0 - 2.0 - spacing - width + gutter::LINE_MARK, row * rows);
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
        let mut heads: Vec<(usize, usize)> = harness.app.tabs[0]
            .view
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
        assert_eq!(harness.app.tabs[0].view.cursor, 1);
        let code = Modifiers::COMMAND | Modifiers::SHIFT;
        jump_keys(&mut harness, Key::Backslash, code);
        assert_eq!(
            harness.app.tabs[0].view.cursor, 9,
            "after the closing bracket"
        );
        jump_keys(&mut harness, Key::Backslash, code);
        assert_eq!(
            harness.app.tabs[0].view.cursor, 1,
            "back before the opening one"
        );
        let idea = Modifiers::CTRL | Modifiers::SHIFT;
        jump_keys(&mut harness, Key::M, idea);
        assert_eq!(harness.app.tabs[0].view.cursor, 9);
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
        assert_eq!(harness.app.tabs[0].view.cursor, 3);
        Ok(())
    }

    /// Review of #48: a breakpoint hidden in a fold shows on the header; clicking that dot
    /// opens the fold to show it instead of adding a breakpoint on the header.
    #[test]
    fn a_click_on_a_hidden_breakpoint_opens_its_fold() -> io::Result<()> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        harness.app.toggle_breakpoint(Path::new("main.rs"), 1);
        let tab = &mut harness.app.tabs[0];
        assert!(tab.view.folds.toggle(&tab.text, 0));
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
        assert!(tab.view.folds.toggle(&tab.text, 2));
        harness.frame(vec![], Modifiers::NONE);
        jump(&mut harness, 0, 0);
        assert!(harness.app.tabs[0].view.carets.toggle_caret(2));
        // The added caret is the primary one, and the text edit shows it, as after a click.
        let view = &harness.app.tabs[0].view.folds;
        super::set_editor_selection(&harness.ctx, harness.editor, view, 2, 2);
        harness.app.tabs[0].view.carets.saw(text);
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
        let heads: Vec<usize> = harness.app.tabs[0]
            .view
            .carets
            .list()
            .iter()
            .map(|c| c.head)
            .collect();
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
        assert!(tab.view.folds.run(&tab.text, 0, FoldCommand::CollapseAll));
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
        assert!(tab.view.folds.run(&tab.text, 0, FoldCommand::CollapseAll));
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
        assert!(tab.view.folds.toggle(&tab.text, 1));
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
            place: Place::default(),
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
            if display(&harness).is_some() && harness.app.tabs[0].view.cursor == real {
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
        harness.app.select(0);
        harness.editor = editor_id(Some(&root), Path::new("main.rs"));
        for _ in 0..3 {
            harness.frame(vec![], Modifiers::NONE);
        }
        assert_eq!(harness.text(), "xa\n", "nor does it run on the way back");
        Ok(())
    }

    /// Ctrl+Tab ends with Ctrl still down: letting go of it and pressing it once more is not
    /// the double press that clones carets.
    #[test]
    fn a_key_held_through_a_switch_of_tabs_is_one_press() -> io::Result<()> {
        let mut harness = Harness::new("a\n", egui::os::OperatingSystem::Nix)?;
        let root = harness.project.path().to_path_buf();
        fs::write(root.join("b.rs"), "b\n")?;
        harness.app.open_tab(Path::new("b.rs"));
        harness.app.select(0);
        harness.frame(vec![], Modifiers::NONE);
        let ctrl = Modifiers::COMMAND | Modifiers::CTRL;
        harness.frame(vec![], ctrl);
        harness.frame(vec![key(Key::Tab, ctrl)], ctrl);
        harness.step = 0.05;
        assert_eq!(harness.app.active, Some(1), "Ctrl+Tab switched");
        let shown = harness.app.workspace.as_ref().map(Workspace::root);
        harness.editor = editor_id(shown, Path::new("b.rs"));
        for modifiers in [ctrl, Modifiers::NONE, ctrl] {
            harness.frame(vec![], modifiers);
        }
        assert!(!harness.app.tabs[1].view.carets.tap.armed);
        for modifiers in [Modifiers::NONE, ctrl] {
            harness.frame(vec![], modifiers);
        }
        assert!(harness.app.tabs[1].view.carets.tap.armed, "a double press");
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
        assert!(tab.view.folds.run(&tab.text, 0, FoldCommand::CollapseAll));
        harness.frame(vec![], Modifiers::NONE);
        jump(&mut harness, 0, 0);
        let end = text.chars().count();
        assert!(harness.app.tabs[0].view.carets.toggle_caret(end));
        let view = &harness.app.tabs[0].view.folds;
        super::set_editor_selection(&harness.ctx, harness.editor, view, end, end);
        harness.app.tabs[0].view.carets.saw(&text);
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
        assert!(tab.view.folds.toggle(&tab.text, 0));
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
        tab.view.folds.blocks(&tab.text);
        assert!(tab.view.folds.report_pending());
        let request = folding_request("rust", Instant::now());
        let error = serde_json::json!({"id": 7, "error": {"code": -32801, "message": "busy"}});
        harness.app.folding_arrived(&request, &error);
        assert!(
            harness.app.tabs[0].view.folds.report_pending(),
            "still to ask"
        );
        let empty = serde_json::json!({"id": 7, "result": []});
        harness.app.folding_arrived(&request, &empty);
        assert!(!harness.app.tabs[0].view.folds.report_pending(), "answered");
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
        tab.view.folds.blocks(&tab.text);
        app.last_edit = Instant::now()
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
        tab.view.folds.blocks(&tab.text);
        let ranges = crate::folding::from_ranges(&tab.text, &[(4, 6)]);
        tab.view.folds.report(&tab.text, ranges);
        assert!(!tab.view.folds.report_pending());
        harness.app.servers_changed();
        assert!(harness.app.tabs[0].view.folds.report_pending());
        Ok(())
    }

    /// Review of #48: a reply settles a request only when the server that was asked
    /// sends it.
    #[test]
    fn a_reply_from_another_server_does_not_settle_a_request() -> io::Result<()> {
        let mut harness = Harness::new(BRACES, egui::os::OperatingSystem::Nix)?;
        let tab = &mut harness.app.tabs[0];
        tab.view.folds.blocks(&tab.text);
        harness
            .app
            .requests
            .push(folding_request("rust", Instant::now()));
        let reply = serde_json::json!({"id": 7, "result": [{"startLine": 4, "endLine": 6}]});
        harness.app.reply("other", 7, &reply);
        assert!(folding_pending(&harness), "still waiting for rust");
        assert!(harness.app.tabs[0].view.folds.report_pending());
        harness.app.reply("rust", 7, &reply);
        assert!(!folding_pending(&harness));
        assert!(!harness.app.tabs[0].view.folds.report_pending());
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
        harness.app.last_edit = Instant::now()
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
        alone.app.last_edit = Instant::now()
            .checked_sub(Duration::from_secs(5))
            .expect("a moment ago");
        let tab = &mut alone.app.tabs[0];
        tab.view.folds.blocks(&tab.text);
        assert!(tab.view.folds.ask_due());
        assert_eq!(
            folding_wake(&mut alone.app),
            Duration::MAX,
            "no server, no wakeups"
        );
        let mut harness = with_silent_server()?;
        let tab = &mut harness.app.tabs[0];
        tab.view.folds.blocks(&tab.text);
        assert!(tab.view.folds.ask_due(), "asked now");
        assert!(tab.view.folds.report_pending());
        let delay = folding_wake(&mut harness.app);
        assert!(delay <= Duration::from_secs(3), "{delay:?}");
        assert!(delay > Duration::from_secs(2), "{delay:?}");
        Ok(())
    }
}

/// Where the tab of a file in a pane was last drawn, for QA scenarios to point at.
pub(crate) fn tab_rect_id(pane: PaneId, path: &Path) -> egui::Id {
    egui::Id::unique(("file-tab-rect", pane, path))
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

/// One document in two views in the same frame.
#[cfg(test)]
mod beside_tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use crate::panes::PaneId;
    use egui::{Event, Modifiers, PointerButton, Pos2};
    use std::{fs, io};

    const TAB: Place = Place::Tab(PaneId::FIRST);
    const PLACES: [Place; 2] = [TAB, Place::Compare];
    const TEXT: &str = "fn a() {\n    let x = 1;\n    let y = 2;\n}\nlast\n";

    struct Pair {
        ctx: Context,
        app: App,
        time: f64,
        _project: tempfile::TempDir,
    }

    impl Pair {
        /// The document in its tab, which has the keyboard, and beside it in a comparison.
        fn new(text: &str) -> io::Result<Self> {
            let project = tempfile::tempdir()?;
            fs::write(project.path().join("main.rs"), text)?;
            let ctx = Context::default();
            ctx.set_os(egui::os::OperatingSystem::Nix);
            let mut app = App::new(&ctx, None);
            app.recent_path = None;
            app.language_servers = false;
            app.open_project(project.path(), &ctx);
            app.open_tab(Path::new("main.rs"));
            app.tabs[0].jump_to(0);
            let mut pair = Self {
                ctx,
                app,
                time: 0.0,
                _project: project,
            };
            pair.frame(vec![]);
            pair.frame(vec![]);
            assert_eq!(pair.front(), TAB);
            Ok(pair)
        }

        fn front(&self) -> Place {
            self.app.tabs[0].view.place
        }

        fn id(&self, place: Place) -> egui::Id {
            let root = self.app.workspace.as_ref().map(Workspace::root);
            let id = editor_id(root, Path::new("main.rs"));
            match place {
                Place::Tab(_) => id,
                Place::Compare => id.with("compare"),
            }
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.frame_with(events, Modifiers::NONE);
        }

        /// Draws the view that commands act on first, as `prepare_editor` asks.
        fn frame_with(&mut self, events: Vec<Event>, modifiers: Modifiers) {
            self.time += 1.0;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                time: Some(self.time),
                events: std::iter::once(Event::ModifiersChanged(modifiers))
                    .chain(events)
                    .collect(),
                ..Default::default()
            };
            let front = self.front();
            let app = &mut self.app;
            let _ = self.ctx.run_ui_quiet(input, |ui| {
                let ctx = &ui.ctx().clone();
                app.shortcuts(ctx);
                let (left, right) = ui.max_rect().split_left_right_at_fraction(0.5);
                let look = Look {
                    font: FontId::monospace(13.0),
                    row_height: 20.0,
                    margin: Margin::Numbers,
                    current_line: true,
                    wrap: false,
                    decorations: &[],
                    blanks: false,
                };
                let other = PLACES.into_iter().filter(|place| *place != front);
                for place in std::iter::once(front).chain(other) {
                    let area = if place == TAB { left } else { right };
                    let layout = egui::Layout::left_to_right(egui::Align::Min);
                    let mut part =
                        ui.new_child(egui::UiBuilder::new().max_rect(area).layout(layout));
                    part.set_clip_rect(area);
                    let ready = app.prepare_editor(ctx, 0, place);
                    let edit = app.draw_editor(&mut part, 0, &ready, &look);
                    app.finish_editor(ctx, 0, &ready, &edit, area.min);
                }
            });
        }

        fn click(&mut self, place: Place, line: u8, button: PointerButton) {
            let rect = self
                .ctx
                .read_response(self.id(place))
                .expect("a drawn view")
                .rect;
            let pos = rect.left_top() + egui::vec2(5.0, 12.0 + 20.0 * f32::from(line));
            self.click_at(pos, button);
        }

        fn click_at(&mut self, pos: Pos2, button: PointerButton) {
            self.frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                // Held for longer, it would not be a click.
                self.time -= 0.9;
                self.frame(vec![Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
        }

        /// The selection of a view, in the real text.
        fn selection(&mut self, place: Place) -> (usize, usize) {
            let id = self.id(place);
            let front = self.front();
            let tab = &mut self.app.tabs[0];
            tab.view.show_in(place, &tab.text);
            let selection = editor_selection(&self.ctx, id, &tab.view.folds);
            tab.view.show_in(front, &tab.text);
            selection.expect("a selection")
        }

        fn select(&mut self, place: Place, anchor: usize, head: usize) {
            assert_eq!(self.front(), place);
            let id = self.id(place);
            let tab = &mut self.app.tabs[0];
            set_editor_selection(&self.ctx, id, &tab.view.folds, anchor, head);
            tab.view.cursor = head;
            self.frame(vec![]);
        }
    }

    fn typed(text: &str) -> Vec<Event> {
        vec![Event::Text(text.into())]
    }

    #[test]
    fn a_click_gives_commands_to_the_view_it_is_in() -> io::Result<()> {
        let mut pair = Pair::new(TEXT)?;
        pair.click(Place::Compare, 4, PointerButton::Primary);
        assert_eq!(pair.front(), Place::Compare);
        let last = TEXT.find("last").expect("the last line");
        assert_eq!(pair.selection(Place::Compare), (last, last));
        assert_eq!(pair.selection(TAB), (0, 0));
        pair.frame(typed("X"));
        assert_eq!(pair.app.tabs[0].text, TEXT.replace("last", "Xlast"));
        pair.click(TAB, 0, PointerButton::Primary);
        assert_eq!(pair.front(), TAB);
        pair.frame(typed("Y"));
        assert!(pair.app.tabs[0].text.starts_with("Yfn a()"));
        assert_eq!(pair.selection(Place::Compare), (last + 2, last + 2));
        Ok(())
    }

    #[test]
    fn a_caret_stays_with_its_text_while_the_other_view_is_edited() -> io::Result<()> {
        let mut pair = Pair::new(TEXT)?;
        let last = TEXT.find("last").expect("the last line");
        pair.select(TAB, last, last + 4);
        assert_eq!(pair.selection(TAB), (last, last + 4));
        pair.click(Place::Compare, 0, PointerButton::Primary);
        for _ in 0..3 {
            pair.frame(vec![]);
            // A text edit without the keyboard keeps the caret of its selection.
            assert_eq!(pair.selection(TAB), (last + 4, last + 4));
        }
        pair.frame(typed("ab"));
        pair.frame(vec![]);
        assert_eq!(pair.selection(TAB), (last + 6, last + 6));
        assert_eq!(pair.selection(Place::Compare), (2, 2));
        Ok(())
    }

    #[test]
    fn folds_belong_to_one_view_and_follow_the_edits_of_the_other() -> io::Result<()> {
        let mut pair = Pair::new(&format!("// top\n{TEXT}"))?;
        let tab = &mut pair.app.tabs[0];
        assert!(tab.view.folds.toggle(&tab.text, 1));
        let last = tab.text.find("last").expect("the last line");
        pair.frame(vec![]);
        pair.select(TAB, last, last);
        pair.click(Place::Compare, 0, PointerButton::Primary);
        assert_eq!(pair.app.tabs[0].view.folds.display_text(), None);
        pair.frame(vec![Event::Paste("// new\n".into())]);
        pair.frame(vec![]);
        assert_eq!(pair.selection(TAB), (last + 7, last + 7));
        pair.click(TAB, 0, PointerButton::Primary);
        let tab = &pair.app.tabs[0];
        assert!(tab.text.starts_with("// new\n// top\n"), "{}", tab.text);
        assert_eq!(tab.view.folds.folded(&tab.text), [(2, 5)]);
        Ok(())
    }

    #[test]
    fn a_click_in_the_gutter_gives_commands_to_its_view() -> io::Result<()> {
        let mut pair = Pair::new(TEXT)?;
        pair.click(Place::Compare, 4, PointerButton::Primary);
        let rect = pair.ctx.read_response(pair.id(TAB));
        let text = rect.expect("a drawn view").rect;
        // The arrow of the fold on the first line, left of the text.
        let pos = text.left_top() + egui::vec2(-2.0 - gutter::FOLDS_WIDTH / 2.0, 12.0);
        pair.click_at(pos, PointerButton::Primary);
        assert_eq!(pair.front(), TAB);
        let tab = &pair.app.tabs[0];
        assert_eq!(tab.view.folds.folded(&tab.text), [(0, 3)]);
        Ok(())
    }

    #[test]
    fn undo_takes_back_what_was_typed_in_the_other_view() -> io::Result<()> {
        let mut pair = Pair::new(TEXT)?;
        for _ in 0..2 {
            pair.frame(vec![]);
        }
        pair.frame(typed("Q"));
        for _ in 0..3 {
            pair.frame(vec![]);
        }
        pair.click(Place::Compare, 4, PointerButton::Primary);
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        for _ in 0..4 {
            if pair.app.tabs[0].text == TEXT {
                break;
            }
            let undo = Event::Key {
                key: Key::Z,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: command,
            };
            pair.frame_with(vec![undo], command);
            pair.frame(vec![]);
        }
        assert_eq!(pair.app.tabs[0].text, TEXT);
        assert_eq!(pair.front(), Place::Compare);
        Ok(())
    }

    #[test]
    fn a_jump_and_the_focus_go_to_the_view_commands_act_on() -> io::Result<()> {
        let mut pair = Pair::new(TEXT)?;
        pair.click(Place::Compare, 1, PointerButton::Primary);
        pair.app.tabs[0].jump_to(3);
        pair.app.focus_editor = true;
        pair.frame(vec![]);
        assert_eq!(pair.front(), Place::Compare);
        assert_eq!(pair.selection(Place::Compare), (3, 3));
        assert_eq!(pair.selection(TAB), (0, 0));
        let focused = pair.id(Place::Compare);
        assert!(pair.ctx.memory(|memory| memory.has_focus(focused)));
        Ok(())
    }

    #[test]
    fn suggestions_and_extra_carets_end_with_the_turn_of_their_view() -> io::Result<()> {
        let mut pair = Pair::new(TEXT)?;
        let item = crate::completion::Item::Server(serde_json::json!({"label": "listed"}));
        pair.app.tabs[0].view.completion.items = vec![item];
        assert!(pair.app.tabs[0].view.carets.toggle_caret(3));
        pair.frame(vec![]);
        let view = &pair.app.tabs[0].view;
        assert_eq!(
            view.completion.items.len(),
            1,
            "drawing both keeps the list"
        );
        pair.click(Place::Compare, 4, PointerButton::Primary);
        assert!(pair.app.tabs[0].view.completion.items.is_empty());
        pair.click(TAB, 4, PointerButton::Primary);
        let view = &pair.app.tabs[0].view;
        assert!(view.completion.items.is_empty());
        assert!(!view.carets.is_multi());
        Ok(())
    }

    #[test]
    fn a_reply_is_only_for_the_view_that_asked() -> io::Result<()> {
        let mut pair = Pair::new(TEXT)?;
        let request = |place| crate::Request {
            id: 1,
            server: "rust".into(),
            operation: Operation::Complete,
            path: "main.rs".into(),
            place,
            changes: 0,
            cursor: 0,
            sent: Instant::now(),
        };
        let reply = serde_json::json!({"result": [{"label": "one"}]});
        pair.app.response(&request(Place::Compare), &reply);
        assert!(pair.app.tabs[0].view.completion.items.is_empty());
        pair.app.response(&request(TAB), &reply);
        assert_eq!(pair.app.tabs[0].view.completion.items.len(), 1);
        Ok(())
    }
}
