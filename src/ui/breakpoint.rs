//! The settings of a breakpoint, in a small window beside its line.

use crate::button::{ActionButton, IconButton};
use crate::checkbox::Checkbox;
use crate::debugger::{Breakpoint, Hits};
use crate::drop_down::{Choice, DropDown};
use crate::number_field::NumberField;
use crate::text_field::TextField;
use crate::theme::{control, radius, text};
use crate::{App, Context, Ui, name, pal};
use egui::text::LayoutJob;
use egui::{
    Align, Area, Frame, Id, Key, Label, Layout, Margin, Modifiers, Order, Popup, Pos2, RichText,
    Sense, Stroke, vec2,
};
use neruvik_plugin_api::debuggers;
use std::path::{Path, PathBuf};

const WIDTH: f32 = 404.0;
/// The names of the fields.
const NAMES: f32 = 88.0;
const MOST: u32 = 1_000_000;

/// The breakpoint whose settings are open.
pub struct Settings {
    path: PathBuf,
    line: usize,
    at: Pos2,
    draft: Breakpoint,
    /// It is in the line already.
    exists: bool,
    /// The keyboard goes to the condition at first.
    fresh: bool,
    /// What the debugger can count, besides the hits from a number on.
    hits: Vec<Kind>,
}

enum Answer {
    Done,
    Remove,
    Cancel,
}

/// The kinds of [`Hits`], without the number.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Each,
    From,
    Exactly,
    Every,
}

impl App {
    /// Opens the settings of the breakpoint in a line, or those of a new one.
    pub(crate) fn breakpoint_settings(&mut self, path: &Path, line: usize, at: Pos2) {
        let there = self.debugger.breakpoint(path, line);
        self.debugger.settings = Some(Settings {
            path: path.to_path_buf(),
            line,
            at,
            draft: there.cloned().unwrap_or_default(),
            exists: there.is_some(),
            fresh: true,
            hits: Vec::new(),
        });
    }

    /// The hits that the debugger for a file can count.
    fn hits_of(&self, path: &Path) -> Vec<Kind> {
        let ending = path.extension().and_then(|ending| ending.to_str());
        if matches!(ending, Some("php" | "py")) {
            return vec![Kind::Exactly, Kind::Every];
        }
        let found = self.debugger.known.find(path);
        let hits = found.map_or(&[][..], |found| &found.debugger.hits);
        let kind = |hits: &debuggers::Hits| match hits {
            debuggers::Hits::Exactly => Kind::Exactly,
            debuggers::Hits::Every => Kind::Every,
        };
        hits.iter().map(kind).collect()
    }

    pub(crate) fn show_breakpoint_settings(&mut self, ctx: &Context) {
        let Some(path) = self.debugger.settings.as_ref().map(|it| it.path.clone()) else {
            return;
        };
        self.ask_debug_plugins(ctx);
        let hits = self.hits_of(&path);
        let Some(settings) = &mut self.debugger.settings else {
            return;
        };
        settings.hits = hits;
        let Some(answer) = settings.show(ctx) else {
            return;
        };
        let Some(settings) = self.debugger.settings.take() else {
            return;
        };
        let breakpoint = match answer {
            Answer::Cancel => return,
            Answer::Remove => None,
            Answer::Done => Some(settings.draft),
        };
        self.change_breakpoint(&settings.path, settings.line, breakpoint);
    }
}

