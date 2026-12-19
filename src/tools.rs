use std::borrow::Cow;

use super::{App, Frame, elastic_workspace, pal};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tool {
    Settings,
    Runs,
    Review,
    Trace,
    Proposal,
    Commit,
    Diff,
    Hunks,
    Conflicts,
    Elasticsearch,
    HttpHistory,
    HttpCompare,
}

impl Tool {
    /// Identifier for egui state that does not depend on the displayed title.
    pub fn id(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Runs => "runs",
            Self::Review => "review",
            Self::Trace => "trace",
            Self::Proposal => "proposal",
            Self::Commit => "commit",
            Self::Diff => "diff",
            Self::Hunks => "hunks",
            Self::Conflicts => "conflicts",
            Self::Elasticsearch => "elasticsearch",
            Self::HttpHistory => "http-history",
            Self::HttpCompare => "http-compare",
        }
    }

    pub fn title(self) -> Cow<'static, str> {
        match self {
            Self::Settings => t!("rail.settings"),
            Self::Runs => t!("tools.runs"),
            Self::Review => t!("tools.review"),
            Self::Trace => t!("tools.trace"),
            Self::Proposal => t!("tools.proposal"),
            Self::Commit => Cow::Borrowed("Commit"),
            Self::Diff => t!("tools.diff"),
            Self::Hunks => t!("tools.hunks"),
            Self::Conflicts => t!("tools.conflicts"),
            Self::Elasticsearch => Cow::Borrowed("Elasticsearch"),
            Self::HttpHistory => t!("http.history.title"),
            Self::HttpCompare => t!("http.compare.tab"),
        }
    }
}

impl App {
    pub(super) fn show_tool(&mut self, tool: Tool) {
        if !self.tools.contains(&tool) {
            self.tools.push(tool);
        }
        self.tool = Some(tool);
    }

    fn tool_alive(&self, tool: Tool) -> bool {
        match tool {
            Tool::Settings => self.preferences_open,
            Tool::Runs => self.run_editor.is_some(),
            Tool::Review => self.reviews.review.is_some(),
            Tool::Trace => self.trace.open,
            Tool::Proposal => self.proposal_open && self.proposal.is_some(),
            Tool::Commit => self.commit_view.is_some(),
            Tool::Diff => self.git.diff.is_some(),
            Tool::Hunks => self
                .work
                .as_ref()
                .is_some_and(|work| !work.hunks.is_empty()),
            Tool::Conflicts => self.conflict.is_some(),
            Tool::Elasticsearch => self.elastic_workspace.is_open(),
            Tool::HttpHistory => self.http.history.is_some(),
            Tool::HttpCompare => self.http.compare.is_some(),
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
            self.tool = self.tools.last().copied().filter(|_| self.active.is_none());
        }
    }

    pub(super) fn close_tool(&mut self, tool: Tool) {
        match tool {
            Tool::Settings => self.preferences_open = false,
            Tool::Runs => self.run_editor = None,
            Tool::Review => self.reviews.review = None,
            Tool::Trace => self.trace.open = false,
            Tool::Proposal => self.proposal_open = false,
            Tool::Commit => self.commit_view = None,
            Tool::Diff => self.git.diff = None,
            Tool::Hunks => {}
            Tool::Conflicts => self.conflict = None,
            Tool::Elasticsearch => {
                self.close_elastic_rest_view();
                self.elastic_workspace = elastic_workspace::Panel::default();
            }
            Tool::HttpHistory => self.http.history = None,
            Tool::HttpCompare => self.http.compare = None,
        }
        self.prune_tools();
    }

    pub(super) fn tool_window(&self, tool: Tool) -> Option<egui::Window<'static>> {
        if self.tool != Some(tool) {
            return None;
        }
        let rect = self.tool_rect?;
        // The window's size is its content's: the frame's margin comes on top of it, so the
        // content gets the editor area less the margin and the window fits the area exactly.
        let margin = 16.0;
        Some(
            egui::Window::new(tool.title())
                .id(egui::Id::unique(("tool", tool.id())))
                .title_bar(false)
                .fixed_pos(rect.min)
                .fixed_size(
                    (rect.size() - egui::vec2(2.0 * margin, 2.0 * margin)).max(egui::Vec2::ZERO),
                )
                .collapsible(false)
                .resizable(false)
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
