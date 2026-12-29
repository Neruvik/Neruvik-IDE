//! Permission prompts from the agent: Claude Code asks Neruvik before a tool that is not
//! allowed up front, such as a command outside the build list, a git commit or a web
//! page. Neruvik shows what the agent wants to do and sends back the person's answer.

use crate::button::ActionButton;
use crate::card::Card;
use crate::dialog::{self, Confirm};
use crate::{App, Context, RichText, Ui, git, guard, pal, trust};
use serde_json::{Value, json};
use std::{io, path::Path};

/// One question from the agent, waiting for an answer.
#[derive(Clone, Debug)]
pub struct Ask {
    id: String,
    tool: String,
    input: Value,
    /// What the agent says the call is for.
    description: String,
    /// The CLI's "allow from now on" suggestions, as sent.
    suggestions: Vec<Value>,
    /// The same suggestions as settings rules, such as `Bash(git commit:*)`.
    pub rules: Vec<String>,
    /// Secrets and risky changes in what a git commit or push would send out.
    pub findings: Vec<guard::Finding>,
}

impl Ask {
    /// Whether it can be allowed for good. A commit or push asks every time: the guard scans only
    /// when asked.
    fn can_always(&self) -> bool {
        !self.rules.is_empty() && self.git_action().is_none()
    }

    /// Read a `can_use_tool` control request; anything else is not a question.
    pub fn from_request(value: &Value) -> Option<Self> {
        let request = &value["request"];
        if request["subtype"].as_str() != Some("can_use_tool") {
            return None;
        }
        let suggestions: Vec<Value> = request["permission_suggestions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| {
                item["type"].as_str() == Some("addRules")
                    && item["behavior"].as_str() == Some("allow")
            })
            .cloned()
            .collect();
        let rules = suggestions
            .iter()
            .flat_map(|item| item["rules"].as_array().into_iter().flatten())
            .filter_map(|rule| {
                let tool = rule["toolName"].as_str()?;
                Some(match rule["ruleContent"].as_str() {
                    Some(content) if !content.is_empty() => format!("{tool}({content})"),
                    _ => tool.to_owned(),
                })
            })
            .collect();
        Some(Self {
            id: value["request_id"].as_str()?.to_owned(),
            tool: request["tool_name"].as_str()?.to_owned(),
            input: request["input"].clone(),
            description: request["description"]
                .as_str()
                .or_else(|| request["input"]["description"].as_str())
                .unwrap_or_default()
                .to_owned(),
            suggestions,
            rules,
            findings: Vec::new(),
        })
    }

    /// The command, page or file the call is about, for the person to read.
    pub fn subject(&self) -> String {
        let text = |key: &str| self.input[key].as_str().map(str::to_owned);
        text("command")
            .or_else(|| text("url"))
            .or_else(|| text("file_path"))
            .or_else(|| text("notebook_path"))
            .unwrap_or_else(|| serde_json::to_string_pretty(&self.input).unwrap_or_default())
    }

    /// What the agent asks for, as a sentence.
    fn wants(&self) -> String {
        match self.tool.as_str() {
            "Bash" => t!("permission.wants.bash").into_owned(),
            "WebFetch" => t!("permission.wants.web_fetch").into_owned(),
            "Edit" | "Write" | "NotebookEdit" => t!("permission.wants.edit").into_owned(),
            tool => t!(
                "permission.wants.tool",
                tool = tool.trim_start_matches("mcp__")
            )
            .into_owned(),
        }
    }

    /// A shell command that commits or pushes: the guard looks at what it sends out.
    fn git_action(&self) -> Option<GitAction> {
        let command = self.input["command"]
            .as_str()
            .filter(|_| self.tool == "Bash")?;
        git_action_of(command, 0)
    }
}

enum GitAction {
    Commit { all: bool },
    Push,
}

