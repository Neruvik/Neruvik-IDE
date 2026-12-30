//! The project map as an interactive graph: modules as nodes pulled together by what
//! they use and pushed apart by everything else, colored by subsystem.
//!
//! Scroll zooms, dragging the background pans, dragging a node moves it, hovering
//! lights up its neighbours, a click shows its details, and the legend hides groups.

use crate::button::{ActionButton, IconButton};
use crate::empty_state::EmptyState;
use crate::link::Link;
use crate::map::{Module, levels};
use crate::pal;
use crate::text_field::TextField;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use egui::{Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};
use std::collections::{BTreeMap, HashMap, HashSet};

/// The categorical hues, in fixed order: a group keeps its color whatever is hidden.
const GROUP_COLORS: [Color32; 8] = [
    Color32::from_rgb(0x33, 0x8c, 0xed),
    Color32::from_rgb(0xe7, 0x66, 0x24),
    Color32::from_rgb(0x00, 0xa8, 0x88),
    Color32::from_rgb(0xd2, 0x8e, 0x05),
    Color32::from_rgb(0xe2, 0x4d, 0x8b),
    Color32::from_rgb(0x0a, 0xac, 0x23),
    Color32::from_rgb(0x98, 0x87, 0xef),
    Color32::from_rgb(0xeb, 0x62, 0x63),
];
/// Groups past the eighth share one gray instead of a made-up hue.
const OTHER: Color32 = Color32::from_rgb(0x8a, 0x8a, 0x8a);

const SPRING: f32 = 150.0;
const DETAILS: f32 = 270.0;

/// What the graph asks the map window to do.
pub enum Action {
    Open(String),
    Ask(String),
}

