//! The project map: the agent's description of the modules and how they depend on each
//! other, as a list and a diagram, kept in `.kern/map.json` with the commit it describes.

use crate::{
    agent, fs, git, history, pal, workspace, App, Context, Frame, Path, PathBuf, RichText, Sidebar,
    Stroke, Ui,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct ProjectMap {
    pub summary: String,
    pub modules: Vec<Module>,
    /// The commit the map describes and when it was made; Kern fills these in.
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
}

fn map_path(root: &Path) -> PathBuf {
    root.join(".kern/map.json")
}

const MAP_PROMPT: &str = "Przejrzyj ten projekt i opisz jego architekturę dla osoby, która widzi go pierwszy raz. \
Odpowiedz wyłącznie obiektem JSON w tej postaci: \
{\"summary\": \"2–4 zdania: co robi projekt i jak jest zbudowany\", \
\"modules\": [{\"name\": \"nazwa modułu\", \"path\": \"ścieżka względna do pliku lub katalogu\", \
\"summary\": \"1–2 zdania, za co odpowiada\", \"depends\": [\"nazwy innych modułów z tej listy, z których korzysta\"]}]}. \
Podaj 4–15 najważniejszych modułów, w kolejności od punktu wejścia. Pomiń katalog .kern (to dane edytora). Pisz po polsku.";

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

fn as_f32(count: usize) -> f32 {
    count as f32
}

/// `5 min temu` style age of the map.
fn age(generated: i64) -> String {
    if generated == 0 {
        return String::new();
    }
    let minutes = (history::now() - generated).max(0) / 60;
    match minutes {
        0 => "przed chwilą".into(),
        1..60 => format!("{minutes} min temu"),
        60..1440 => format!("{} godz. temu", minutes / 60),
        _ => format!("{} dni temu", minutes / 1440),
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
            "Mapa projektu".into(),
            MAP_PROMPT.into(),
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
                self.status = format!("Zapis mapy: {error}");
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
        egui::Window::new("Mapa projektu")
            .id(egui::Id::new("project-map"))
            .open(&mut open)
            .default_size([720.0, 600.0])
            .collapsible(false)
            .show(ctx, |ui| {
                click = self.map_toolbar(ui, busy, idle);
                if let Some(error) = &self.views.map_error {
                    ui.label(RichText::new(error).color(pal().error));
                }
                ui.separator();
                let Some(map) = &self.views.map else {
                    ui.label(
                        RichText::new(
                            "Mapy jeszcze nie ma. Agent opisze moduły projektu i zależności między nimi; wynik trafi do .kern/map.json.",
                        )
                        .color(pal().muted),
                    );
                    return;
                };
                ui.add(egui::Label::new(RichText::new(&map.summary).size(13.5)).wrap());
                ui.add_space(8.0);
                let opened = if self.views.map_diagram {
                    diagram(ui, &map.modules)
                } else {
                    module_list(ui, &map.modules)
                };
                if let Some(path) = opened {
                    click = Some(MapClick::Open(path));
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
                "Odśwież mapę"
            } else {
                "Wygeneruj mapę"
            };
            if ui
                .add_enabled(idle, egui::Button::new(label))
                .on_hover_text("Agent przegląda projekt (tylko odczyt)")
                .clicked()
            {
                click = Some(MapClick::Generate);
            }
            if busy {
                ui.spinner();
                ui.label(RichText::new("Agent przegląda projekt…").color(pal().muted));
            } else if let Some(map) = &self.views.map {
                let mut note = age(map.generated);
                if let Some(behind) = self.views.map_behind.filter(|behind| *behind > 0) {
                    note = format!("{note} · od tego czasu {behind} commitów");
                }
                let color = if self.views.map_behind.unwrap_or(0) > 20 {
                    pal().amber
                } else {
                    pal().muted
                };
                ui.label(RichText::new(note).size(12.0).color(color));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.selectable_value(&mut self.views.map_diagram, true, "Diagram");
                ui.selectable_value(&mut self.views.map_diagram, false, "Lista");
            });
        });
        ui.horizontal(|ui| {
            let input = ui.add(
                egui::TextEdit::singleline(&mut self.views.map_question)
                    .hint_text("Zapytaj o projekt, np. gdzie jest logowanie?")
                    .desired_width((ui.available_width() - 210.0).max(120.0)),
            );
            let question = self.views.map_question.trim().to_owned();
            let ready = idle && !question.is_empty();
            let enter = input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if ui
                .add_enabled(ready, egui::Button::new("Znajdź w kodzie"))
                .on_hover_text("Miejsca w kodzie, które pasują do pytania, z linkami")
                .clicked()
                || (enter && ready)
            {
                click = Some(MapClick::Find(question.clone()));
            }
            if ui
                .add_enabled(ready, egui::Button::new("Zapytaj agenta"))
                .on_hover_text("Odpowiedź w panelu Agenta")
                .clicked()
            {
                click = Some(MapClick::Ask(question));
            }
        });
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
            self.status = format!("{path} to katalog. Znajdziesz go w drzewie projektu.");
            self.sidebar = Sidebar::Project;
            self.sidebar_open = true;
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
                        if link.on_hover_text("Otwórz").clicked() {
                            target = Some(module.path.clone());
                        }
                    });
                    ui.add(egui::Label::new(&module.summary).wrap());
                    if !module.depends.is_empty() {
                        ui.label(
                            RichText::new(format!("korzysta z: {}", module.depends.join(", ")))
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

const NODE: egui::Vec2 = egui::vec2(168.0, 46.0);
const GAP: egui::Vec2 = egui::vec2(22.0, 54.0);

/// Modules in rows by level, each above what it uses, with arrows to its dependencies;
/// the path of the module clicked.
fn diagram(ui: &mut Ui, modules: &[Module]) -> Option<String> {
    let levels = levels(modules);
    let rows = levels.iter().max().map_or(0, |top| top + 1);
    let mut places = vec![egui::Pos2::ZERO; modules.len()];
    let mut widest = 0;
    for row in 0..rows {
        let members: Vec<usize> = (0..modules.len()).filter(|at| levels[*at] == row).collect();
        widest = widest.max(members.len());
        for (column, at) in members.into_iter().enumerate() {
            places[at] = egui::pos2(
                as_f32(column) * (NODE.x + GAP.x),
                as_f32(rows - 1 - row) * (NODE.y + GAP.y),
            );
        }
    }
    let size = egui::vec2(
        as_f32(widest) * (NODE.x + GAP.x),
        as_f32(rows) * (NODE.y + GAP.y),
    );
    let mut target = None;
    egui::ScrollArea::both().show(ui, |ui| {
        let (canvas, _) = ui.allocate_exact_size(size + egui::vec2(8.0, 8.0), egui::Sense::hover());
        let origin = canvas.min.to_vec2() + egui::vec2(4.0, 4.0);
        let rect = |at: usize| egui::Rect::from_min_size(places[at] + origin, NODE);
        let index = |name: &str| modules.iter().position(|module| module.name == name);
        for (at, module) in modules.iter().enumerate() {
            for depend in module.depends.iter().filter_map(|name| index(name)) {
                if depend != at {
                    arrow(ui, rect(at), rect(depend));
                }
            }
        }
        for (at, module) in modules.iter().enumerate() {
            if node(ui, rect(at), module) {
                target = Some(module.path.clone());
            }
        }
    });
    target
}

/// A curve from the bottom of the user to the top of the module it uses, with a head.
fn arrow(ui: &Ui, from: egui::Rect, to: egui::Rect) {
    let color = pal().soft_line;
    let start = from.center_bottom();
    let end = to.center_top();
    let bend = ((end.y - start.y).abs() / 2.0).max(30.0);
    let curve = egui::epaint::CubicBezierShape::from_points_stroke(
        [
            start,
            start + egui::vec2(0.0, bend),
            end - egui::vec2(0.0, bend),
            end,
        ],
        false,
        egui::Color32::TRANSPARENT,
        Stroke::new(1.5_f32, color),
    );
    ui.painter().add(curve);
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            end,
            end + egui::vec2(-5.0, -8.0),
            end + egui::vec2(5.0, -8.0),
        ],
        color,
        Stroke::NONE,
    ));
}

