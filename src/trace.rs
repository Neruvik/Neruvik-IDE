use super::{
    App, Context, Frame, HashMap, Location, Path, PathBuf, RichText, Ui, Value, dataflow, git,
    json, language, pal, tools,
};
use crate::button::ActionButton;
use crate::segmented::{Choice, Segmented};
use crate::tabs::{self, TabStrip};

const MAX_DEPTH: usize = 16;

#[derive(Clone, Copy, PartialEq)]
pub enum Direction {
    Incoming,
    Outgoing,
}

impl Direction {
    fn method(self) -> &'static str {
        match self {
            Self::Incoming => "callHierarchy/incomingCalls",
            Self::Outgoing => "callHierarchy/outgoingCalls",
        }
    }

    fn field(self) -> &'static str {
        match self {
            Self::Incoming => "from",
            Self::Outgoing => "to",
        }
    }
}

pub struct Node {
    item: Value,
    name: String,
    detail: String,
    location: Option<Location>,
    calls: Vec<Location>,
    children: Option<Vec<usize>>,
}

impl Node {
    fn new(item: Value, calls: Vec<Location>) -> Self {
        let location = serde_json::from_value(json!({
            "uri": item["uri"],
            "range": item["selectionRange"],
        }))
        .ok();
        Self {
            name: item["name"].as_str().unwrap_or("?").to_owned(),
            detail: item["detail"].as_str().unwrap_or_default().to_owned(),
            location,
            calls,
            children: None,
            item,
        }
    }
}

pub enum Pending {
    Children(usize),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Calls,
    Data,
    Compare,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Baseline {
    /// HEAD against the current text.
    Head,
    /// The current text against the agent's proposal.
    Proposal,
}

pub struct Trace {
    pub open: bool,
    pub page: Page,
    baseline: Baseline,
    data: Option<Result<(PathBuf, dataflow::Flow), String>>,
    comparison: Option<Result<dataflow::Comparison, String>>,
    pub server: String,
    pub direction: Direction,
    nodes: Vec<Node>,
    roots: Vec<usize>,
    pub pending: HashMap<u64, Pending>,
    pub error: Option<String>,
}

impl Default for Trace {
    fn default() -> Self {
        Self {
            open: false,
            page: Page::Calls,
            baseline: Baseline::Head,
            data: None,
            comparison: None,
            server: String::new(),
            direction: Direction::Incoming,
            nodes: Vec::new(),
            roots: Vec::new(),
            pending: HashMap::new(),
            error: None,
        }
    }
}

fn locations(uri: &Value, ranges: &Value) -> Vec<Location> {
    ranges
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|range| serde_json::from_value(json!({"uri": uri, "range": range})).ok())
        .collect()
}

impl Trace {
    pub fn start(&mut self, server: String, items: &Value) {
        self.nodes.clear();
        self.roots.clear();
        self.pending.clear();
        self.server = server;
        self.open = true;
        self.error = None;
        self.data = None;
        self.comparison = None;
        for item in items.as_array().into_iter().flatten() {
            self.roots.push(self.nodes.len());
            self.nodes.push(Node::new(item.clone(), Vec::new()));
        }
        if self.roots.is_empty() {
            self.error = Some(t!("trace.error.no_symbol").into_owned());
        }
    }

    pub fn set_direction(&mut self, direction: Direction) {
        if self.direction == direction {
            return;
        }
        self.direction = direction;
        self.pending.clear();
        let roots: Vec<Value> = self
            .roots
            .iter()
            .map(|&index| self.nodes[index].item.clone())
            .collect();
        self.nodes.clear();
        self.roots.clear();
        for item in roots {
            self.roots.push(self.nodes.len());
            self.nodes.push(Node::new(item, Vec::new()));
        }
    }