/// Subsystems: the agent's `group` names when it gave them, otherwise communities found
/// by label propagation, each named after its most connected module.
pub fn groups(modules: &[Module], edges: &[(usize, usize)]) -> (Vec<usize>, Vec<String>) {
    if modules.iter().any(|module| !module.group.trim().is_empty()) {
        let mut names: Vec<String> = Vec::new();
        let of = modules
            .iter()
            .map(|module| {
                let name = match module.group.trim() {
                    "" => t!("map_graph.group_other"),
                    name => name.into(),
                };
                names
                    .iter()
                    .position(|known| *known == name)
                    .unwrap_or_else(|| {
                        names.push(name.to_string());
                        names.len() - 1
                    })
            })
            .collect();
        return (of, names);
    }
    let degree = |at: usize| edges.iter().filter(|(a, b)| *a == at || *b == at).count();
    let mut labels: Vec<usize> = (0..modules.len()).collect();
    for _ in 0..20 {
        let mut changed = false;
        for at in 0..modules.len() {
            let mut scores = BTreeMap::<usize, f32>::new();
            for (a, b) in edges {
                let other = match (*a == at, *b == at) {
                    (true, false) => *b,
                    (false, true) => *a,
                    _ => continue,
                };
                // A hub such as main touches everything: its vote counts for less, so
                // it does not pull the whole project into one group.
                *scores.entry(labels[other]).or_default() += 1.0 / degree(other) as f32;
            }
            // The best scoring label, the smallest on a tie: the same graph always
            // splits the same way.
            let best = scores.iter().max_by(|(a_label, a), (b_label, b)| {
                a.total_cmp(b).then_with(|| b_label.cmp(a_label))
            });
            if let Some((label, score)) = best {
                let current = scores.get(&labels[at]).copied().unwrap_or(0.0);
                if *label != labels[at] && current < *score {
                    labels[at] = *label;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let mut order: Vec<usize> = Vec::new();
    let of: Vec<usize> = labels
        .iter()
        .map(|label| {
            order
                .iter()
                .position(|known| known == label)
                .unwrap_or_else(|| {
                    order.push(*label);
                    order.len() - 1
                })
        })
        .collect();
    let names = (0..order.len())
        .map(|group| {
            (0..modules.len())
                .filter(|at| of[*at] == group)
                .max_by_key(|at| (degree(*at), std::cmp::Reverse(*at)))
                .map_or_else(String::new, |hub| {
                    t!("map_graph.group_around", name = modules[hub].name).into_owned()
                })
        })
        .collect();
    (of, names)
}

/// Each dependency between modules on the map as (user, used), by position; names
/// that are not on the map and a module using itself are left out.
pub fn edges(modules: &[Module]) -> Vec<(usize, usize)> {
    let index = |name: &str| modules.iter().position(|module| module.name == name);
    modules
        .iter()
        .enumerate()
        .flat_map(|(at, module)| {
            module
                .depends
                .iter()
                .filter_map(move |name| index(name))
                .filter(move |used| *used != at)
                .map(move |used| (at, used))
        })
        .collect()
}

fn group_color(group: usize) -> Color32 {
    GROUP_COLORS.get(group).copied().unwrap_or(OTHER)
}

/// The graph's layout and what the person is doing with it; kept between frames.
#[derive(Default)]
pub struct Graph {
    /// The modules and dependencies the layout was made for.
    shape: Vec<(String, Vec<String>)>,
    pos: Vec<Vec2>,
    vel: Vec<Vec2>,
    edges: Vec<(usize, usize)>,
    group: Vec<usize>,
    group_names: Vec<String>,
    hidden: HashSet<usize>,
    pan: Vec2,
    zoom: f32,
    /// How much the layout still moves; it cools down to rest.
    heat: f32,
    dragging: Option<usize>,
    selected: Option<usize>,
    search: String,
    fit: bool,
}

/// Beyond this distance two nodes no longer push each other (the push is under 0.1).
const REPEL_CUTOFF: f32 = 400.0;

/// The grid cell a coordinate falls in; the cast saturates for far-out values.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a grid index, saturating is fine"
)]
fn grid_index(coordinate: f32) -> i32 {
    (coordinate / REPEL_CUTOFF).floor() as i32
}

/// How many steps the layout may take before the first frame: fewer for big maps.
fn settle_steps(nodes: usize) -> usize {
    const MAX_STEPS: usize = 120;
    const FULL_SIZE: usize = 300;
    if nodes <= FULL_SIZE {
        MAX_STEPS
    } else {
        (MAX_STEPS * FULL_SIZE / nodes).max(10)
    }
}

impl Graph {
    /// Start a fresh layout when the modules or their dependencies changed.
    fn prepare(&mut self, modules: &[Module]) {
        let shape: Vec<_> = modules
            .iter()
            .map(|module| (module.name.clone(), module.depends.clone()))
            .collect();
        if shape == self.shape {
            return;
        }
        self.edges = edges(modules);
        (self.group, self.group_names) = groups(modules, &self.edges);
        // Seeded from the levels: users above what they use, spread sideways.
        let levels = levels(modules);
        let mut row_count = BTreeMap::new();
        self.pos = levels
            .iter()
            .enumerate()
            .map(|(at, level)| {
                let column = row_count.entry(*level).or_insert(0_usize);
                *column += 1;
                let wobble = ((at * 37) % 11) as f32 - 5.0;
                Vec2::new(
                    *column as f32 * 90.0 + wobble,
                    -(*level as f32) * 110.0 + wobble,
                )
            })
            .collect();
        self.vel = vec![Vec2::ZERO; modules.len()];
        self.shape = shape;
        self.hidden.clear();
        self.selected = None;
        self.dragging = None;
        self.heat = 1.0;
        // Settled before the first frame, so the view fits the final layout instead of
        // the seed, which then drifts off to a corner.
        // Capped, so a big map does not stall the first frame; what is left of the heat
        // cools down while the graph is drawn.
        for _ in 0..settle_steps(self.pos.len()) {
            if self.heat <= 0.01 {
                break;
            }
            self.step();
        }
        self.fit = true;
        self.zoom = 1.0;
    }

    /// Pushes nodes apart. Beyond `REPEL_CUTOFF` the push is negligible, so only nodes
    /// in the same or a neighbouring grid cell are compared.
    fn repel(&self, force: &mut [Vec2]) {
        let cell_of = |at: Vec2| (grid_index(at.x), grid_index(at.y));
        let mut cells = HashMap::<(i32, i32), Vec<usize>>::new();
        for (at, pos) in self.pos.iter().enumerate() {
            cells.entry(cell_of(*pos)).or_default().push(at);
        }
        for a in 0..self.pos.len() {
            let (cx, cy) = cell_of(self.pos[a]);
            for dx in -1..=1 {
                for dy in -1..=1 {
                    let Some(members) = cells.get(&(cx + dx, cy + dy)) else {
                        continue;
                    };
                    for &b in members.iter().filter(|&&b| b > a) {
                        let apart = self.pos[a] - self.pos[b];
                        let distance = apart.length().max(8.0);
                        if distance > REPEL_CUTOFF {
                            continue;
                        }
                        let push = apart / distance * (16000.0 / (distance * distance));
                        force[a] += push;
                        force[b] -= push;
                    }
                }
            }
        }
    }

    /// One step of the forces: every pair repels, dependencies pull like springs, groups
    /// keep together and everything drifts to the middle.
    fn step(&mut self) {
        let count = self.pos.len();
        let mut force = vec![Vec2::ZERO; count];
        for (at, force) in force.iter_mut().enumerate() {
            *force -= self.pos[at] * 0.003;
        }
        self.repel(&mut force);
        for (a, b) in &self.edges {
            let apart = self.pos[*b] - self.pos[*a];
            let distance = apart.length().max(1.0);
            let pull = apart / distance * (distance - SPRING) * 0.03;
            force[*a] += pull;
            force[*b] -= pull;
        }
        let mut centers = BTreeMap::<usize, (Vec2, f32)>::new();
        for (at, group) in self.group.iter().enumerate() {
            let center = centers.entry(*group).or_default();
            center.0 += self.pos[at];
            center.1 += 1.0;
        }
        for at in 0..count {
            if Some(at) == self.dragging {
                self.vel[at] = Vec2::ZERO;
                continue;
            }
            let (sum, members) = centers[&self.group[at]];
            force[at] += (sum / members - self.pos[at]) * 0.008;
            self.vel[at] = (self.vel[at] + force[at]) * 0.82;
            if self.vel[at].length() > 25.0 {
                self.vel[at] = self.vel[at].normalized() * 25.0;
            }
            self.pos[at] += self.vel[at] * self.heat;
        }
        self.heat = (self.heat * 0.985).max(if self.dragging.is_some() { 0.3 } else { 0.0 });
    }

    /// The search box, the fit button and the graph with the details of the selected
    /// module beside it.
    pub fn show(&mut self, ui: &mut Ui, modules: &[Module]) -> Option<Action> {
        self.prepare(modules);
        if modules.is_empty() {
            EmptyState::new(MenuIcon::Structure, t!("map_graph.empty"))
                .inline()
                .show(ui);
            return None;
        }
        ui.horizontal(|ui| {
            ui.add(
                TextField::search(&mut self.search)
                    .hint(t!("map_graph.search.hint"))
                    .width(220.0),
            );
            if ui
                .add(ActionButton::secondary(t!("map_graph.fit")))
                .clicked()
            {
                self.fit = true;
            }
            if ui
                .add(ActionButton::secondary(t!("map_graph.relayout")))
                .clicked()
            {
                self.shape.clear();
            }
            // Truncated: a long label in a row would widen the window.
            ui.add(
                egui::Label::new(
                    RichText::new(t!("map_graph.help"))
                        .size(text::SMALL)
                        .color(pal().muted),
                )
                .truncate(),
            );
        });
        let mut action = None;
        let size = ui.available_size();
        ui.horizontal_top(|ui| {
            let details = self.selected.is_some() && size.x > DETAILS * 2.0;
            let width = if details {
                size.x - DETAILS - 8.0
            } else {
                size.x
            };
            action = self.canvas(ui, modules, Vec2::new(width, size.y));
            if details {
                ui.vertical(|ui| {
                    ui.set_width(DETAILS);
                    action = self.details(ui, modules).or(action.take());
                });
            }
        });
        if self.heat > 0.01 || self.dragging.is_some() {
            ui.ctx().request_repaint();
        }
        action
    }

    /// Positions on screen, from the layout's own coordinates.
    fn to_screen(&self, area: Rect, at: Vec2) -> Pos2 {
        area.center() + self.pan + at * self.zoom
    }

    fn radius(&self, at: usize) -> f32 {
        let degree = self
            .edges
            .iter()
            .filter(|(a, b)| *a == at || *b == at)
            .count();
        (7.0 + 2.0 * degree as f32).min(18.0) * self.zoom.sqrt()
    }

    /// Zoom and pan so the visible modules fill the area.
    fn fit_to(&mut self, area: Rect) {
        let shown: Vec<Vec2> = (0..self.pos.len())
            .filter(|at| !self.hidden.contains(&self.group[*at]))
            .map(|at| self.pos[at])
            .collect();
        let Some(first) = shown.first() else {
            return;
        };
        let bounds = shown.iter().fold(
            Rect::from_min_max(first.to_pos2(), first.to_pos2()),
            |rect, at| rect.union(Rect::from_min_max(at.to_pos2(), at.to_pos2())),
        );
        let room = area.shrink(60.0).size();
        self.zoom = (room.x / bounds.width().max(1.0))
            .min(room.y / bounds.height().max(1.0))
            .clamp(0.3, 1.6);
        self.pan = -bounds.center().to_vec2() * self.zoom;
    }

    /// Scroll to zoom around the pointer, drag the background to pan or a node to move.
    fn navigate(&mut self, ui: &Ui, area: Rect, response: &egui::Response, hovered: Option<usize>) {
        if let (true, Some(pointer)) = (response.hovered(), response.hover_pos()) {
            let (scroll, pinch) =
                ui.input(|input| (input.smooth_scroll_delta.y, input.zoom_delta()));
            let factor = (scroll * 0.0015).exp() * pinch;
            if (factor - 1.0).abs() > f32::EPSILON {
                let world = (pointer - area.center() - self.pan) / self.zoom;
                self.zoom = (self.zoom * factor).clamp(0.25, 4.0);
                self.pan = pointer - area.center() - world * self.zoom;
            }
        }
        if response.drag_started() {
            self.dragging = hovered;
        }
        if response.dragged() {
            match (self.dragging, response.interact_pointer_pos()) {
                (Some(at), Some(pointer)) => {
                    self.pos[at] = (pointer - area.center() - self.pan) / self.zoom;
                    self.heat = self.heat.max(0.3);
                }
                _ => self.pan += response.drag_delta(),
            }
        }
        if response.drag_stopped() {
            self.dragging = None;
        }
    }

    /// The node under the pointer, if any.
    fn node_at(&self, area: Rect, pointer: Option<Pos2>) -> Option<usize> {
        let pointer = pointer.filter(|pointer| area.contains(*pointer))?;
        (0..self.pos.len())
            .filter(|at| !self.hidden.contains(&self.group[*at]))
            .filter(|at| {
                self.to_screen(area, self.pos[*at]).distance(pointer) <= self.radius(*at) + 4.0
            })
            .min_by(|a, b| {
                let distance = |at: &usize| self.to_screen(area, self.pos[*at]).distance(pointer);
                distance(a).total_cmp(&distance(b))
            })
    }

    fn canvas(&mut self, ui: &mut Ui, modules: &[Module], size: Vec2) -> Option<Action> {
        let (area, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        for _ in 0..3 {
            if self.heat > 0.01 || self.dragging.is_some() {
                self.step();
            }
        }
        if std::mem::take(&mut self.fit) {
            self.fit_to(area);
        }
        let hovered = self
            .dragging
            .or_else(|| self.node_at(area, response.hover_pos()));
        self.navigate(ui, area, &response, hovered);
        let mut action = None;
        if response.clicked() {
            self.selected = hovered;
        }
        if let (true, Some(at)) = (response.double_clicked(), hovered) {
            action = Some(Action::Open(modules[at].path.clone()));
        }
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 8.0, pal().base);
        self.paint(&painter, area, modules, hovered.or(self.selected));
        if let Some(at) = hovered {
            response
                .on_hover_text_at_pointer(format!("{}\n{}", modules[at].path, modules[at].summary));
        }
        self.legend(ui, area);
        action
    }

    /// Edges first, then nodes and their names; what is not near the focus or the
    /// search fades.
    fn paint(&self, painter: &egui::Painter, area: Rect, modules: &[Module], focus: Option<usize>) {
        let query = self.search.trim().to_lowercase();
        let near = |at: usize| {
            focus.is_none_or(|focus| {
                at == focus
                    || self
                        .edges
                        .iter()
                        .any(|edge| *edge == (focus, at) || *edge == (at, focus))
            })
        };
        let found = |at: usize| {
            query.is_empty()
                || modules[at].name.to_lowercase().contains(&query)
                || modules[at].path.to_lowercase().contains(&query)
        };
        let shown = |at: usize| !self.hidden.contains(&self.group[at]);
        for (a, b) in self
            .edges
            .iter()
            .copied()
            .filter(|(a, b)| shown(*a) && shown(*b))
        {
            let lit = focus.is_some_and(|focus| focus == a || focus == b);
            let color = if lit {
                group_color(self.group[a])
            } else {
                pal()
                    .soft_line
                    .gamma_multiply(if focus.is_some() { 0.35 } else { 1.0 })
            };
            let start = self.to_screen(area, self.pos[a]);
            let end = self.to_screen(area, self.pos[b]);
            let along = (end - start).normalized();
            let tip = end - along * (self.radius(b) + 2.0);
            painter.line_segment(
                [start + along * self.radius(a), tip],
                Stroke::new(if lit { 2.0_f32 } else { 1.2 }, color),
            );
            let side = along.rot90() * 4.0;
            painter.add(egui::Shape::convex_polygon(
                vec![tip, tip - along * 8.0 + side, tip - along * 8.0 - side],
                color,
                Stroke::NONE,
            ));
        }
        for at in (0..modules.len()).filter(|at| shown(*at)) {
            let faded = !near(at) || !found(at);
            let center = self.to_screen(area, self.pos[at]);
            let radius = self.radius(at);
            let fill = group_color(self.group[at]).gamma_multiply(if faded { 0.25 } else { 1.0 });
            if self.selected == Some(at) {
                painter.circle_stroke(center, radius + 4.0, Stroke::new(2.0_f32, pal().accent));
            }
            painter.circle(center, radius, fill, Stroke::new(2.0_f32, pal().base));
            let labelled = !faded
                && (self.zoom >= 0.6 || focus.is_some_and(|_| near(at)) || !query.is_empty());
            if labelled {
                painter.text(
                    center + Vec2::new(0.0, radius + 3.0),
                    egui::Align2::CENTER_TOP,
                    &modules[at].name,
                    FontId::proportional(text::SMALL),
                    pal().ink,
                );
            }
        }
    }

    /// The groups and their colors in the corner; a click hides or shows a group.
    fn legend(&mut self, ui: &mut Ui, area: Rect) {
        let mut at = area.left_top() + Vec2::new(10.0, 10.0);
        for (group, name) in self.group_names.clone().iter().enumerate() {
            let hidden = self.hidden.contains(&group);
            let text = ui.painter().layout_no_wrap(
                name.clone(),
                FontId::proportional(text::SMALL),
                if hidden { pal().muted } else { pal().ink },
            );
            let row = Rect::from_min_size(at, Vec2::new(text.size().x + 26.0, 20.0));
            let response = ui
                .interact(
                    row,
                    ui.scope_id().with(("map-legend", group)),
                    Sense::click(),
                )
                .on_hover_text(if hidden {
                    t!("map_graph.group.show")
                } else {
                    t!("map_graph.group.hide")
                });
            let painter = ui.painter_at(area);
            painter.rect_filled(row, 4.0, pal().card.gamma_multiply(0.9));
            let swatch = Pos2::new(row.left() + 11.0, row.center().y);
            if hidden {
                painter.circle_stroke(swatch, 5.0, Stroke::new(1.5_f32, group_color(group)));
            } else {
                painter.circle_filled(swatch, 5.0, group_color(group));
            }
            painter.galley(
                Pos2::new(row.left() + 21.0, row.center().y - text.size().y / 2.0),
                text,
                pal().ink,
            );
            if response.clicked() && !self.hidden.remove(&group) {
                self.hidden.insert(group);
            }
            at.y += 24.0;
        }
    }

    /// The selected module: its group, path, summary, what it uses and what uses it.
    fn details(&mut self, ui: &mut Ui, modules: &[Module]) -> Option<Action> {
        let at = self.selected?;
        let module = &modules[at];
        let mut action = None;
        let mut select = None;
        egui::Frame::new()
            .fill(pal().card)
            .corner_radius(8.0)
            .inner_margin(12.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&module.name).strong().size(text::HEADING));
                    if ui
                        .add(IconButton::close(t!("map_graph.details.close")).row())
                        .clicked()
                    {
                        self.selected = None;
                    }
                });
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                    ui.painter()
                        .circle_filled(dot.center(), 5.0, group_color(self.group[at]));
                    ui.label(
                        RichText::new(&self.group_names[self.group[at]])
                            .size(text::SMALL)
                            .color(pal().muted),
                    );
                });
                if ui.add(Link::new(&module.path).code()).clicked() {
                    action = Some(Action::Open(module.path.clone()));
                }
                ui.add_space(6.0);
                ui.add(egui::Label::new(&module.summary).wrap());
                let uses: Vec<usize> = self
                    .edges
                    .iter()
                    .filter(|(a, _)| *a == at)
                    .map(|(_, b)| *b)
                    .collect();
                let used_by: Vec<usize> = self
                    .edges
                    .iter()
                    .filter(|(_, b)| *b == at)
                    .map(|(a, _)| *a)
                    .collect();
                for (title, list) in [
                    (t!("map_graph.uses"), uses),
                    (t!("map_graph.used_by"), used_by),
                ] {
                    if list.is_empty() {
                        continue;
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new(title).size(text::SMALL).color(pal().muted));
                    ui.horizontal_wrapped(|ui| {
                        for other in list {
                            if ui.add(ActionButton::secondary(&modules[other].name).row()).clicked() {
                                select = Some(other);
                            }
                        }
                    });
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.add(ActionButton::secondary(t!("common.open")).row()).clicked() {
                        action = Some(Action::Open(module.path.clone()));
                    }
                    if ui.add(ActionButton::secondary(t!("map.ask")).row()).clicked() {
                        action = Some(Action::Ask(format!(
                            "Describe the module {} ({}): how it works, what it uses and what uses it. Write your answer in {}.",
                            module.name,
                            module.path,
                            crate::i18n::answer_language()
                        )));
                    }
                });
            });
        if select.is_some() {
            self.selected = select;
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(name: &str, group: &str, depends: &[&str]) -> Module {
        Module {
            name: name.into(),
            path: format!("src/{name}"),
            group: group.into(),
            depends: depends.iter().map(|name| (*name).to_owned()).collect(),
            ..Module::default()
        }
    }

    #[test]
    fn the_agents_groups_are_kept_in_order() {
        let modules = [
            module("ui", "Interfejs", &[]),
            module("db", "Dane", &[]),
            module("panel", "Interfejs", &[]),
            module("x", "", &[]),
        ];
        let (of, names) = groups(&modules, &[]);
        assert_eq!(of, [0, 1, 0, 2]);
        assert_eq!(names, ["Interfejs", "Dane", "Other"]);
    }

    #[test]
    fn without_groups_connected_clusters_split_apart() {
        let modules = [
            module("a", "", &["b", "c"]),
            module("b", "", &["c"]),
            module("c", "", &[]),
            module("x", "", &["y"]),
            module("y", "", &[]),
        ];
        let edges = [(0, 1), (0, 2), (1, 2), (3, 4)];
        let (of, names) = groups(&modules, &edges);
        assert_eq!(of[0], of[1]);
        assert_eq!(of[1], of[2]);
        assert_eq!(of[3], of[4]);
        assert_ne!(of[0], of[3]);
        assert_eq!(names.len(), 2);
    }

    #[test]
    fn a_hub_using_everything_does_not_merge_the_clusters() {
        let modules = [
            module("main", "", &["a", "b", "c", "x", "y", "z"]),
            module("a", "", &["b", "c"]),
            module("b", "", &["c"]),
            module("c", "", &[]),
            module("x", "", &["y", "z"]),
            module("y", "", &["z"]),
            module("z", "", &[]),
        ];
        let mut edges = vec![(1, 2), (1, 3), (2, 3), (4, 5), (4, 6), (5, 6)];
        edges.extend((1..7).map(|used| (0, used)));
        let (of, _) = groups(&modules, &edges);
        assert_eq!((of[1], of[2]), (of[3], of[3]));
        assert_eq!((of[4], of[5]), (of[6], of[6]));
        assert_ne!(of[1], of[4]);
    }

    #[test]
    fn the_layout_settles_without_overlaps() {
        let modules = [
            module("main", "", &["ui", "store"]),
            module("ui", "", &["store"]),
            module("store", "", &[]),
            module("tools", "", &[]),
        ];
        let mut graph = Graph::default();
        graph.prepare(&modules);
        for _ in 0..600 {
            graph.step();
        }
        assert!(graph.heat < 0.01);
        for a in 0..modules.len() {
            assert!(graph.pos[a].x.is_finite() && graph.pos[a].y.is_finite());
            for b in (a + 1)..modules.len() {
                assert!(
                    (graph.pos[a] - graph.pos[b]).length() > 30.0,
                    "{a} and {b} overlap"
                );
            }
        }
    }

    #[test]
    fn a_large_graph_settles_quickly() {
        let modules: Vec<_> = (0..2000)
            .map(|at| {
                let uses = if at > 0 {
                    vec![format!("m{}", at / 3)]
                } else {
                    vec![]
                };
                Module {
                    name: format!("m{at}"),
                    depends: uses,
                    ..Module::default()
                }
            })
            .collect();
        let started = std::time::Instant::now();
        let mut graph = Graph::default();
        graph.prepare(&modules);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert!(
            graph
                .pos
                .iter()
                .all(|pos| pos.x.is_finite() && pos.y.is_finite())
        );
    }
}
