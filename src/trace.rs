use super::*;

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

pub struct Trace {
    pub open: bool,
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
        for item in items.as_array().into_iter().flatten() {
            self.roots.push(self.nodes.len());
            self.nodes.push(Node::new(item.clone(), Vec::new()));
        }
        if self.roots.is_empty() {
            self.error = Some(
                "Serwer nie znalazł funkcji ani metody pod kursorem. Ustaw kursor na nazwie i spróbuj ponownie."
                    .into(),
            );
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

    pub fn receive(&mut self, pending: Pending, message: &Value) {
        let Pending::Children(parent) = pending;
        if let Some(error) = message.get("error") {
            self.error = Some(error["message"].as_str().unwrap_or("Błąd serwera").into());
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
}

impl App {
    pub(super) fn trace_window(&mut self, ctx: &Context) {
        if !self.trace.open {
            return;
        }
        let mut open = true;
        let mut clicks = Vec::new();
        let mut direction = self.trace.direction;
        let title = self
            .trace
            .roots
            .first()
            .map_or("Ślad wykonania".to_owned(), |&root| {
                format!("Ślad wykonania · {}", self.trace.nodes[root].name)
            });
        egui::Window::new(title)
            .id(egui::Id::new("trace"))
            .open(&mut open)
            .collapsible(false)
            .default_size([560.0, 460.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut direction, Direction::Incoming, "Kto wywołuje");
                    ui.selectable_value(&mut direction, Direction::Outgoing, "Co wywołuje");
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
        self.trace.set_direction(direction);
        self.trace.open = open;
        for click in clicks {
            match click {
                Click::Open(location) => self.navigate(location),
                Click::Load(index) => self.load_trace(index),
            }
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
                    .on_hover_text("Przejdź do definicji")
                    .clicked()
                {
                    if let Some(location) = &node.location {
                        clicks.push(Click::Open(location.clone()));
                    }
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
                if let Some(call) = node.calls.first() {
                    if ui
                        .small_button("miejsce wywołania")
                        .on_hover_text("Otwórz miejsce, w którym następuje wywołanie")
                        .clicked()
                    {
                        clicks.push(Click::Open(call.clone()));
                    }
                }
            })
            .body(|ui| match &node.children {
                None => {
                    ui.spinner();
                }
                Some(children) if children.is_empty() => {
                    ui.label(RichText::new("Brak").color(pal().muted));
                }
                Some(_) if depth >= MAX_DEPTH => {
                    ui.label(RichText::new("Za głęboko").color(pal().muted));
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
            self.trace.error = Some("Serwer językowy nie działa. Otwórz ślad ponownie.".into());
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
            Pending::Children(0),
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
            Pending::Children(0),
            &json!({"result": [{"to": item("launch", "file:///p/runs.rs", 30), "fromRanges": [range]}]}),
        );
        let child = &trace.nodes[1];
        assert_eq!(child.name, "launch");
        assert_eq!(child.calls[0].uri.as_str(), "file:///p/a.rs");
    }

    #[test]
    fn empty_results_explain_themselves() {
        let mut trace = Trace::default();
        trace.start("gopls".into(), &Value::Null);
        assert!(trace.error.is_some());
        trace.start("gopls".into(), &json!([item("x", "file:///x.go", 0)]));
        trace.receive(
            Pending::Children(0),
            &json!({"error": {"message": "unsupported"}}),
        );
        assert_eq!(trace.error.as_deref(), Some("unsupported"));
        assert_eq!(trace.nodes[0].children, Some(Vec::new()));
    }
}
