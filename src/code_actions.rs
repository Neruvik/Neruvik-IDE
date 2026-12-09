//! Quick fixes and refactorings from the language server (`textDocument/codeAction`,
//! Ctrl+.), and formatting the document (`textDocument/formatting`), also on save.

use crate::{
    editing, language, name, pal, App, Color32, Context, Frame, Key, Operation, Range, RichText,
    Stroke, Value,
};
use serde_json::json;
use std::time::{Duration, Instant};

/// How long a save waits for the server to format the file before saving it as it is.
const FORMAT_WAIT: Duration = Duration::from_millis(2500);

/// The fixes on offer at the cursor.
#[derive(Default)]
pub struct CodeActions {
    pub items: Vec<Value>,
    pub index: usize,
}

/// A save waiting for the formatter: which file, since when.
pub struct PendingSave {
    pub path: std::path::PathBuf,
    pub since: Instant,
}

/// The parameters of a code action request at the cursor: the line's diagnostics go
/// along, so the server can offer their fixes.
pub fn action_params(uri: &url::Url, text: &str, cursor: usize, diagnostics: &[Value]) -> Value {
    let pos = language::position(text, cursor);
    let here: Vec<&Value> = diagnostics
        .iter()
        .filter(|diagnostic| {
            let start = diagnostic["range"]["start"]["line"].as_u64().unwrap_or(0);
            let end = diagnostic["range"]["end"]["line"].as_u64().unwrap_or(start);
            (start..=end).contains(&(pos.line as u64))
        })
        .collect();
    let at = json!({"line": pos.line, "character": pos.character});
    json!({
        "textDocument": {"uri": uri},
        "range": {"start": at, "end": at},
        "context": {"diagnostics": here, "triggerKind": 1},
    })
}

/// The parameters of a formatting request, with the editor's indentation.
pub fn format_params(uri: &url::Url, indent: usize, tabs: bool) -> Value {
    json!({
        "textDocument": {"uri": uri},
        "options": {"tabSize": indent, "insertSpaces": !tabs, "trimTrailingWhitespace": true,
                    "insertFinalNewline": true, "trimFinalNewlines": true},
    })
}

