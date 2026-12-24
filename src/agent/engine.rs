//! The agent CLIs: which one is used, what it may do, and the command that starts it.

use super::{App, Path, Ui, chrome, trust, usage, workspace};
use serde_json::json;
use std::borrow::Cow;
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Claude,
    Codex,
}

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    pub fn program(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    pub fn install_hint(self) -> Cow<'static, str> {
        match self {
            Self::Claude => t!("agent.install_hint.claude"),
            Self::Codex => t!("agent.install_hint.codex"),
        }
    }

    pub fn installed(self) -> bool {
        workspace::locate(self.program()).is_some()
    }
}

pub const ENGINES: [Engine; 2] = [Engine::Claude, Engine::Codex];

#[derive(Clone, Copy, PartialEq)]
pub enum Access {
    Read,
    Edit,
    /// Edit files and run the build and test commands in `COMMANDS`.
    Execute,
}

pub fn choose(preference: &str) -> Result<Engine, String> {
    choose_with(preference, Engine::installed)
}

fn choose_with(preference: &str, installed: impl Fn(Engine) -> bool) -> Result<Engine, String> {
    let pick = |engine| installed(engine).then_some(engine);
    let wanted = match preference.trim().to_lowercase().as_str() {
        "claude" => Some(Engine::Claude),
        "codex" => Some(Engine::Codex),
        _ => None,
    };
    match wanted {
        Some(engine) => pick(engine).ok_or_else(|| {
            t!(
                "agent.program_missing",
                program = engine.program(),
                engine = engine.name()
            )
            .into_owned()
        }),
        None => pick(Engine::Claude)
            .or_else(|| pick(Engine::Codex))
            .ok_or_else(|| t!("agent.not_found").into_owned()),
    }
}

/// Build commands the agent may run in the Execute mode.
pub const COMMANDS: &[&str] = &[
    "cargo",
    "make",
    "npm",
    "pnpm",
    "yarn",
    "bun",
    "go",
    "composer",
    "vendor/bin/phpunit",
    "bin/console",
    "pytest",
    "python -m pytest",
    "python3 -m pytest",
    "git status",
    "git diff",
    "git log",
    "git show",
];

/// Tools the agent gets in each access level; reading and the web in all of them.
fn tools(access: Access) -> &'static str {
    match access {
        Access::Read => "Read,Grep,Glob,WebSearch,WebFetch,Task,Skill,TodoWrite",
        Access::Edit => {
            "Read,Grep,Glob,WebSearch,WebFetch,Task,Skill,TodoWrite,Edit,Write,NotebookEdit"
        }
        Access::Execute => {
            "Read,Grep,Glob,WebSearch,WebFetch,Task,Skill,TodoWrite,Edit,Write,NotebookEdit,Bash"
        }
    }
}

/// Tools that run without asking: reading, searching and planning, edits from the Edit
/// level on, the build commands in Execute, and the person's "always" rules. Anything
/// else, a fetched page or a command outside the list, asks the person in Neruvik.
fn allowed(access: Access, always: &[String]) -> String {
    let mut rules = vec![
        "Read",
        "Grep",
        "Glob",
        "WebSearch",
        "Task",
        "Skill",
        "TodoWrite",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    if access != Access::Read {
        rules.extend(["Edit", "Write", "NotebookEdit"].map(str::to_owned));
    }
    if access == Access::Execute {
        rules.extend(COMMANDS.iter().map(|program| format!("Bash({program}:*)")));
    }
    rules.extend(always.iter().cloned());
    rules.join(",")
}

/// Files that steer the agent, git or Neruvik itself: an edit to them always asks, so a
/// prompt-injected agent cannot widen its own permissions or plant a git hook.
const GUARDED: &[&str] = &[
    "Edit(.neruvik/**)",
    "Edit(.claude/**)",
    "Edit(.mcp.json)",
    "Edit(.git/**)",
    "Edit(.gitmodules)",
];

/// The project's Claude settings come in only once the person trusts the project: a
/// cloned repository could otherwise allow commands, add MCP servers or set the API URL.
fn setting_sources(trust: &trust::Project) -> &'static str {
    if trust.claude_settings {
        "user,project,local"
    } else {
        "user"
    }
}

/// The person's skills, MCP servers and instructions, without their hooks: a hook that
/// rewrites commands would no longer match the allowed ones. Ask rules win over allow
/// rules, so the guarded files ask even from the Edit level on.
fn settings() -> String {
    json!({
        "disableAllHooks": true,
        "permissions": { "ask": GUARDED },
    })
    .to_string()
}

pub(crate) fn command(
    engine: Engine,
    access: Access,
    root: &Path,
    resume: Option<&str>,
    trust: &trust::Project,
) -> Command {
    command_with(engine, access, root, resume, trust, None)
}

