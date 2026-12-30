//! A dialog to choose one from a list. A click or Enter chooses and closes, so there is only
//! Cancel at the bottom.

use crate::button::ActionButton;
use crate::checkbox::Checkbox;
use crate::chrome::text_cell;
use crate::dialog::{self, Form, Surface};
use crate::list_row::ListRow;
use crate::pal;
use crate::text_field::TextField;
use crate::theme::{row, text};
use egui::accesskit::Role as Kind;
use egui::{
    Align, Context, EventFilter, FontId, Id, Key, Layout, Modifiers, PointerButton, Rect, Response,
    RichText, ScrollArea, Sense, Ui, UiBuilder, vec2,
};

const WIDTH: f32 = 480.0;
/// From how many options on there is a field to search in them.
const MANY: usize = 10;

/// What the person did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Picked {
    /// The option with this index. `always` is what the box at the bottom says.
    Option {
        index: usize,
        always: bool,
    },
    Cancel,
}

struct Choice {
    label: String,
    about: String,
    mark: String,
}

/// Options below each other. The first is highlighted, so add the one used last first.
#[must_use = "a dialog is only drawn by `show`"]
pub(crate) struct Choose {
    id: &'static str,
    title: String,
    about: String,
    options: Vec<Choice>,
    always: Option<String>,
}

/// What is kept while the dialog is open.
#[derive(Clone, Default)]
struct Opened {
    pass: u64,
    query: String,
    /// The highlighted option, among those that match.
    at: usize,
    always: bool,
}

impl Choose {
    pub(crate) fn new(id: &'static str, title: impl Into<String>) -> Self {
        Self {
            id,
            title: title.into(),
            about: String::new(),
            options: Vec::new(),
            always: None,
        }
    }

    /// What it is for, below the title.
    pub(crate) fn about(mut self, about: impl Into<String>) -> Self {
        self.about = about.into();
        self
    }

    /// `about` tells the option from the others, such as an address, a date or a count. `mark`
    /// is at its right, and can be empty.
    pub(crate) fn option(
        mut self,
        label: impl Into<String>,
        about: impl Into<String>,
        mark: impl Into<String>,
    ) -> Self {
        self.options.push(Choice {
            label: label.into(),
            about: about.into(),
            mark: mark.into(),
        });
        self
    }

    /// A box at the bottom to choose the same from now on.
    pub(crate) fn always(mut self, label: impl Into<String>) -> Self {
        self.always = Some(label.into());
        self
    }

    /// Draws it. Returns what the person did in the frame they did it.
    pub(crate) fn show(self, ctx: &Context) -> Option<Picked> {
        let id = Id::unique(self.id);
        let key = id.with("choose");
        let pass = ctx.cumulative_pass_nr();
        // After a gap it is opened anew.
        let kept = ctx.data(|data| data.get_temp::<Opened>(key));
        let mut opened = kept
            .filter(|opened| opened.pass + 1 >= pass)
            .unwrap_or_default();
        opened.pass = pass;
        let surface = Surface::new(self.id, WIDTH).name(&self.title);
        let picked = surface.show(ctx, Picked::Cancel, |ui, form| {
            dialog::heading(ui, &self.title);
            if !self.about.is_empty() {
                let about = RichText::new(&self.about).size(text::SMALL);
                ui.label(about.color(pal().muted));
            }
            ui.add_space(8.0);
            let picked = self.list(ui, form, id, &mut opened);
            let cancelled = self.bottom(ui, id, &mut opened);
            picked.or(cancelled)
        });
        ctx.data_mut(|data| data.insert_temp(key, opened));
        picked
    }

    fn many(&self) -> bool {
        self.options.len() >= MANY
    }

    /// What has the keyboard: the search, or the list when there is none.
    fn focus(&self, id: Id) -> Id {
        id.with(if self.many() { "search" } else { "list" })
    }

