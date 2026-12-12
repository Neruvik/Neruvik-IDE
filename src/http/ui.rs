//! The application's side of `.http` files: the sidebar list, the dock and the editor's
//! gutter. Everything else in this folder works without the application.

use super::{
    Request, Response, SuggestionKind, Summary, har, is_http_file, request_at, save_body, send,
    summaries,
};
use crate::{
    App, Color32, Context, Dock, Document, Frame, PathBuf, Receiver, RichText, TryRecvError, Ui,
    completion::Local, fs, gutter::GutterMark, language, mpsc, pal,
};
use neruvik::DATA_DIR;

/// The grammar that colors `.http` files, offered to the editor's highlighter.
pub static GRAMMAR: crate::grammars::Grammar =
    crate::grammars::Grammar::new(&["http", "rest"], include_str!("http.sublime-syntax"));

const DIR: &str = "http";

/// The starter `.http` file; only the request names are translated.
fn sample() -> String {
    format!(
        "@host = https://httpbin.org

### {}
GET {{{{host}}}}/get?neruvik=1
Accept: application/json

### {}
POST {{{{host}}}}/post
Content-Type: application/json

{{\"hello\": \"neruvik\"}}
",
        t!("http.sample.get"),
        t!("http.sample.post")
    )
}

#[derive(Default)]
pub struct Panel {
    pub job: Option<Receiver<(String, Result<String, String>)>>,
    pub result: String,
    pub collection: Option<Vec<(PathBuf, Vec<Summary>)>>,
}

impl App {
    fn http_collection(&mut self) {
        if self.http.collection.is_some() {
            return;
        }
        let Some(workspace) = &self.workspace else {
            return;
        };
        let root = workspace.root();
        let mut paths: Vec<PathBuf> = workspace
            .files
            .iter()
            .filter(|path| is_http_file(path))
            .cloned()
            .collect();
        for entry in fs::read_dir(root.join(DATA_DIR).join(DIR))
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            if is_http_file(&path)
                && let Ok(relative) = path.strip_prefix(root)
                && !paths.iter().any(|known| known == relative)
            {
                paths.push(relative.to_path_buf());
            }
        }
        paths.sort();
        let collection = paths
            .into_iter()
            .filter_map(|path| {
                let text = self
                    .tabs
                    .iter()
                    .find(|tab| tab.relative == path)
                    .map(|tab| tab.text.clone())
                    .or_else(|| fs::read_to_string(root.join(&path)).ok())?;
                Some((path, summaries(&text)))
            })
            .collect();
        self.http.collection = Some(collection);
    }

    /// Sends the request under the caret of the active `.http` tab.
    pub(crate) fn execute_http_tab(&mut self, ctx: &Context) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        if is_http_file(&tab.relative) {
            let line = tab.cursor_position().line;
            self.execute_http_at(line, ctx);
        }
    }

    /// Sends the request at `line` of the active `.http` tab, and shows its response in
    /// the dock. The gutter's play button calls this with its own line.
    pub(crate) fn execute_http_at(&mut self, line: usize, ctx: &Context) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        if !is_http_file(&tab.relative) || self.http.job.is_some() {
            return;
        }
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let directory = root.join(&tab.relative).parent().map(PathBuf::from);
        let directory = directory.unwrap_or_else(|| root.clone());
        let request = request_at(&tab.text, line, &self.variables(), &directory);
        self.dock = Some(Dock::Http);
        let (name, request) = match request {
            Ok(found) => found,
            Err(error) => {
                self.http.result = error;
                return;
            }
        };
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.http.result = format!("{name}\n{}", t!("http.sending"));
        std::thread::spawn(move || {
            let result = run(&request, &root, &directory);
            let _ = tx.send((name, result));
            ctx.request_repaint();
        });
        self.http.job = Some(rx);
    }

    pub(crate) fn poll_http(&mut self) {
        let Some(received) = self.http.job.as_ref().map(Receiver::try_recv) else {
            return;
        };
        let (name, result) = match received {
            Ok(value) => value,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                (String::new(), Err(t!("http.error.no_result").into_owned()))
            }
        };
        self.http.job = None;
        self.http.result = match result {
            Ok(response) => format!("{name}\n{response}"),
            Err(error) => format!("{name}\n{error}"),
        };
        self.dock = Some(Dock::Http);
    }

    pub(crate) fn http_panel(&mut self, ui: &mut Ui) {
        self.sidebar_header(ui, "HTTP");
        self.http_collection();
        let mut open = None;
        let mut create = false;
        Frame::new().inner_margin(12.0).show(ui, |ui| {
            ui.label(
                RichText::new(t!("http.panel.intro", environment = self.environment))
                    .size(12.0)
                    .color(pal().muted),
            );
            ui.add_space(8.0);
            let collection = self.http.collection.as_deref().unwrap_or_default();
            if collection.is_empty() {
                ui.label(RichText::new(t!("http.panel.empty")).color(pal().muted));
            }
            egui::ScrollArea::vertical()
                .id_salt("http-collection")
                .show(ui, |ui| {
                    for (path, requests) in collection {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(path.display().to_string())
                                .monospace()
                                .size(11.5)
                                .color(pal().muted),
                        );
                        for summary in requests {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("{:<6}", summary.method))
                                        .monospace()
                                        .size(11.5)
                                        .color(method_color(&summary.method)),
                                );
                                if ui
                                    .link(RichText::new(&summary.name).color(pal().ink))
                                    .on_hover_text(&summary.target)
                                    .clicked()
                                {
                                    open = Some((path.clone(), summary.line));
                                }
                            });
                        }
                    }
                });
            ui.add_space(10.0);
            create = ui.button(t!("http.panel.new_file")).clicked();
            ui.label(
                RichText::new(t!("http.panel.hint"))
                    .size(11.5)
                    .color(pal().muted),
            );
        });
        if let Some((path, line)) = open {
            self.open_at(&path, language::Position { line, character: 0 });
        }
        if create {
            self.create_http_file();
        }
    }

    fn create_http_file(&mut self) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let dir = root.join(DATA_DIR).join(DIR);
        let mut index = 1;
        let mut path = dir.join("requests.http");
        while path.exists() {
            index += 1;
            path = dir.join(format!("requests-{index}.http"));
        }
        match fs::create_dir_all(&dir).and_then(|()| fs::write(&path, sample())) {
            Ok(()) => {
                self.http.collection = None;
                if let Ok(relative) = path.strip_prefix(&root) {
                    self.open_tab(relative);
                }
            }
            Err(error) => self.status = t!("http.error.file", error = error).into_owned(),
        }
    }
}

