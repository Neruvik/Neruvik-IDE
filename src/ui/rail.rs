use std::borrow::Cow;

use crate::chrome::paint_icon;
use crate::{
    pal, panel, preferences, search, tools, App, Color32, Context, Dock, FontId, Sidebar, Stream,
    Stroke, Ui,
};

impl App {
    pub(crate) fn rail(&mut self, ctx: &Context) {
        let mut clicked = None;
        let changes = self.git.count() > 0;
        egui::SidePanel::left("rail")
            .exact_width(77.0)
            .resizable(false)
            .frame(panel(pal().rail))
            .show(ctx, |ui| {
                let atlas = self.icon_atlas.as_ref();
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    ui.add_space(4.0);
                    if rail_button(ui, atlas, None, &t!("rail.settings"), false, false) {
                        clicked = Some(RailAction::Settings);
                    }
                    ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                        let sidebar = |page| self.sidebar_open && self.sidebar == page;
                        let groups: [&[RailButton<'_>]; 3] = [
                            &[
                                (
                                    RailAction::Side(Sidebar::Project),
                                    0,
                                    t!("rail.project"),
                                    sidebar(Sidebar::Project),
                                ),
                                (RailAction::Search, 1, t!("rail.search"), self.search.open),
                                (
                                    RailAction::Side(Sidebar::Git),
                                    2,
                                    Cow::Borrowed("Git"),
                                    sidebar(Sidebar::Git),
                                ),
                                (
                                    RailAction::Side(Sidebar::Reviews),
                                    6,
                                    Cow::Borrowed("PR"),
                                    sidebar(Sidebar::Reviews),
                                ),
                                (
                                    RailAction::Side(Sidebar::Specs),
                                    7,
                                    t!("rail.tasks"),
                                    sidebar(Sidebar::Specs),
                                ),
                            ],
                            &[
                                (
                                    RailAction::Elastic,
                                    3,
                                    Cow::Borrowed("Elastic"),
                                    self.tool == Some(tools::Tool::Elasticsearch),
                                ),
                                (
                                    RailAction::Side(Sidebar::Databases),
                                    8,
                                    t!("rail.databases"),
                                    sidebar(Sidebar::Databases),
                                ),
                                (
                                    RailAction::Side(Sidebar::Http),
                                    5,
                                    Cow::Borrowed("HTTP"),
                                    sidebar(Sidebar::Http),
                                ),
                            ],
                            &[(
                                RailAction::Terminal,
                                4,
                                t!("rail.terminal"),
                                self.dock == Some(Dock::Process(Stream::Terminal)),
                            )],
                        ];
                        for (group, buttons) in groups.into_iter().enumerate() {
                            if group > 0 {
                                rail_separator(ui);
                            }
                            for (action, icon, label, selected) in buttons {
                                let dot = *action == RailAction::Side(Sidebar::Git) && changes;
                                if rail_button(ui, atlas, Some(*icon), label, *selected, dot) {
                                    clicked = Some(*action);
                                }
                            }
                        }
                    });
                });
            });
        match clicked {
            Some(RailAction::Side(page)) => {
                self.sidebar_open = !self.sidebar_open || self.sidebar != page;
                self.sidebar = page;
                self.git.wanted |= page == Sidebar::Git;
            }
            Some(RailAction::Elastic) => self.open_elastic_workspace(ctx),
            Some(RailAction::Search) => {
                if self.search.open {
                    self.search.open = false;
                } else {
                    self.search.kind = search::Kind::Code;
                    self.open_project_search(ctx, None);
                }
            }
            Some(RailAction::Terminal) => {
                let terminal = Dock::Process(Stream::Terminal);
                self.dock = (self.dock != Some(terminal)).then_some(terminal);
                self.shell.focus = self.dock.is_some();
            }
            Some(RailAction::Settings) => self.open_preferences(preferences::Page::Editor),
            None => {}
        }
    }
}

/// An action, its icon, label and whether it is selected.
type RailButton<'a> = (RailAction, usize, Cow<'a, str>, bool);

#[derive(Clone, Copy, PartialEq)]
enum RailAction {
    Side(Sidebar),
    Elastic,
    Search,
    Terminal,
    Settings,
}

fn rail_separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(60.0, 9.0), egui::Sense::hover());
    ui.painter().hline(
        rect.center().x - 16.0..=rect.center().x + 16.0,
        rect.center().y,
        Stroke::new(1.0_f32, pal().line),
    );
}

fn rail_button(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    icon: Option<usize>,
    label: &str,
    selected: bool,
    dot: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(60.0, 44.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let center = egui::pos2(rect.center().x, rect.top() + 13.0);
    if selected || response.hovered() {
        let color = if selected { pal().active } else { pal().side };
        ui.painter().rect_filled(
            egui::Rect::from_center_size(center, egui::vec2(43.0, 26.0)),
            13.0,
            color,
        );
    }
    let ink = if selected { pal().accent } else { pal().muted };
    match icon {
        Some(index) => paint_icon(ui, atlas, index, center, 16.0, ink),
        None => paint_gear(ui, center, ink),
    }
    if dot {
        ui.painter()
            .circle_filled(center + egui::vec2(11.0, -7.0), 2.5, pal().amber);
    }
    ui.painter().text(
        egui::pos2(center.x, rect.top() + 35.0),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.0),
        ink,
    );
    response.clicked()
}

fn paint_gear(ui: &Ui, center: egui::Pos2, ink: Color32) {
    let stroke = Stroke::new(1.4_f32, ink);
    ui.painter().circle_stroke(center, 2.4, stroke);
    ui.painter().circle_stroke(center, 5.2, stroke);
    for step in 0..8 {
        let direction = egui::Vec2::angled(step as f32 * std::f32::consts::FRAC_PI_4);
        ui.painter()
            .line_segment([center + direction * 5.2, center + direction * 7.6], stroke);
    }
}
