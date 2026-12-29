//! The bars at the left and right with the buttons of the panels and of what opens in the editor.

use super::panel_icons::PanelIcon;
use super::tool_windows::BarItem;
use crate::bars::{BarButton, ButtonBar, Side};
use crate::theme::bar;
use crate::tool_windows::Slot;
use crate::{App, Context, Ui, pal, preferences, search, tools};

/// The panel of a bar at a side, with the room around its buttons.
fn side_frame(labels: bool) -> (f32, egui::Frame) {
    let [wide, narrow, _] = bar::MARGIN;
    let (width, margin) = if labels {
        (bar::WIDE, wide)
    } else {
        (bar::NARROW, narrow)
    };
    let frame = egui::Frame::new().fill(pal().rail).inner_margin(margin);
    (width, frame)
}

impl App {
    /// The bar at the left: the panels above and below, the search, Elasticsearch and settings.
    pub(crate) fn rail(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        let labels = !self.preferences.navigation_icons_only || self.icon_atlas.is_none();
        let settings = BarButton::new(BarItem::Settings, PanelIcon::Gear, t!("rail.settings"))
            .lit(self.tool == Some(tools::Tool::Settings));
        let buttons = ButtonBar::new(t!("bars.left"), Side::Left)
            .labels(labels)
            .group(self.slot_buttons(Slot::LeftTop))
            .group(self.slot_buttons(Slot::LeftBottom))
            .group(self.rail_actions())
            .end([settings]);
        let (width, frame) = side_frame(labels);
        let used = egui::Panel::left("rail")
            .exact_size(width)
            .resizable(false)
            .frame(frame)
            .show(root, |ui| buttons.show(ui, self.icon_atlas.as_ref()))
            .inner;
        self.bar_used(used, Side::Left, ctx);
    }

    /// The bar at the right, always without labels.
    pub(crate) fn right_rail(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        let buttons = ButtonBar::new(t!("bars.right"), Side::Right)
            .labels(false)
            .group(self.slot_buttons(Slot::RightTop))
            .group(self.slot_buttons(Slot::RightBottom));
        let (width, frame) = side_frame(false);
        let used = egui::Panel::right("rail-right")
            .exact_size(width)
            .resizable(false)
            .frame(frame)
            .show(root, |ui| buttons.show(ui, self.icon_atlas.as_ref()))
            .inner;
        self.bar_used(used, Side::Right, ctx);
    }

    /// The buttons of the left bar that open something else than a panel.
    fn rail_actions(&self) -> Vec<BarButton<BarItem>> {
        let search = BarButton::new(BarItem::Search, PanelIcon::Strip(1), t!("rail.search"));
        let elastic = BarButton::new(BarItem::Elastic, PanelIcon::Strip(3), "Elastic")
            .lit(self.tool == Some(tools::Tool::Elasticsearch));
        let mut buttons = vec![search.lit(self.search.open)];
        buttons.extend(self.preferences.elasticsearch_enabled.then_some(elastic));
        buttons
    }

    /// Does what the button of a bar that has no panel is for.
    pub(super) fn open_from_bar(&mut self, item: BarItem, ctx: &Context) {
        match item {
            BarItem::Elastic => self.open_elastic_workspace(ctx),
            BarItem::Search => {
                if self.search.open {
                    self.search.open = false;
                } else {
                    self.search.kind = search::Kind::Code;
                    self.open_project_search(ctx, None);
                }
            }
            BarItem::Settings => self.open_preferences(preferences::Page::Editor),
            BarItem::Panel(_) => {}
        }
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
            });
            let visible = |label: &str| {
                output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label)
            })
            };
            assert_eq!(visible("Git"), !icons_only || missing);
        }
    }
}
