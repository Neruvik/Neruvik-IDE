//! Permission prompts from the agent: Claude Code asks Neruvik before a tool that is not
//! allowed up front, such as a command outside the build list, a git commit or a web
//! page. Neruvik shows what the agent wants to do and sends back the person's answer.

use crate::button::ActionButton;
use crate::card::Card;
use crate::checkbox::Checkbox;
use crate::dialog;
use crate::theme::{control, radius, text};
use crate::tool_windows::Panel;
use crate::ui::menu_icons::{self, MenuIcon};
use crate::{App, Context, RichText, Sidebar, Ui, git, guard, pal, trust};
use egui::text::LayoutJob;
use egui::{Align, Id, Layout, Sense, Stroke, Vec2, vec2};
use serde_json::{Value, json};
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};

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
    /// When the agent asked.
    asked: Instant,
    /// The box to allow the rules for good is ticked.
    always: bool,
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
            asked: Instant::now(),
            always: false,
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

    /// What the agent asks for, as a question.
    fn title(&self) -> String {
        match self.tool.as_str() {
            "Bash" => t!("permission.title.bash").into_owned(),
            "WebFetch" => t!("permission.title.web_fetch").into_owned(),
            "Edit" | "Write" | "NotebookEdit" => t!("permission.title.edit").into_owned(),
            tool => t!(
                "permission.title.tool",
                tool = tool.trim_start_matches("mcp__")
            )
            .into_owned(),
        }
    }

    /// Whether it is a command that is known to delete something.
    fn deletes(&self) -> bool {
        let command = self.input["command"].as_str();
        command
            .filter(|_| self.tool == "Bash")
            .is_some_and(|command| commands(command, 0).iter().any(|words| deletes(words)))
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
    commands(command, depth)
        .iter()
        .find_map(|words| words_git_action(words))
}

/// The programs a shell command runs, each with its arguments, looking through separators,
/// environment assignments and `sh -c` scripts.
fn commands(command: &str, depth: u8) -> Vec<Vec<String>> {
    let mut found = Vec::new();
    for segment in shell_segments(command) {
        let before = |word: &String| {
            is_assignment(word)
                || matches!(
                    program_name(word),
                    "env" | "sudo" | "command" | "exec" | "nohup" | "time"
                )
        };
        let words: Vec<String> = segment.into_iter().skip_while(before).collect();
        let Some((program, rest)) = words.split_first() else {
            continue;
        };
        if !matches!(program_name(program), "sh" | "bash" | "zsh" | "dash") {
            found.push(words);
            continue;
        }
        let script = rest.iter().position(|word| {
            word.starts_with('-') && !word.starts_with("--") && word.contains('c')
        });
        if let Some(script) = script.and_then(|at| rest.get(at + 1))
            && depth < 3
        {
            found.extend(commands(script, depth + 1));
        }
    }
    found
}

/// The subcommand of git and its arguments, after the options of git itself.
fn git_words(words: &[String]) -> Option<(&str, &[String])> {
    let (program, rest) = words.split_first()?;
    if program_name(program) != "git" {
        return None;
    }
    let mut index = 0;
    while let Some(word) = rest.get(index) {
        if !word.starts_with('-') {
            break;
        }
        let takes_value = matches!(
            word.as_str(),
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--exec-path"
        );
        index += if takes_value { 2 } else { 1 };
    }
    let (action, args) = rest.get(index..)?.split_first()?;
    Some((action, args))
}

