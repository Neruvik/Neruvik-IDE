//! The project map in a tab of the editor: one toolbar, the modules as a graph or a list, and
//! beside them the module that is chosen, or the project when none is.

use super::{MapClick, Module, age};
use crate::button::{ActionButton, IconButton};
use crate::chrome::{bottom_border, text_cell};
use crate::empty_state::EmptyState;
use crate::i18n::plural;
use crate::link::Link;
use crate::list_row::ListRow;
use crate::map_graph::{Graph, group_color};
use crate::menu::{self, Item};
use crate::message::Message;
use crate::section::SectionHeader;
use crate::segmented::Segmented;
use crate::text_field::TextField;
use crate::theme::{control, row, text};
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Context, Ui, agent, pal};
use egui::{Align, FontId, Layout, Margin, Rect, RichText, Stroke, UiBuilder, pos2, vec2};

/// How high the toolbar is, with the space around its controls.
const BAR: f32 = 40.0;
/// At the ends of the toolbar.
const EDGE: f32 = 12.0;
/// How wide the details are beside the modules.
const DETAILS: f32 = 260.0;
/// In less width the details are below the modules, and only for a chosen one.
const BESIDE: f32 = 620.0;
/// In less width the buttons of the toolbar are icons.
const NARROW: f32 = 700.0;
/// Around the details.
const PADDING: i8 = 16;

