//! Quick fixes and refactorings from the language server (Ctrl+.).

mod popup;

#[cfg(test)]
mod live;

use crate::{language, App};
use serde_json::{json, Value};

/// The fixes on offer at the cursor.
#[derive(Default)]
pub(super) struct CodeActions {
    items: Vec<Value>,
    index: usize,
}

/// The parameters of a code action request at the cursor: the line's diagnostics go
/// along, so the server can offer their fixes.
pub(super) fn action_params(
    uri: &url::Url,
    text: &str,
    cursor: usize,
    diagnostics: &[Value],
) -> Value {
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

/// The action's title, and whether it is the one the server prefers.
fn title(action: &Value) -> (&str, bool) {
    (
        action["title"].as_str().unwrap_or("?"),
        action["isPreferred"].as_bool().unwrap_or(false),
    )
}

/// The fixes first, then refactorings; disabled ones out.
fn sorted(actions: &[Value]) -> Vec<Value> {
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
        let label = title(&action).0;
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
            &action
        } else {
            &action["command"]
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
        let Some((_, key)) = self.active.and_then(|index| self.ready_server(index)) else {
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
}

#[cfg(test)]
mod tests {
    use super::{action_params, sorted, title};
    use serde_json::json;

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
}
