//! The bars at the left and right with the icons of the panels and of what opens in the editor.

use super::panel_icons::PanelIcon;
use super::tool_windows::GEAR;
use crate::tool_windows::Slot;
use crate::{App, Color32, Context, FontId, Stroke, Ui, bar, pal, preferences, search, tools};

impl App {
    /// The bar at the left: the panels above and below, the search, Elasticsearch and settings.
    pub(crate) fn rail(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        let mut clicked = None;
        let icons_only = self.preferences.navigation_icons_only && self.icon_atlas.is_some();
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
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    ui.add_space(4.0);
                    let settings = Look {
                        icon: GEAR,
                        label: &t!("rail.settings"),
                        selected: self.tool == Some(tools::Tool::Settings),
                        dot: false,
                        icons_only,
                    };
                    if rail_button(ui, self.icon_atlas.as_ref(), &settings).clicked() {
                        clicked = Some(RailAction::Settings);
                    }
                    ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                        side_scroll("rail-icons").show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                self.slot_icons(ui, Slot::LeftTop, icons_only);
                                if !self.panels.icons(Slot::LeftBottom).is_empty() {
                                    rail_separator(ui, icons_only);
                                    self.slot_icons(ui, Slot::LeftBottom, icons_only);
                                }
                                rail_separator(ui, icons_only);
                                clicked = self.rail_actions(ui, icons_only).or(clicked);
                            });
                        });
                    });
                });
            });
        self.apply_rail_action(clicked, ctx);
    }

    /// The bar at the right, always without labels.
    pub(crate) fn right_rail(&mut self, root: &mut Ui) {
        egui::Panel::right("rail-right")
            .exact_size(52.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(pal().rail).inner_margin(6.0))
            .show(root, |ui| {
                side_scroll("rail-right-icons").show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        self.slot_icons(ui, Slot::RightTop, true);
                        if !self.panels.icons(Slot::RightBottom).is_empty() {
                            rail_separator(ui, true);
                            self.slot_icons(ui, Slot::RightBottom, true);
                        }
                    });
                });
            });
    }

    /// The buttons of the left bar that open something else than a panel.
    fn rail_actions(&self, ui: &mut Ui, icons_only: bool) -> Option<RailAction> {
        let atlas = self.icon_atlas.as_ref();
        let mut clicked = None;
        let search = Look {
            icon: PanelIcon::Strip(1),
            label: &t!("rail.search"),
            selected: self.search.open,
            dot: false,
            icons_only,
        };
        if rail_button(ui, atlas, &search).clicked() {
            clicked = Some(RailAction::Search);
        }
        let elastic = Look {
            icon: PanelIcon::Strip(3),
            label: "Elastic",
            selected: self.tool == Some(tools::Tool::Elasticsearch),
            dot: false,
            icons_only,
        };
        if self.preferences.elasticsearch_enabled && rail_button(ui, atlas, &elastic).clicked() {
            clicked = Some(RailAction::Elastic);
        }
        clicked
    }

    fn apply_rail_action(&mut self, clicked: Option<RailAction>, ctx: &Context) {
        match clicked {
            Some(RailAction::Elastic) => self.open_elastic_workspace(ctx),
            Some(RailAction::Search) => {
                if self.search.open {
                    self.search.open = false;
                } else {
                    self.search.kind = search::Kind::Code;
                    self.open_project_search(ctx, None);
                }
            }
            Some(RailAction::Settings) => self.open_preferences(preferences::Page::Editor),
            None => {}
        }
    }
}

/// The icons of a bar scroll when there is no room for all of them.
fn side_scroll(id: &str) -> egui::ScrollArea {
    egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        // Dragging moves the icons.
        .scroll_source(egui::scroll_area::ScrollSource::MOUSE_WHEEL)
}

#[derive(Clone, Copy, PartialEq)]
enum RailAction {
    Elastic,
    Search,
    Settings,
}

/// What a button of a bar shows.
pub(super) struct Look<'a> {
    pub(super) icon: PanelIcon,
    pub(super) label: &'a str,
    pub(super) selected: bool,
    /// Something new is there.
    pub(super) dot: bool,
    pub(super) icons_only: bool,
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

pub(super) fn rail_button(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    look: &Look<'_>,
) -> egui::Response {
    let &Look {
        icon,
        label,
        selected,
        dot,
        icons_only,
    } = look;
    let size = if icons_only {
        egui::vec2(40.0, 34.0)
    } else {
        egui::vec2(60.0, 44.0)
    };
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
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
    icon.paint(ui, atlas, center, 16.0 * scale, ink);
    if dot {
        ui.painter()
            .circle_filled(center + egui::vec2(11.0, -7.0) * scale, 2.5, pal().amber);
    }
    if icons_only {
        return response.on_hover_text(label);
    }
    ui.painter().text(
        egui::pos2(center.x, rect.top() + 35.0),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.0),
        ink,
    );
    response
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
