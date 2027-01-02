//! What shows over a control when the pointer rests on it: its name, and its shortcut as keys.

use crate::pal;
use crate::theme::{control, text};
use crate::ui::menu_list;
use egui::{KeyboardShortcut, Response, RichText, Sense, Ui, vec2};

/// Shows `text` over a control, also while it cannot be used, with the keys that do the same.
pub(crate) fn tooltip(
    response: Response,
    text: &str,
    shortcut: Option<KeyboardShortcut>,
) -> Response {
    let Some(shortcut) = shortcut else {
        return response.on_hover_text(text).on_disabled_hover_text(text);
    };
    let show = |ui: &mut Ui| contents(ui, text, shortcut);
    response.on_hover_ui(show).on_disabled_hover_ui(show)
}

fn contents(ui: &mut Ui, name: &str, shortcut: KeyboardShortcut) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = control::GAP;
        ui.label(RichText::new(name).size(text::BODY).color(pal().ink));
        let keys = menu_list::keys(ui, shortcut);
        let size = vec2(menu_list::key_width(ui, &keys), 18.0);
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &keys));
        menu_list::paint_key(ui, &keys, rect.right(), rect.center().y);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Key, Modifiers};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    #[test]
    fn it_has_the_name_and_the_keys() {
        let page = |ui: &mut Ui| {
            crate::theme::apply(ui.ctx(), "material");
            ui.ctx().set_os(egui::os::OperatingSystem::Nix);
            ui.style_mut().interaction.tooltip_delay = 0.0;
            let run = KeyboardShortcut::new(Modifiers::SHIFT, Key::F10);
            let button = crate::button::IconButton::run("Run");
            ui.add(button.shortcut(run));
        };
        let mut harness = Harness::new_ui(page);
        harness.run_steps(2);
        harness.get_by_label("Run").hover();
        harness.run_steps(5);
        assert!(harness.query_by_label("Shift F10").is_some());
    }
}
