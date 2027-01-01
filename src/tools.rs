use std::borrow::Cow;

use super::{App, Frame, elastic_workspace, pal};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Tool {
    Agent,
    Settings,
    Runs,
    Review,
    Trace,
    Proposal,
    Commit,
    Diff,
    Compare,
    Hunks,
    Conflicts,
    Elasticsearch,
    HttpHistory,
    HttpCompare,
    Map,
    /// A background task, by its id.
    Task(u64),
    /// A plan, by its place among those that were opened.
    Plan(usize),
    /// A table of a database, by the id of its page.
    Table(u64),
}

impl Tool {
    /// Identifier for egui state that does not depend on the displayed title. Tasks, plans and
    /// tables have a tab each, so the tool itself tells their tabs apart.
    pub fn id(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Settings => "settings",
            Self::Runs => "runs",
            Self::Review => "review",
            Self::Trace => "trace",
            Self::Proposal => "proposal",
            Self::Commit => "commit",
            Self::Diff => "diff",
            Self::Compare => "compare",
            Self::Hunks => "hunks",
            Self::Conflicts => "conflicts",
            Self::Elasticsearch => "elasticsearch",
            Self::HttpHistory => "http-history",
            Self::HttpCompare => "http-compare",
            Self::Map => "map",
            Self::Task(_) => "task",
            Self::Plan(_) => "plan",
            Self::Table(_) => "table",
        }
    }

    /// The id of the window that some tools are drawn in.
    pub(crate) fn window(self) -> egui::Id {
        egui::Id::unique(("tool", self.id()))
    }

    pub fn title(self) -> Cow<'static, str> {
        match self {
            Self::Agent => Cow::Borrowed("Agent"),
            Self::Settings => t!("rail.settings"),
            Self::Runs => t!("tools.runs"),
            Self::Review => t!("tools.review"),
            Self::Trace => t!("tools.trace"),
            Self::Proposal => t!("tools.proposal"),
            Self::Commit => Cow::Borrowed("Commit"),
            Self::Diff => t!("tools.diff"),
            Self::Compare => t!("compare.title"),
            Self::Hunks => t!("tools.hunks"),
            Self::Conflicts => t!("tools.conflicts"),
            Self::Elasticsearch => Cow::Borrowed("Elasticsearch"),
            Self::HttpHistory => t!("http.history.title"),
            Self::HttpCompare => t!("http.compare.tab"),
            Self::Map => t!("map.title"),
            Self::Task(_) => t!("tasks_panel.task"),
            Self::Plan(_) => t!("specs.plan"),
            Self::Table(_) => t!("database.table.title"),
        }
    }
}

impl App {
    pub(super) fn show_tool(&mut self, tool: Tool) {
        if !self.tools.contains(&tool) {
            self.tools.push(tool);
        }
        self.tool = Some(tool);
        self.open_problem = None;
        let pane = self.panes.tools();
        self.sync_panes();
        if let Some(pane) = pane.filter(|pane| *pane != self.panes.focused()) {
            self.focus_pane(pane);
        }
    }

    fn tool_alive(&self, tool: Tool) -> bool {
        match tool {
            Tool::Agent => true,
            Tool::Settings => self.preferences_open,
            Tool::Runs => self.run_editor.is_some(),
            Tool::Review => self.reviews.review.is_some(),
            Tool::Trace => self.trace.open,
            Tool::Proposal => self.proposal_open && self.proposal.is_some(),
            Tool::Commit => self.commit_view.is_some(),
            Tool::Diff => self.git.diff.is_some(),
            Tool::Compare => self.compare.is_some(),
            Tool::Hunks => self
                .work
                .as_ref()
                .is_some_and(|work| !work.hunks.is_empty()),
            Tool::Conflicts => self.conflict.is_some(),
            Tool::Elasticsearch => self.elastic_workspace.is_open(),
            Tool::HttpHistory => self.http.history.is_some(),
            Tool::HttpCompare => self.http.compare.is_some(),
            Tool::Map => self.views.map_open && self.workspace.is_some(),
            Tool::Task(id) => self.tasks.find(id).is_some(),
            Tool::Plan(at) => self.specs.opened(at).is_some(),
            Tool::Table(id) => self.table_open(id),
        }
    }

    pub(super) fn prune_tools(&mut self) {
        let alive: Vec<Tool> = self
            .tools
            .iter()
            .copied()
            .filter(|tool| self.tool_alive(*tool))
            .collect();
        self.tools = alive;
        if self.tool.is_some_and(|tool| !self.tools.contains(&tool)) {
            let files = |pane| !self.strip(pane).is_empty();
            let last = self.tools.last().copied();
            self.tool = last.filter(|_| !self.panes.tools().is_some_and(files));
            let focused = self.panes.focused();
            self.sync_panes();
            if self.panes.tools().is_none() && self.panes.is_split()
                || self.panes.focused() != focused
            {
                self.focus_editor = true;
            }
        }
    }

