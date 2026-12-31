//! What the agent CLIs print: their events become steps, the answer and the session of a turn.

use super::{AgentTurn, Path, Value, usage};
use serde::de::DeserializeOwned;

fn short_path(root: &Path, path: &str) -> String {
    Path::new(path).strip_prefix(root).map_or_else(
        |_| path.to_owned(),
        |relative| relative.display().to_string(),
    )
}

/// One thing that the agent did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Step {
    /// What it did, such as "Read".
    pub verb: String,
    /// The file, the command or the text it was about.
    pub what: String,
    /// What came of it, such as the lines of a change.
    pub note: String,
    /// It only looked at something.
    pub quiet: bool,
    pub failed: bool,
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts = [&self.verb, &self.what, &self.note];
        let parts: Vec<&str> = parts
            .into_iter()
            .map(String::as_str)
            .filter(|part| !part.is_empty())
            .collect();
        f.write_str(&parts.join(" "))
    }
}

impl Step {
    fn new(verb: impl Into<String>, what: impl Into<String>) -> Self {
        Self {
            verb: verb.into(),
            // A command can have several lines.
            what: what.into().split_whitespace().collect::<Vec<_>>().join(" "),
            ..Self::default()
        }
    }

    fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }

    fn lines(mut self, (added, removed): (usize, usize)) -> Self {
        self.note = match (added, removed) {
            (0, 0) => String::new(),
            (added, 0) => format!("+{added}"),
            (0, removed) => format!("−{removed}"),
            (added, removed) => format!("+{added} −{removed}"),
        };
        self
    }
}

/// How many lines a change adds and removes, less the ones it leaves at its start and end.
fn changed_lines(edit: &Value) -> (usize, usize) {
    let lines = |key: &str| -> Vec<&str> {
        let text = edit[key].as_str().unwrap_or_default();
        text.lines().collect()
    };
    let (old, new) = (lines("old_string"), lines("new_string"));
    let same = |pairs: usize, equal: &dyn Fn(usize) -> bool| {
        (0..pairs).take_while(|at| equal(*at)).count()
    };
    let shorter = old.len().min(new.len());
    let start = same(shorter, &|at| old[at] == new[at]);
    let end = same(shorter - start, &|at| {
        old[old.len() - 1 - at] == new[new.len() - 1 - at]
    });
    (new.len() - start - end, old.len() - start - end)
}

fn describe_tool(root: &Path, name: &str, input: &Value) -> Step {
    let text = |key: &str| input[key].as_str().unwrap_or_default();
    let path = || short_path(root, text("file_path"));
    match name {
        "Read" => Step::new(t!("agent.step.read"), path()).quiet(),
        "Edit" => Step::new(t!("agent.step.edit"), path()).lines(changed_lines(input)),
        "MultiEdit" => {
            let edits = input["edits"].as_array().into_iter().flatten();
            let lines = edits
                .map(changed_lines)
                .fold((0, 0), |all, one| (all.0 + one.0, all.1 + one.1));
            Step::new(t!("agent.step.edit"), path()).lines(lines)
        }
        "Write" => {
            let lines = text("content").lines().count();
            Step::new(t!("agent.step.write"), path()).lines((lines, 0))
        }
        "Grep" => Step::new(t!("agent.step.grep"), text("pattern")).quiet(),
        "Glob" => Step::new(t!("agent.step.glob"), text("pattern")).quiet(),
        "Bash" => Step::new(t!("agent.step.run"), text("command")),
        "TodoWrite" => Step::new(t!("agent.step.todo"), "").quiet(),
        other => Step::new(other, ""),
    }
}

