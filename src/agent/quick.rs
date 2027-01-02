//! Local defaults for short editor requests. A popup edits its own copy.
use super::Engine;
use crate::{button::ActionButton, segmented::Segmented, text_field::TextField};
use egui::{Response, Ui};
use serde::{Deserialize, Serialize};
use std::process::Command;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct QuickSettings {
    client: Option<Engine>,
    model: String,
    effort: Option<Effort>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Effort {
    Low,
    Medium,
    High,
}

impl Effort {
    fn value(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

impl QuickSettings {
    pub(crate) fn client<'a>(&self, project: &'a str) -> &'a str {
        match self.client {
            Some(engine) => engine.program(),
            None => project,
        }
    }

    pub(super) fn configure(&self, command: &mut Command, engine: Engine) {
        let model = self.model.trim();
        if !model.is_empty() {
            command.arg(format!("--model={model}"));
        }
        if let Some(effort) = self.effort {
            match engine {
                Engine::Claude => command.args(["--effort", effort.value()]),
                Engine::Codex => command
                    .arg("-c")
                    .arg(format!("model_reasoning_effort=\"{}\"", effort.value())),
            };
        }
    }

    pub(crate) fn fields(&mut self, ui: &mut Ui) {
        ui.label(t!("quick.client"));
        Segmented::new(
            t!("quick.client"),
            [
                (None, t!("quick.project")),
                (Some(Engine::Claude), "Claude Code".into()),
                (Some(Engine::Codex), "Codex".into()),
            ],
        )
        .show(ui, &mut self.client);
        ui.label(t!("quick.model"));
        ui.add(
            TextField::new(&mut self.model)
                .name(t!("quick.model"))
                .hint(t!("quick.cli_default")),
        );
        ui.label(t!("quick.effort"));
        Segmented::new(
            t!("quick.effort"),
            [
                (None, t!("quick.cli_default")),
                (Some(Effort::Low), t!("quick.low")),
                (Some(Effort::Medium), t!("quick.medium")),
                (Some(Effort::High), t!("quick.high")),
            ],
        )
        .show(ui, &mut self.effort);
    }

    pub(crate) fn explain_menu(&self, button: &Response) -> Option<Self> {
        let id = button.id.with("explain-once");
        if button.secondary_clicked() {
            button
                .ctx
                .data_mut(|data| data.insert_temp(id, self.clone()));
        }
        crate::menu::context(button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(crate::theme::menu::WIDEST);
                let mut draft = ui
                    .data(|data| data.get_temp::<Self>(id))
                    .unwrap_or_else(|| self.clone());
                ui.strong(t!("quick.once"));
                draft.fields(ui);
                ui.separator();
                if ui.add(ActionButton::primary(t!("quick.run"))).clicked() {
                    ui.close();
                    return Some(draft);
                }
                ui.data_mut(|data| data.insert_temp(id, draft));
                None
            })
            .and_then(|response| response.inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{agent, preferences::Preferences, trust, workspace};
    use std::path::Path;

    fn args(settings: &QuickSettings, engine: Engine) -> Vec<String> {
        agent::command_with(
            engine,
            agent::Access::Read,
            Path::new("."),
            None,
            &trust::Project::default(),
            Some(settings),
        )
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
    }

    #[test]
    fn old_preferences_keep_project_and_cli_defaults() -> serde_json::Result<()> {
        let settings = serde_json::from_str::<Preferences>("{}")?.quick_agent;
        assert_eq!(settings.client("codex"), "codex");
        for engine in crate::agent::ENGINES {
            let plain = agent::command(
                engine,
                agent::Access::Read,
                Path::new("."),
                None,
                &trust::Project::default(),
            );
            assert!(
                plain
                    .get_args()
                    .eq(args(&settings, engine).iter().map(std::ffi::OsStr::new))
            );
        }
        Ok(())
    }

    #[test]
    fn local_settings_survive_a_one_time_override() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("preferences.json");
        let prefs = Preferences {
            quick_agent: QuickSettings {
                client: Some(Engine::Claude),
                model: " sonnet ".into(),
                effort: Some(Effort::Low),
            },
            ..Preferences::default()
        };
        workspace::write_json(&path, &prefs)?;
        let saved = Preferences::load(Some(&path)).quick_agent;
        assert_eq!(saved.client("codex"), "claude");
        let once = QuickSettings {
            client: Some(Engine::Codex),
            model: "custom-model".into(),
            effort: Some(Effort::High),
        };
        assert_eq!(once.client("claude"), "codex");
        let codex = args(&once, Engine::Codex);
        assert!(codex.ends_with(&[
            "--model=custom-model".into(),
            "-c".into(),
            "model_reasoning_effort=\"high\"".into(),
            "-".into()
        ]));
        assert!(codex.iter().any(|arg| arg == "read-only"));
        let claude = args(&saved, Engine::Claude);
        assert!(claude.ends_with(&["--model=sonnet".into(), "--effort".into(), "low".into()]));
        assert_eq!(saved, prefs.quick_agent);
        Ok(())
    }
}