    fn list(&self, ui: &mut Ui, form: &mut Form, id: Id, opened: &mut Opened) -> Option<Picked> {
        let many = self.many();
        let focus = self.focus(id);
        let focused = ui.memory(|memory| memory.has_focus(focus));
        // Before the field sees them.
        let (steps, enter) = if focused { keys(ui) } else { (0, false) };
        if many {
            let search = TextField::search(&mut opened.query);
            let search = ui.add(search.hint(t!("choose.filter")).id(focus));
            form.first(&search);
            if search.changed() {
                opened.at = 0;
            }
            ui.add_space(8.0);
        }
        let shown = self.matching(&opened.query);
        if shown.is_empty() {
            if nothing(ui, &opened.query) {
                opened.query.clear();
                ui.memory_mut(|memory| memory.request_focus(focus));
            }
            return None;
        }
        let last = shown.len() - 1;
        opened.at = opened.at.min(last).saturating_add_signed(steps).min(last);
        let mut picked = enter.then(|| shown[opened.at]);

        let highest = ui.ctx().content_rect().height() * 0.5;
        let area = ScrollArea::vertical().max_height(highest);
        let area = area.show(ui, |ui| {
            let builder = UiBuilder::new().accessibility_role(Kind::ListBox);
            ui.scope_builder(builder, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (at, index) in shown.iter().enumerate() {
                    let option = &self.options[*index];
                    let row = option.draw(ui, at == opened.at);
                    if at == opened.at {
                        // The focus stays where it is, and a reader follows the highlight.
                        ui.ctx().accesskit_node_builder(focus, |node| {
                            node.set_active_descendant(row.id.accesskit_id());
                        });
                        if steps != 0 {
                            row.scroll_to_me(None);
                        }
                    }
                    if row.clicked() {
                        picked = Some(*index);
                    }
                }
            });
        });
        if !many {
            // One stop of Tab for all the rows, which take their clicks themselves.
            let sense = Sense::focusable_noninteractive();
            let list = ui.interact(area.inner_rect, focus, sense);
            ui.ctx().accesskit_node_builder(list.id, |node| {
                node.set_role(Kind::ListBox);
                node.set_label(self.title.clone());
            });
            form.first(&list);
            let filter = EventFilter {
                vertical_arrows: true,
                ..EventFilter::default()
            };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(list.id, filter));
        }
        picked.map(|index| Picked::Option {
            index,
            always: opened.always,
        })
    }

    /// The options with all the words of the query in their label.
    fn matching(&self, query: &str) -> Vec<usize> {
        let query = query.to_lowercase();
        let matches = |option: &Choice| {
            let label = option.label.to_lowercase();
            query.split_whitespace().all(|word| label.contains(word))
        };
        let options = self.options.iter().enumerate();
        options
            .filter(|(_, option)| matches(option))
            .map(|(index, _)| index)
            .collect()
    }

    fn bottom(&self, ui: &mut Ui, id: Id, opened: &mut Opened) -> Option<Picked> {
        dialog::buttons(ui, |ui| {
            let cancel = ui.add(ActionButton::secondary(t!("common.cancel")));
            if let Some(label) = &self.always {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let always = ui.add(Checkbox::new(&mut opened.always, label));
                    if always.clicked_by(PointerButton::Primary) {
                        // The next key chooses, and does not take the tick away.
                        let focus = self.focus(id);
                        ui.memory_mut(|memory| memory.request_focus(focus));
                    }
                });
            }
            cancel.clicked().then_some(Picked::Cancel)
        })
    }
}

impl Choice {
    fn draw(&self, ui: &mut Ui, highlighted: bool) -> Response {
        let place = ListRow::new()
            .height(row::TALL)
            .selected(highlighted)
            .sense(Sense::CLICK);
        let (rect, response) = place.show(ui, &self.label);
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_role(Kind::ListBoxOption);
            node.set_selected(highlighted);
            node.set_description([&*self.about, &*self.mark].join(" ").trim());
        });
        let inner = rect.shrink2(vec2(row::PADDING, 5.0));
        let small = FontId::proportional(text::SMALL);
        let mark = ui
            .painter()
            .layout_no_wrap(self.mark.clone(), small.clone(), pal().muted);
        let width = inner.width() - mark.size().x - row::PADDING;
        let (upper, lower) = inner.split_top_bottom_at_fraction(0.53);
        let ink = place.ink();
        let label = (&*self.label, FontId::proportional(text::BODY), ink);
        let cut = text_cell(ui, upper, (inner.left(), width), label);
        let about = (&*self.about, small, pal().muted);
        let cut = text_cell(ui, lower, (inner.left(), width), about) || cut;
        let at = Rect::from_center_size(rect.center(), mark.size()).min.y;
        let left = inner.right() - mark.size().x;
        ui.painter().galley(egui::pos2(left, at), mark, pal().muted);
        if cut {
            response.on_hover_text(format!("{}\n{}", self.label, self.about))
        } else {
            response
        }
    }
}

/// Says that no option matches. True when the button to clear the search was pressed.
fn nothing(ui: &mut Ui, query: &str) -> bool {
    ui.add_space(12.0);
    let clear = ui.vertical_centered(|ui| {
        let text = t!("choose.nothing", text = query.trim());
        ui.label(RichText::new(text).size(text::BODY).color(pal().muted));
        ui.add_space(8.0);
        let clear = ActionButton::secondary(t!("choose.clear")).toolbar();
        ui.add(clear).clicked()
    });
    ui.add_space(12.0);
    clear.inner
}

/// How far the arrows go in this frame, and whether Enter chooses.
fn keys(ui: &Ui) -> (isize, bool) {
    ui.input_mut(|input| {
        let mut pressed = |key| {
            input
                .count_and_consume_key(Modifiers::NONE, key)
                .cast_signed()
        };
        let steps = pressed(Key::ArrowDown) - pressed(Key::ArrowUp);
        (steps, pressed(Key::Enter) > 0)
    })
}

#[cfg(test)]
mod tests;