fn words_git_action(words: &[String]) -> Option<GitAction> {
    let (action, args) = git_words(words)?;
    match action {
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

/// Whether a program with its arguments is one of those that delete. It only decides how the
/// question looks: what is not known here still asks.
fn deletes(words: &[String]) -> bool {
    let has = |wanted: &str| words.iter().skip(1).any(|word| word == wanted);
    if let Some((action, _)) = git_words(words) {
        return match action {
            "rm" | "clean" => true,
            "reset" => has("--hard"),
            "branch" => has("-D") || has("-d") || has("--delete"),
            _ => false,
        };
    }
    let program = words.first().map_or("", |word| program_name(word));
    match program {
        "rm" | "rmdir" | "unlink" | "shred" => true,
        "find" => has("-delete") || has("rm"),
        "xargs" => has("rm"),
        _ => false,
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

/// Where the command would run, as a person reads it below the command.
#[derive(Clone, Copy)]
pub enum Place {
    Project,
    Worktree,
}

/// How long ago something was, in one unit.
fn since(asked: Instant) -> String {
    let seconds = asked.elapsed().as_secs();
    if seconds < 5 {
        t!("permission.asked.now").into_owned()
    } else if seconds < 60 {
        t!("permission.asked.seconds", n = seconds).into_owned()
    } else {
        t!("permission.asked.minutes", n = seconds / 60).into_owned()
    }
}

/// The question of an agent, where the agent is. It takes no key and no focus by itself: only
/// [`App::show_question`] moves the focus to it. `count` says how many questions there are.
pub fn view(ui: &mut Ui, ask: &mut Ask, place: Place, count: Option<&str>) -> Option<Answer> {
    // The time in it goes on.
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    let frame = Card::new().dense().frame();
    let frame = frame.stroke(Stroke::new(1.0_f32, pal().amber));
    let shown = frame.show(ui, |ui| {
        ui.push_id(("question", ask.id.clone()), |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(control::GAP, 8.0);
            title(ui, ask, count);
            details(ui, ask);
            let line = circumstances(ask, place);
            ui.label(RichText::new(line).size(text::SMALL).color(pal().muted));
            if ask.can_always() {
                // Whole, on as many lines as it takes: nobody should allow for good what they
                // cannot read.
                let label = t!("permission.always", rules = ask.rules.join(", "));
                ui.add(Checkbox::new(&mut ask.always, label))
                    .on_hover_text(t!("permission.always.tooltip"));
            }
            answers(ui, ask)
        })
        .inner
    });
    shown.inner
}

fn title(ui: &mut Ui, ask: &Ask, count: Option<&str>) {
    let small = |text: &str| RichText::new(text).size(text::SMALL).color(pal().muted);
    ui.horizontal_top(|ui| {
        let (icon, _) = ui.allocate_exact_size(Vec2::splat(control::ICON), Sense::hover());
        menu_icons::paint(ui, icon, MenuIcon::ShieldAlert, pal().amber);
        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
            if let Some(count) = count {
                ui.label(small(count));
            }
            ui.with_layout(Layout::left_to_right(Align::TOP), |ui| {
                let title = ask.title();
                let format = text::weighted(text::BODY, text::SEMIBOLD, pal().ink);
                let label = LayoutJob::single_section(title, format);
                let label = ui.add(egui::Label::new(label).wrap());
                // It is said when the reader is done with what it says now.
                ui.ctx().accesskit_node_builder(label.id, |node| {
                    node.set_live(egui::accesskit::Live::Polite);
                });
            });
        });
    });
}

/// What the call is about, and the guard's findings. Long ones scroll, so that the buttons stay
/// in sight.
fn details(ui: &mut Ui, ask: &Ask) {
    let most = ui.ctx().content_rect().height() * 0.3;
    egui::ScrollArea::vertical()
        .max_height(most)
        .show(ui, |ui| {
            if !ask.description.is_empty() {
                ui.label(RichText::new(&ask.description).color(pal().muted));
            }
            let frame = egui::Frame::new()
                .fill(pal().rail)
                .stroke(Stroke::new(1.0_f32, pal().line))
                .corner_radius(radius::SMALL)
                .inner_margin(8);
            frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                let subject = RichText::new(ask.subject()).monospace().size(text::SMALL);
                ui.add(egui::Label::new(subject).selectable(true).wrap());
            });
            if !ask.findings.is_empty() {
                ui.label(RichText::new(t!("permission.guard_found")).color(pal().amber));
                guard::list(ui, &ask.findings);
            }
        });
}

/// Where a command would run, and when the agent asked.
fn circumstances(ask: &Ask, place: Place) -> String {
    let asked = since(ask.asked);
    if ask.tool != "Bash" {
        return asked;
    }
    let place = match place {
        Place::Project => t!("permission.place.project"),
        Place::Worktree => t!("permission.place.worktree"),
    };
    format!("{place} {asked}")
}

fn answers(ui: &mut Ui, ask: &Ask) -> Option<Answer> {
    let mut answer = None;
    let size = vec2(ui.available_width(), control::TOOLBAR);
    let layout = Layout::right_to_left(Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        for allows in dialog::from_right(ui.ctx(), [true, false]) {
            let button = match (allows, ask.deletes()) {
                (false, _) => ActionButton::secondary(t!("permission.deny")),
                (true, true) => ActionButton::danger(t!("permission.allow")),
                (true, false) => ActionButton::primary(t!("permission.allow")),
            };
            let response = ui.add(button.toolbar());
            if !allows && wanted(ui, &ask.id) {
                response.request_focus();
                response.scroll_to_me(None);
            }
            if response.clicked() {
                answer = Some(match (allows, ask.always && ask.can_always()) {
                    (false, _) => Answer::Deny,
                    (true, true) => Answer::Always,
                    (true, false) => Answer::Allow,
                });
            }
        }
    });
    answer
}

/// The question that the person asked to go to, and when.
#[derive(Clone)]
struct Wanted {
    ask: String,
    at: f64,
}

