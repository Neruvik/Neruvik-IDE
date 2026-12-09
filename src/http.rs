use super::{
    fs, language, mpsc, pal, App, BTreeMap, Color32, Context, Dock, Duration, Frame, Instant,
    PathBuf, Receiver, RichText, TryRecvError, Ui, Value,
};
use std::io::Read;

const MAX_RESPONSE: u64 = 2 * 1024 * 1024;
const DIR: &str = ".neruvik/http";
const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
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

#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub name: String,
    pub method: String,
    pub target: String,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

struct Block<'a> {
    name: String,
    start: usize,
    lines: Vec<(usize, &'a str)>,
}

fn comment(line: &str) -> bool {
    let line = line.trim_start();
    (line.starts_with('#') && !line.starts_with("###")) || line.starts_with("//")
}

fn blocks(text: &str) -> Vec<Block<'_>> {
    let mut blocks = vec![Block {
        name: String::new(),
        start: 0,
        lines: Vec::new(),
    }];
    for (number, line) in text.lines().enumerate() {
        if let Some(name) = line.trim_start().strip_prefix("###") {
            blocks.push(Block {
                name: name.trim().to_owned(),
                start: number,
                lines: Vec::new(),
            });
        } else if let Some(block) = blocks.last_mut() {
            if let Some(name) = line.trim_start().strip_prefix("# @name ") {
                block.name = name.trim().to_owned();
            }
            block.lines.push((number, line));
        }
    }
    blocks
}

fn variable(line: &str) -> Option<(String, String)> {
    let (name, value) = line.trim().strip_prefix('@')?.split_once('=')?;
    let name = name.trim();
    (!name.is_empty() && !name.contains(char::is_whitespace))
        .then(|| (name.to_owned(), value.trim().to_owned()))
}

fn request_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    let mut parts = line.split_whitespace();
    let first = parts.next()?;
    if METHODS.contains(&first.to_ascii_uppercase().as_str()) {
        let target = parts.next()?;
        Some((first.to_ascii_uppercase(), target.to_owned()))
    } else if first.starts_with("http://")
        || first.starts_with("https://")
        || first.starts_with("{{")
    {
        Some(("GET".into(), first.to_owned()))
    } else {
        None
    }
}

struct Parts<'a> {
    line: usize,
    method: String,
    target: String,
    headers: Vec<&'a str>,
    body: Vec<&'a str>,
}

fn split<'a>(block: &Block<'a>) -> Option<Parts<'a>> {
    let mut lines = block.lines.iter().skip_while(|(_, line)| {
        line.trim().is_empty() || comment(line) || variable(line).is_some()
    });
    let &(number, first) = lines.next()?;
    let (method, target) = request_line(first)?;
    let mut headers = Vec::new();
    let mut body = Vec::new();
    let mut in_body = false;
    for &(_, line) in lines {
        if in_body {
            body.push(line);
        } else if line.trim().is_empty() {
            in_body = true;
        } else if !comment(line) {
            headers.push(line);
        }
    }
    while body.last().is_some_and(|line| line.trim().is_empty()) {
        body.pop();
    }
    Some(Parts {
        line: number,
        method,
        target,
        headers,
        body,
    })
}

pub fn summaries(text: &str) -> Vec<Summary> {
    blocks(text)
        .iter()
        .filter_map(|block| {
            let Parts {
                line,
                method,
                target,
                ..
            } = split(block)?;
            Some(Summary {
                name: if block.name.is_empty() {
                    target.clone()
                } else {
                    block.name.clone()
                },
                method,
                target,
                line,
            })
        })
        .collect()
}

pub fn variables(text: &str) -> BTreeMap<String, String> {
    text.lines().filter_map(variable).collect()
}

