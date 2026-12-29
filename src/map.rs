//! The project map: the agent's description of the modules and how they depend on each
//! other, as a list and a diagram, kept in `.neruvik/map.json` with the commit it describes.

use crate::button::ActionButton;
use crate::message::Message;
use crate::segmented::Segmented;
use crate::text_field::TextField;
use crate::{
    App, Context, Frame, Path, PathBuf, RichText, Sidebar, Ui, agent, fs, git, history, map_graph,
    pal, workspace,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ProjectMap {
    pub summary: String,
    pub modules: Vec<Module>,
    /// The commit the map describes and when it was made; Neruvik fills these in.
    pub commit: String,
    pub generated: i64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Module {
    pub name: String,
    pub path: String,
    pub summary: String,
    pub depends: Vec<String>,
    /// The subsystem the module belongs to; empty in maps made before groups.
    pub group: String,
}

fn map_path(root: &Path) -> PathBuf {
    root.join(".neruvik/map.json")
}

fn map_prompt() -> String {
    format!(
        "Look through this project and describe its architecture for someone seeing it for the first time. \
Answer only with a JSON object of this shape: \
{{\"summary\": \"2-4 sentences: what the project does and how it is built\", \
\"modules\": [{{\"name\": \"module name\", \"path\": \"relative path to a file or directory\", \
\"summary\": \"1-2 sentences on what it is responsible for\", \"group\": \"the subsystem it belongs to, e.g. Interface, Data, Agent\", \
\"depends\": [\"names of other modules from this list that it uses\"]}}]}}. \
List the 6-30 most important modules, in order from the entry point, divided into 2-8 subsystems. Skip the .neruvik directory (it holds editor data). Write the text in {language}.",
        language = crate::i18n::answer_language()
    )
}

/// The map as text for the agent: the summary, then each subsystem with its modules,
/// what each uses and what uses it. `behind` is how many commits came since the map
/// was made, so the agent knows how far to trust it.
pub fn agent_context(map: &ProjectMap, behind: Option<usize>) -> String {
    let modules = &map.modules;
    let edges = map_graph::edges(modules);
    let (group_of, group_names) = map_graph::groups(modules, &edges);
    let freshness = match behind {
        Some(0) => "up to date with the current commit".to_owned(),
        Some(count) => {
            format!("{count} commits have come since it was made, it may be out of date")
        }
        None => "its freshness cannot be checked".to_owned(),
    };
    let mut text = format!(
        "Project map from .neruvik/map.json ({freshness}). Treat it as a starting point: \
begin with the modules it points to, and check the details in the code.\n\n{}\n",
        map.summary.trim()
    );
    let names = |list: Vec<usize>| {
        list.into_iter()
            .map(|at| modules[at].name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    for (group, group_name) in group_names.iter().enumerate() {
        text.push_str(&format!("\n## {group_name}\n"));
        for (at, module) in modules
            .iter()
            .enumerate()
            .filter(|(at, _)| group_of[*at] == group)
        {
            text.push_str(&format!(
                "- {} ({}): {}",
                module.name,
                module.path,
                module.summary.trim()
            ));
            let uses: Vec<usize> = edges
                .iter()
                .filter(|(a, _)| *a == at)
                .map(|(_, b)| *b)
                .collect();
            let used_by: Vec<usize> = edges
                .iter()
                .filter(|(_, b)| *b == at)
                .map(|(a, _)| *a)
                .collect();
            if !uses.is_empty() {
                text.push_str(&format!(" Uses: {}.", names(uses)));
            }
            if !used_by.is_empty() {
                text.push_str(&format!(" Used by: {}.", names(used_by)));
            }
            text.push('\n');
        }
    }
    text
}

/// How far up each module sits in the diagram: modules that use nothing else on the map
/// at 0, every other one above everything it uses. Cycles stop at the module count.
pub fn levels(modules: &[Module]) -> Vec<usize> {
    let index = |name: &str| modules.iter().position(|module| module.name == name);
    let mut levels = vec![0; modules.len()];
    let top = modules.len().saturating_sub(1);
    for _ in 0..modules.len() {
        let mut changed = false;
        for (at, module) in modules.iter().enumerate() {
            for depend in module.depends.iter().filter_map(|name| index(name)) {
                let level = (levels[depend] + 1).min(top);
                if depend != at && level > levels[at] {
                    levels[at] = level;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    levels
}

/// `5 min temu` style age of the map.
fn age(generated: i64) -> String {
    if generated == 0 {
        return String::new();
    }
    let minutes = (history::now() - generated).max(0) / 60;
    match minutes {
        0 => t!("map.age.now").into_owned(),
        1..60 => t!("map.age.minutes", n = minutes).into_owned(),
        60..1440 => t!("map.age.hours", n = minutes / 60).into_owned(),
        _ => crate::i18n::plural("map.age.days", minutes / 1440),
    }
}

enum MapClick {
    Generate,
    Open(String),
    Find(String),
    Ask(String),
}

impl App {
    /// Read the saved map of the open project, and how many commits came since.
    pub(super) fn load_map(&mut self) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        self.views.map = fs::read(map_path(&root))
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok());
        self.views.map_behind = self
            .views
            .map
            .as_ref()
            .filter(|map| !map.commit.is_empty())
            .and_then(|map| git::commits_since(&root, &map.commit).ok());
    }

    pub(super) fn open_map(&mut self) {
        self.load_map();
        self.views.map_open = true;
    }

    pub(super) fn generate_map(&mut self, ctx: &Context) {
        self.views.map_error = None;
        self.start_agent(
            t!("map.title").into_owned(),
            map_prompt(),
            agent::Access::Read,
            agent::Purpose::Map,
            ctx,
        );
    }

    pub(super) fn map_arrived(&mut self, answer: &str) {
        let mut map = match agent::extract_json::<ProjectMap>(answer) {
            Ok(map) => map,
            Err(error) => {
                self.views.map_error = Some(error);
                return;
            }
        };
        if let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) {
            map.commit = git::head(&root).unwrap_or_default();
            map.generated = history::now();
            if let Err(error) = workspace::write_json(&map_path(&root), &map) {
                self.status = t!("map.error.save", error = error).into_owned();
            }
        }
        self.views.map = Some(map);
        self.views.map_behind = Some(0);
        self.views.map_error = None;
        self.views.map_open = true;
    }

    pub(super) fn map_window(&mut self, ctx: &Context) {
        if !self.views.map_open {
            return;
        }
        let mut open = true;
        let mut click = None;
        let busy = self.agent_running(&agent::Purpose::Map);
        let idle = self.agent_job.is_none();
        let screen = ctx.content_rect().size();
        egui::Window::new(t!("map.title"))
            .id(egui::Id::unique("project-map"))
            .open(&mut open)
            .default_size([
                1040.0_f32.min(screen.x - 48.0),
                720.0_f32.min(screen.y - 96.0),
            ])
            .max_size([(screen.x - 48.0).max(320.0), (screen.y - 96.0).max(240.0)])
            .constrain(true)
            .collapsible(false)
            .show(ctx, |ui| {
                click = self.map_toolbar(ui, busy, idle);
                if let Some(error) = &self.views.map_error {
                    Message::error(error).show(ui);
                }
                ui.separator();
                let Some(map) = &self.views.map else {
                    ui.label(RichText::new(t!("map.empty")).color(pal().muted));
                    return;
                };
                ui.add(egui::Label::new(RichText::new(&map.summary).size(13.5)).wrap());
                ui.add_space(8.0);
                if self.views.map_list {
                    if let Some(path) = module_list(ui, &map.modules) {
                        click = Some(MapClick::Open(path));
                    }
                } else if let Some(action) = self.views.map_graph.show(ui, &map.modules) {
                    click = Some(match action {
                        map_graph::Action::Open(path) => MapClick::Open(path),
                        map_graph::Action::Ask(question) => MapClick::Ask(question),
                    });
                }
            });
        self.views.map_open = open;
        match click {
            Some(MapClick::Generate) => self.generate_map(ctx),
            Some(MapClick::Open(path)) => self.open_map_target(&path),
            Some(MapClick::Find(question)) => self.search_meaning(question, ctx),
            Some(MapClick::Ask(question)) => {
                self.prompt = question;
                self.agent_mode = agent::Mode::Ask;
                self.send_agent(ctx);
            }
            None => {}
        }
    }

    /// Generate or refresh, the map's age, list or diagram, and a question about the
    /// project.
    fn map_toolbar(&mut self, ui: &mut Ui, busy: bool, idle: bool) -> Option<MapClick> {
        let mut click = None;
        ui.horizontal(|ui| {
            let label = if self.views.map.is_some() {
                t!("map.refresh")
            } else {
                t!("map.generate")
            };
            if ui
                .add_enabled(idle, ActionButton::secondary(label).toolbar())
                .on_hover_text(t!("map.generate.tooltip"))
                .clicked()
            {
                click = Some(MapClick::Generate);
            }
            if busy {
                ui.spinner();
                ui.label(RichText::new(t!("map.busy")).color(pal().muted));
            } else if let Some(map) = &self.views.map {
                let mut note = age(map.generated);
                if let Some(behind) = self.views.map_behind.filter(|behind| *behind > 0) {
                    note = format!("{note} · {}", crate::i18n::plural("map.behind", behind));
                }
                let color = if self.views.map_behind.unwrap_or(0) > 20 {
                    pal().amber
                } else {
                    pal().muted
                };
                ui.label(RichText::new(note).size(12.0).color(color));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let options = [(false, t!("map.view.graph")), (true, t!("map.view.list"))];
                Segmented::new(t!("map.view"), options).show(ui, &mut self.views.map_list);
            });
        });
        // Right to left: the buttons take their own width and the field the rest, so
        // the row never asks for more than the window has. One row high: a bare
        // with_layout would take the window's whole height.
        let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(
            row,
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let question = self.views.map_question.trim().to_owned();
                let ready = idle && !question.is_empty();
                if ui
                    .add_enabled(ready, ActionButton::secondary(t!("map.ask")).toolbar())
                    .on_hover_text(t!("map.ask.tooltip"))
                    .clicked()
                {
                    click = Some(MapClick::Ask(question.clone()));
                }
                let find = ui
                    .add_enabled(ready, ActionButton::secondary(t!("map.find")).toolbar())
                    .on_hover_text(t!("map.find.tooltip"))
                    .clicked();
                let input = ui.add(
                    TextField::new(&mut self.views.map_question)
                        .hint(t!("map.question.hint"))
                        .toolbar(),
                );
                let enter =
                    input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if ready && (find || enter) {
                    click = Some(MapClick::Find(question));
                }
            },
        );
        click
    }

    fn open_map_target(&mut self, path: &str) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let full = workspace.root().join(path.trim_matches('/'));
        if full.is_file() {
            self.open_tab(Path::new(path.trim_matches('/')));
        } else {
            self.status = t!("map.is_directory", path = path).into_owned();
            self.panels.show(Sidebar::Project);
        }
    }
}

/// The modules as cards; the path of the one whose link was clicked.
fn module_list(ui: &mut Ui, modules: &[Module]) -> Option<String> {
    let mut target = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        for module in modules {
            Frame::new()
                .fill(pal().card)
                .corner_radius(8.0)
                .inner_margin(10.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&module.name).strong());
                        let link = ui.link(RichText::new(&module.path).monospace().size(11.5));
                        if link.on_hover_text(t!("common.open")).clicked() {
                            target = Some(module.path.clone());
                        }
                    });
                    ui.add(egui::Label::new(&module.summary).wrap());
                    if !module.depends.is_empty() {
                        ui.label(
                            RichText::new(t!("map.uses", names = module.depends.join(", ")))
                                .size(11.5)
                                .color(pal().muted),
                        );
                    }
                });
            ui.add_space(6.0);
        }
    });
    target
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(name: &str, depends: &[&str]) -> Module {
        Module {
            name: name.into(),
            path: format!("src/{name}"),
            depends: depends.iter().map(|name| (*name).to_owned()).collect(),
            ..Module::default()
        }
    }

    #[test]
    fn modules_sit_above_what_they_use() {
        let modules = [
            module("main", &["ui", "store"]),
            module("ui", &["store", "missing"]),
            module("store", &[]),
            module("tools", &[]),
        ];
        assert_eq!(levels(&modules), [2, 1, 0, 0]);
    }

    #[test]
    fn cycles_end() {
        let modules = [
            module("a", &["b"]),
            module("b", &["a"]),
            module("c", &["c"]),
        ];
        let levels = levels(&modules);
        assert!(
            levels.iter().all(|level| *level < modules.len()),
            "{levels:?}"
        );
        assert_eq!(levels[2], 0);
    }

    #[test]
    fn the_agent_reads_groups_and_both_directions_of_each_dependency() {
        let map = ProjectMap {
            summary: "Sklep internetowy.".into(),
            modules: vec![
                Module {
                    group: "Interfejs".into(),
                    summary: "Widoki.".into(),
                    ..module("ui", &["store"])
                },
                Module {
                    group: "Dane".into(),
                    summary: "Zapis.".into(),
                    ..module("store", &[])
                },
            ],
            ..ProjectMap::default()
        };
        let text = agent_context(&map, Some(3));
        assert!(text.contains("3 commits have come since"));
        assert!(text.contains("Sklep internetowy."));
        assert!(text.contains("## Interfejs\n- ui (src/ui): Widoki. Uses: store.\n"));
        assert!(text.contains("## Dane\n- store (src/store): Zapis. Used by: ui.\n"));
    }

    #[test]
    fn maps_saved_before_the_commit_field_still_load() {
        let map: ProjectMap =
            serde_json::from_str(r#"{"summary": "Sklep", "modules": []}"#).unwrap();
        assert_eq!((map.commit.as_str(), map.generated), ("", 0));
    }
}