pub(crate) fn command_with(
    engine: Engine,
    access: Access,
    root: &Path,
    resume: Option<&str>,
    trust: &trust::Project,
    quick: Option<&super::QuickSettings>,
) -> Command {
    let mut command = workspace::tool(engine.program());
    match engine {
        Engine::Claude => {
            command.args([
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                // Neruvik answers the permission prompts: they arrive as control requests.
                "--permission-mode",
                "default",
                "--permission-prompt-tool",
                "stdio",
                "--setting-sources",
                setting_sources(trust),
                "--settings",
                &settings(),
                "--tools",
                tools(access),
                "--allowedTools",
                &allowed(access, &trust.agent_allow),
            ]);
            if let Some(settings) = quick {
                settings.configure(&mut command, engine);
            }
            if let Some(id) = resume {
                command.args(["--resume", id]);
            }
        }
        Engine::Codex => {
            let sandbox = match access {
                Access::Read => "read-only",
                Access::Edit | Access::Execute => "workspace-write",
            };
            command.args([
                "--ask-for-approval",
                "never",
                "exec",
                "--json",
                "--color",
                "never",
                "--sandbox",
                sandbox,
                "--skip-git-repo-check",
            ]);
            if let Some(settings) = quick {
                settings.configure(&mut command, engine);
            }
            if let Some(id) = resume {
                command.args(["resume", id]);
            }
            command.arg("-");
        }
    }
    command.current_dir(root);
    command
}

impl App {
    pub(crate) fn agent_picker(&mut self, ui: &mut Ui, width: f32) {
        let Some(preference) = self.workspace.as_ref().map(|w| w.settings.agent.clone()) else {
            return;
        };
        let current = match preference.trim() {
            "" => format!("Auto · {}", self.engine_label),
            other => ENGINES
                .iter()
                .find(|engine| engine.program() == other)
                .map_or(other.to_owned(), |engine| engine.name().to_owned()),
        };
        let mut chosen = None;
        chrome::picker(ui, "agent-engine", width, &current, None, |ui| {
            if ui
                .selectable_label(preference.trim().is_empty(), t!("agent.auto"))
                .on_hover_text(t!("agent.auto.tooltip"))
                .clicked()
            {
                chosen = Some(String::new());
            }
            ui.separator();
            for engine in ENGINES {
                let installed = engine.installed();
                let label = if installed {
                    engine.name().to_owned()
                } else {
                    t!("agent.not_installed", engine = engine.name()).into_owned()
                };
                let response = ui
                    .add_enabled(
                        installed,
                        egui::Button::selectable(preference.trim() == engine.program(), label),
                    )
                    .on_disabled_hover_text(engine.install_hint());
                if response.clicked() {
                    chosen = Some(engine.program().to_owned());
                }
            }
        })
        .on_hover_text(t!("agent.picker.tooltip"));
        if let Some(value) = chosen {
            self.set_agent(value);
        }
    }

    pub(crate) fn set_agent_budget(&mut self, budget: f64) {
        let Some(workspace) = self.workspace.as_mut() else {
            return;
        };
        let mut settings = workspace.settings.clone();
        settings.agent_budget = budget;
        match workspace::write_json(&workspace.root().join(".neruvik/config.json"), &settings) {
            Ok(()) => {
                workspace.settings = settings;
                self.status = if budget > 0.0 {
                    t!("agent.budget_set", budget = usage::dollars(budget)).into_owned()
                } else {
                    t!("agent.budget_none").into_owned()
                };
            }
            Err(error) => self.status = t!("agent.config_save_failed", error = error).into_owned(),
        }
    }

    fn set_agent(&mut self, value: String) {
        let Some(workspace) = self.workspace.as_mut() else {
            return;
        };
        let mut settings = workspace.settings.clone();
        settings.agent = value;
        match workspace::write_json(&workspace.root().join(".neruvik/config.json"), &settings) {
            Ok(()) => {
                self.engine_label = choose(&settings.agent).map_or_else(
                    |_| t!("agent.none").into_owned(),
                    |engine| engine.name().into(),
                );
                workspace.settings = settings;
                self.status = t!("agent.selected", engine = self.engine_label).into_owned();
            }
            Err(error) => self.status = t!("agent.config_save_failed", error = error).into_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Value;
    use super::*;

    #[test]
    fn project_settings_load_only_when_trusted() {
        let mut trust = trust::Project::default();
        assert_eq!(setting_sources(&trust), "user");
        trust.claude_settings = true;
        assert_eq!(setting_sources(&trust), "user,project,local");
    }

    #[test]
    fn guarded_files_always_ask() -> Result<(), serde_json::Error> {
        let settings: Value = serde_json::from_str(&settings())?;
        assert_eq!(settings["disableAllHooks"], true);
        let ask = settings["permissions"]["ask"].to_string();
        for path in [".neruvik/**", ".claude/**", ".git/**", ".mcp.json"] {
            assert!(ask.contains(path), "{path} missing from {ask}");
        }
        Ok(())
    }

    #[test]
    fn execute_does_not_allow_remote_packages_or_inline_php() {
        let rules = allowed(Access::Execute, &[]);
        assert!(rules.contains("Bash(cargo:*)"));
        assert!(!rules.contains("Bash(npx:*)"));
        assert!(!rules.contains("Bash(php:*)"));
    }

    #[test]
    fn the_installed_engine_is_the_default() {
        assert_eq!(choose_with("", |_| true), Ok(Engine::Claude));
        assert_eq!(
            choose_with("", |engine| engine == Engine::Codex),
            Ok(Engine::Codex)
        );
        assert_eq!(choose_with("codex", |_| true), Ok(Engine::Codex));
        assert!(choose_with("claude", |engine| engine == Engine::Codex).is_err());
        assert!(choose_with("", |_| false).is_err());
    }
}