fn substitute(text: &str, variables: &BTreeMap<String, String>) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find("}}") else {
            return Err(t!("http.error.unclosed").into_owned());
        };
        let name = rest[start + 2..start + end].trim();
        let value = variables
            .get(name)
            .ok_or_else(|| t!("http.error.variable", name = name).into_owned())?;
        out.push_str(value);
        rest = &rest[start + end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

pub fn request_at(
    text: &str,
    line: usize,
    environment: &BTreeMap<String, String>,
) -> Result<(String, Request), String> {
    let all = blocks(text);
    let block = all
        .iter()
        .rev()
        .find(|block| block.start <= line && split(block).is_some())
        .or_else(|| all.iter().find(|block| split(block).is_some()))
        .ok_or_else(|| t!("http.error.no_request_in_file").into_owned())?;
    let Parts {
        method,
        target,
        headers,
        body,
        ..
    } = split(block).ok_or_else(|| t!("http.error.no_request").into_owned())?;
    let mut scope = variables(text);
    scope.extend(environment.iter().map(|(k, v)| (k.clone(), v.clone())));
    let url = substitute(&target, &scope)?;
    let headers = headers
        .iter()
        .map(|line| {
            let (name, value) = line
                .split_once(':')
                .ok_or_else(|| t!("http.error.header_colon", line = line).into_owned())?;
            Ok((name.trim().to_owned(), substitute(value.trim(), &scope)?))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let body = substitute(&body.join("\n"), &scope)?;
    let name = if block.name.is_empty() {
        format!("{method} {url}")
    } else {
        block.name.clone()
    };
    Ok((
        name,
        Request {
            method,
            url,
            headers,
            body,
        },
    ))
}

pub fn send(request: &Request) -> Result<String, String> {
    let url = url::Url::parse(&request.url)
        .map_err(|e| t!("http.error.url", url = request.url, error = e).into_owned())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(t!("http.error.scheme").into_owned());
    }
    let method = reqwest::Method::from_bytes(request.method.as_bytes())
        .map_err(|e| t!("http.error.method", error = e).into_owned())?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| t!("http.error.client", error = e).into_owned())?;
    let mut builder = client.request(method, url);
    for (name, value) in &request.headers {
        builder = builder.header(name, value);
    }
    if !request.body.is_empty() {
        builder = builder.body(request.body.clone());
    }
    let started = Instant::now();
    let response = builder
        .send()
        .map_err(|e| t!("http.error.connection", error = e.without_url()).into_owned())?;
    let status = response.status();
    let headers: Vec<String> = response
        .headers()
        .iter()
        .map(|(name, value)| format!("{name}: {}", value.to_str().unwrap_or("…")))
        .collect();
    let mut bytes = Vec::new();
    response
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| t!("http.error.read", error = e).into_owned())?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err(t!("http.error.too_large").into_owned());
    }
    let elapsed = started.elapsed().as_millis();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let body = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| serde_json::to_string_pretty(&value).ok())
        .unwrap_or(text);
    Ok(format!(
        "HTTP {} · {elapsed} ms · {} B\n\n{}\n\n{body}",
        status,
        bytes.len(),
        headers.join("\n")
    ))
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
            .filter(|path| path.extension().is_some_and(|ext| ext == "http"))
            .cloned()
            .collect();
        for entry in fs::read_dir(root.join(DIR)).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "http") {
                if let Ok(relative) = path.strip_prefix(root) {
                    if !paths.iter().any(|known| known == relative) {
                        paths.push(relative.to_path_buf());
                    }
                }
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

    pub(super) fn execute_http_tab(&mut self, ctx: &Context) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        if tab.relative.extension().and_then(|ext| ext.to_str()) != Some("http")
            || self.http.job.is_some()
        {
            return;
        }
        let line = language::position(&tab.text, tab.cursor).line;
        let request = request_at(&tab.text, line, &self.variables());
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
            let result = send(&request);
            let _ = tx.send((name, result));
            ctx.request_repaint();
        });
        self.http.job = Some(rx);
    }

    pub(super) fn poll_http(&mut self) {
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

    pub(super) fn http_panel(&mut self, ui: &mut Ui) {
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
        let dir = root.join(DIR);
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

fn method_color(method: &str) -> Color32 {
    match method {
        "GET" => pal().green,
        "POST" => pal().amber,
        "DELETE" => pal().error,
        _ => pal().accent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    const FILE: &str = "@host = http://localhost:1
@token = abc

### Lista
GET {{host}}/items?limit=2
Accept: application/json
# komentarz
Authorization: Bearer {{token}}

### Dodaj
# @name nadpisana
POST {{host}}/items
Content-Type: application/json

{\"name\": \"{{token}}\"}


###
https://example.com/plain
";

    #[test]
    fn summaries_list_requests_with_names_and_lines() {
        let found = summaries(FILE);
        let names: Vec<_> = found
            .iter()
            .map(|s| (s.method.as_str(), s.name.as_str(), s.line))
            .collect();
        assert_eq!(
            names,
            [
                ("GET", "Lista", 4),
                ("POST", "nadpisana", 11),
                ("GET", "https://example.com/plain", 18)
            ]
        );
    }

    #[test]
    fn request_under_cursor_resolves_variables() {
        let mut environment = BTreeMap::new();
        environment.insert("host".to_owned(), "https://api.test".to_owned());
        let (name, request) = request_at(FILE, 6, &environment).unwrap();
        assert_eq!(name, "Lista");
        assert_eq!(request.url, "https://api.test/items?limit=2");
        assert_eq!(
            request.headers,
            [
                ("Accept".to_owned(), "application/json".to_owned()),
                ("Authorization".to_owned(), "Bearer abc".to_owned())
            ]
        );
        let (_, post) = request_at(FILE, 14, &BTreeMap::new()).unwrap();
        assert_eq!(post.method, "POST");
        assert_eq!(post.url, "http://localhost:1/items");
        assert_eq!(post.body, "{\"name\": \"abc\"}");
        let (_, first) = request_at(FILE, 0, &BTreeMap::new()).unwrap();
        assert_eq!(first.method, "GET");
        let error = request_at("GET {{missing}}/x", 0, &BTreeMap::new()).unwrap_err();
        assert!(error.contains("missing"), "{error}");
        assert!(request_at("# nic\n", 0, &BTreeMap::new()).is_err());
    }

    #[test]
    fn sends_a_real_request_and_formats_json() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let read = stream.read(&mut buffer).unwrap();
            let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
            let body = "{\"ok\":true}";
            write!(
                stream,
                "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            request
        });
        let request = Request {
            method: "POST".into(),
            url: format!("http://127.0.0.1:{port}/items"),
            headers: vec![("X-Neruvik".into(), "1".into())],
            body: "{}".into(),
        };
        let response = send(&request).unwrap();
        let received = server.join().unwrap();
        assert!(received.starts_with("POST /items HTTP/1.1"), "{received}");
        assert!(
            received.to_ascii_lowercase().contains("x-neruvik: 1"),
            "{received}"
        );
        assert!(response.starts_with("HTTP 201 Created"), "{response}");
        assert!(response.contains("\"ok\": true"), "{response}");
        assert!(send(&Request {
            url: "ftp://x".into(),
            ..request
        })
        .is_err());
    }
}
