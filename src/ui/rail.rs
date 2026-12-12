use std::borrow::Cow;

use crate::chrome::paint_icon;
use crate::{
    App, Color32, Context, Dock, FontId, Sidebar, Stream, Stroke, Ui, bar, pal, preferences,
    search, tools,
};

impl App {
    pub(crate) fn rail(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        let mut clicked = None;
        let icons_only = self.preferences.navigation_icons_only && self.icon_atlas.is_some();
        let changes = self.git.count() > 0;
        // Without labels the bar and its buttons shrink to two thirds, and the icons grow.
        let frame = if icons_only {
            egui::Frame::new().fill(pal().rail).inner_margin(6.0)
        } else {
            bar(pal().rail)
        };
        egui::Panel::left("rail")
            .exact_size(if icons_only { 52.0 } else { 77.0 })
            .resizable(false)
            .frame(frame)
            .show(root, |ui| {
                let atlas = self.icon_atlas.as_ref();
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    ui.add_space(4.0);
                    if rail_button(
                        ui,
                        atlas,
                        None,
                        &t!("rail.settings"),
                        false,
                        false,
                        icons_only,
                    ) {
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
                                rail_separator(ui, icons_only);
                            }
                            for (action, icon, label, selected) in buttons {
                                let dot = *action == RailAction::Side(Sidebar::Git) && changes;
                                if rail_button(
                                    ui,
                                    atlas,
                                    Some(*icon),
                                    label,
                                    *selected,
                                    dot,
                                    icons_only,
                                ) {
                                    clicked = Some(*action);
                                }
                            }
                        }
                    });
                });
            });
        self.apply_rail_action(clicked, ctx);
    }

    fn apply_rail_action(&mut self, clicked: Option<RailAction>, ctx: &Context) {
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

fn rail_separator(ui: &mut Ui, icons_only: bool) {
    let half = if icons_only { 11.0 } else { 16.0 };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(40.0, 9.0), egui::Sense::hover());
    ui.painter().hline(
        rect.center().x - half..=rect.center().x + half,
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
    icons_only: bool,
) -> bool {
    let size = if icons_only {
        egui::vec2(40.0, 34.0)
    } else {
        egui::vec2(60.0, 44.0)
    };
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let center = if icons_only {
        rect.center()
    } else {
        egui::pos2(rect.center().x, rect.top() + 13.0)
    };
    let scale = if icons_only { 1.3 } else { 1.0 };
    if selected || response.hovered() {
        // The whole button, icon and label, so a hover on the label shows on it too. The tints
        // of the accent and of the text color stay visible on every theme.
        let (tint, alpha) = if selected {
            (pal().accent, 44)
        } else {
            (pal().ink, 18)
        };
        ui.painter().rect_filled(
            rect,
            6.0,
            Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), alpha),
        );
    }
    let ink = if selected { pal().accent } else { pal().muted };
    match icon {
        Some(index) => paint_icon(ui, atlas, index, center, 16.0 * scale, ink),
        None => paint_gear(ui, center, scale, ink),
    }
    if dot {
        ui.painter()
            .circle_filled(center + egui::vec2(11.0, -7.0) * scale, 2.5, pal().amber);
    }
    if icons_only {
        return response.on_hover_text(label).clicked();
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

fn paint_gear(ui: &Ui, center: egui::Pos2, scale: f32, ink: Color32) {
    let stroke = Stroke::new(1.4_f32, ink);
    ui.painter().circle_stroke(center, 2.4 * scale, stroke);
    ui.painter().circle_stroke(center, 5.2 * scale, stroke);
    for step in 0..8 {
        let direction = egui::Vec2::angled(step as f32 * std::f32::consts::FRAC_PI_4);
        ui.painter().line_segment(
            [
                center + direction * 5.2 * scale,
                center + direction * 7.6 * scale,
            ],
            stroke,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;

    #[test]
    fn navigation_labels_return_when_disabled_or_icons_are_missing() {
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        for (icons_only, missing) in [(true, false), (false, false), (true, true)] {
            app.preferences.navigation_icons_only = icons_only;
            if missing {
                app.icon_atlas = None;
            }
            let output = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
                app.rail(ui);
                egui::CentralPanel::default().show(ui, |ui| {
                    let _ = crate::chrome::tab(
                        ui,
                        app.icon_atlas.as_ref(),
                        Some(2),
                        "Changes",
                        true,
                        Some(3),
                        icons_only,
                    );
                    let _ = crate::chrome::tab(ui, None, None, "Chat", false, None, icons_only);
                });
            });
            let visible = |label: &str| {
                output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label)
            })
            };
            assert_eq!(visible("Git"), !icons_only || missing);
            assert_eq!(visible("Changes"), !icons_only || missing);
            assert!(visible("Chat"));
            assert!(visible("3"));
        }
    }
}