    pub fn receive(&mut self, pending: &Pending, message: &Value) {
        let &Pending::Children(parent) = pending;
        if let Some(error) = message.get("error") {
            self.error = Some(
                error["message"]
                    .as_str()
                    .map_or_else(|| t!("trace.error.server").into_owned(), Into::into),
            );
            self.nodes[parent].children = Some(Vec::new());
            return;
        }
        let field = self.direction.field();
        let parent_uri = self.nodes[parent].item["uri"].clone();
        let mut children = Vec::new();
        for call in message["result"].as_array().into_iter().flatten() {
            let item = call[field].clone();
            let uri = match self.direction {
                Direction::Incoming => item["uri"].clone(),
                Direction::Outgoing => parent_uri.clone(),
            };
            let calls = locations(&uri, &call["fromRanges"]);
            children.push(self.nodes.len());
            self.nodes.push(Node::new(item, calls));
        }
        self.nodes[parent].children = Some(children);
    }

    fn request(&self, index: usize) -> Value {
        json!({"method": self.direction.method(), "params": {"item": self.nodes[index].item}})
    }
}

enum Click {
    Open(Location),
    Load(usize),
    Line(PathBuf, usize),
    Refresh,
}

fn line_link(ui: &mut Ui, path: &Path, clicks: &mut Vec<Click>, label: &str, lines: &[usize]) {
    if lines.is_empty() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(label).size(11.5).color(pal().muted));
        for &line in lines {
            if ui
                .add(ActionButton::secondary((line + 1).to_string()).row())
                .clicked()
            {
                clicks.push(Click::Line(path.to_path_buf(), line));
            }
        }
    });
}

/// The button that reads what a page shows again.
fn refresh_button(ui: &mut Ui) -> bool {
    ui.add(ActionButton::secondary(t!("trace.refresh")).toolbar())
        .clicked()
}

