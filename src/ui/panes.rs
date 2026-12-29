//! The panes of the editor on screen: their tabs, toolbars and texts, and the lines
//! between them.

use super::editor::outline_match;
use crate::button::IconButton;
use crate::panes::{self, Areas, Direction, Drop, PaneId, Side};
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Context, Stroke, Ui, pal, tabs, theme};
use egui::{Pos2, Rect, Sense, pos2};

/// What a button at the end of a pane's tabs does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PaneButton {
    Split(Direction),
    Close,
}

impl PaneButton {
    fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Split(Direction::Right) => t!("panes.split_right"),
            Self::Split(Direction::Down) => t!("panes.split_down"),
            Self::Close => t!("panes.close"),
        }
    }

    /// Those at the end of the tabs, with one that closes the pane when there are several.
    pub(super) fn all(split: bool) -> &'static [Self] {
        const ALL: [PaneButton; 3] = [
            PaneButton::Split(Direction::Right),
            PaneButton::Split(Direction::Down),
            PaneButton::Close,
        ];
        &ALL[..if split { 3 } else { 2 }]
    }

    pub(super) fn icon(self) -> IconButton {
        let icon = match self {
            Self::Split(Direction::Right) => MenuIcon::SplitRight,
            Self::Split(Direction::Down) => MenuIcon::SplitDown,
            Self::Close => MenuIcon::ClosePane,
        };
        IconButton::new(icon, self.label())
    }
}