impl Settings {
    fn show(&mut self, ctx: &Context) -> Option<Answer> {
        let frame = Frame::new()
            .fill(pal().card)
            .stroke(Stroke::new(1.0_f32, pal().line))
            .corner_radius(radius::WINDOW)
            .inner_margin(Margin::same(16))
            .shadow(ctx.global_style().visuals.window_shadow);
        let area = Area::new(Id::unique("breakpoint-settings"))
            .order(Order::Foreground)
            .fixed_pos(self.at + vec2(12.0, 14.0))
            .constrain(true);
        let shown = area.show(ctx, |ui| frame.show(ui, |ui| self.contents(ui)).inner);
        ctx.accesskit_node_builder(shown.response.id, |node| {
            node.set_role(egui::accesskit::Role::Dialog);
            node.set_label(t!("breakpoint.title").into_owned());
        });
        if shown.inner.is_some() || Popup::is_any_open(ctx) {
            return shown.inner;
        }
        let pressed = |key| ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key));
        if pressed(Key::Escape) {
            return Some(Answer::Cancel);
        }
        pressed(Key::Enter).then_some(Answer::Done)
    }

    fn contents(&mut self, ui: &mut Ui) -> Option<Answer> {
        ui.set_width(WIDTH);
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        let mut answer = None;
        let place = format!("{}:{}", name(&self.path), self.line + 1);
        ui.horizontal(|ui| {
            let format = text::weighted(text::BODY, text::SEMIBOLD, pal().ink);
            let title = t!("breakpoint.title").into_owned();
            ui.label(LayoutJob::single_section(title, format));
            let place = RichText::new(place).monospace().size(text::SMALL);
            ui.label(place.color(pal().muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(IconButton::close(t!("common.close"))).clicked() {
                    answer = Some(Answer::Cancel);
                }
            });
        });
        self.condition(ui);
        self.hits(ui);
        self.log(ui);
        ui.separator();
        let bottom = vec2(ui.available_width(), control::HEIGHT);
        ui.allocate_ui_with_layout(bottom, Layout::left_to_right(Align::Center), |ui| {
            let mut on = !self.draft.off;
            ui.add(Checkbox::new(&mut on, t!("breakpoint.on")));
            self.draft.off = !on;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(ActionButton::primary(t!("breakpoint.done")))
                    .clicked()
                {
                    answer = Some(Answer::Done);
                }
                let remove = ActionButton::quiet(t!("breakpoint.remove"));
                if self.exists && ui.add(remove).clicked() {
                    answer = Some(Answer::Remove);
                }
            });
        });
        answer
    }

    fn condition(&mut self, ui: &mut Ui) {
        let label = t!("breakpoint.condition");
        let fresh = std::mem::take(&mut self.fresh);
        row(ui, &label, |ui| {
            let field = TextField::new(&mut self.draft.condition);
            let response = ui.add(field.name(&*label).code());
            if fresh {
                response.request_focus();
            }
        });
        about(ui, &t!("breakpoint.condition.about"));
    }

    fn hits(&mut self, ui: &mut Ui) {
        let label = t!("breakpoint.hits");
        let each = (Kind::Each, t!("breakpoint.hits.each"));
        let mut kinds = vec![each, (Kind::From, t!("breakpoint.hits.from"))];
        for (kind, text) in [
            (Kind::Exactly, t!("breakpoint.hits.exactly")),
            (Kind::Every, t!("breakpoint.hits.every")),
        ] {
            if self.hits.contains(&kind) {
                kinds.push((kind, text));
            }
        }
        let kinds = kinds
            .into_iter()
            .map(|(kind, text)| Choice::new(kind, text));
        let mut kind = match self.draft.hits {
            None => Kind::Each,
            Some(Hits::From(_)) => Kind::From,
            Some(Hits::Exactly(_)) => Kind::Exactly,
            Some(Hits::Every(_)) => Kind::Every,
        };
        let mut count = self.draft.hits.map_or(2, Hits::count);
        row(ui, &label, |ui| {
            DropDown::new(&*label, kinds)
                .width(160.0)
                .show(ui, &mut kind);
            if kind != Kind::Each {
                NumberField::new(t!("breakpoint.hits.count"), 1..=MOST, 1).show(ui, &mut count);
            }
        });
        self.draft.hits = match kind {
            Kind::Each => None,
            Kind::From => Some(Hits::From(count)),
            Kind::Exactly => Some(Hits::Exactly(count)),
            Kind::Every => Some(Hits::Every(count)),
        };
    }

    fn log(&mut self, ui: &mut Ui) {
        let label = t!("breakpoint.log");
        let php = self.path.extension().is_some_and(|ending| ending == "php");
        let example = if php { "{$total}" } else { "{total}" };
        row(ui, &label, |ui| {
            let field = TextField::new(&mut self.draft.log).name(&*label).code();
            ui.add(field.hint(t!("breakpoint.log.hint", example = example)));
        });
        about(ui, &t!("breakpoint.log.about"));
    }
}

/// A field with its name at the left.
fn row(ui: &mut Ui, label: &str, field: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        let size = vec2(NAMES, control::HEIGHT);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let place = egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center));
        let label = RichText::new(label).size(text::BODY).color(pal().ink);
        ui.new_child(place).add(Label::new(label).truncate());
        field(ui);
    });
}

/// A quieter line below a field.
fn about(ui: &mut Ui, words: &str) {
    // It belongs to the field above it.
    ui.add_space(-4.0);
    ui.spacing_mut().interact_size.y = 0.0;
    ui.horizontal(|ui| {
        ui.add_space(NAMES + 8.0);
        let words = RichText::new(words).size(text::CAPTION).color(pal().muted);
        ui.add(Label::new(words).wrap());
    });
}
