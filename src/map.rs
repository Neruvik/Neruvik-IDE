//! The project map: the agent's description of the modules and how they depend on each
//! other, as a list and a diagram, kept in `.neruvik/map.json` with the commit it describes.

mod page;

use crate::{App, Context, Path, PathBuf, Sidebar, agent, fs, git, history, map_graph, workspace};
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

impl Module {
    /// Whether its name or path has `query`, which is in lower case. Nothing finds all of them.
    pub(crate) fn is_found(&self, query: &str) -> bool {
        self.name.to_lowercase().contains(query) || self.path.to_lowercase().contains(query)
    }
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

/// What a click on the page asks for.
pub(crate) enum MapClick {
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
        self.show_map();
    }

    /// Brings the tab of the map to the front.
    pub(crate) fn show_map(&mut self) {
        self.views.map_open = true;
        self.show_tool(crate::tools::Tool::Map);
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
        // An open tab stays where it is: the person may be at work in another one.
        if !self.views.map_open {
            self.show_map();
        }
    }

    fn map_click(&mut self, click: Option<MapClick>, ctx: &Context) {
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