/// One module: its name and path; true when clicked.
fn node(ui: &mut Ui, rect: egui::Rect, module: &Module) -> bool {
    let response = ui
        .interact(
            rect,
            ui.id().with(("map-node", &module.name)),
            egui::Sense::click(),
        )
        .on_hover_text(format!("{}\n\n{}", module.path, module.summary))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let fill = if response.hovered() {
        pal().hover
    } else {
        pal().card
    };
    ui.painter().rect(
        rect,
        8.0,
        fill,
        Stroke::new(1.0_f32, pal().accent),
        egui::StrokeKind::Inside,
    );
    let text = |y: f32, text: &str, size: f32, color| {
        crate::chrome::paint_clipped(
            ui,
            egui::Rect::from_min_size(
                rect.min + egui::vec2(0.0, y),
                egui::vec2(rect.width() - 8.0, 18.0),
            ),
            10.0,
            text,
            egui::FontId::proportional(size),
            color,
        );
    };
    text(5.0, &module.name, 13.0, pal().ink);
    text(24.0, &module.path, 11.0, pal().muted);
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(name: &str, depends: &[&str]) -> Module {
        Module {
            name: name.into(),
            path: format!("src/{name}"),
            summary: String::new(),
            depends: depends.iter().map(|name| (*name).to_owned()).collect(),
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
    fn maps_saved_before_the_commit_field_still_load() {
        let map: ProjectMap =
            serde_json::from_str(r#"{"summary": "Sklep", "modules": []}"#).unwrap();
        assert_eq!((map.commit.as_str(), map.generated), ("", 0));
    }
}
