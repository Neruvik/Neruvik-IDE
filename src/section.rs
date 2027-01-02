//! The header of a part of a panel that can be folded away, with the count of what is in it.

use egui::collapsing_header::CollapsingState;
use egui::{
    Align, Id, Layout, Rect, Response, Role, Sense, Shape, Stroke, Ui, UiBuilder, WidgetInfo, pos2,
    vec2,
};

use crate::badge::Badge;
use crate::button::{ActionButton, IconButton, focus_ring_in};
use crate::pal;
use crate::theme::{radius, row, section, text};

/// What a person pressed in a header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pressed {
    /// The section opens or closes.
    pub(crate) fold: bool,
    pub(crate) action: bool,
    /// The index of the button among those of [`SectionHeader::tool`].
    pub(crate) tool: Option<usize>,
}

#[must_use = "a header is only drawn by `show` or `fold`"]
pub(crate) struct SectionHeader {
    title: String,
    count: Option<String>,
    problem: bool,
    note: String,
    action: Option<ActionButton>,
    tools: Vec<IconButton>,
}

impl SectionHeader {
    pub(crate) fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            count: None,
            problem: false,
            note: String::new(),
            action: None,
            tools: Vec::new(),
        }
    }

    /// How many items there are in the section. A screen reader says it after the title.
    pub(crate) fn count(mut self, count: usize) -> Self {
        self.count = Some(count.to_string());
        self
    }

    /// What is in the section has to be solved: the count is red.
    pub(crate) fn problem(mut self) -> Self {
        self.problem = true;
        self
    }

    /// What the section is about, quieter at the right, such as the name of a file.
    pub(crate) fn note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }

    /// What can be done with all items of the section, at the right.
    pub(crate) fn action(mut self, button: ActionButton) -> Self {
        self.action = Some(button.row());
        self
    }

    /// An icon at the right. The first one is the leftmost.
    pub(crate) fn tool(mut self, button: IconButton) -> Self {
        self.tools.push(button.row());
        self
    }

    fn spoken(&self) -> String {
        let parts = [&self.title, self.count.as_ref().unwrap_or(&self.note)];
        let parts: Vec<&str> = parts
            .into_iter()
            .map(String::as_str)
            .filter(|part| !part.is_empty())
            .collect();
        parts.join(", ")
    }

    /// Draws it for a section that is `open` or not. The caller keeps that and the content.
    pub(crate) fn show(mut self, ui: &mut Ui, open: bool) -> Pressed {
        let size = vec2(ui.available_width(), row::DENSE);
        let (rect, header) = ui.allocate_exact_size(size, Sense::click());
        let spoken = self.spoken();
        header.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &spoken));
        ui.ctx()
            .accesskit_node_builder(header.id, |node| node.set_expanded(open));
        // The button at the right is drawn before the width that is left for the title is known.
        let behind = ui.painter().add(Shape::Noop);
        let button = self.action.take().map(|button| {
            let width = button.width(ui).ceil();
            let middle = pos2(rect.right() - 1.0 - width / 2.0, rect.center().y);
            let place = Rect::from_center_size(middle, vec2(width, row::DENSE - 2.0));
            button.show_at(ui, header.id.with("action"), place)
        });
        let mut free = button
            .as_ref()
            .map_or(rect.right() - 2.0, |button| button.rect.left());
        let mut tool = None;
        for (index, icon) in std::mem::take(&mut self.tools)
            .into_iter()
            .enumerate()
            .rev()
        {
            let size = row::DENSE - 4.0;
            let place =
                Rect::from_center_size(pos2(free - size / 2.0, rect.center().y), vec2(size, size));
            if icon
                .show_at(ui, header.id.with(("tool", index)), place)
                .clicked()
            {
                tool = Some(index);
            }
            free = place.left();
        }
        if ui.is_rect_visible(rect) {
            let end = if free < rect.right() - 2.0 {
                free - section::GAP
            } else {
                rect.right() - section::END
            };
            let shape = self.shape(ui, &header, open, end);
            ui.painter().set(behind, shape);
            focus_ring_in(ui, &header, rect.shrink(1.0), radius::SMALL);
        }
        let action = button.is_some_and(|button| button.clicked());
        Pressed {
            fold: header.clicked() && !action && tool.is_none(),
            action,
            tool,
        }
    }

    fn shape(&self, ui: &Ui, header: &Response, open: bool, end: f32) -> Shape {
        let rect = header.rect;
        let (fill, ink) = if header.hovered() {
            (pal().hover, pal().ink)
        } else {
            (pal().chrome, pal().muted)
        };
        let mut shapes = vec![Shape::rect_filled(rect, 0.0, fill)];
        let y = rect.center().y;
        shapes.push(chevron(pos2(rect.left() + section::CHEVRON, y), open, ink));
        let count = self
            .count
            .as_ref()
            .map(|count| Badge::count(count, self.problem).lay_out(ui.painter()));
        let left = rect.left() + section::TITLE;
        let taken = count
            .as_ref()
            .map_or(0.0, |count| count.width() + section::GAP);
        let title = cut(
            ui,
            &self.title,
            text::SEMIBOLD,
            ink,
            (end - left - taken).max(0.0),
        );
        let mut x = left + title.size().x;
        shapes.push(Shape::galley(
            pos2(left, y - title.size().y / 2.0),
            title,
            ink,
        ));
        if let Some(count) = count {
            x += section::GAP;
            shapes.extend(count.shapes(x, y));
            x += count.width();
        }
        let room = end - x - section::GAP;
        if !self.note.is_empty() && room > section::LEAST_NOTE {
            let note = cut(ui, &self.note, text::NORMAL, pal().muted, room);
            let at = pos2(end, y) - vec2(note.size().x, note.size().y / 2.0);
            shapes.push(Shape::galley(at, note, pal().muted));
        }
        Shape::Vec(shapes)
    }

    /// Draws the section with its content, and remembers whether it is open. It has `id` of its
    /// own in `ui`, and is `open` until the person folds it.
    pub(crate) fn fold<R>(
        self,
        ui: &mut Ui,
        id: impl egui::AsIdSalt,
        open: bool,
        contents: impl FnOnce(&mut Ui) -> R,
    ) -> Option<R> {
        let id: Id = ui.make_persistent_id(id);
        let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, open);
        if self.show(ui, state.is_open()).fold {
            state.toggle(ui);
        }
        let shown = state.show_body_unindented(ui, |ui| {
            let builder = UiBuilder::new().layout(Layout::top_down(Align::Min));
            ui.scope_builder(builder, |ui| {
                ui.add_space(section::BELOW);
                let shown = contents(ui);
                ui.add_space(section::BELOW);
                shown
            })
            .inner
        });
        state.store(ui.ctx());
        shown.map(|shown| shown.inner)
    }
}

fn cut(
    ui: &Ui,
    content: &str,
    weight: f32,
    ink: egui::Color32,
    room: f32,
) -> std::sync::Arc<egui::Galley> {
    let format = text::weighted(text::SMALL, weight, ink);
    let mut job = egui::text::LayoutJob::single_section(content.to_owned(), format);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    ui.painter().layout_job(job)
}

/// The arrow of what can be folded: down when it is open, else to the right.
pub(crate) fn chevron(center: egui::Pos2, open: bool, ink: egui::Color32) -> Shape {
    let points = if open {
        [vec2(-3.5, -1.8), vec2(0.0, 1.8), vec2(3.5, -1.8)]
    } else {
        [vec2(-1.8, -3.5), vec2(1.8, 0.0), vec2(-1.8, 3.5)]
    };
    let points = points.map(|point| center + point).to_vec();
    Shape::line(points, Stroke::new(1.4_f32, ink))
}

#[cfg(test)]
mod tests;