/// Splits a shell command into segments of words at `;`, `&&`, `||`, `|`, `&`, newlines,
/// backticks and parentheses outside quotes. Quotes are removed from the words.
fn shell_segments(command: &str) -> Vec<Vec<String>> {
    let mut segments = vec![Vec::new()];
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut chars = command.chars();
    let end_word = |segments: &mut Vec<Vec<String>>, word: &mut String, in_word: &mut bool| {
        if *in_word {
            if let Some(last) = segments.last_mut() {
                last.push(std::mem::take(word));
            }
            *in_word = false;
        }
    };
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => {
                if let Some(next) = chars.next() {
                    word.push(next);
                }
            }
            (Some(_), c) => word.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                in_word = true;
            }
            (None, '\\') => {
                in_word = true;
                if let Some(next) = chars.next() {
                    word.push(next);
                }
            }
            (None, ';' | '&' | '|' | '\n' | '`' | '(' | ')') => {
                end_word(&mut segments, &mut word, &mut in_word);
                if segments.last().is_some_and(|last| !last.is_empty()) {
                    segments.push(Vec::new());
                }
            }
            (None, c) if c.is_whitespace() => end_word(&mut segments, &mut word, &mut in_word),
            (None, c) => {
                word.push(c);
                in_word = true;
            }
        }
    }
    end_word(&mut segments, &mut word, &mut in_word);
    segments.retain(|segment| !segment.is_empty());
    segments
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn program_name(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// The git action a shell command performs, looking through separators, environment
/// assignments, global git options and `sh -c` scripts.
fn git_action_of(command: &str, depth: u8) -> Option<GitAction> {
    shell_segments(command)
        .iter()
        .find_map(|segment| segment_git_action(segment, depth))
}

fn segment_git_action(segment: &[String], depth: u8) -> Option<GitAction> {
    let mut words = segment.iter().map(String::as_str).peekable();
    while words
        .next_if(|word| {
            is_assignment(word)
                || matches!(
                    program_name(word),
                    "env" | "sudo" | "command" | "exec" | "nohup" | "time"
                )
        })
        .is_some()
    {}
    let program = program_name(words.next()?);
    if matches!(program, "sh" | "bash" | "zsh" | "dash") {
        let rest: Vec<&str> = words.collect();
        let script = rest.iter().position(|word| {
            word.starts_with('-') && !word.starts_with("--") && word.contains('c')
        })?;
        let script = rest.get(script + 1)?;
        return (depth < 3).then(|| git_action_of(script, depth + 1))?;
    }
    if program != "git" {
        return None;
    }
    let rest: Vec<&str> = words.collect();
    let mut index = 0;
    while let Some(word) = rest.get(index) {
        if !word.starts_with('-') {
            break;
        }
        let takes_value = matches!(
            *word,
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--exec-path"
        );
        index += if takes_value { 2 } else { 1 };
    }
    let args = rest.get(index + 1..).unwrap_or_default();
    match rest.get(index).copied()? {
        "push" => Some(GitAction::Push),
        "commit" => {
            let all = args.iter().any(|word| {
                *word == "--all"
                    || (word.starts_with('-') && !word.starts_with("--") && word.contains('a'))
            });
            Some(GitAction::Commit { all })
        }
        _ => None,
    }
}

/// The answer that lets the call run; with `always`, the CLI also allows the suggested
/// rules for the rest of this session.
pub fn allow(ask: &Ask, always: bool) -> String {
    let mut response = json!({"behavior": "allow", "updatedInput": ask.input});
    if always && !ask.suggestions.is_empty() {
        // Neruvik keeps the rule in .neruvik/config.json; the CLI must not write its own file.
        let session: Vec<Value> = ask
            .suggestions
            .iter()
            .map(|item| {
                let mut item = item.clone();
                item["destination"] = json!("session");
                item
            })
            .collect();
        response["updatedPermissions"] = json!(session);
    }
    reply(&ask.id, &response)
}

/// The answer that refuses the call; the agent reads the message and carries on.
pub fn deny(ask: &Ask) -> String {
    reply(
        &ask.id,
        &json!({"behavior": "deny", "message": "The user did not approve this in Neruvik."}),
    )
}

fn reply(id: &str, response: &Value) -> String {
    let line = json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": id, "response": response},
    });
    format!("{line}\n")
}

/// What the person chose for a question.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer {
    Allow,
    Always,
    Deny,
}

impl Ask {
    /// For a git commit or push, what the guard finds in what it would send out; `root`
    /// is where the agent works.
    pub fn inspect(&mut self, root: &Path) {
        let Some(action) = self.git_action() else {
            return;
        };
        let patch = match action {
            GitAction::Push => git::outgoing_patch(root),
            GitAction::Commit { all: true } => git::head_patch(root),
            GitAction::Commit { all: false } => git::staged_patch(root),
        };
        self.findings = patch.map_or_else(|_| Vec::new(), |patch| guard::scan(&patch));
    }

    /// The line for the agent's input that carries the answer.
    pub fn reply(&self, answer: Answer) -> String {
        match answer {
            Answer::Allow => allow(self, false),
            Answer::Always => allow(self, true),
            Answer::Deny => deny(self),
        }
    }
}

/// How many characters of the rules fit on a button.
const RULES: usize = 40;

/// What the agent wants, and the guard's findings.
fn details(ui: &mut Ui, ask: &Ask, subject_height: f32) {
    ui.label(RichText::new(ask.wants()).strong());
    if !ask.description.is_empty() {
        ui.label(RichText::new(&ask.description).color(pal().muted));
    }
    Card::new().dense().show(ui, |ui| {
        egui::ScrollArea::vertical()
            .id_salt(("ask", &ask.id))
            .max_height(subject_height)
            .show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(ask.subject()).monospace()).wrap());
            });
    });
    if !ask.findings.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new(t!("permission.guard_found")).color(pal().amber));
        guard::list(ui, &ask.findings);
    }
}