/// A formatting reply as edits Neruvik can apply.
pub fn text_edits(result: &Value) -> Vec<(Range, String)> {
    result
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|edit| {
            Some((
                serde_json::from_value(edit["range"].clone()).ok()?,
                edit["newText"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

/// The action's title, and whether it is the one the server prefers.
fn title(action: &Value) -> (&str, bool) {
    (
        action["title"].as_str().unwrap_or("?"),
        action["isPreferred"].as_bool().unwrap_or(false),
    )
}

/// The fixes first, then refactorings; disabled ones out.
pub fn sorted(actions: &[Value]) -> Vec<Value> {
    let mut list: Vec<Value> = actions
        .iter()
        .filter(|action| action.get("disabled").is_none())
        .cloned()
        .collect();
    list.sort_by_key(|action| {
        let kind = action["kind"].as_str().unwrap_or_default();
        (
            !title(action).1,
            !kind.starts_with("quickfix"),
            kind.starts_with("source"),
        )
    });
    list
}

impl App {
    /// The server's answer to Ctrl+.: the list to pick from, or why there is none.
    pub(super) fn code_actions_arrived(&mut self, result: &Value) {
        let list = sorted(result.as_array().map_or(&[][..], Vec::as_slice));
        if list.is_empty() {
            self.status = t!("code_actions.status.none").into_owned();
        }
        self.code_actions = CodeActions {
            items: list,
            index: 0,
        };
    }

    /// Run the chosen action: its edit first, then its command on the server.
    pub(super) fn run_code_action(&mut self, index: usize) {
        let Some(action) = self.code_actions.items.get(index).cloned() else {
            return;
        };
        self.code_actions = CodeActions::default();
        let label = title(&action).0.to_owned();
        if action.get("edit").is_some() {
            match self.apply_workspace_edit(&action["edit"]) {
                Ok(applied) => {
                    self.status = t!(
                        "code_actions.status.applied",
                        label = label,
                        edits = crate::i18n::plural("editing.edits", applied.edits),
                        files = crate::i18n::plural("editing.in_files", applied.files)
                    )
                    .into_owned();
                }
                Err(error) => {
                    self.status = format!("{label}: {error}");
                    return;
                }
            }
        }
        // A bare Command, or the command of a CodeAction.
        let command = if action["command"].is_string() {
            action.clone()
        } else {
            action["command"].clone()
        };
        if let Some(name) = command["command"].as_str() {
            self.execute_command(name, &command["arguments"]);
        } else if action.get("edit").is_none() {
            self.status = t!("code_actions.status.no_change", label = label).into_owned();
        }
    }

    /// Ask the active file's server to run a command; edits it makes come back as
    /// `workspace/applyEdit`.
    fn execute_command(&mut self, command: &str, arguments: &Value) {
        let Some(key) = self.active_server() else {
            return;
        };
        let id = self.next_id;
        self.next_id += 1;
        let mut params = json!({"command": command});
        if !arguments.is_null() {
            params["arguments"] = arguments.clone();
        }
        if let Some(client) = self.clients.get_mut(&key) {
            if let Err(error) = client
                .send(json!({"id": id, "method": "workspace/executeCommand", "params": params}))
            {
                self.status = error.to_string();
            }
        }
    }

    /// The server of the active tab, when it runs.
    pub(super) fn active_server(&self) -> Option<String> {
        let tab = &self.tabs[self.active?];
        if tab.external() {
            return None;
        }
        let (_, default) = language::server(&tab.relative)?;
        let key = self.server_key(&tab.relative, default[0]);
        self.clients
            .get(&key)
            .filter(|client| client.ready)
            .map(|_| key)
    }

    /// Whether the active file's server can format it now.
    fn can_format(&self) -> bool {
        self.active_server()
            .and_then(|key| self.clients.get(&key))
            .is_some_and(|client| {
                let provider = &client.capabilities["documentFormattingProvider"];
                provider.as_bool().unwrap_or(provider.is_object())
            })
    }

    /// Ctrl+S: format first when the preference is on and the server can, then save.
    pub(super) fn save(&mut self, ctx: &Context) {
        let Some(index) = self.active else {
            return;
        };
        if self.preferences.format_on_save && self.pending_save.is_none() && self.can_format() {
            self.pending_save = Some(PendingSave {
                path: self.tabs[index].relative.clone(),
                since: Instant::now(),
            });
            self.request(Operation::FormatOnSave, ctx, true);
            if self.pending_save.is_some() {
                return;
            }
        }
        self.save_now();
    }

    /// The server formatted the file: apply its edits, then save when this was a save.
    pub(super) fn formatted(&mut self, result: &Value, then_save: bool) {
        let edits = text_edits(result);
        if let Some(index) = self.active {
            if !edits.is_empty() {
                let tab = &mut self.tabs[index];
                match editing::apply_edits(&tab.text, &edits) {
                    Ok(text) if text != tab.text => {
                        tab.text = text;
                        tab.changes += 1;
                        tab.highlight = None;
                        self.jump = Some(tab.cursor.min(tab.text.chars().count()));
                    }
                    Ok(_) => {}
                    Err(error) => {
                        self.status =
                            t!("code_actions.status.format_failed", error = error).into_owned();
                    }
                }
            }
            if !then_save {
                self.status = t!(
                    "code_actions.status.formatted",
                    name = name(&self.tabs[index].relative)
                )
                .into_owned();
            }
        }
        if then_save && self.pending_save.take().is_some() {
            self.save_now();
        }
    }

    /// A save the server did not format in time goes through as it is.
    pub(super) fn poll_pending_save(&mut self) {
        let Some(pending) = &self.pending_save else {
            return;
        };
        let active = self.active.map(|index| &self.tabs[index].relative);
        if active != Some(&pending.path) {
            // The person moved on: the save is not done behind their back.
            self.pending_save = None;
        } else if pending.since.elapsed() > FORMAT_WAIT {
            self.pending_save = None;
            self.save_now();
            self.status += &t!("code_actions.status.unformatted");
        }
    }

    /// Arrows, Enter and Escape while the fixes are on screen, before the editor sees
    /// them.
    pub(super) fn code_action_keys(&mut self, ctx: &Context) {
        let count = self.code_actions.items.len();
        if count == 0 {
            return;
        }
        let (down, up, enter, escape) = ctx.input_mut(|input| {
            (
                input.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                input.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                input.consume_key(egui::Modifiers::NONE, Key::Enter),
                input.consume_key(egui::Modifiers::NONE, Key::Escape),
            )
        });
        if down {
            self.code_actions.index = (self.code_actions.index + 1) % count;
        }
        if up {
            self.code_actions.index = (self.code_actions.index + count - 1) % count;
        }
        if escape {
            self.code_actions = CodeActions::default();
        } else if enter {
            self.run_code_action(self.code_actions.index);
        }
    }

    /// The fixes at the caret.
    pub(super) fn code_actions_popup(&mut self, ctx: &Context, caret: egui::Pos2) {
        if self.code_actions.items.is_empty() {
            return;
        }
        let mut choose = None;
        egui::Window::new(t!("code_actions.title"))
            .id(egui::Id::new("code-actions"))
            .fixed_pos(caret + egui::vec2(0.0, 4.0))
            .constrain(true)
            .title_bar(false)
            .movable(false)
            .resizable(false)
            .frame(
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
                    }),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(t!("code_actions.header"))
                        .size(11.5)
                        .color(pal().muted),
                );
                egui::ScrollArea::vertical()
                    .max_height(262.0)
                    .show(ui, |ui| {
                        for (index, action) in self.code_actions.items.iter().enumerate() {
                            let (label, preferred) = title(action);
                            let mut text = RichText::new(label).size(12.5);
                            if preferred {
                                text = text.strong();
                            }
                            if ui
                                .selectable_label(index == self.code_actions.index, text)
                                .clicked()
                            {
                                choose = Some(index);
                            }
                        }
                    });
            });
        if let Some(index) = choose {
            self.run_code_action(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixes_for_the_cursor_line_go_with_the_request() {
        let uri = url::Url::parse("file:///p/src/main.rs").expect("uri");
        let diagnostics = [
            json!({"range":{"start":{"line":1,"character":0},"end":{"line":1,"character":3}},"message":"tu"}),
            json!({"range":{"start":{"line":5,"character":0},"end":{"line":5,"character":3}},"message":"gdzie indziej"}),
        ];
        let params = action_params(&uri, "fn a() {}\nlet x = 1;\n", 12, &diagnostics);
        assert_eq!(params["range"]["start"]["line"], 1);
        assert_eq!(
            params["context"]["diagnostics"].as_array().map(Vec::len),
            Some(1)
        );
        assert_eq!(params["context"]["diagnostics"][0]["message"], "tu");
    }

    #[test]
    fn preferred_fixes_come_first_and_disabled_ones_go() {
        let actions = [
            json!({"title":"Wydziel funkcję","kind":"refactor.extract"}),
            json!({"title":"Organizuj importy","kind":"source.organizeImports"}),
            json!({"title":"Dodaj import","kind":"quickfix"}),
            json!({"title":"Napraw literówkę","kind":"quickfix","isPreferred":true}),
            json!({"title":"Niedostępne","kind":"quickfix","disabled":{"reason":"nie"}}),
        ];
        let titles: Vec<String> = sorted(&actions)
            .iter()
            .map(|action| title(action).0.to_owned())
            .collect();
        assert_eq!(
            titles,
            [
                "Napraw literówkę",
                "Dodaj import",
                "Wydziel funkcję",
                "Organizuj importy"
            ]
        );
    }

    #[test]
    fn formatting_edits_apply_to_the_text() -> Result<(), String> {
        let result = json!([
            {"range":{"start":{"line":0,"character":6},"end":{"line":0,"character":6}},"newText":" "},
            {"range":{"start":{"line":0,"character":7},"end":{"line":0,"character":9}},"newText":" "}
        ]);
        let text = editing::apply_edits("fn a(){  }", &text_edits(&result))?;
        assert_eq!(text, "fn a() { }");
        Ok(())
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use std::{fs, io, path::Path};

    fn until(app: &mut App, ctx: &Context, mut done: impl FnMut(&mut App) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(120);
        while Instant::now() < deadline {
            app.poll(ctx);
            if done(app) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }

    #[test]
    #[ignore = "uruchamia rust-analyzer"]
    fn rust_analyzer_formats_on_save_and_offers_fixes() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir_all(root.join("src"))?;
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )?;
        let main = root.join("src/main.rs");
        fs::write(&main, "fn main(){let value=1;println!(\"{value}\");}\n")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        app.open_tab(Path::new("src/main.rs"));
        app.request(Operation::Hover, &ctx, true);
        assert!(
            until(&mut app, &ctx, |app| app.can_format()),
            "{}",
            app.status
        );

        // A save waits for the formatter, then writes the formatted text.
        app.tabs[0].text.push('\n');
        app.tabs[0].changes += 1;
        app.save(&ctx);
        assert!(app.pending_save.is_some());
        assert!(until(&mut app, &ctx, |app| app.pending_save.is_none()));
        assert_eq!(
            fs::read_to_string(&main)?,
            "fn main() {\n    let value = 1;\n    println!(\"{value}\");\n}\n",
            "{}",
            app.status
        );

        // Ctrl+. on the variable offers to write its type out.
        let text = app.tabs[0].text.clone();
        app.tabs[0].cursor = text[..text.find("value").unwrap_or(0)].chars().count() + 1;
        let mut asked: Option<Instant> = None;
        let found = until(&mut app, &ctx, |app| {
            let waiting = app
                .requests
                .iter()
                .any(|r| r.operation == Operation::CodeActions);
            if app.code_actions.items.is_empty()
                && !waiting
                && asked.is_none_or(|at| at.elapsed() > Duration::from_secs(2))
            {
                // The server may still be loading the project: ask again.
                app.request(Operation::CodeActions, &ctx, true);
                asked = Some(Instant::now());
            }
            app.code_actions
                .items
                .iter()
                .any(|action| title(action).0.contains("explicit type"))
        });
        let titles: Vec<String> = app
            .code_actions
            .items
            .iter()
            .map(|action| title(action).0.to_owned())
            .collect();
        assert!(found, "{titles:?} {}", app.status);
        let index = titles
            .iter()
            .position(|t| t.contains("explicit type"))
            .unwrap_or(0);
        app.run_code_action(index);
        assert!(
            app.tabs[0].text.contains("let value: i32 = 1;"),
            "{}",
            app.tabs[0].text
        );
        Ok(())
    }
}