/// Take one JSON event from Claude Code (`stream-json`) or Codex (`exec --json`).
fn event(turn: &mut AgentTurn, root: &Path, value: &Value) {
    if let Some(run) = usage::from_event(value) {
        turn.usage.get_or_insert_with(Default::default).add(&run);
    }
    let kind = value["type"].as_str().unwrap_or_default();
    match kind {
        // Claude Code
        "system" => {
            if let Some(id) = value["session_id"].as_str() {
                turn.thread = Some(id.to_owned());
            }
        }
        "assistant" => {
            for item in value["message"]["content"].as_array().into_iter().flatten() {
                match item["type"].as_str() {
                    Some("text") => {
                        let text = item["text"].as_str().unwrap_or_default();
                        if !turn.answer.is_empty() {
                            turn.answer.push_str("\n\n");
                        }
                        turn.answer.push_str(text);
                    }
                    Some("tool_use") => turn.steps.push(describe_tool(
                        root,
                        item["name"].as_str().unwrap_or("?"),
                        &item["input"],
                    )),
                    _ => {}
                }
            }
        }
        "control_request" => {
            if let Some(ask) = crate::permission::Ask::from_request(value) {
                turn.asks.push(ask);
            }
        }
        "result" => {
            turn.answered = true;
            if let Some(id) = value["session_id"].as_str() {
                turn.thread = Some(id.to_owned());
            }
            if let Some(result) = value["result"].as_str() {
                turn.answer = result.to_owned();
            }
            if value["is_error"].as_bool() == Some(true) && turn.answer.is_empty() {
                turn.answer = value["subtype"].as_str().unwrap_or("error").to_owned();
            }
        }
        // Codex
        "thread.started" => {
            if let Some(id) = value["thread_id"].as_str() {
                turn.thread = Some(id.to_owned());
            }
        }
        "item.started" | "item.completed" => {
            let item = &value["item"];
            let done = kind == "item.completed";
            match item["type"].as_str() {
                Some("agent_message") if done => {
                    turn.answer = item["text"].as_str().unwrap_or_default().to_owned();
                }
                Some("command_execution") if !done => {
                    let command = item["command"].as_str().unwrap_or_default();
                    turn.steps.push(Step::new(t!("agent.step.run"), command));
                }
                Some("command_execution") => {
                    if let Some(code) = item["exit_code"].as_i64().filter(|code| *code != 0) {
                        let command = item["command"].as_str().unwrap_or_default();
                        let mut steps = turn.steps.iter_mut().rev();
                        // Another one can have started meanwhile.
                        if let Some(step) =
                            steps.find(|step| step.what == Step::new("", command).what)
                        {
                            step.note = t!("agent.step.exit_code", code = code).into_owned();
                            step.failed = true;
                        }
                    }
                }
                Some("file_change") if done => {
                    for change in item["changes"].as_array().into_iter().flatten() {
                        let path = change["path"].as_str().unwrap_or_default();
                        let path = short_path(root, path);
                        turn.steps.push(Step::new(t!("agent.step.edit"), path));
                    }
                }
                _ => {}
            }
        }
        "turn.failed" | "error" => {
            let fallback = t!("agent.error");
            let message = value["error"]["message"]
                .as_str()
                .or_else(|| value["message"].as_str())
                .unwrap_or(&fallback);
            if !turn.answer.is_empty() {
                turn.answer.push('\n');
            }
            turn.answer.push_str(message);
        }
        _ => {}
    }
}

/// Feed raw output: JSON lines become events, anything else (errors) goes to the answer.
pub fn feed(turn: &mut AgentTurn, root: &Path, chunk: &str) {
    turn.pending.push_str(chunk);
    while let Some(end) = turn.pending.find('\n') {
        let line: String = turn.pending.drain(..=end).collect();
        take_line(turn, root, line.trim());
    }
}

pub fn finish_feed(turn: &mut AgentTurn, root: &Path) {
    let rest = std::mem::take(&mut turn.pending);
    take_line(turn, root, rest.trim());
}

fn take_line(turn: &mut AgentTurn, root: &Path, line: &str) {
    if line.is_empty() {
        return;
    }
    match serde_json::from_str::<Value>(line) {
        Ok(value) if value["type"].is_string() => event(turn, root, &value),
        _ => {
            if !turn.answer.is_empty() {
                turn.answer.push('\n');
            }
            turn.answer.push_str(line);
        }
    }
}