impl App {
    /// The tab with the map.
    pub(crate) fn map_page(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let busy = self.agent_running(&agent::Purpose::Map);
        let mut click = None;
        if busy || self.views.map.is_some() {
            click = self.map_bar(ui, busy);
        }
        if let Some(error) = &self.views.map_error {
            egui::Frame::new()
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| Message::error(error).show(ui));
        }
        // Taken for the frame instead of copied.
        if let Some(map) = self.views.map.take() {
            if map.modules.is_empty() {
                EmptyState::new(MenuIcon::Structure, t!("map_graph.empty")).show(ui);
            } else {
                click = self.map_body(ui, &map).or(click);
            }
            self.views.map = Some(map);
        } else if !busy {
            let make = ActionButton::primary(t!("map.generate")).enabled(self.agent_job.is_none());
            let empty = EmptyState::new(MenuIcon::Structure, t!("map.none"));
            if empty.about(t!("map.empty")).action(make).show(ui) {
                click = Some(MapClick::Generate);
            }
        }
        self.map_click(click, ctx);
    }

    /// The field, the graph or the list, and what can be done with the whole map.
    fn map_bar(&mut self, ui: &mut Ui, busy: bool) -> Option<MapClick> {
        let size = vec2(ui.available_width(), BAR);
        let (bar, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        bottom_border(ui, bar, pal().line);
        let inner = bar.shrink2(vec2(EDGE, 0.0));
        let narrow = bar.width() < NARROW;
        let mut click = None;
        let place = UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(place, |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if self.views.map.is_some() {
                let width = (bar.width() * 0.34).clamp(120.0, 300.0);
                let field = TextField::search(&mut self.views.map_question)
                    .hint(t!("map.question.hint"))
                    .toolbar()
                    .width(width);
                let field = ui.add(field);
                if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    click = self.map_enter();
                }
                let options = [(false, t!("map.view.graph")), (true, t!("map.view.list"))];
                Segmented::new(t!("map.view"), options).show(ui, &mut self.views.map_list);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if self.views.map.is_some() {
                    click = self.map_actions(ui, narrow).or(click.take());
                }
                if busy {
                    ui.spinner();
                    if !narrow || self.views.map.is_none() {
                        let text = RichText::new(t!("map.busy")).size(text::SMALL);
                        ui.label(text.color(pal().muted));
                    }
                } else if self.views.map_question.trim().is_empty() {
                    // Without the room for it, it is in the tooltip of the refresh.
                    let (note, color) = self.map_age();
                    let font = FontId::proportional(text::SMALL);
                    let note = ui.painter().layout_no_wrap(note, font, color);
                    if note.size().x <= ui.available_width() {
                        ui.label(note);
                    }
                } else {
                    click = self.map_questions(ui, narrow).or(click.take());
                }
            });
        });
        click
    }

    /// Enter in the field goes to the module that is found, and asks the agent when none is.
    fn map_enter(&mut self) -> Option<MapClick> {
        let question = self.views.map_question.trim().to_owned();
        let map = self.views.map.as_ref()?;
        if question.is_empty() {
            return None;
        }
        let exact = |module: &Module| module.name.eq_ignore_ascii_case(&question);
        let found = map.modules.iter().position(exact).or_else(|| {
            let found = |module: &Module| module.is_found(&question.to_lowercase());
            map.modules.iter().position(found)
        });
        if found.is_some() {
            self.views.map_graph.selected = found;
            // All of its neighbours are of interest now, not only what the text finds.
            self.views.map_question.clear();
            return None;
        }
        self.agent_job.is_none().then_some(MapClick::Ask(question))
    }

    /// From the right: the menu, the whole graph, and the refresh.
    fn map_actions(&mut self, ui: &mut Ui, narrow: bool) -> Option<MapClick> {
        if !self.views.map_list {
            let dots = ui.add(IconButton::new(MenuIcon::Dots, t!("map.options")));
            menu::below(&dots).show(|ui| {
                let again = Item::new(t!("map_graph.relayout")).icon(MenuIcon::Again);
                if again.chosen(ui) {
                    self.views.map_graph.relayout();
                }
                menu::separator(ui);
                menu::caption(ui, &t!("map_graph.help"));
            });
            let fit = IconButton::new(MenuIcon::Locate, t!("map_graph.fit"));
            if ui.add(fit).clicked() {
                self.views.map_graph.fit = true;
            }
        }
        let idle = self.agent_job.is_none();
        let hint = format!("{}\n{}", self.map_age().0, t!("map.generate.tooltip"));
        let refresh = if narrow {
            let refresh = IconButton::new(MenuIcon::Refresh, t!("map.refresh")).enabled(idle);
            ui.add(refresh.hint(hint.trim()))
        } else {
            let refresh = ActionButton::quiet(t!("map.refresh")).icon(MenuIcon::Refresh);
            ui.add(refresh.toolbar().enabled(idle))
                .on_hover_text(hint.trim())
        };
        refresh.clicked().then_some(MapClick::Generate)
    }

    /// When the map was made, and how many commits came since, with its color.
    fn map_age(&self) -> (String, egui::Color32) {
        let made = self.views.map.as_ref().map_or(0, |map| map.generated);
        let behind = self.views.map_behind.unwrap_or(0);
        let mut note = age(made);
        if behind > 0 {
            note = format!("{note} · {}", plural("map.behind", behind));
        }
        let old = behind > 20;
        (note, if old { pal().amber } else { pal().muted })
    }

    /// What can be done with the text in the field when it is a question.
    fn map_questions(&self, ui: &mut Ui, narrow: bool) -> Option<MapClick> {
        let question = || self.views.map_question.trim().to_owned();
        let idle = self.agent_job.is_none();
        let mut click = None;
        for (label, hint, icon, asks) in [
            (t!("map.ask"), t!("map.ask.tooltip"), MenuIcon::Agent, true),
            (
                t!("map.find"),
                t!("map.find.tooltip"),
                MenuIcon::Search,
                false,
            ),
        ] {
            let pressed = if narrow {
                ui.add(IconButton::new(icon, label).enabled(idle).hint(hint))
            } else {
                let button = ActionButton::quiet(label).icon(icon).toolbar();
                ui.add(button.enabled(idle)).on_hover_text(hint)
            };
            if pressed.clicked() {
                click = Some(if asks {
                    MapClick::Ask(question())
                } else {
                    MapClick::Find(question())
                });
            }
        }
        click
    }

    /// The modules, and the details beside or below them.
    fn map_body(&mut self, ui: &mut Ui, map: &super::ProjectMap) -> Option<MapClick> {
        let area = ui.available_rect_before_wrap();
        self.views.map_graph.prepare(&map.modules);
        let chosen = self.views.map_graph.selected.is_some();
        let (modules, details) = if area.width() >= BESIDE {
            let (modules, details) = area.split_left_right_at_x(area.right() - DETAILS);
            (modules, Some(details))
        } else if chosen {
            let height = (area.height() * 0.45).min(240.0);
            let (modules, details) = area.split_top_bottom_at_y(area.bottom() - height);
            (modules, Some(details))
        } else {
            (area, None)
        };
        let query = self.views.map_question.trim().to_lowercase();
        let graph = &mut self.views.map_graph;
        let mut click = None;
        ui.scope_builder(UiBuilder::new().max_rect(modules), |ui| {
            click = if self.views.map_list {
                module_list(ui, graph, &map.modules, &query)
            } else {
                graph.show(ui, &map.modules, &query)
            };
        });
        if let Some(rect) = details {
            ui.painter().rect_filled(rect, 0.0, pal().panel);
            let line = Stroke::new(1.0_f32, pal().line);
            if rect.left() > area.left() {
                ui.painter().vline(rect.left(), rect.y_range(), line);
            } else {
                ui.painter().hline(rect.x_range(), rect.top(), line);
            }
            let idle = self.agent_job.is_none();
            let place = UiBuilder::new()
                .id_salt("map-details")
                .max_rect(rect.shrink(1.0));
            ui.scope_builder(place, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(Margin::same(PADDING))
                            .show(ui, |ui| {
                                click = details_of(ui, graph, map, idle).or(click.take());
                            });
                    });
            });
        }
        ui.allocate_rect(area, egui::Sense::hover());
        click
    }
}