/// Sends the request, keeps it in the history and saves the body where `>>` points.
/// What the dock shows is the response, then what was written where.
fn run(
    request: &Request,
    root: &std::path::Path,
    directory: &std::path::Path,
) -> Result<String, String> {
    let response = send(request)?;
    let mut shown = response.display();
    notes(request, &response, root, directory, &mut shown);
    Ok(shown)
}

fn notes(
    request: &Request,
    response: &Response,
    root: &std::path::Path,
    directory: &std::path::Path,
    shown: &mut String,
) {
    if let Some(save) = &request.save {
        match save_body(save, response, directory) {
            Ok(path) => shown.push_str(&format!(
                "\n\n{}",
                t!("http.saved_response", path = path.display())
            )),
            Err(error) => shown.push_str(&format!("\n\n{error}")),
        }
    }
    if !request.directives.no_log {
        let history = root.join(DATA_DIR).join(har::HISTORY_DIR);
        match har::save(&history, request, response) {
            Ok(path) => {
                let path = path.strip_prefix(root).unwrap_or(&path);
                shown.push_str(&format!(
                    "\n\n{}",
                    t!("http.history.saved", path = path.display())
                ));
            }
            Err(error) => {
                shown.push_str(&format!("\n\n{}", t!("http.history.failed", error = error)));
            }
        }
    }
}

/// Methods, headers, directives and variables while typing in a `.http` file.
pub fn completions(app: &App, tab: &Document) -> Vec<Local> {
    if !is_http_file(&tab.relative) {
        return Vec::new();
    }
    let environment: Vec<String> = app.variables().into_keys().collect();
    super::suggestions(&tab.text, tab.cursor, &environment)
        .into_iter()
        .map(|suggestion| Local {
            kind: match suggestion.kind {
                SuggestionKind::Method => 2,
                SuggestionKind::Header => 10,
                SuggestionKind::Value => 12,
                SuggestionKind::Variable => 6,
                SuggestionKind::Directive => 14,
            },
            label: suggestion.label,
            detail: suggestion.detail,
            replace: suggestion.replace,
            insert: suggestion.insert,
        })
        .collect()
}

/// A green play button at every request line of a `.http` file.
pub fn gutter_marks(_app: &App, tab: &Document) -> Vec<GutterMark> {
    if !is_http_file(&tab.relative) {
        return Vec::new();
    }
    super::request_lines(&tab.text)
        .into_iter()
        .map(|line| GutterMark {
            line,
            glyph: "▶",
            color: pal().green,
            tooltip: Some(t!("http.run.tooltip").into_owned()),
            action: App::execute_http_at,
        })
        .collect()
}

fn method_color(method: &str) -> Color32 {
    match method {
        "GET" => pal().green,
        "POST" => pal().amber,
        "DELETE" => pal().error,
        _ => pal().accent,
    }
}