pub fn extract_json<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    let mut last = t!("agent.no_json").into_owned();
    for (start, _) in text.match_indices(['{', '[']) {
        match serde_json::Deserializer::from_str(&text[start..])
            .into_iter::<T>()
            .next()
        {
            Some(Ok(value)) => return Ok(value),
            Some(Err(error)) => last = t!("agent.unreadable_reply", error = error).into_owned(),
            None => {}
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::turn;
    use crate::agent::{Place, map};

    fn said(turn: &AgentTurn) -> Vec<String> {
        turn.steps.iter().map(Step::to_string).collect()
    }

    #[test]
    fn a_change_says_how_many_lines_it_adds_and_removes() {
        let root = Path::new("/p");
        let step = |name: &str, input| describe_tool(root, name, &input).note;
        let edit = |old: &str, new: &str| serde_json::json!({"file_path": "/p/a.rs", "old_string": old, "new_string": new});
        assert_eq!(step("Edit", edit("a\nb\nc", "a\nx\ny\nc")), "+2 −1");
        assert_eq!(step("Edit", edit("a\nb", "a")), "−1");
        assert_eq!(step("Edit", edit("a\na", "a\na\na")), "+1");
        assert_eq!(step("Edit", edit("a", "a")), "");
        let edits =
            serde_json::json!({"file_path": "/p/a.rs", "edits": [edit("a", "b"), edit("", "c")]});
        assert_eq!(step("MultiEdit", edits), "+2 −1");
        let write = serde_json::json!({"file_path": "/p/a.rs", "content": "a\nb\n"});
        assert_eq!(step("Write", write), "+2");
    }

    #[test]
    fn claude_stream_becomes_steps_answer_and_session() {
        let root = Path::new("/p");
        let mut answer = turn(0, "q", "", true);
        let stream = concat!(
            r#"{"type":"system","subtype":"init","session_id":"abc"}"#,
            "\n",
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Czytam."},{"type":"tool_use","name":"Read","input":{"file_path":"/p/src/a.rs"}}]}}"#,
            "\n",
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"cargo test"}}]}}"#,
            "\n",
            r#"{"type":"result","subtype":"success","is_error":false,"result":"Gotowe.","session_id":"abc"}"#,
        );
        // Split mid-line, the way pipes deliver output.
        let (a, b) = stream.split_at(60);
        feed(&mut answer, root, a);
        assert!(answer.steps.is_empty(), "{:?}", answer.steps);
        feed(&mut answer, root, b);
        assert_eq!(answer.answer, "Czytam.");
        finish_feed(&mut answer, root);
        assert_eq!(said(&answer), ["Read src/a.rs", "Ran cargo test"]);
        assert_eq!(answer.answer, "Gotowe.");
        assert_eq!(answer.thread.as_deref(), Some("abc"));
    }

    #[test]
    fn codex_events_and_plain_errors() {
        let root = Path::new("/p");
        let mut answer = turn(0, "q", "", true);
        feed(
            &mut answer,
            root,
            concat!(
                r#"{"type":"thread.started","thread_id":"t-9"}"#,
                "\n",
                r#"{"type":"item.started","item":{"type":"command_execution","command":"cargo build"}}"#,
                "\n",
                r#"{"type":"item.completed","item":{"type":"command_execution","command":"cargo build","exit_code":101}}"#,
                "\n",
                r#"{"type":"item.completed","item":{"type":"file_change","changes":[{"path":"/p/src/b.rs","kind":"update"}]}}"#,
                "\n",
                r#"{"type":"item.completed","item":{"type":"agent_message","text":"Poprawione."}}"#,
                "\nNot logged in\n",
            ),
        );
        assert_eq!(answer.thread.as_deref(), Some("t-9"));
        assert_eq!(
            said(&answer),
            ["Ran cargo build exit code 101", "Changed src/b.rs"]
        );
        assert!(answer.steps[0].failed);
        assert_eq!(answer.answer, "Poprawione.\nNot logged in");
    }

    #[test]
    fn json_is_found_inside_a_chatty_answer() {
        let answer = "Oto plan:\n```json\n[\"Dodaj model\", \"Dodaj test\"]\n```\nGotowe.";
        assert_eq!(
            extract_json::<Vec<String>>(answer).unwrap(),
            ["Dodaj model", "Dodaj test"]
        );
        let map = "Mapa {nie json} {\"summary\": \"Sklep\", \"modules\": [{\"name\": \"api\", \"path\": \"src/api\"}]}";
        let parsed: map::ProjectMap = extract_json(map).unwrap();
        assert_eq!(parsed.modules[0].path, "src/api");
        assert!(extract_json::<Vec<Place>>("brak danych").is_err());
    }
}