    pub(super) fn close_tool(&mut self, tool: Tool) {
        match tool {
            Tool::Agent => self.tools.retain(|item| *item != Tool::Agent),
            Tool::Settings => self.preferences_open = false,
            Tool::Runs => self.close_run_editor(),
            Tool::Review => self.reviews.review = None,
            Tool::Trace => self.trace.open = false,
            Tool::Proposal => self.proposal_open = false,
            Tool::Commit => self.commit_view = None,
            Tool::Diff => self.git.diff = None,
            Tool::Compare => self.compare = None,
            Tool::Hunks => {}
            Tool::Conflicts => self.conflict = None,
            Tool::Table(id) => self.close_table(id),
            Tool::Elasticsearch => {
                self.close_elastic_views();
                self.elastic_workspace = elastic_workspace::Panel::default();
            }
            Tool::HttpHistory => self.http.history = None,
            Tool::HttpCompare => self.http.compare = None,
            Tool::Map => self.views.map_open = false,
            Tool::Task(_) | Tool::Plan(_) => self.tools.retain(|item| *item != tool),
        }
        self.prune_tools();
    }

    /// What a tool's tab says: the diff names its file.
    pub(super) fn tool_title(&self, tool: Tool) -> String {
        if tool == Tool::Compare
            && let Some(title) = self.compare_title()
        {
            return title;
        }
        if tool == Tool::Review
            && let Some(title) = self.review_title()
        {
            return title;
        }
        match tool {
            Tool::Task(id) => {
                if let Some(task) = self.tasks.find(id) {
                    return task.title.clone();
                }
            }
            Tool::Plan(at) => {
                if let Some(plan) = self.specs.opened(at) {
                    return self.specs.title_of(plan);
                }
            }
            Tool::Table(id) => {
                if let Some(title) = self.table_title(id) {
                    return title;
                }
            }
            _ => {}
        }
        let file = match tool {
            Tool::Diff => self.git.diff.as_ref().and_then(|diff| diff.path.as_deref()),
            _ => None,
        };
        match file.and_then(|path| path.file_name()) {
            Some(name) => format!("{} \u{b7} {}", name.to_string_lossy(), tool.title()),
            None => tool.title().into_owned(),
        }
    }

    pub(super) fn tool_window(&self, tool: Tool) -> Option<egui::Window<'static>> {
        self.tool_window_with(tool, 16.0)
    }

    /// The tool's window with a margin of its own, which is 0 when the content draws its own bars.
    pub(super) fn tool_window_with(
        &self,
        tool: Tool,
        margin: f32,
    ) -> Option<egui::Window<'static>> {
        #[expect(
            clippy::disallowed_methods,
            reason = "the page of a tab is as large as the tab"
        )]
        let window = egui::Window::new(tool.title());
        if self.tool != Some(tool) {
            return None;
        }
        let rect = self.tool_rect?;
        // The window's size is its content's: the frame's margin comes on top of it, so the
        // content gets the editor area less the margin and the window fits the area exactly.
        Some(
            window
                .id(tool.window())
                .title_bar(false)
                .fixed_pos(rect.min)
                .fixed_size(
                    (rect.size() - egui::vec2(2.0 * margin, 2.0 * margin)).max(egui::Vec2::ZERO),
                )
                .collapsible(false)
                .resizable(false)
                // Under the panels that cover the editor.
                .order(egui::Order::Background)
                .frame(Frame::new().fill(pal().base).inner_margin(margin)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences;
    use egui::Context;
    use std::fs;
    use std::path::Path;

    #[test]
    fn agent_session_survives_file_switches_and_reopening() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("main.rs"), "fn main() {}").unwrap();
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.preferences_path = None;
        app.open_project(temp.path(), &ctx);
        app.preferences.agent_in_tab = true;
        app.agent_session = 42;
        app.show_tool(Tool::Agent);
        app.open_tab(Path::new("main.rs"));
        assert_eq!(app.tool, None);
        app.show_tool(Tool::Agent);
        assert_eq!(app.tools, [Tool::Agent]);
        app.close_tool(Tool::Agent);
        assert!(app.tools.is_empty(), "{:?}", app.tools);
        app.show_tool(Tool::Agent);
        assert_eq!(app.agent_session, 42);
    }

    #[test]
    fn tool_tabs_open_switch_and_close() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("main.rs"), "fn main() {}\n").unwrap();
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.preferences_path = None;
        app.open_project(temp.path(), &ctx);
        app.open_tab(Path::new("main.rs"));
        app.open_preferences(preferences::Page::Editor);
        app.open_run_editor();
        assert_eq!(app.tools, [Tool::Settings, Tool::Runs]);
        assert_eq!(app.tool, Some(Tool::Runs));
        app.open_tab(Path::new("main.rs"));
        assert_eq!(app.tool, None);
        app.tool = Some(Tool::Settings);
        app.close_tool(Tool::Settings);
        assert_eq!(app.tools, [Tool::Runs]);
        assert!(!app.preferences_open);
        assert_eq!(app.tool, None);
        app.run_editor = None;
        app.prune_tools();
        assert!(app.tools.is_empty(), "{:?}", app.tools);
    }
}
