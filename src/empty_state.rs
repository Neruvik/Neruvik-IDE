//! What a place shows when it has nothing: what is missing, why, and the one thing to do about it.

use crate::button::ActionButton;
use crate::message::Tone;
use crate::pal;
use crate::theme::{empty, text};
use crate::ui::menu_icons::{self, MenuIcon};
use egui::accesskit::{Live, Role as Kind};
use egui::{
    Color32, FontId, Id, Pos2, Rect, Role, Sense, TextWrapMode, Ui, UiBuilder, Vec2, WidgetInfo,
    WidgetText, pos2, vec2,
};

/// What the place waits for.
#[derive(Clone, Copy, Eq, PartialEq)]
enum State {
    Empty(MenuIcon),
    Failed,
    Loading,
}

#[must_use = "it is only drawn by `show`"]
pub(crate) struct EmptyState {
    state: State,
    title: String,
    about: String,
    action: Option<ActionButton>,
    other: Option<ActionButton>,
    note: String,
    /// Takes only the height it needs.
    inline: bool,
    wide: bool,
}

impl EmptyState {
    fn with(state: State, title: impl Into<String>) -> Self {
        Self {
            state,
            title: title.into(),
            about: String::new(),
            action: None,
            other: None,
            note: String::new(),
            inline: false,
            wide: false,
        }
    }

    /// Nothing is there yet, or nothing matches. The icon says what would be there.
    pub(crate) fn new(icon: MenuIcon, title: impl Into<String>) -> Self {
        Self::with(State::Empty(icon), title)
    }

    /// It could not be read.
    pub(crate) fn failed(title: impl Into<String>) -> Self {
        Self::with(State::Failed, title)
    }

    /// It is being read. It only shows after half a second, so that a quick answer does not flash.
    pub(crate) fn loading(title: impl Into<String>) -> Self {
        Self::with(State::Loading, title)
    }

    /// Why, or how something gets there.
    pub(crate) fn about(mut self, about: impl Into<String>) -> Self {
        self.about = about.into();
        self
    }

    /// The one thing to do about it.
    pub(crate) fn action(mut self, button: ActionButton) -> Self {
        self.action = Some(button.toolbar());
        self
    }

    /// Another way to the same, beside the first one. See [`Self::show_both`].
    pub(crate) fn other(mut self, button: ActionButton) -> Self {
        self.other = Some(button.toolbar());
        self
    }

    /// A word below the buttons, such as the keys of the first one.
    pub(crate) fn note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }

    /// In a low and wide panel, where a line more costs much.
    pub(crate) fn wide(mut self) -> Self {
        self.wide = true;
        self
    }

    /// Under other things, or in something as high as its content: with some room above and
    /// below, not in the middle of the height that is left.
    pub(crate) fn inline(mut self) -> Self {
        self.inline = true;
        self
    }

    /// Draws it in the middle of the room that is left. True when its action was pressed.
    pub(crate) fn show(self, ui: &mut Ui) -> bool {
        self.show_both(ui) == Some(false)
    }

    /// The same with two actions. True when the other one was pressed.
    pub(crate) fn show_both(self, ui: &mut Ui) -> Option<bool> {
        let id = ui.scope_id().with(("empty-state", &self.title));
        if self.state == State::Loading && !waited(ui, id) {
            return None;
        }
        let place = ui.available_rect_before_wrap();
        let most = if self.wide { empty::WIDE } else { empty::WIDTH };
        let width = (place.width() - 2.0 * empty::SIDE).clamp(1.0, most);
        let galley = |content: &str, format: egui::TextFormat| {
            let mut job = egui::text::LayoutJob::single_section(content.to_owned(), format);
            job.halign = egui::Align::Center;
            let font = FontId::proportional(text::BODY);
            WidgetText::from(job).into_galley(ui, Some(TextWrapMode::Wrap), width, font)
        };
        let strong = text::weighted(text::BODY, text::SEMIBOLD, pal().ink);
        let title = galley(&self.title, strong);
        let quiet = egui::TextFormat::simple(FontId::proportional(text::SMALL), pal().muted);
        let about = (!self.about.is_empty()).then(|| galley(&self.about, quiet.clone()));
        let note = (!self.note.is_empty()).then(|| galley(&self.note, quiet));
        let buttons = [(self.action, false), (self.other, true)];
        let buttons = buttons.into_iter().filter_map(|(button, other)| {
            let button = button?;
            let width = button.width(ui).ceil().min(width);
            Some((button, other, width))
        });
        let buttons: Vec<_> = buttons.collect();
        let tall = crate::theme::control::TOOLBAR;
        let across = buttons
            .iter()
            .map(|(_, _, width)| width + empty::GAP)
            .sum::<f32>()
            - empty::GAP;
        // Two that do not fit beside each other are below each other.
        let beside = across <= place.width() - 2.0 * empty::SIDE;

        let mut height = title.size().y;
        height += about
            .as_ref()
            .map_or(0.0, |about| empty::GAP + about.size().y);
        // What the buttons take below the texts.
        let rows = buttons.len().min(if beside { 1 } else { 2 });
        let below = if rows == 0 {
            0.0
        } else {
            empty::ABOVE_BUTTON + rows as f32 * (tall + empty::GAP) - empty::GAP
        };
        height += below;
        height += note
            .as_ref()
            .map_or(0.0, |note| empty::ABOVE_BUTTON + note.size().y);
        // In a low panel the words are worth more than the icon.
        let with_icon = height + empty::CIRCLE + empty::BELOW_ICON;
        let inline = self.inline || !place.height().is_finite();
        let pictured = inline || with_icon <= place.height();
        if pictured {
            height = with_icon;
        }
        let room = if inline {
            height + 2.0 * empty::AROUND
        } else {
            place.height().max(height)
        };
        let (rect, _) = ui.allocate_exact_size(vec2(place.width(), room), Sense::hover());
        let mut top = rect.top() + ((room - height) / 2.0).floor();
        let center = rect.center().x;

        let builder = UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .accessibility_role(Kind::Status);
        let ui = &mut ui.new_child(builder);
        if pictured {
            let middle = pos2(center, top + empty::CIRCLE / 2.0);
            self.state.paint(ui, middle);
            top += empty::CIRCLE + empty::BELOW_ICON;
        }
        let mut line = |ui: &Ui, name: &str, galley: std::sync::Arc<egui::Galley>, gap: f32| {
            // The lines are centered around the left of the text.
            let at = pos2(center, top + gap);
            let place = galley.rect.translate(at.to_vec2());
            let label = ui.interact(place, id.with(name), Sense::hover());
            label.widget_info(|| WidgetInfo::labeled(Role::Label, true, galley.text()));
            ui.ctx()
                .accesskit_node_builder(label.id, |node| node.set_live(Live::Polite));
            ui.painter().galley(at, galley, Color32::PLACEHOLDER);
            top = place.bottom();
            top
        };
        let mut end = line(ui, "title", title, 0.0);
        if let Some(about) = about {
            end = line(ui, "about", about, empty::GAP);
        }
        let first = end + empty::ABOVE_BUTTON;
        if let Some(note) = note {
            line(ui, "note", note, below + empty::ABOVE_BUTTON);
        }
        let mut pressed = None;
        let mut corner = pos2(center - across / 2.0, first);
        for (button, other, width) in buttons {
            if !beside {
                corner.x = center - width / 2.0;
            }
            let place = Rect::from_min_size(corner, vec2(width, tall));
            let name = if other { "other" } else { "action" };
            if button.show_at(ui, id.with(name), place).clicked() {
                pressed = Some(other);
            }
            if beside {
                corner.x += width + empty::GAP;
            } else {
                corner.y += tall + empty::GAP;
            }
        }
        pressed
    }
}

