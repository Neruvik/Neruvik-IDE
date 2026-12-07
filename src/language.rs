use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Child, Stdio},
    sync::mpsc::{self, Receiver},
};
use url::Url;

pub fn server(path: &Path) -> Option<(&'static str, &'static [&'static str])> {
    Some(match path.extension()?.to_str()? {
        "rs" => ("rust", &["rust-analyzer"]),
        "php" => ("php", &["intelephense", "--stdio"]),
        "go" => ("go", &["gopls"]),
        "ts" | "mts" | "cts" => ("typescript", &["typescript-language-server", "--stdio"]),
        "tsx" => (
            "typescriptreact",
            &["typescript-language-server", "--stdio"],
        ),
        "js" | "mjs" | "cjs" => ("javascript", &["typescript-language-server", "--stdio"]),
        "jsx" => (
            "javascriptreact",
            &["typescript-language-server", "--stdio"],
        ),
        "html" => ("html", &["vscode-html-language-server", "--stdio"]),
        "css" => ("css", &["vscode-css-language-server", "--stdio"]),
        "scss" => ("scss", &["vscode-css-language-server", "--stdio"]),
        "json" => ("json", &["vscode-json-language-server", "--stdio"]),
        "vue" => ("vue", &["vue-language-server", "--stdio"]),
        "svelte" => ("svelte", &["svelteserver", "--stdio"]),
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
pub struct Position {
    pub line: usize,
    pub character: usize,
}
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Location {
    pub uri: Url,
    pub range: Range,
}

/// Decode both ordinary LSP locations and the links returned by some definition providers.
pub(super) fn locations(result: &Value) -> impl Iterator<Item = Location> + '_ {
    let items = result
        .as_array()
        .map_or_else(|| std::slice::from_ref(result), Vec::as_slice);
    items.iter().filter_map(|item| {
        if let Some(target) = item.get("targetUri") {
            Some(Location {
                uri: Url::deserialize(target).ok()?,
                range: Range::deserialize(&item["targetSelectionRange"]).ok()?,
            })
        } else {
            Location::deserialize(item).ok()
        }
    })
}

pub fn position(text: &str, chars: usize) -> Position {
    let mut pos = Position::default();
    for c in text.chars().take(chars) {
        if c == '\n' {
            pos.line += 1;
            pos.character = 0;
        } else {
            pos.character += c.len_utf16();
        }
    }
    pos
}

pub fn offset(text: &str, pos: Position) -> usize {
    let mut units = 0;
    let mut line = 0;
    for (index, c) in text.chars().enumerate() {
        if line == pos.line {
            if units >= pos.character || c == '\n' {
                return index;
            }
            units += c.len_utf16();
        }
        if c == '\n' {
            line += 1;
        }
    }
    text.chars().count()
}

pub(super) fn uri(path: &Path) -> io::Result<Url> {
    #[cfg(windows)]
    let path = {
        use std::path::Prefix;
        let mut parts = path.components();
        match parts.next() {
            Some(std::path::Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::VerbatimDisk(drive) => {
                    std::path::PathBuf::from(format!("{}:\\", char::from(drive)))
                        .join(parts.as_path())
                }
                Prefix::VerbatimUNC(host, share) => std::path::PathBuf::from(r"\\")
                    .join(host)
                    .join(share)
                    .join(parts.as_path()),
                _ => path.to_path_buf(),
            },
            _ => path.to_path_buf(),
        }
    };
    Url::from_file_path(path).map_err(|()| io::Error::other("Nieprawidłowa ścieżka LSP"))
}

pub struct Client {
    child: Child,
    input: mpsc::SyncSender<String>,
    pub messages: Receiver<Value>,
    pub ready: bool,
    pub sync_kind: u64,
    /// What the server said it can do, in its reply to initialize.
    pub capabilities: Value,
    documents: HashMap<Url, (i64, String)>,
}

impl Client {
    pub fn start(root: &Path, command: &[String], ctx: egui::Context) -> io::Result<Self> {
        let root_uri = uri(root)?;
        let (program, args) = command
            .split_first()
            .ok_or_else(|| io::Error::other("Brak polecenia LSP"))?;
        let mut child = crate::workspace::tool(program)
            .args(args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("Brak stdin LSP"))?;
        let mut reader = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("Brak stdout LSP"))?,
        );
        let (tx, messages) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(message) = read_message(&mut reader) {
                if tx.send(message).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
            ctx.request_repaint();
        });
        let (input, writes) = mpsc::sync_channel::<String>(64);
        std::thread::spawn(move || {
            while let Ok(body) = writes.recv() {
                if write!(stdin, "Content-Length: {}\r\n\r\n{}", body.len(), body)
                    .and_then(|()| stdin.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut client = Self {
            child,
            input,
            messages,
            ready: false,
            sync_kind: 1,
            capabilities: Value::Null,
            documents: HashMap::new(),
        };
        client.send(json!({"id":0,"method":"initialize","params":{
            "processId":std::process::id(),"rootUri":root_uri,
            "workspaceFolders":[{"uri":root_uri,"name":root.file_name().unwrap_or_default().to_string_lossy()}],
            "capabilities":{"general":{"positionEncodings":["utf-16"]},
                "workspace":{"applyEdit":true,"workspaceEdit":{"documentChanges":true}},
                "textDocument":{"completion":{"completionItem":{"snippetSupport":false}},"callHierarchy":{"dynamicRegistration":false},
                "formatting":{"dynamicRegistration":false},
                "codeAction":{"dynamicRegistration":false,"isPreferredSupport":true,"disabledSupport":true,
                    "codeActionLiteralSupport":{"codeActionKind":{"valueSet":["","quickfix","refactor","refactor.extract","refactor.inline","refactor.rewrite","source","source.organizeImports"]}}}}}
        }}))?;
        Ok(client)
    }

    pub fn send(&mut self, mut message: Value) -> io::Result<()> {
        message["jsonrpc"] = json!("2.0");
        let body = message.to_string();
        self.input.try_send(body).map_err(io::Error::other)
    }

    pub fn sync(&mut self, path: &Path, language: &str, text: &str) -> io::Result<Url> {
        let uri = uri(path)?;
        if let Some((version, previous)) = self.documents.get(&uri) {
            if previous != text {
                let version = version + 1;
                let end = position(previous, previous.chars().count());
                let changes = if self.sync_kind == 2 {
                    json!([{"range":{"start":{"line":0,"character":0},"end":{"line":end.line,"character":end.character}},"text":text}])
                } else {
                    json!([{"text":text}])
                };
                if self.sync_kind != 0 {
                    self.send(json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":version},"contentChanges":changes}}))?;
                }
                self.documents.insert(uri.clone(), (version, text.into()));
            }
        } else {
            self.send(json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":language,"version":1,"text":text}}}))?;
            self.documents.insert(uri.clone(), (1, text.into()));
        }
        Ok(uri)
    }

    pub fn close(&mut self, path: &Path) -> io::Result<()> {
        let uri = uri(path)?;
        if self.documents.remove(&uri).is_some() {
            self.send(
                json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":uri}}}),
            )?;
        }
        Ok(())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn read_message(reader: &mut impl BufRead) -> io::Result<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some((header, value)) = line.split_once(':') {
            if header.eq_ignore_ascii_case("Content-Length") {
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let size = length
        .filter(|n| *n <= 32 * 1024 * 1024)
        .ok_or_else(|| io::Error::other("Nieprawidłowa ramka LSP"))?;
    let mut body = vec![0; size];
    reader.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf16_cursor_round_trip() {
        let text = "ó😺\n$zmienna";
        assert_eq!(
            position(text, 2),
            Position {
                line: 0,
                character: 3
            }
        );
        assert_eq!(
            offset(
                text,
                Position {
                    line: 1,
                    character: 2
                }
            ),
            5
        );
    }
    #[test]
    fn reads_consecutive_lsp_frames() {
        let mut messages = &b"Content-Length: 2\r\n\r\n{}content-length: 4\r\n\r\nnull"[..];
        assert_eq!(read_message(&mut messages).unwrap(), json!({}));
        assert_eq!(read_message(&mut messages).unwrap(), Value::Null);
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use std::{
        fs,
        time::{Duration, Instant},
    };

    #[test]
    #[ignore = "requires installed language servers; run explicitly"]
    fn real_servers_complete_and_resolve_references() {
        let cases = [
            ("rust", "src/lib.rs", "pub fn neruvik_value() -> i32 { 42 }\npub fn call() -> i32 { neruvik_value() }\n"),
            ("php", "src/Test.php", "<?php\nfunction neruvik_value(): int { return 42; }\nfunction call_value(): int { return neruvik_value(); }\n"),
            ("typescript", "src/main.ts", "function neruvik_value(): number { return 42; }\nexport function call(): number { return neruvik_value(); }\n"),
            ("go", "src/main.go", "package sample\nfunc neruvik_value() int { return 42 }\nfunc call() int { return neruvik_value() }\n"),
        ];
        let filter = std::env::var("NERUVIK_TEST_LSP").unwrap_or_else(|_| "rust".into());
        for (lang, file, text) in cases {
            if !filter.split(',').any(|entry| entry == lang) {
                continue;
            }
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            fs::create_dir(root.join("src")).unwrap();
            fs::write(
                root.join("Cargo.toml"),
                "[package]\nname = \"neruvik-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            )
            .unwrap();
            fs::write(
                root.join("go.mod"),
                "module example.com/neruvikfixture\n\ngo 1.22\n",
            )
            .unwrap();
            fs::write(root.join("tsconfig.json"), "{\"include\":[\"src\"]}").unwrap();
            let path = root.join(file);
            fs::write(&path, text).unwrap();
            let (_, default) = server(&path).unwrap();
            let command: Vec<String> = default.iter().map(|arg| (*arg).into()).collect();
            let mut client = Client::start(&root, &command, egui::Context::default()).unwrap();
            let initialization = receive(&mut client, 0);
            let sync = &initialization["result"]["capabilities"]["textDocumentSync"];
            client.sync_kind = sync
                .as_u64()
                .or_else(|| sync["change"].as_u64())
                .unwrap_or(1);
            client
                .send(json!({"method":"initialized","params":{}}))
                .unwrap();
            let uri = client.sync(&path, lang, text).unwrap();
            let declaration = text.find("neruvik_value").unwrap();
            let mut references = false;
            let mut completions = false;
            for attempt in 0..18 {
                let one = 1 + attempt * 2;
                let two = one + 1;
                let pos = position(text, declaration + 3);
                client.send(json!({"id":one,"method":"textDocument/references","params":{"textDocument":{"uri":uri},"position":{"line":pos.line,"character":pos.character},"context":{"includeDeclaration":false}}})).unwrap();
                let result = receive(&mut client, one);
                references |= result["result"].as_array().is_some_and(|locations| {
                    locations
                        .iter()
                        .any(|location| location["uri"] == json!(uri))
                });
                let call = text.rfind("neruvik_value").unwrap();
                let pos = position(text, call + 4);
                client.send(json!({"id":two,"method":"textDocument/completion","params":{"textDocument":{"uri":uri},"position":{"line":pos.line,"character":pos.character}}})).unwrap();
                let result = receive(&mut client, two);
                completions |= result["result"]
                    .as_array()
                    .or_else(|| result["result"]["items"].as_array())
                    .is_some_and(|items| {
                        items.iter().any(|item| {
                            item["label"]
                                .as_str()
                                .is_some_and(|label| label.starts_with("neruvik_value"))
                        })
                    });
                if references && completions {
                    break;
                }
                std::thread::sleep(Duration::from_millis(450));
            }
            assert!(
                references && completions,
                "{lang}: references={references}, completions={completions}"
            );
            eprintln!("{lang}: references and completions passed");
            let pos = position(text, declaration + 3);
            let mut callers = Vec::new();
            for attempt in 0..10 {
                let prepare = 100 + attempt * 2;
                client.send(json!({"id":prepare,"method":"textDocument/prepareCallHierarchy","params":{"textDocument":{"uri":uri},"position":{"line":pos.line,"character":pos.character}}})).unwrap();
                let items = receive(&mut client, prepare)["result"].clone();
                if let Some(item) = items.as_array().and_then(|items| items.first()) {
                    client.send(json!({"id":prepare + 1,"method":"callHierarchy/incomingCalls","params":{"item":item}})).unwrap();
                    callers = receive(&mut client, prepare + 1)["result"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|call| call["from"]["name"].as_str().map(str::to_owned))
                        .collect();
                    if !callers.is_empty() {
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(450));
            }
            if matches!(lang, "rust" | "go") {
                assert!(
                    callers.iter().any(|name| name.starts_with("call")),
                    "{lang}: callers={callers:?}"
                );
            }
            eprintln!("{lang}: call hierarchy callers {callers:?}");
        }
    }

    #[test]
    #[ignore = "requires vscode-langservers-extracted"]
    fn html_and_css_complete_markup_and_properties() {
        for (file, before, after, label) in [
            ("index.html", "<di", "", "div"),
            ("style.css", "body { col", "}", "color"),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let path = root.join(file);
            let text = format!("{before}{after}");
            fs::write(&path, &text).unwrap();
            let (lang, default) = server(&path).unwrap();
            let command: Vec<String> = default.iter().map(|arg| (*arg).into()).collect();
            let mut client = Client::start(&root, &command, egui::Context::default()).unwrap();
            assert!(receive(&mut client, 0).get("result").is_some());
            client
                .send(json!({"method":"initialized","params":{}}))
                .unwrap();
            let uri = client.sync(&path, lang, &text).unwrap();
            client.send(json!({"id":1,"method":"textDocument/completion","params":{"textDocument":{"uri":uri},"position":{"line":0,"character":before.len()}}})).unwrap();
            let result = receive(&mut client, 1);
            let items = result["result"]
                .as_array()
                .or_else(|| result["result"]["items"].as_array())
                .unwrap();
            assert!(
                items.iter().any(|item| item["label"] == label),
                "{lang}: {result}"
            );
            eprintln!("{lang}: completions passed");
        }
    }

    fn receive(client: &mut Client, id: u64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let response = client
                .messages
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            if response["id"] == json!(id) && response.get("method").is_none() {
                return response;
            }
            if let Some(id) = response
                .get("id")
                .filter(|_| response.get("method").is_some())
            {
                let result = if let Some(items) = response["params"]["items"].as_array() {
                    json!(vec![Value::Null; items.len()])
                } else {
                    Value::Null
                };
                client.send(json!({"id":id,"result":result})).unwrap();
            }
        }
    }
}