/// Whether the focus should go to this question now. A wish that nothing answered for a second,
/// such as in a folded section, is over: it would take the focus from the person later.
fn wanted(ui: &Ui, ask: &str) -> bool {
    let key = Id::unique("question-wanted");
    let now = ui.input(|input| input.time);
    let wanted = ui.data(|data| data.get_temp::<Wanted>(key));
    let wanted = wanted.is_some_and(|wanted| wanted.ask == ask && now - wanted.at < 1.0);
    if wanted {
        ui.data_mut(|data| data.remove::<Wanted>(key));
    }
    wanted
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

    /// Whether the agent or a task waits for an answer.
    pub(crate) fn question_waits(&self) -> bool {
        self.permission.is_some() || self.tasks.tasks.iter().any(|task| task.ask.is_some())
    }

    /// Opens the panel that has the question which waits, and moves the focus to it if `focus`.
    pub(crate) fn show_question(&mut self, ctx: &Context, focus: bool) {
        let mut tasks = self.tasks.tasks.iter();
        let asked_by_task = tasks.find_map(|task| Some((task.id, task.ask.as_ref()?.id.clone())));
        let id = if let Some(ask) = &self.permission {
            self.panels.show(Panel::Agent);
            ask.id.clone()
        } else if let Some((task, ask)) = asked_by_task {
            self.panels.show(Sidebar::Specs);
            self.show_tool(crate::tools::Tool::Task(task));
            ask
        } else {
            return;
        };
        if focus {
            let at = ctx.input(|input| input.time);
            let wanted = Wanted { ask: id, at };
            ctx.data_mut(|data| data.insert_temp(Id::unique("question-wanted"), wanted));
            ctx.request_repaint();
        }
    }

    /// The question of the agent above its message, also beside the tab "Activity".
    pub(crate) fn permission_panel(&mut self, ui: &mut Ui) {
        let more = self.agent_turns.last().map_or(0, |turn| turn.asks.len());
        let Some(ask) = &mut self.permission else {
            return;
        };
        let count = (more > 0).then(|| t!("permission.count", n = more + 1));
        let margin = egui::Margin::symmetric(12, 4);
        let answer = egui::Panel::bottom("agent-question")
            .frame(egui::Frame::new().inner_margin(margin))
            .show_separator_line(false)
            .show(ui, |ui| view(ui, ask, Place::Project, count.as_deref()));
        if let Some(answer) = answer.inner {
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
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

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
    fn commands_that_delete_are_known() {
        let deletes = |command: &str| {
            let mut value = request();
            value["request"]["input"]["command"] = json!(command);
            Ask::from_request(&value).expect("question").deletes()
        };
        for command in [
            "rm -rf target",
            "cd x && sudo /bin/rm a",
            "sh -c 'rm a'",
            "git -C . clean -fd",
            "git reset --hard HEAD~1",
            "find . -name '*.o' -delete",
            "ls | xargs rm",
        ] {
            assert!(deletes(command), "{command}");
        }
        for command in [
            "make notes",
            "echo rm",
            "git reset HEAD a",
            "cargo rm serde",
        ] {
            assert!(!deletes(command), "{command}");
        }
    }

    type Page = (Ask, String, Option<Answer>);

    /// A question beside a field in which the person types.
    fn page(always: bool) -> Harness<'static, Page> {
        let mut value = request();
        if always {
            value["request"]["input"]["command"] = json!("make notes");
        }
        let ask = Ask::from_request(&value).expect("question");
        let mut page = Harness::new_ui_state(
            |ui, (ask, text, answer): &mut Page| {
                crate::theme::apply(ui.ctx(), "material");
                let field = crate::text_field::TextField::new(text).name("Text");
                ui.add(field.id(Id::unique("field")));
                *answer = answer.or(view(ui, ask, Place::Project, Some("1 of 2")));
            },
            (ask, String::new(), None),
        );
        let focus = |memory: &mut egui::Memory| memory.request_focus(Id::unique("field"));
        page.ctx.memory_mut(focus);
        page.run_steps(3);
        page
    }

    #[test]
    fn a_question_takes_no_key_and_no_focus() {
        let mut page = page(true);
        page.event(egui::Event::Text("more".into()));
        page.run_steps(2);
        for key in [egui::Key::Enter, egui::Key::Escape] {
            page.key_press(key);
            page.run_steps(2);
        }
        assert_eq!((page.state().1.as_str(), page.state().2), ("more", None));
        assert!(page.query_by_label("1 of 2").is_some());
        page.get_by_label("Allow").click();
        page.run_steps(2);
        assert_eq!(page.state().2, Some(Answer::Allow));
    }

    #[test]
    fn the_box_allows_for_good_but_never_a_commit() {
        let mut one = page(true);
        one.get_by_label("Always allow Bash(git commit:*)").click();
        one.run_steps(2);
        one.get_by_label("Allow").click();
        one.run_steps(2);
        assert_eq!(one.state().2, Some(Answer::Always));
        let label = "Always allow Bash(git commit:*)";
        assert!(page(false).query_by_label(label).is_none());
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