/// The question among the messages of a task, with its answers; the chosen answer.
pub fn view(ui: &mut Ui, ask: &Ask, subject_height: f32) -> Option<Answer> {
    let mut answer = None;
    details(ui, ask, subject_height);
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        if ui
            .add(ActionButton::primary(t!("permission.allow")))
            .clicked()
        {
            answer = Some(Answer::Allow);
        }
        if ask.can_always()
            && ui
                .add(ActionButton::secondary(t!(
                    "permission.always",
                    rules = ask.rules.join(", ")
                )))
                .on_hover_text(t!("permission.always.tooltip"))
                .clicked()
        {
            answer = Some(Answer::Always);
        }
        if ui
            .add(ActionButton::secondary(t!("permission.deny")))
            .clicked()
        {
            answer = Some(Answer::Deny);
        }
    });
    answer
}

impl App {
    /// The next question from the running agent, with the guard's findings for a git
    /// commit or push.
    pub(super) fn next_permission(&mut self) {
        if self.permission.is_some() {
            return;
        }
        let Some(turn) = self.agent_turns.last_mut() else {
            return;
        };
        if turn.asks.is_empty() {
            return;
        }
        let mut ask = turn.asks.remove(0);
        if let Some(workspace) = &self.workspace {
            ask.inspect(workspace.root());
        }
        self.permission = Some(ask);
    }

    /// The question in a window.
    pub(super) fn permission_window(&mut self, ctx: &Context) {
        let Some(ask) = &self.permission else {
            return;
        };
        let title = t!("permission.window");
        let mut question = Confirm::new("agent_permission", title, t!("permission.allow"))
            .caution()
            .beside()
            .cancel(t!("permission.deny"))
            .width(520.0);
        let rules = ask.rules.join(", ");
        let short: String = rules.chars().take(RULES).collect();
        let cut = short.len() < rules.len();
        if ask.can_always() {
            let shown = if cut { format!("{short}…") } else { short };
            question = question
                .alternative(t!("permission.always", rules = shown))
                .alternative_hint(t!("permission.always.tooltip"));
        }
        let answer = question.show(ctx, |ui| {
            details(ui, ask, 220.0);
            if cut && ask.can_always() {
                // Nobody should allow for good what they cannot read.
                let rules = RichText::new(t!("permission.always", rules = rules));
                ui.add_space(6.0);
                ui.add(egui::Label::new(rules.color(pal().muted)).wrap());
            }
        });
        if let Some(answer) = answer {
            let answer = match answer {
                dialog::Answer::Confirm => Answer::Allow,
                dialog::Answer::Alternative => Answer::Always,
                dialog::Answer::Cancel => Answer::Deny,
            };
            self.answer_permission(answer);
        }
    }

    fn answer_permission(&mut self, answer: Answer) {
        let Some(ask) = self.permission.take() else {
            return;
        };
        if answer == Answer::Always {
            self.remember_rules(&ask.rules);
        }
        if !self
            .agent_job
            .as_ref()
            .is_some_and(|job| job.send(ask.reply(answer)))
        {
            self.status = t!("permission.not_waiting").into_owned();
        }
        self.next_permission();
    }

    /// Keep "always" rules in the person's own settings, for the next runs; never in the
    /// project, where a cloned repository could ship its own.
    pub(crate) fn remember_rules(&mut self, rules: &[String]) {
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        for rule in rules {
            if !workspace.trust.agent_allow.contains(rule) {
                workspace.trust.agent_allow.push(rule.clone());
            }
        }
        self.save_trust();
    }

    /// Write the project's trust decisions to the person's settings folder.
    pub(crate) fn save_trust(&mut self) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let saved = trust::path().map_or_else(
            || {
                Err(io::Error::other(
                    t!("permission.no_settings_folder").into_owned(),
                ))
            },
            |store| trust::save(&store, workspace.root(), &workspace.trust),
        );
        if let Err(error) = saved {
            self.status = t!("permission.save_failed", error = error).into_owned();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Value {
        json!({
            "type": "control_request",
            "request_id": "r1",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "Bash",
                "input": {"command": "git commit -am 'Fix'", "description": "Commit the fix"},
                "permission_suggestions": [
                    {"type": "addRules", "behavior": "allow", "destination": "localSettings",
                     "rules": [{"toolName": "Bash", "ruleContent": "git commit:*"}]},
                    {"type": "addDirectories", "directories": ["/tmp"]}
                ]
            }
        })
    }