/// The modules in their groups. A click chooses one, and a double click opens it.
fn module_list(
    ui: &mut Ui,
    graph: &mut Graph,
    modules: &[Module],
    query: &str,
) -> Option<MapClick> {
    let mut click = None;
    egui::ScrollArea::vertical()
        .id_salt("map-list")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(Margin::symmetric(8, 8))
                .show(ui, |ui| {
                    for (group, name) in graph.group_names.clone().iter().enumerate() {
                        let here: Vec<usize> = (0..modules.len())
                            .filter(|at| graph.group[*at] == group && modules[*at].is_found(query))
                            .collect();
                        if here.is_empty() {
                            continue;
                        }
                        let header = SectionHeader::new(name).count(here.len());
                        header.fold(ui, ("map-group", group), true, |ui| {
                            for at in here {
                                let response = module_row(ui, graph, at, &modules[at]);
                                if response.clicked() {
                                    graph.selected = Some(at);
                                }
                                if response.double_clicked() {
                                    click = Some(MapClick::Open(modules[at].path.clone()));
                                }
                            }
                        });
                        ui.add_space(8.0);
                    }
                });
        });
    click
}

/// A module: the color of its group, its name and path, and below them what it is for.
fn module_row(ui: &mut Ui, graph: &Graph, at: usize, module: &Module) -> egui::Response {
    let look = ListRow::new()
        .height(row::TALL)
        .selected(graph.selected == Some(at));
    let (rect, response) = look.show(ui, &format!("{}, {}", module.name, module.path));
    let (left, right) = (rect.left() + 30.0, rect.right() - 10.0);
    let line = |middle: f32| Rect::from_x_y_ranges(rect.x_range(), middle - 9.0..=middle + 9.0);
    let (first, second) = (line(rect.top() + 14.0), line(rect.top() + 31.0));
    let dot = pos2(rect.left() + 16.0, first.center().y);
    ui.painter()
        .circle_filled(dot, 4.0, group_color(graph.group[at]));
    let body = FontId::proportional(text::BODY);
    let name = ui
        .painter()
        .layout_no_wrap(module.name.clone(), body.clone(), look.ink());
    let after = (left + name.size().x + 16.0).min(right);
    text_cell(
        ui,
        first,
        (left, right - left),
        (&module.name, body, look.ink()),
    );
    let mono = FontId::monospace(text::SMALL);
    let path = crate::chrome::cut_text(ui, &module.path, right - after, mono, pal().muted);
    let place = pos2(
        right - path.size().x,
        first.center().y - path.size().y / 2.0,
    );
    if right - after > 24.0 {
        ui.painter().galley(place, path, pal().muted);
    }
    let small = FontId::proportional(text::SMALL);
    let about = (module.summary.as_str(), small, pal().muted);
    if text_cell(ui, second, (left, right - left), about) {
        response.on_hover_text(&module.summary)
    } else {
        response
    }
}