/// What a panel shows without a project. True when one was asked for.
pub(crate) fn open_project(ui: &mut Ui) -> bool {
    EmptyState::new(MenuIcon::Folder, t!("empty.no_project"))
        .about(t!("empty.no_project.about"))
        .action(ActionButton::secondary(t!("sidebar.project.open")))
        .show(ui)
}

impl State {
    fn paint(self, ui: &Ui, middle: Pos2) {
        ui.painter().circle_filled(
            middle,
            empty::CIRCLE / 2.0,
            pal().muted.gamma_multiply(empty::TINT),
        );
        let square = Rect::from_center_size(middle, Vec2::splat(empty::ICON));
        match self {
            Self::Empty(icon) => menu_icons::paint(ui, square, icon, pal().muted),
            Self::Failed => {
                menu_icons::paint(ui, square, Tone::Error.look().1, pal().error);
            }
            Self::Loading => egui::Spinner::new()
                .color(pal().accent)
                .paint_at(ui, square),
        }
    }
}

/// Whether this was asked for since at least half a second. A gap starts it anew.
fn waited(ui: &Ui, id: Id) -> bool {
    let (now, pass) = (ui.input(|input| input.time), ui.ctx().cumulative_pass_nr());
    let kept = ui.data(|data| data.get_temp::<(f64, u64)>(id));
    let since = kept.filter(|(_, last)| last + 1 >= pass);
    let since = since.map_or(now, |(since, _)| since);
    ui.data_mut(|data| data.insert_temp(id, (since, pass)));
    let left = empty::DELAY - (now - since);
    if left > 0.0 {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(left));
    }
    left <= 0.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    fn harness(size: Vec2, state: impl Fn() -> EmptyState + 'static) -> Harness<'static, bool> {
        let page = move |ui: &mut Ui, pressed: &mut bool| {
            crate::theme::apply(ui.ctx(), "material");
            *pressed |= state().show(ui);
        };
        let mut harness = Harness::builder()
            .with_size(size)
            .with_step_dt(0.05)
            .build_ui_state(page, false);
        harness.run_steps(3);
        harness
    }

    #[test]
    fn it_is_in_the_middle_and_its_action_can_be_pressed() {
        let empty = || {
            EmptyState::new(MenuIcon::Search, "Nothing matches")
                .about("Check the spelling, or search in the whole project instead of a folder.")
                .action(ActionButton::secondary("Clear search"))
        };
        for size in [vec2(400.0, 400.0), vec2(180.0, 150.0)] {
            let mut page = harness(size, empty);
            let title = page.get_by_label("Nothing matches").rect();
            let button = page.get_by_label("Clear search").rect();
            assert!((title.center().x - size.x / 2.0).abs() < 1.0, "{size}");
            assert!(title.bottom() < button.top() && button.bottom() <= size.y);
            page.get_by_label("Clear search").click();
            page.run_steps(2);
            assert!(*page.state());
        }
    }

    #[test]
    fn loading_shows_after_half_a_second() {
        let mut page = harness(vec2(300.0, 300.0), || EmptyState::loading("Reading…"));
        assert!(page.query_by_label("Reading…").is_none());
        page.run_steps(12);
        assert!(page.query_by_label("Reading…").is_some());
    }
}