impl App {
    pub(super) fn trace_window(&mut self, ctx: &Context) {
        if !self.trace.open {
            return;
        }
        let mut clicks = Vec::new();
        let mut direction = self.trace.direction;
        let title = self.trace.roots.first().map_or_else(
            || t!("trace.title").into_owned(),
            |&root| t!("trace.title_named", name = self.trace.nodes[root].name).into_owned(),
        );
        let Some(window) = self.tool_window(tools::Tool::Trace) else {
            return;
        };
        let mut page = self.trace.page;
        let mut baseline = self.trace.baseline;
        let has_proposal = self.proposal.is_some();
        window.show(ctx, |ui| {
            ui.heading(title);
            let tabs = [
                (Page::Calls, t!("trace.page.calls")),
                (Page::Data, t!("trace.page.data")),
                (Page::Compare, t!("trace.page.compare")),
            ];
            let tab = TabStrip::new(t!("trace.title"), tabs).show(ui, &mut page);
            ui.add_space(6.0);
            tabs::panel(ui, tab.selected, |ui| {
                if page == Page::Data {
                    self.data_page(ui, &mut clicks);
                    return;
                }
                if page == Page::Compare {
                    ui.horizontal(|ui| {
                        let options = [
                            Choice::new(Baseline::Head, t!("trace.baseline.head")),
                            Choice::new(Baseline::Proposal, t!("trace.baseline.proposal"))
                                .enabled(has_proposal),
                        ];
                        Segmented::new(t!("trace.baseline"), options).show(ui, &mut baseline);
                        if refresh_button(ui) {
                            clicks.push(Click::Refresh);
                        }
                    });
                    ui.separator();
                    self.compare_page(ui);
                    return;
                }
                ui.horizontal(|ui| {
                    let options = [
                        (Direction::Incoming, t!("trace.direction.incoming")),
                        (Direction::Outgoing, t!("trace.direction.outgoing")),
                    ];
                    Segmented::new(t!("trace.direction"), options).show(ui, &mut direction);
                    ui.label(RichText::new(format!("· {}", self.trace.server)).color(pal().muted));
                });
                ui.separator();
                if let Some(error) = &self.trace.error {
                    ui.label(RichText::new(error).color(pal().amber));
                }
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let root = self.workspace.as_ref().map(|w| w.root().to_path_buf());
                        for &index in &self.trace.roots {
                            self.trace_node(ui, index, 0, root.as_deref(), &mut clicks);
                        }
                    });
            });
        });
        self.trace.set_direction(direction);
        if baseline != self.trace.baseline {
            self.trace.baseline = baseline;
            self.trace.comparison = None;
        }
        self.trace.page = page;
        if page == Page::Data && self.trace.data.is_none() {
            self.trace.data = Some(self.trace_flow());
        }
        if page == Page::Compare && self.trace.comparison.is_none() {
            self.trace.comparison = Some(self.trace_comparison());
        }
        for click in clicks {
            match click {
                Click::Open(location) => self.navigate(&location),
                Click::Load(index) => self.load_trace(index),
                Click::Line(path, line) => {
                    self.open_at(&path, language::Position { line, character: 0 });
                }
                Click::Refresh => {
                    self.trace.data = None;
                    self.trace.comparison = None;
                }
            }
        }
    }

    /// Project-relative path, declaration line and name of the traced function.
    fn trace_root(&self) -> Result<(PathBuf, usize, String), String> {
        let node = self
            .trace
            .roots
            .first()
            .map(|&root| &self.trace.nodes[root])
            .ok_or_else(|| t!("trace.error.no_function").into_owned())?;
        let location = node
            .location
            .as_ref()
            .ok_or_else(|| t!("trace.error.no_location").into_owned())?;
        let full = location
            .uri
            .to_file_path()
            .map_err(|()| t!("trace.error.not_local").into_owned())?;
        let root = self
            .workspace
            .as_ref()
            .ok_or_else(|| t!("trace.error.open_project").into_owned())?
            .root();
        let relative = full
            .strip_prefix(root)
            .map_err(|_| t!("trace.error.outside_project").into_owned())?
            .to_path_buf();
        Ok((relative, location.range.start.line, node.name.clone()))
    }

    fn current_text(&self, relative: &Path) -> Result<String, String> {
        if let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| tab.editable() && tab.relative == relative)
        {
            return Ok(tab.text.clone());
        }
        let root = self
            .workspace
            .as_ref()
            .ok_or_else(|| t!("trace.error.open_project").into_owned())?
            .root();
        crate::FileText::read(&root.join(relative))
            .map(|file| file.text)
            .map_err(|error| error.to_string())
    }

    fn trace_flow(&self) -> Result<(PathBuf, dataflow::Flow), String> {
        let (relative, line, _) = self.trace_root()?;
        let text = self.current_text(&relative)?;
        let flow = dataflow::flow_at(&text, line, dataflow::is_python(&relative))
            .ok_or_else(|| t!("trace.error.no_body").into_owned())?;
        Ok((relative, flow))
    }

    fn trace_comparison(&self) -> Result<dataflow::Comparison, String> {
        let (relative, line, name) = self.trace_root()?;
        let python = dataflow::is_python(&relative);
        let current = self.current_text(&relative)?;
        let (before, after) = match self.trace.baseline {
            Baseline::Head => {
                let root = self
                    .workspace
                    .as_ref()
                    .ok_or_else(|| t!("trace.error.open_project").into_owned())?
                    .root();
                let head = git::base_text(root, &relative, git::Place::Head)?;
                (head, current)
            }
            Baseline::Proposal => {
                let proposal = self
                    .proposal
                    .as_ref()
                    .ok_or_else(|| t!("trace.error.no_proposal").into_owned())?;
                let file = proposal
                    .files
                    .iter()
                    .find(|file| file.path == relative)
                    .ok_or_else(|| t!("trace.error.proposal_unchanged").into_owned())?;
                (current, file.after.replace("\r\n", "\n"))
            }
        };
        let flow = |text: &str, fallback: Option<usize>| {
            dataflow::find_function(text, &name)
                .or(fallback)
                .and_then(|start| dataflow::flow_at(text, start, python))
        };
        let new = flow(
            &after,
            (self.trace.baseline == Baseline::Head).then_some(line),
        )
        .ok_or_else(|| t!("trace.error.not_in_new", name = name).into_owned())?;
        let Some(old) = flow(&before, None) else {
            return Err(t!(
                "trace.error.not_in_old",
                name = name,
                calls = new.call_names().into_iter().collect::<Vec<_>>().join(", ")
            )
            .into_owned());
        };
        Ok(dataflow::compare(&old, &new))
    }

    fn data_page(&self, ui: &mut Ui, clicks: &mut Vec<Click>) {
        if refresh_button(ui) {
            clicks.push(Click::Refresh);
        }
        let (path, flow) = match &self.trace.data {
            None => {
                ui.spinner();
                return;
            }
            Some(Err(error)) => {
                ui.label(RichText::new(error).color(pal().amber));
                return;
            }
            Some(Ok(data)) => data,
        };
        ui.label(
            RichText::new(t!("trace.data.intro"))
                .size(11.5)
                .color(pal().muted),
        );
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (title, role) in [
                    (t!("trace.data.parameters"), dataflow::Role::Parameter),
                    (t!("trace.data.fields"), dataflow::Role::Field),
                    (t!("trace.data.locals"), dataflow::Role::Local),
                ] {
                    let variables: Vec<_> =
                        flow.variables.iter().filter(|v| v.role == role).collect();
                    if variables.is_empty() {
                        continue;
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new(title).strong());
                    for variable in variables {
                        Frame::new()
                            .fill(pal().card)
                            .corner_radius(6.0)
                            .inner_margin(6.0)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let written = variable.written();
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&variable.name).monospace());
                                    if role == dataflow::Role::Field {
                                        let (text, color) = if written {
                                            (t!("trace.data.state_write"), pal().amber)
                                        } else {
                                            (t!("trace.data.state_read"), pal().accent)
                                        };
                                        ui.label(RichText::new(text).size(11.5).color(color));
                                    }
                                });
                                line_link(
                                    ui,
                                    path,
                                    clicks,
                                    &t!("trace.data.writes"),
                                    &variable.lines(|a| *a == dataflow::Access::Write),
                                );
                                line_link(
                                    ui,
                                    path,
                                    clicks,
                                    &t!("trace.data.reads"),
                                    &variable.lines(|a| *a == dataflow::Access::Read),
                                );
                                let mut passed: Vec<String> = variable
                                    .uses
                                    .iter()
                                    .filter_map(|u| match &u.access {
                                        dataflow::Access::Passed(call) => {
                                            Some(format!("{call} ({})", u.line + 1))
                                        }
                                        _ => None,
                                    })
                                    .collect();
                                passed.dedup();
                                if !passed.is_empty() {
                                    ui.label(
                                        RichText::new(t!(
                                            "trace.data.passed_to",
                                            calls = passed.join(", ")
                                        ))
                                        .size(11.5)
                                        .color(pal().green),
                                    );
                                }
                            });
                        ui.add_space(3.0);
                    }
                }
                ui.add_space(6.0);
                ui.label(RichText::new(t!("trace.data.output")).strong());
                if flow.returns.is_empty() {
                    ui.label(
                        RichText::new(t!("trace.data.no_return"))
                            .size(11.5)
                            .color(pal().muted),
                    );
                } else {
                    line_link(
                        ui,
                        path,
                        clicks,
                        &t!("trace.data.returns_at"),
                        &flow.returns,
                    );
                }
                ui.add_space(6.0);
                ui.label(RichText::new(t!("trace.data.calls")).strong());
                for (name, line) in &flow.calls {
                    if ui
                        .link(RichText::new(format!("{name} · {}", line + 1)).monospace())
                        .clicked()
                    {
                        clicks.push(Click::Line(path.clone(), *line));
                    }
                }
            });
    }

    fn compare_page(&self, ui: &mut Ui) {
        let comparison = match &self.trace.comparison {
            None => {
                ui.spinner();
                return;
            }
            Some(Err(error)) => {
                ui.label(RichText::new(error).color(pal().amber));
                return;
            }
            Some(Ok(comparison)) => comparison,
        };
        if comparison.unchanged() {
            ui.label(RichText::new(t!("trace.compare.unchanged")).color(pal().green));
            return;
        }
        let row = |ui: &mut Ui, title: &str, added: &[String], removed: &[String]| {
            if added.is_empty() && removed.is_empty() {
                return;
            }
            ui.add_space(6.0);
            ui.label(RichText::new(title).strong());
            for name in added {
                ui.label(
                    RichText::new(format!("+ {name}"))
                        .monospace()
                        .color(pal().green),
                );
            }
            for name in removed {
                ui.label(
                    RichText::new(format!("− {name}"))
                        .monospace()
                        .color(pal().error),
                );
            }
        };
        ui.columns(2, |columns| {
            columns[0].label(RichText::new(t!("trace.compare.before")).color(pal().muted));
            columns[0].label(
                RichText::new(format!("({})", comparison.parameters_before.join(", "))).monospace(),
            );
            columns[1].label(RichText::new(t!("trace.compare.after")).color(pal().muted));
            columns[1].label(
                RichText::new(format!("({})", comparison.parameters_after.join(", "))).monospace(),
            );
        });
        row(
            ui,
            &t!("trace.data.calls"),
            &comparison.calls_added,
            &comparison.calls_removed,
        );
        row(
            ui,
            &t!("trace.compare.writes"),
            &comparison.writes_added,
            &comparison.writes_removed,
        );
        row(
            ui,
            &t!("trace.compare.state_reads"),
            &comparison.reads_added,
            &comparison.reads_removed,
        );
        if comparison.returns.0 != comparison.returns.1 {
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!(
                    "return: {} → {}",
                    comparison.returns.0, comparison.returns.1
                ))
                .strong(),
            );
        }
    }

    fn trace_node(
        &self,
        ui: &mut Ui,
        index: usize,
        depth: usize,
        root: Option<&Path>,
        clicks: &mut Vec<Click>,
    ) {
        let node = &self.trace.nodes[index];
        let id = ui.make_persistent_id(("trace-node", index, depth, &node.name));
        let state = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            id,
            depth == 0,
        );
        if state.is_open()
            && node.children.is_none()
            && !self
                .trace
                .pending
                .values()
                .any(|p| matches!(p, Pending::Children(i) if *i == index))
        {
            clicks.push(Click::Load(index));
        }
        state
            .show_header(ui, |ui| {
                if ui
                    .link(RichText::new(&node.name).monospace().color(pal().ink))
                    .on_hover_text(t!("trace.node.definition.tooltip"))
                    .clicked()
                    && let Some(location) = &node.location
                {
                    clicks.push(Click::Open(location.clone()));
                }
                if let Some(location) = &node.location {
                    let path = location.uri.to_file_path().ok();
                    let shown = path
                        .as_deref()
                        .and_then(|path| root.and_then(|root| path.strip_prefix(root).ok()))
                        .map_or_else(
                            || location.uri.path().to_owned(),
                            |path| path.display().to_string(),
                        );
                    ui.label(
                        RichText::new(format!("{shown}:{}", location.range.start.line + 1))
                            .size(11.5)
                            .color(pal().muted),
                    );
                }
                if !node.detail.is_empty() {
                    ui.label(RichText::new(&node.detail).size(11.5).color(pal().muted));
                }
                if node.calls.len() > 1 {
                    ui.label(
                        RichText::new(format!("{}×", node.calls.len()))
                            .size(11.5)
                            .color(pal().accent),
                    );
                }
                if let Some(call) = node.calls.first()
                    && ui
                        .add(ActionButton::secondary(t!("trace.node.call_site")).row())
                        .on_hover_text(t!("trace.node.call_site.tooltip"))
                        .clicked()
                {
                    clicks.push(Click::Open(call.clone()));
                }
            })
            .body(|ui| match &node.children {
                None => {
                    ui.spinner();
                }
                Some(children) if children.is_empty() => {
                    ui.label(RichText::new(t!("trace.node.none")).color(pal().muted));
                }
                Some(_) if depth >= MAX_DEPTH => {
                    ui.label(RichText::new(t!("trace.node.too_deep")).color(pal().muted));
                }
                Some(children) => {
                    for &child in children {
                        self.trace_node(ui, child, depth + 1, root, clicks);
                    }
                }
            });
    }

    fn load_trace(&mut self, index: usize) {
        let id = self.next_id;
        let message = self.trace.request(index);
        let Some(client) = self.clients.get_mut(&self.trace.server) else {
            self.trace.error = Some(t!("trace.error.server_down").into_owned());
            return;
        };
        let mut message = message;
        message["id"] = json!(id);
        match client.send(message) {
            Ok(()) => {
                self.next_id += 1;
                self.trace.pending.insert(id, Pending::Children(index));
            }
            Err(error) => self.trace.error = Some(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn item(name: &str, uri: &str, line: u32) -> Value {
        let range =
            json!({"start": {"line": line, "character": 3}, "end": {"line": line, "character": 8}});
        json!({"name": name, "kind": 12, "uri": uri, "range": range, "selectionRange": range})
    }

    #[test]
    fn calls_build_a_tree_with_call_sites() {
        let mut trace = Trace::default();
        trace.start(
            "rust-analyzer".into(),
            &json!([item("run", "file:///p/a.rs", 4)]),
        );
        assert_eq!(trace.roots, [0]);
        assert_eq!(trace.request(0)["method"], "callHierarchy/incomingCalls");
        let range =
            json!({"start": {"line": 9, "character": 1}, "end": {"line": 9, "character": 4}});
        trace.receive(
            &Pending::Children(0),
            &json!({"result": [{"from": item("main", "file:///p/main.rs", 2), "fromRanges": [range, range]}]}),
        );
        let child = &trace.nodes[trace.nodes[0].children.as_ref().unwrap()[0]];
        assert_eq!(child.name, "main");
        assert_eq!(child.calls.len(), 2);
        assert_eq!(child.calls[0].uri.as_str(), "file:///p/main.rs");
        assert_eq!(child.calls[0].range.start.line, 9);

        trace.set_direction(Direction::Outgoing);
        assert_eq!(trace.nodes.len(), 1);
        assert!(trace.nodes[0].children.is_none());
        trace.receive(
            &Pending::Children(0),
            &json!({"result": [{"to": item("launch", "file:///p/runs.rs", 30), "fromRanges": [range]}]}),
        );
        let child = &trace.nodes[1];
        assert_eq!(child.name, "launch");
        assert_eq!(child.calls[0].uri.as_str(), "file:///p/a.rs");
    }

    #[test]
    fn data_flow_and_comparison_with_head() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let git = |args: &[&str]| {
            assert!(
                std::process::Command::new("git")
                    .args(["-c", "user.name=K", "-c", "user.email=k@example.invalid"])
                    .args(args)
                    .current_dir(root)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        };
        git(&["init", "-q"]);
        fs::write(
            root.join("a.rs"),
            "fn run(n: u8) {\n    self.count = n;\n    log(n);\n}\n",
        )
        .unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "init"]);
        fs::write(
            root.join("a.rs"),
            "// moved\nfn run(n: u8) {\n    let m = n + 1;\n    send(m);\n}\n",
        )
        .unwrap();
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        let uri =
            url::Url::from_file_path(dunce::canonicalize(root).unwrap().join("a.rs")).unwrap();
        app.trace.start(
            "rust-analyzer".into(),
            &json!([item("run", uri.as_str(), 1)]),
        );
        let (path, flow) = app.trace_flow().unwrap();
        assert_eq!(path, PathBuf::from("a.rs"));
        assert_eq!(flow.parameters(), ["n"]);
        assert_eq!(flow.calls, [("send".to_owned(), 3)]);
        let comparison = app.trace_comparison().unwrap();
        assert_eq!(comparison.calls_added, ["send"]);
        assert_eq!(comparison.calls_removed, ["log"]);
        assert_eq!(comparison.writes_removed, ["self.count"]);
        app.trace.baseline = Baseline::Proposal;
        assert!(app.trace_comparison().is_err());
    }

    #[test]
    fn empty_results_explain_themselves() {
        let mut trace = Trace::default();
        trace.start("gopls".into(), &Value::Null);
        assert!(trace.error.is_some());
        trace.start("gopls".into(), &json!([item("x", "file:///x.go", 0)]));
        trace.receive(
            &Pending::Children(0),
            &json!({"error": {"message": "unsupported"}}),
        );
        assert_eq!(trace.error.as_deref(), Some("unsupported"));
        assert_eq!(trace.nodes[0].children, Some(Vec::new()));
    }
}