/// The chosen module: its path, what it is for, what it uses and what uses it. Then the project.
fn details_of(
    ui: &mut Ui,
    graph: &mut Graph,
    map: &super::ProjectMap,
    idle: bool,
) -> Option<MapClick> {
    let mut click = None;
    if let Some(at) = graph.selected.filter(|at| *at < map.modules.len()) {
        click = module_details(ui, graph, at, &map.modules, idle);
        ui.add_space(18.0);
        let size = vec2(ui.available_width(), 1.0);
        let (line, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        ui.painter().hline(
            line.x_range(),
            line.center().y,
            Stroke::new(1.0_f32, pal().line),
        );
        ui.add_space(14.0);
    }
    heading(ui, &t!("map.about"), None);
    ui.add_space(6.0);
    let summary = RichText::new(map.summary.trim()).size(text::SMALL);
    ui.add(egui::Label::new(summary.color(pal().muted)).wrap());
    ui.add_space(10.0);
    let counts = format!(
        "{} · {}",
        plural("map.modules", map.modules.len()),
        plural("map.groups", graph.group_names.len())
    );
    ui.label(RichText::new(counts).size(text::SMALL).color(pal().muted));
    click
}

/// A small title, with the number of what is below it.
fn heading(ui: &mut Ui, title: &str, count: Option<usize>) {
    let format = text::weighted(text::SMALL, text::SEMIBOLD, pal().muted);
    let mut job = egui::text::LayoutJob::single_section(title.to_owned(), format);
    if let Some(count) = count {
        let format = text::weighted(text::SMALL, text::NORMAL, pal().muted);
        job.append(&format!(" {count}"), 4.0, format);
    }
    ui.label(job);
}

fn module_details(
    ui: &mut Ui,
    graph: &mut Graph,
    at: usize,
    modules: &[Module],
    idle: bool,
) -> Option<MapClick> {
    let module = &modules[at];
    let mut click = None;
    let (line, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), control::TOOLBAR),
        egui::Sense::hover(),
    );
    let middle = line.center().y;
    ui.painter().circle_filled(
        pos2(line.left() + 6.0, middle),
        6.0,
        group_color(graph.group[at]),
    );
    let format = text::weighted(text::HEADING, text::SEMIBOLD, pal().ink);
    let name = egui::text::LayoutJob::single_section(module.name.clone(), format);
    let close = Rect::from_center_size(
        pos2(line.right() - control::TOOLBAR / 2.0, middle),
        vec2(control::TOOLBAR, control::TOOLBAR),
    );
    let place = Rect::from_min_max(
        pos2(line.left() + 20.0, line.top()),
        pos2(close.left() - 4.0, line.bottom()),
    );
    let builder = UiBuilder::new()
        .max_rect(place)
        .layout(Layout::left_to_right(Align::Center));
    ui.scope_builder(builder, |ui| ui.add(egui::Label::new(name).truncate()));
    let id = ui.scope_id().with("map-close");
    let button = IconButton::close(t!("map_graph.details.close"));
    if button.show_at(ui, id, close).clicked() {
        graph.selected = None;
    }
    if ui.add(Link::new(&module.path).code()).clicked() {
        click = Some(MapClick::Open(module.path.clone()));
    }
    ui.add_space(8.0);
    ui.add(egui::Label::new(RichText::new(&module.summary).size(text::BODY)).wrap());
    for (title, list) in [
        (t!("map_graph.uses"), graph.used_by_module(at)),
        (t!("map_graph.used_by"), graph.users_of(at)),
    ] {
        if list.is_empty() {
            continue;
        }
        ui.add_space(14.0);
        heading(ui, &title, Some(list.len()));
        ui.add_space(4.0);
        for other in list {
            let look = ListRow::new();
            let (rect, response) = look.show(ui, &modules[other].name);
            let dot = pos2(rect.left() + 8.0, rect.center().y);
            ui.painter()
                .circle_filled(dot, 4.0, group_color(graph.group[other]));
            let font = FontId::proportional(text::BODY);
            let place = (rect.left() + 22.0, rect.width() - 30.0);
            text_cell(ui, rect, place, (&modules[other].name, font, look.ink()));
            if response.clicked() {
                graph.selected = Some(other);
            }
        }
    }
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let open = ActionButton::primary(t!("common.open")).toolbar();
        if ui.add(open).clicked() {
            click = Some(MapClick::Open(module.path.clone()));
        }
        let ask = ActionButton::secondary(t!("map.ask"))
            .toolbar()
            .icon(MenuIcon::Agent)
            .enabled(idle);
        if ui.add(ask).on_hover_text(t!("map.ask.tooltip")).clicked() {
            click = Some(MapClick::Ask(format!(
                "Describe the module {} ({}): how it works, what it uses and what uses it. Write your answer in {}.",
                module.name,
                module.path,
                crate::i18n::answer_language()
            )));
        }
    });
    click
}