    #[test]
    fn git_actions_are_found_by_tokens() {
        let push = |c: &str| matches!(git_action_of(c, 0), Some(GitAction::Push));
        let commit = |c: &str| matches!(git_action_of(c, 0), Some(GitAction::Commit { .. }));
        assert!(push("git  push"));
        assert!(push("git -C . push origin main"));
        assert!(push("GIT_X=1 git push"));
        assert!(push("/usr/bin/git --no-pager push"));
        assert!(push("git --git-dir x push"));
        assert!(push("ls; git push"));
        assert!(push("bash -c 'git push --force'"));
        assert!(commit("git -c a=b commit -m x"));
        assert!(commit("cd x && git commit"));
        assert!(commit("sh -c \"echo hi && git commit -m x\""));
        assert!(matches!(
            git_action_of("git commit -am x", 0),
            Some(GitAction::Commit { all: true })
        ));
        assert!(!push("git log --grep push"));
        assert!(!push("echo git push"));
        assert!(!push("git status"));
        assert!(!commit("git status && echo commit"));
    }

    #[test]
    fn a_tool_request_becomes_a_question_with_its_rules() {
        let ask = Ask::from_request(&request()).expect("question");
        assert_eq!(ask.subject(), "git commit -am 'Fix'");
        assert_eq!(ask.description, "Commit the fix");
        assert_eq!(ask.rules, ["Bash(git commit:*)"]);
        assert!(matches!(
            ask.git_action(),
            Some(GitAction::Commit { all: true })
        ));
        assert!(Ask::from_request(&json!({"request": {"subtype": "initialize"}})).is_none());
    }

    #[test]
    fn answers_follow_the_control_protocol() {
        let ask = Ask::from_request(&request()).expect("question");
        let allowed: Value = serde_json::from_str(&allow(&ask, true)).expect("json");
        assert_eq!(allowed["response"]["request_id"], "r1");
        assert_eq!(allowed["response"]["response"]["behavior"], "allow");
        assert_eq!(
            allowed["response"]["response"]["updatedInput"]["command"],
            "git commit -am 'Fix'"
        );
        assert_eq!(
            allowed["response"]["response"]["updatedPermissions"][0]["destination"],
            "session"
        );
        let once: Value = serde_json::from_str(&allow(&ask, false)).expect("json");
        assert!(
            once["response"]["response"]
                .get("updatedPermissions")
                .is_none()
        );
        let denied: Value = serde_json::from_str(&deny(&ask)).expect("json");
        assert_eq!(denied["response"]["response"]["behavior"], "deny");
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use crate::{agent::Mode, images::Image};
    use std::{
        fs, io,
        time::{Duration, Instant},
    };

    #[test]
    #[ignore = "uruchamia zainstalowanego agenta claude"]
    fn the_agent_asks_sees_a_picture_and_takes_queued_messages() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::write(root.join("README.md"), "test\n")?;
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(["-c", "user.name=K", "-c", "user.email=k@example.invalid"])
                .args(args)
                .current_dir(root)
                .output()
                .map(drop)
        };
        git(&["init", "-q"])?;
        git(&["add", "."])?;
        git(&["commit", "-q", "-m", "init"])?;
        let red = image::RgbaImage::from_pixel(64, 64, image::Rgba([220, 20, 20, 255]));
        red.save(root.join("red.png")).map_err(io::Error::other)?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        let mut asked = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(300);

        app.agent_mode = Mode::Execute;
        app.prompt = "Uruchom dokładnie to polecenie powłoki i nic więcej: touch marker.txt".into();
        app.send_agent(&ctx);
        // Queued while the first one runs, with a picture.
        app.agent_mode = Mode::Ask;
        app.agent_images
            .push(Image::from_file(&root.join("red.png"))?);
        app.prompt =
            "Jakiego koloru jest załączony obraz? Odpowiedz jednym słowem po polsku.".into();
        app.send_agent(&ctx);
        assert_eq!(app.agent_queue.len(), 1);
        while (app.agent_job.is_some() || !app.agent_queue.is_empty() || app.work.is_some())
            && Instant::now() < deadline
        {
            app.poll(&ctx);
            if let Some(ask) = &app.permission {
                asked.push(ask.subject());
                app.answer_permission(Answer::Allow);
            }
            if app.agent_job.is_none()
                && app
                    .work
                    .as_ref()
                    .is_some_and(|work| !work.changes.is_empty())
            {
                app.work = None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        println!("asked: {asked:?}");
        for turn in &app.agent_turns {
            println!("{} {:?}: {}", turn.prompt, turn.result, turn.answer);
        }
        assert!(
            asked
                .iter()
                .any(|command| command.contains("touch marker.txt")),
            "{asked:?}"
        );
        assert!(root.join("marker.txt").exists());
        let picture = app
            .agent_turns
            .iter()
            .find(|turn| turn.images == 1)
            .expect("the queued turn with the picture");
        assert!(
            picture.answer.to_lowercase().contains("czerwon"),
            "{}",
            picture.answer
        );
        Ok(())
    }
}