impl App {
    /// Draws every pane. The one with the focus comes first, because the first editor
    /// prepared in a frame is the one that commands act on.
    pub(super) fn panes_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let areas = self.panes.areas(ui.available_rect_before_wrap());
        self.focus_pressed_pane(ui, &areas);
        self.leave_preview_for_jump();
        let focused = self.panes.focused();
        self.tool_rect = None;
        if !self.editor_shown() {
            self.keep_editors_beside(ctx);
        }
        let (front, beside): (Vec<_>, Vec<_>) =
            areas.panes.iter().partition(|(pane, _)| *pane == focused);
        let mut done = None;
        let mut drag = None;
        let mut tool_drag = None;
        for &(pane, rect) in front.into_iter().chain(beside) {
            let builder = egui::UiBuilder::new()
                .id_salt(pane)
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min));
            let mut part = ui.new_child(builder);
            part.set_clip_rect(rect.intersect(ui.clip_rect()));
            let mut actions = self.pane_ui(&mut part, ctx, pane);
            if let Some((tab, dropped)) = actions.drag.take() {
                drag = Some((pane, tab, dropped));
            }
            if let Some((tool, dropped)) = actions.tool_drag.take() {
                tool_drag = Some((pane, tool, dropped));
            }
            if actions != super::editor::TabActions::default() {
                done = Some((pane, actions));
            }
        }
        self.pane_handles(ui, &areas);
        ui.advance_cursor_after_rect(ui.max_rect());
        self.pane_rects = areas.panes;
        if let Some((from, tab, dropped)) = drag {
            self.drag_tab(ctx, from, dropped, |app, target| {
                app.drop_tab(tab, from, target);
            });
        }
        if let Some((from, tool, dropped)) = tool_drag {
            self.drag_tab(ctx, from, dropped, |app, target| {
                app.drop_tool(tool, from, target);
            });
        }
        if let Some((pane, actions)) = done {
            self.focus_pane(pane);
            self.apply_tab_actions(&actions, ctx);
        }
    }

    /// The pane with the focus has no editor in front: those of the other panes do not take its
    /// place as the one that commands act on, until one of them is clicked.
    fn keep_editors_beside(&mut self, ctx: &Context) {
        self.front_pass = Some(ctx.cumulative_pass_nr());
        if std::mem::take(&mut self.focus_editor) {
            ctx.memory_mut(|memory| {
                if let Some(id) = memory.focused() {
                    memory.surrender_focus(id);
                }
            });
        }
    }

    /// Whether the pointer is over the tabs of this pane, which are this high up.
    pub(super) fn over_strip(&self, pane: PaneId, tabs: egui::Rangef, pointer: Pos2) -> bool {
        tabs.contains(pointer.y)
            && self
                .pane_rects
                .iter()
                .any(|(id, rect)| *id == pane && rect.x_range().contains(pointer.x))
    }

    /// Shows where the tab held by the pointer would go, and moves it there once it is let
    /// go. Over the tabs of its own pane it only changes its place among them.
    fn drag_tab(
        &mut self,
        ctx: &Context,
        from: PaneId,
        dropped: bool,
        put: impl FnOnce(&mut Self, Drop),
    ) {
        let Some(pointer) = ctx.input(|input| input.pointer.interact_pos()) else {
            return;
        };
        let Some((target, area)) = self.drop_target(from, pointer) else {
            return;
        };
        if dropped {
            put(self, target);
            ctx.request_repaint();
            return;
        }
        let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("pane-drop"));
        let painter = ctx.layer_painter(layer);
        painter.rect(
            area.shrink(2.0),
            4.0,
            pal().accent.gamma_multiply(0.16),
            Stroke::new(1.5_f32, pal().accent),
            egui::StrokeKind::Inside,
        );
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        ctx.request_repaint();
    }

    /// Where a tab of the pane `from` goes when it is let go here, and the room it gets.
    fn drop_target(&self, from: PaneId, pointer: Pos2) -> Option<(Drop, Rect)> {
        let (pane, rect) = *self
            .pane_rects
            .iter()
            .find(|(_, rect)| rect.contains(pointer))?;
        let (strip, body) = rect.split_top_bottom_at_y(rect.top() + theme::tab::HEIGHT);
        if !strip.contains(pointer)
            && let Some(side) = Side::near(body, pointer)
            && panes::has_room(rect, side.direction())
        {
            return Some((Drop::Beside(pane, side), side.half(rect)));
        }
        (pane != from).then_some((Drop::Into(pane), rect))
    }

    /// A press in a pane gives it the focus before anything in it is drawn, so a click
    /// always lands in the pane that commands act on.
    fn focus_pressed_pane(&mut self, ui: &Ui, areas: &Areas) {
        if !ui.input(|input| input.pointer.any_pressed()) {
            return;
        }
        let pressed = areas
            .panes
            .iter()
            .find(|(pane, rect)| ui.rect_contains_pointer(*rect) || self.pressed_tool(ui, *pane));
        if let Some((pane, _)) = pressed {
            self.focus_pane(*pane);
        }
    }

    /// Whether the pointer is in the window that the tool in front of this pane is drawn in.
    fn pressed_tool(&self, ui: &Ui, pane: PaneId) -> bool {
        let pointer = ui.input(|input| input.pointer.interact_pos());
        let layer = pointer.and_then(|pointer| ui.ctx().layer_id_at(pointer));
        self.tool_in(pane)
            .zip(layer)
            .is_some_and(|(tool, layer)| layer.id == tool.window())
    }

    /// One pane: its tabs, and the toolbar and the text of the file in front.
    fn pane_ui(&mut self, ui: &mut Ui, ctx: &Context, pane: PaneId) -> super::editor::TabActions {
        let (mut actions, selected) = self.editor_tabs(ui, pane);
        if self.tool_in(pane).is_some() {
            self.tool_ui(ui, ctx);
        } else if let Some(selected) = selected {
            tabs::panel(ui, selected, |ui| self.file_ui(ui, ctx, pane, &mut actions));
        }
        actions
    }

    /// The toolbar and the text of the file in front of a pane.
    fn file_ui(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        pane: PaneId,
        actions: &mut super::editor::TabActions,
    ) {
        let front = self
            .panes
            .get(pane)
            .and_then(|pane| self.tab_of(pane.front()?));
        let Some(index) = front else {
            return;
        };
        let request = self.editor_toolbar(ui, (index, pane), actions);
        let decided = self.outside_bar(ui, ctx, index, actions);
        if !self.tabs[index].editable() {
            self.large_file_ui(ui, ctx, (index, pane));
            return;
        }
        // The toolbar may have changed what the pane shows.
        let front = self.panes.get(pane);
        if front.is_some_and(|pane| pane.previews(&self.tabs[index].relative)) {
            self.preview_ui(ui, (index, pane));
            return;
        }
        // The bar speaks of the active file: for as long as it is drawn, that is this one.
        let active = self.active.replace(index);
        self.file_bar(ui, ctx, index);
        if self.active == Some(index) {
            self.active = active;
        }
        self.code_editor(ui, ctx, (index, pane), request);
        // The click took the keyboard from the text just drawn; what is typed next goes there.
        self.focus_editor |= decided;
        if self.find.open && pane == self.panes.focused() {
            outline_match(ui, &self.tabs[index], &self.find.text);
        }
    }

    /// The file of a tab that is too large to edit.
    fn large_file_ui(&mut self, ui: &mut Ui, ctx: &Context, (index, pane): (usize, PaneId)) {
        let front = pane == self.panes.focused() && self.tool_focused().is_none();
        if front {
            // Editors beside it do not take its place as the one that commands act on.
            self.front_pass = Some(ctx.cumulative_pass_nr());
        }
        let look = crate::large_file::Look {
            font: egui::FontId::monospace(self.preferences.font_size),
            row_height: self.preferences.row_height(),
            line_numbers: self.preferences.line_numbers,
            take_focus: front && std::mem::take(&mut self.focus_editor),
            front,
        };
        let tab = &mut self.tabs[index];
        let Some((large, workspace)) = tab.large.as_mut().zip(self.workspace.as_ref()) else {
            return;
        };
        let id = egui::Id::unique(("large-file", pane));
        if large.ui(
            ui,
            id.with(&tab.relative),
            &workspace.root().join(&tab.relative),
            &look,
        ) {
            self.status = t!("large_file.status.read_only").into_owned();
        }
    }

    /// The lines between the panes; dragging one changes their sizes.
    fn pane_handles(&mut self, ui: &Ui, areas: &Areas) {
        for handle in &areas.handles {
            let response = ui.interact(handle.rect, handle.id(), Sense::drag());
            let held = response.hovered() || response.dragged();
            let color = if held { pal().accent } else { pal().line };
            let stroke = Stroke::new(if held { 2.0_f32 } else { 1.0 }, color);
            let (rect, center) = (handle.rect, handle.rect.center());
            let (line, cursor) = match handle.direction {
                Direction::Right => (
                    [pos2(center.x, rect.top()), pos2(center.x, rect.bottom())],
                    egui::CursorIcon::ResizeHorizontal,
                ),
                Direction::Down => (
                    [pos2(rect.left(), center.y), pos2(rect.right(), center.y)],
                    egui::CursorIcon::ResizeVertical,
                ),
            };
            ui.painter().line_segment(line, stroke);
            if held {
                ui.ctx().set_cursor_icon(cursor);
            }
            if response.dragged()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                self.panes.drag(handle, pointer);
                ui.ctx().request_repaint();
            }
            if response.drag_stopped() {
                self.persist_session();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use crate::ui::editor::tab_rect_id;
    use crate::ui::editor::{editor_selection, view_id};
    use egui::{Event, Key, Modifiers, PointerButton, vec2};
    use std::path::Path;
    use std::{fs, io};

    const A: &str = "first\nsecond\nthird\n";

    struct Harness {
        ctx: Context,
        app: App,
        time: f64,
        project: tempfile::TempDir,
    }

    impl Harness {
        /// A project with three files, `a.rs` and `b.rs` open and `b.rs` in front.
        fn new() -> io::Result<Self> {
            let project = tempfile::tempdir()?;
            fs::write(project.path().join("a.rs"), A)?;
            fs::write(project.path().join("b.rs"), "other\n")?;
            fs::write(project.path().join("c.rs"), "last\n")?;
            let mut harness = Self::open(project);
            harness.app.open_tab(Path::new("a.rs"));
            harness.app.open_tab(Path::new("b.rs"));
            harness.rest();
            Ok(harness)
        }

        fn open(project: tempfile::TempDir) -> Self {
            let ctx = Context::default();
            ctx.set_os(egui::os::OperatingSystem::Nix);
            let mut app = App::new(&ctx, None);
            app.recent_path = None;
            app.language_servers = false;
            app.open_project(project.path(), &ctx);
            Self {
                ctx,
                app,
                time: 0.0,
                project,
            }
        }

        fn frame(&mut self, modifiers: Modifiers, events: Vec<Event>) {
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))),
                time: Some(self.time),
                events: std::iter::once(Event::ModifiersChanged(modifiers))
                    .chain(events)
                    .collect(),
                ..Default::default()
            };
            let app = &mut self.app;
            let _ = self.ctx.run_ui_quiet(input, |ui| {
                app.shortcuts(&ui.ctx().clone());
                app.workbench(ui);
            });
        }

        fn rest(&mut self) {
            for _ in 0..3 {
                self.frame(Modifiers::NONE, vec![]);
            }
        }

        fn key(&mut self, modifiers: Modifiers, key: Key) {
            let event = Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            };
            self.frame(modifiers, vec![event]);
            self.rest();
        }

        fn write(&mut self, text: &str) {
            self.frame(Modifiers::NONE, vec![Event::Text(text.into())]);
            self.rest();
        }

        fn click(&mut self, pos: Pos2) {
            self.time += 1.0;
            self.frame(Modifiers::NONE, vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                let button = Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                self.frame(Modifiers::NONE, vec![button]);
            }
            self.rest();
        }

        /// The files in front of the panes.
        fn fronts(&self) -> Vec<String> {
            let panes = self.app.panes.all();
            let front = |path: &Path| path.display().to_string();
            panes
                .iter()
                .filter_map(|pane| pane.front().map(front))
                .collect()
        }

        fn active(&self) -> &str {
            let index = self.app.active.expect("an active tab");
            self.app.tabs[index].relative.to_str().expect("a name")
        }

        fn text(&self, path: &str) -> &str {
            let index = self.app.tab_of(Path::new(path)).expect("an open file");
            &self.app.tabs[index].text
        }

        /// The caret of the view that commands act on, and whether it has the keyboard.
        fn caret(&self) -> (usize, bool) {
            let tab = &self.app.tabs[self.app.active.expect("an active tab")];
            let id = view_id(self.app.workspace.as_ref().map(crate::Workspace::root), tab);
            let selection = editor_selection(&self.ctx, id, &tab.view.folds);
            assert_eq!(selection, Some((tab.view.cursor, tab.view.cursor)));
            (
                tab.view.cursor,
                self.ctx.memory(|memory| memory.has_focus(id)),
            )
        }

        fn open_files(&self) -> Vec<String> {
            let tabs = self.app.tabs.iter();
            tabs.map(|tab| tab.relative.display().to_string()).collect()
        }

        /// Puts the keyboard focus on the tab of a file.
        fn focus_tab(&mut self, file: &str) {
            let place = tab_rect_id(self.app.panes.focused(), Path::new(file));
            let rect: Rect = self.ctx.data(|data| data.get_temp(place)).expect("a tab");
            let tab = self.ctx.viewport(|viewport| {
                let mut widgets = viewport.prev_pass.widgets.layers().flat_map(|(_, all)| all);
                let tab = widgets.find(|widget| widget.rect == rect && widget.sense.senses_drag());
                tab.map(|widget| widget.id)
            });
            let tab = tab.expect("the tab is drawn");
            self.ctx.memory_mut(|memory| memory.request_focus(tab));
            self.rest();
        }

        fn rect(&self, pane: usize) -> Rect {
            self.app.pane_rects[pane].1
        }

        fn split(&mut self, direction: Direction) {
            self.app.split_pane(direction);
            self.rest();
        }
    }

    #[test]
    fn the_lines_in_view_stay_when_a_program_adds_some_above() -> io::Result<()> {
        let mut harness = Harness::new()?;
        let lines = |range: std::ops::Range<usize>| -> String {
            range
                .map(|line| format!("let line_{line} = {line};\n"))
                .collect()
        };
        let path = dunce::canonicalize(harness.project.path())?.join("a.rs");
        fs::write(&path, lines(10..400))?;
        let ctx = harness.ctx.clone();
        harness.app.select(0);
        harness.app.check_tab(0, &ctx);
        harness.app.tabs[0].jump_to(5000);
        harness.rest();
        harness.split(Direction::Right);
        // Jumps scroll with an animation.
        for _ in 0..10 {
            harness.rest();
        }
        let scrolled = harness.app.tabs[0].view.scrolled;
        assert!(scrolled > 500.0, "{scrolled}");

        fs::write(&path, lines(0..400))?;
        harness.app.check_tab(0, &ctx);
        harness.rest();
        let moved = 10.0 * harness.app.preferences.row_height();
        for _pane in 0..2 {
            let now = harness.app.tabs[0].view.scrolled;
            assert!((now - scrolled - moved).abs() < 1.0, "{scrolled} to {now}");
            harness.key(Modifiers::NONE, Key::F6);
        }
        Ok(())
    }

    #[test]
    fn a_split_keeps_the_caret_and_each_pane_has_its_own() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.app.select(0);
        harness.app.tabs[0].jump_to(6);
        harness.rest();
        harness.key(Modifiers::COMMAND | Modifiers::CTRL, Key::Backslash);
        assert_eq!(harness.fronts(), ["a.rs", "a.rs"]);
        assert_eq!(harness.caret(), (6, true));
        harness.write("X");
        assert_eq!(harness.caret(), (7, true));
        harness.key(Modifiers::NONE, Key::F6);
        assert_eq!(harness.caret(), (6, true), "typed after this caret");
        harness.key(Modifiers::NONE, Key::ArrowUp);
        harness.write("Y");
        assert_eq!(harness.text("a.rs"), "Yfirst\nXsecond\nthird\n");
        harness.key(Modifiers::SHIFT, Key::F6);
        assert_eq!(harness.caret(), (8, true));
        Ok(())
    }

    #[test]
    fn delete_closes_files_one_after_another_from_the_tabs() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.app.open_tab(Path::new("c.rs"));
        harness.rest();
        harness.focus_tab("b.rs");
        harness.key(Modifiers::NONE, Key::Delete);
        assert_eq!(harness.open_files(), ["a.rs", "c.rs"]);
        // The keyboard stays with the tabs: the text of the file in front is as it was.
        harness.key(Modifiers::NONE, Key::Delete);
        assert_eq!(harness.open_files(), ["a.rs"]);
        assert_eq!(harness.text("a.rs"), A);
        Ok(())
    }

    #[test]
    fn delete_asks_before_it_closes_an_unsaved_file() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.write("X");
        harness.focus_tab("b.rs");
        harness.key(Modifiers::NONE, Key::Delete);
        assert_eq!(harness.open_files(), ["a.rs", "b.rs"]);
        assert!(harness.app.closing != crate::Closing::No);
        Ok(())
    }

    #[test]
    fn a_click_in_a_pane_makes_its_file_the_active_one() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.split(Direction::Down);
        harness.app.open_tab(Path::new("a.rs"));
        harness.rest();
        assert_eq!(harness.fronts(), ["b.rs", "a.rs"]);
        let [top, bottom] = [harness.rect(0), harness.rect(1)];
        assert!(top.bottom() < bottom.top());
        // The second line, which is empty.
        harness.click(top.left_top() + vec2(200.0, 125.0));
        assert_eq!(harness.active(), "b.rs");
        assert_eq!(harness.caret(), (6, true));
        harness.write("Z");
        assert_eq!(harness.text("b.rs"), "other\nZ");
        // The third line, in the pane that has no focus: the click both focuses and places.
        let line = harness.app.preferences.row_height();
        let id = {
            let root = harness.app.workspace.as_ref().map(crate::Workspace::root);
            let tab = &harness.app.tabs[0];
            assert_eq!(
                tab.view.place,
                crate::ui::editor::Place::Tab(harness.app.panes.all()[1].id())
            );
            view_id(root, tab)
        };
        let text = harness.ctx.read_response(id).expect("drawn").rect;
        harness.click(text.left_top() + vec2(2.0, 2.0 + line * 2.5));
        assert_eq!(harness.active(), "a.rs");
        assert_eq!(harness.caret(), (13, true));
        Ok(())
    }

    #[test]
    fn a_click_on_a_background_file_of_two_panes_stays_in_its_pane() -> io::Result<()> {
        let mut harness = Harness::new()?;
        // b.rs is in both panes, behind a.rs in the first one.
        harness.split(Direction::Right);
        harness.app.focus_pane(PaneId::FIRST);
        harness.app.select(0);
        harness.rest();
        assert_eq!(harness.fronts(), ["a.rs", "b.rs"]);
        harness.click(harness.rect(1).center());
        assert_eq!(harness.fronts(), ["a.rs", "b.rs"]);
        assert_eq!(harness.active(), "b.rs");
        Ok(())
    }

    #[test]
    fn a_tab_closes_only_in_its_pane_while_another_has_the_file() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.split(Direction::Right);
        harness.write("unsaved ");
        let command = Modifiers::COMMAND | Modifiers::CTRL;
        harness.key(command, Key::W);
        assert!(harness.app.closing == crate::Closing::No, "nothing is lost");
        assert_eq!(harness.fronts(), ["b.rs"], "the empty pane closed");
        assert_eq!(harness.app.tabs.len(), 2);
        assert!(harness.caret().1);
        harness.key(command, Key::W);
        assert!(matches!(harness.app.closing, crate::Closing::Files { .. }));
        Ok(())
    }

    #[test]
    fn a_closed_pane_keeps_its_files_open() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.split(Direction::Right);
        harness.app.open_tab(Path::new("c.rs"));
        harness.app.close_pane(harness.app.panes.focused());
        harness.rest();
        assert_eq!(harness.fronts(), ["b.rs"]);
        assert_eq!(harness.active(), "b.rs");
        assert_eq!(harness.app.strip(harness.app.panes.focused()), [0, 1, 2]);
        assert!(harness.caret().1);
        // The view of the closed pane is dropped, and the one left goes on.
        harness.write("!");
        assert!(harness.text("b.rs").contains('!'));
        Ok(())
    }

    #[test]
    fn the_tab_limit_spares_what_is_on_screen() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.split(Direction::Right);
        harness.app.focus_pane(PaneId::FIRST);
        harness.app.select(0);
        harness.app.preferences.max_tabs = 2;
        harness.app.focus_pane(harness.app.panes.step(true));
        harness.app.open_tab(Path::new("c.rs"));
        harness.rest();
        assert_eq!(harness.fronts(), ["a.rs", "c.rs"]);
        assert_eq!(harness.app.tabs.len(), 2);
        Ok(())
    }

    #[test]
    fn the_panes_come_back_with_the_project() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.split(Direction::Right);
        harness.app.open_tab(Path::new("a.rs"));
        harness.split(Direction::Down);
        harness.app.open_tab(Path::new("c.rs"));
        harness.app.focus_pane(harness.app.panes.step(false));
        let mut again = Harness::open(harness.project);
        again.rest();
        assert_eq!(again.fronts(), ["b.rs", "a.rs", "c.rs"]);
        assert_eq!(again.active(), "a.rs");
        assert!(again.app.panes.is_split());
        Ok(())
    }

    impl Harness {
        /// Drags the tab of a file from the pane with the focus to a place in another one,
        /// given as parts of its width and height.
        fn drag(&mut self, file: &str, pane: usize, to: (f32, f32), escape: bool) {
            let id = tab_rect_id(self.app.panes.focused(), Path::new(file));
            let tab: Rect = self.ctx.data(|data| data.get_temp(id)).expect("a tab");
            let to = self.rect(pane).lerp_inside(vec2(to.0, to.1));
            self.drag_from(tab, to, escape);
        }

        fn drag_from(&mut self, tab: Rect, to: Pos2, escape: bool) {
            let from = tab.left_center() + vec2(20.0, 0.0);
            let button = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(Modifiers::NONE, vec![Event::PointerMoved(from)]);
            self.frame(Modifiers::NONE, vec![button(from, true)]);
            self.frame(
                Modifiers::NONE,
                vec![Event::PointerMoved(from.lerp(to, 0.5))],
            );
            self.frame(Modifiers::NONE, vec![Event::PointerMoved(to)]);
            if escape {
                self.key(Modifiers::NONE, Key::Escape);
            }
            self.frame(Modifiers::NONE, vec![button(to, false)]);
            self.rest();
        }
    }

    #[test]
    fn a_tab_dropped_at_a_side_goes_to_a_new_pane_there() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.drag("a.rs", 0, (0.95, 0.5), false);
        assert_eq!(harness.fronts(), ["b.rs", "a.rs"]);
        assert_eq!(harness.active(), "a.rs");
        assert_eq!(harness.app.strip(PaneId::FIRST), [1], "it moved");
        assert!(harness.caret().1);
        // The only tab of a pane stays in it, as in a split.
        harness.drag("a.rs", 1, (0.5, 0.95), false);
        assert_eq!(harness.fronts(), ["b.rs", "a.rs", "a.rs"]);
        Ok(())
    }

    #[test]
    fn a_tab_dropped_in_another_pane_moves_there() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.drag("a.rs", 0, (0.05, 0.5), false);
        assert_eq!(harness.fronts(), ["a.rs", "b.rs"]);
        harness.drag("a.rs", 1, (0.5, 0.5), false);
        assert_eq!(harness.fronts(), ["a.rs"], "the empty pane closed");
        assert_eq!(harness.app.strip(harness.app.panes.focused()), [0, 1]);
        harness.write("moved ");
        assert!(harness.text("a.rs").starts_with("moved "));
        Ok(())
    }

    #[test]
    fn a_tab_let_go_in_its_own_pane_or_with_escape_stays() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.drag("a.rs", 0, (0.5, 0.5), false);
        harness.drag("a.rs", 0, (0.95, 0.5), true);
        assert_eq!(harness.fronts(), ["b.rs"]);
        assert_eq!(harness.app.strip(PaneId::FIRST), [0, 1]);
        // Along the strip it changes its place among the tabs.
        harness.drag("a.rs", 0, (0.6, 0.02), false);
        assert_eq!(harness.app.tab_of(Path::new("a.rs")), Some(1));
        assert_eq!(harness.fronts(), ["b.rs"]);
        Ok(())
    }

    #[test]
    fn a_renamed_file_stays_in_its_panes() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.split(Direction::Right);
        harness.app.open_tab(Path::new("a.rs"));
        let root = harness.project.path();
        fs::rename(root.join("b.rs"), root.join("new.rs"))?;
        harness
            .app
            .follow_move(Path::new("b.rs"), Path::new("new.rs"));
        harness.rest();
        assert_eq!(harness.fronts(), ["new.rs", "a.rs"]);
        assert_eq!(harness.active(), "a.rs");
        Ok(())
    }

    /// `b.rs` alone in the first pane, `a.rs` alone in the second, which has the focus.
    fn apart() -> io::Result<Harness> {
        let mut harness = Harness::new()?;
        harness.drag("a.rs", 0, (0.95, 0.5), false);
        assert_eq!(harness.fronts(), ["b.rs", "a.rs"]);
        Ok(harness)
    }

    /// How many tabs each pane has, and which pane has the focus.
    fn strips(harness: &Harness) -> (Vec<usize>, usize) {
        let panes: Vec<_> = harness
            .app
            .panes
            .all()
            .iter()
            .map(|pane| pane.id())
            .collect();
        let focused = harness.app.panes.focused();
        let tabs = panes.iter().map(|id| harness.app.strip(*id).len());
        let at = panes.iter().position(|id| *id == focused);
        (tabs.collect(), at.expect("a pane has the focus"))
    }

    #[test]
    fn a_file_renamed_in_a_pane_without_the_focus_stays_there() -> io::Result<()> {
        let mut harness = apart()?;
        let root = harness.project.path();
        fs::rename(root.join("b.rs"), root.join("new.rs"))?;
        harness
            .app
            .follow_move(Path::new("b.rs"), Path::new("new.rs"));
        harness.rest();
        assert_eq!(harness.fronts(), ["new.rs", "a.rs"]);
        assert_eq!(harness.active(), "a.rs");
        assert_eq!(strips(&harness), (vec![1, 1], 1));
        Ok(())
    }

    #[test]
    fn closing_everything_asks_in_the_pane_of_the_unsaved_file() -> io::Result<()> {
        let mut harness = apart()?;
        harness.app.focus_pane(PaneId::FIRST);
        harness.rest();
        harness.write("unsaved ");
        harness.key(Modifiers::NONE, Key::F6);
        assert_eq!(strips(&harness), (vec![1, 1], 1));
        harness.app.close_files(0..2);
        harness.rest();
        assert!(matches!(harness.app.closing, crate::Closing::Files { .. }));
        assert_eq!(harness.active(), "b.rs");
        assert_eq!(strips(&harness), (vec![1, 1], 0));
        Ok(())
    }

    #[test]
    fn a_dragged_line_changes_the_sizes() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.split(Direction::Right);
        let from = pos2(harness.rect(0).right() + 2.5, 400.0);
        let to = from - vec2(200.0, 0.0);
        let width = harness.rect(0).width();
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let focused = harness.app.panes.focused();
        harness.frame(Modifiers::NONE, vec![Event::PointerMoved(from)]);
        harness.frame(Modifiers::NONE, vec![button(from, true)]);
        harness.frame(Modifiers::NONE, vec![Event::PointerMoved(to)]);
        harness.frame(Modifiers::NONE, vec![button(to, false)]);
        harness.rest();
        assert!((width - harness.rect(0).width() - 200.0).abs() < 2.0);
        assert_eq!(harness.app.panes.focused(), focused);
        Ok(())
    }

    use crate::tools::Tool;

    #[test]
    fn a_tool_has_one_pane_and_the_others_go_on() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.split(Direction::Right);
        harness
            .app
            .open_preferences(crate::preferences::Page::Editor);
        harness.rest();
        assert_eq!(harness.app.tool_focused(), Some(Tool::Settings));
        assert!(!harness.app.editor_shown());
        harness.write("lost");
        assert_eq!(harness.text("b.rs"), "other\n");
        // The file beside it is typed in while the tool stays.
        harness.click(harness.rect(0).left_top() + vec2(200.0, 100.0));
        assert_eq!(harness.app.tool_focused(), None);
        assert_eq!(harness.app.tool, Some(Tool::Settings));
        harness.write("kept");
        assert!(harness.text("b.rs").contains("kept"));
        harness.key(Modifiers::NONE, Key::F6);
        assert_eq!(harness.app.tool_focused(), Some(Tool::Settings));
        harness.write("lost");
        assert!(!harness.text("b.rs").contains("lost"));
        // A file that the other pane has opens there; closing the tool shows what was behind.
        harness.app.open_tab(Path::new("b.rs"));
        harness.rest();
        assert_eq!(harness.app.tool, None, "both panes have it");
        harness.app.tool = Some(Tool::Settings);
        harness.app.close_tool(Tool::Settings);
        harness.rest();
        assert_eq!(harness.fronts(), ["b.rs", "b.rs"]);
        Ok(())
    }

    #[test]
    fn a_tool_is_split_off_and_its_pane_closes_with_it() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness
            .app
            .open_preferences(crate::preferences::Page::Editor);
        harness.split(Direction::Right);
        assert_eq!(harness.app.panes.all().len(), 2);
        assert_eq!(harness.fronts(), ["b.rs"], "the tool is alone in its pane");
        assert_eq!(harness.app.tool_focused(), Some(Tool::Settings));
        // Alone in its pane it has nothing to be split from.
        harness.split(Direction::Down);
        assert_eq!(harness.app.panes.all().len(), 2);
        harness.app.open_tab(Path::new("a.rs"));
        harness.rest();
        assert_eq!(harness.app.panes.focused(), PaneId::FIRST);
        assert_eq!(harness.app.tool, Some(Tool::Settings), "it stays in view");
        harness.write("x");
        harness.key(Modifiers::NONE, Key::F6);
        assert_eq!(harness.app.tool_focused(), Some(Tool::Settings));
        harness.key(Modifiers::COMMAND | Modifiers::CTRL, Key::W);
        assert_eq!(harness.app.tool, None);
        harness.rest();
        assert_eq!(harness.fronts(), ["a.rs"]);
        assert!(!harness.app.panes.is_split());
        harness.write("typed");
        assert!(harness.text("a.rs").contains("typed"));
        Ok(())
    }

    #[test]
    fn a_dragged_tool_goes_beside_the_file() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness
            .app
            .open_preferences(crate::preferences::Page::Editor);
        harness.rest();
        let id = crate::ui::editor::tool_tab_rect_id(Tool::Settings);
        let tab: Rect = harness.ctx.data(|data| data.get_temp(id)).expect("a tab");
        let to = harness.rect(0).lerp_inside(vec2(0.95, 0.5));
        harness.drag_from(tab, to, false);
        assert_eq!(harness.app.panes.all().len(), 2);
        assert_eq!(harness.fronts(), ["b.rs"]);
        assert_eq!(harness.app.tool_focused(), Some(Tool::Settings));
        // The tools are not saved with the panes.
        let mut again = Harness::open(harness.project);
        again.rest();
        assert!(!again.app.panes.is_split());
        Ok(())
    }

    /// `notes.md` in front of the only pane.
    fn markdown() -> io::Result<Harness> {
        let mut harness = Harness::new()?;
        let text = "# Title\n\n[other](b.rs)\n";
        fs::write(harness.project.path().join("notes.md"), text)?;
        harness.app.open_tab(Path::new("notes.md"));
        harness.rest();
        Ok(harness)
    }

    #[test]
    fn a_preview_beside_follows_what_is_typed() -> io::Result<()> {
        let mut harness = markdown()?;
        let index = harness.app.active.expect("an active tab");
        harness.app.preview_beside(index, PaneId::FIRST);
        harness.rest();
        assert_eq!(harness.fronts(), ["notes.md", "notes.md"]);
        assert_eq!(harness.app.panes.focused(), PaneId::FIRST);
        assert!(harness.caret().1, "typing goes on in the text");
        harness.write("New ");
        assert!(harness.text("notes.md").contains("New "));
        // The one that is shown already is used again.
        harness.app.preview_beside(index, PaneId::FIRST);
        harness.rest();
        assert_eq!(harness.app.panes.all().len(), 2);
        Ok(())
    }

    #[test]
    fn keys_in_a_preview_change_no_file() -> io::Result<()> {
        let mut harness = markdown()?;
        harness.split(Direction::Right);
        let index = harness.app.active.expect("an active tab");
        harness
            .app
            .toggle_preview(index, harness.app.panes.focused());
        harness.rest();
        assert!(!harness.app.editor_shown());
        let before = harness.text("notes.md").to_owned();
        harness.write("lost");
        assert_eq!(harness.text("notes.md"), before);
        // The other pane goes on being an editor.
        harness.key(Modifiers::NONE, Key::F6);
        harness.write("kept ");
        assert!(harness.text("notes.md").contains("kept "));
        harness.key(Modifiers::NONE, Key::F6);
        harness.write("lost");
        assert!(!harness.text("notes.md").contains("lost"));
        Ok(())
    }

    #[test]
    fn a_jump_shows_the_text_in_place_of_the_preview() -> io::Result<()> {
        let mut harness = markdown()?;
        let index = harness.app.active.expect("an active tab");
        harness.app.toggle_preview(index, PaneId::FIRST);
        harness.rest();
        let position = crate::language::Position {
            line: 2,
            character: 0,
        };
        harness.app.open_at(Path::new("notes.md"), position);
        harness.rest();
        assert!(!harness.app.panes.previewing());
        assert_eq!(harness.caret(), (9, true));
        Ok(())
    }

    #[test]
    fn find_in_a_preview_shows_the_text_in_its_place() -> io::Result<()> {
        let mut harness = markdown()?;
        let index = harness.app.active.expect("an active tab");
        harness.app.toggle_preview(index, PaneId::FIRST);
        harness.rest();
        harness.key(Modifiers::COMMAND | Modifiers::CTRL, Key::F);
        assert!(!harness.app.panes.previewing());
        assert!(harness.app.find.open);
        let find = egui::Id::unique("neruvik-find");
        assert!(harness.ctx.memory(|memory| memory.has_focus(find)));
        Ok(())
    }

    #[test]
    fn find_in_a_preview_goes_to_the_text_beside_it() -> io::Result<()> {
        let mut harness = markdown()?;
        let index = harness.app.active.expect("an active tab");
        harness.app.preview_beside(index, PaneId::FIRST);
        harness.rest();
        harness.key(Modifiers::NONE, Key::F6);
        assert!(harness.app.panes.previewing());
        harness.key(Modifiers::COMMAND | Modifiers::CTRL, Key::F);
        assert_eq!(harness.app.panes.focused(), PaneId::FIRST);
        assert!(harness.app.find.open);
        let path = Path::new("notes.md");
        let panes = harness.app.panes.all();
        assert!(panes.iter().any(|pane| pane.previews(path)));
        Ok(())
    }

    #[test]
    fn find_with_a_tool_in_front_leaves_the_preview() -> io::Result<()> {
        let mut harness = markdown()?;
        let index = harness.app.active.expect("an active tab");
        harness.app.toggle_preview(index, PaneId::FIRST);
        harness.rest();
        harness
            .app
            .open_preferences(crate::preferences::Page::Editor);
        harness.rest();
        harness.key(Modifiers::COMMAND | Modifiers::CTRL, Key::F);
        assert!(!harness.app.find.open);
        assert!(harness.app.panes.previewing());
        Ok(())
    }

    #[test]
    fn a_preview_shows_the_pictures_of_the_project() -> io::Result<()> {
        fn shows(shape: &egui::Shape, size: egui::Vec2) -> bool {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().any(|shape| shows(shape, size)),
                egui::Shape::Rect(shape) => {
                    shape.brush.is_some() && (shape.rect.size() - size).length() < 1.0
                }
                _ => false,
            }
        }
        let mut harness = Harness::new()?;
        let folder = harness.project.path().join("docs");
        fs::create_dir(&folder)?;
        fs::write(folder.join("a.md"), "![Logo](logo.png)\n")?;
        image::RgbaImage::new(37, 23)
            .save(folder.join("logo.png"))
            .map_err(io::Error::other)?;
        harness.app.preferences.markdown_view = crate::preview::View::Rendered;
        harness.app.open_to_read(Path::new("docs/a.md"));
        for _ in 0..500 {
            harness.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))),
                time: Some(harness.time),
                ..Default::default()
            };
            let app = &mut harness.app;
            let output = harness.ctx.run_ui_quiet(input, |ui| app.workbench(ui));
            let shapes = &output.shapes;
            if shapes
                .iter()
                .any(|clipped| shows(&clipped.shape, vec2(37.0, 23.0)))
            {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the picture is not shown");
    }

    #[test]
    fn a_file_opened_to_be_read_follows_the_setting() -> io::Result<()> {
        let mut harness = Harness::new()?;
        let root = harness.project.path().to_path_buf();
        for (file, text) in [("a.md", "# A\n"), ("b.md", "# B\n"), ("empty.md", "\n")] {
            fs::write(root.join(file), text)?;
        }
        harness.app.open_to_read(Path::new("a.md"));
        harness.rest();
        assert!(!harness.app.panes.previewing(), "text unless set otherwise");
        harness.app.preferences.markdown_view = crate::preview::View::Rendered;
        for (file, rendered) in [
            ("b.md", true),
            // It has a tab with its text already.
            ("a.md", false),
            ("empty.md", false),
            ("c.rs", false),
            ("b.md", true),
        ] {
            harness.app.open_to_read(Path::new(file));
            harness.rest();
            assert_eq!(harness.active(), file);
            assert_eq!(harness.app.panes.previewing(), rendered, "{file}");
        }
        // The files come back as they were shown, whatever the setting is.
        harness
            .app
            .select(harness.app.tab_of(Path::new("a.md")).expect("open"));
        harness.rest();
        let ctx = harness.ctx.clone();
        harness.app.persist_session();
        harness.app.close_project();
        harness.app.open_project(&root, &ctx);
        harness.rest();
        assert_eq!(harness.active(), "a.md");
        assert!(!harness.app.panes.previewing());
        Ok(())
    }

    #[test]
    fn a_jump_into_a_file_opens_its_text_whatever_the_setting_is() -> io::Result<()> {
        let mut harness = Harness::new()?;
        fs::write(harness.project.path().join("a.md"), "# A\n\ntext\n")?;
        harness.app.preferences.markdown_view = crate::preview::View::Rendered;
        let position = crate::language::Position {
            line: 2,
            character: 0,
        };
        harness.app.open_at(Path::new("a.md"), position);
        harness.rest();
        assert!(!harness.app.panes.previewing());
        assert_eq!(harness.caret(), (5, true));
        Ok(())
    }

    #[test]
    fn a_preview_comes_back_with_the_project() -> io::Result<()> {
        let mut harness = markdown()?;
        let index = harness.app.active.expect("an active tab");
        harness.app.toggle_preview(index, PaneId::FIRST);
        let mut again = Harness::open(harness.project);
        again.rest();
        assert!(again.app.panes.previewing());
        assert_eq!(again.active(), "notes.md");
        Ok(())
    }

    #[test]
    fn the_jump_to_a_bracket_does_not_split() -> io::Result<()> {
        let mut harness = Harness::new()?;
        let keys = Modifiers::COMMAND | Modifiers::CTRL | Modifiers::SHIFT;
        harness.key(keys, Key::Backslash);
        assert_eq!(harness.fronts(), ["b.rs"]);
        Ok(())
    }
}
