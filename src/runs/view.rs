//! The tab with run configurations and run targets on screen: the two lists on the left, and the
//! chosen configuration, target or the kinds of new targets on the right.

use super::card::{
    self, Field, badge, card, control_width, field, frame, glyph, group_caption, link, primary, row,
};
use super::editor::{Action, Editor, Page};
use super::{TEMPLATES, command_line, invocation, split_args, template_name};
use crate::preferences::widgets::{button, dropdown, paint_semibold, toggle};
use crate::run_targets::plugins::{Absence, Plugin};
use crate::run_targets::{Launcher, Target};
use crate::workspace::RunConfig;
use crate::{Context, FontId, Frame, RichText, Ui, pal};
use egui::{Align, Align2, Layout, Popup, Rect, Response, Role, Sense, UiBuilder, WidgetInfo};
use egui::{pos2, vec2};
use neruvik_plugin_api::targets::Kind;
use std::collections::BTreeMap;

/// The width of the cards, and the least one that has room for them.
const COLUMN: f32 = 820.0;
const NARROWEST: f32 = 460.0;
/// The width of the fields of a configuration.
const FIELD: f32 = 420.0;

/// A plugin with run targets that a subscribed catalog offers.
#[derive(Clone, Debug)]
pub(crate) struct PluginOffer {
    pub id: String,
    pub name: String,
    pub summary: String,
}

/// What the tab shows but does not own.
pub(super) struct Shared<'a> {
    pub launcher: &'a Launcher,
    /// The variables of the project's environment.
    pub environment: BTreeMap<String, String>,
    pub offers: Vec<PluginOffer>,
}

/// The top of a page.
pub(super) struct Header<'a> {
    pub crumbs: &'a [&'a str],
    pub title: &'a str,
    pub subtitle: &'a str,
    pub badge: Option<&'a str>,
}

/// One line of text cut to a width.
pub(super) fn cut(ui: &Ui, text: &str, font: FontId, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, pal().ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(10.0));
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

impl Header<'_> {
    /// Draws the texts. Returns where the title is, for one that can be edited, and the
    /// room for buttons, from right to left.
    pub(super) fn show(&self, ui: &mut Ui, buttons: impl FnOnce(&mut Ui)) -> Rect {
        let full = vec2(ui.available_width(), 84.0);
        let (rect, _) = ui.allocate_exact_size(full, Sense::hover());
        let small = FontId::proportional(12.0);
        let mut x = rect.left();
        for (index, crumb) in self.crumbs.iter().enumerate() {
            let last = index + 1 == self.crumbs.len();
            let ink = if last { pal().ink } else { pal().muted };
            let at = pos2(x, rect.top() + 9.0);
            if index > 0 {
                let mark =
                    ui.painter()
                        .text(at, Align2::LEFT_CENTER, "›", small.clone(), pal().muted);
                x = mark.right() + 6.0;
            }
            let galley = cut(ui, crumb, small.clone(), rect.right() - x);
            let at = pos2(x, at.y - galley.size().y / 2.0);
            x += galley.size().x + 6.0;
            ui.painter()
                .galley_with_override_text_color(at, galley, ink);
        }
        let mut right = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    pos2(rect.left(), rect.top() + 30.0),
                    pos2(rect.right(), rect.top() + 62.0),
                ))
                .layout(Layout::right_to_left(Align::Center)),
        );
        right.spacing_mut().item_spacing.x = 10.0;
        buttons(&mut right);
        let mut left = rect.left();
        if let Some(letters) = self.badge {
            let square = Rect::from_min_size(pos2(left, rect.top() + 26.0), vec2(40.0, 40.0));
            badge(ui, square, letters, true);
            left += 52.0;
        }
        let room = (right.min_rect().left() - 12.0 - left).max(40.0);
        let title = cut(ui, self.title, FontId::proportional(20.0), room);
        let place = Rect::from_min_size(pos2(left, rect.top() + 25.0), vec2(room, 24.0));
        if !self.title.is_empty() {
            let name = self.title.to_owned();
            let response = ui.interact(place, ui.scope_id().with("page-title"), Sense::hover());
            response.widget_info(|| WidgetInfo::labeled(Role::Heading, true, &name));
            let at = place.left_center() - vec2(0.0, title.size().y / 2.0);
            ui.painter()
                .galley(at, std::sync::Arc::clone(&title), pal().ink);
            ui.painter().galley(at + vec2(0.5, 0.0), title, pal().ink);
        }
        let subtitle = cut(ui, self.subtitle, small, room);
        let at = pos2(left, rect.top() + 60.0 - subtitle.size().y / 2.0);
        ui.painter().galley_with_override_text_color(
            at,
            std::sync::Arc::clone(&subtitle),
            pal().muted,
        );
        if !self.subtitle.is_empty() {
            let area = Rect::from_min_size(at, subtitle.size());
            let response = ui.interact(area, ui.scope_id().with("subtitle"), Sense::hover());
            response.widget_info(|| WidgetInfo::labeled(Role::Label, true, self.subtitle));
        }
        place
    }
}

/// The letters for a target whose plugin does not say them.
pub(crate) fn initial(name: &str) -> String {
    name.chars().take(1).flat_map(char::to_uppercase).collect()
}

/// A row of one of the lists.
struct Entry<'a> {
    name: &'a str,
    detail: &'a str,
    /// The letters of a target; a configuration has none and shows the detail on the right.
    letters: Option<&'a str>,
    chosen: bool,
}

impl Entry<'_> {
    fn show(&self, ui: &mut Ui) -> Response {
        let height = if self.letters.is_some() { 44.0 } else { 30.0 };
        let full = vec2(ui.available_width(), height);
        let (rect, response) = ui.allocate_exact_size(full, Sense::click());
        let label = format!("{} ({})", self.name, self.detail);
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, self.chosen, &label));
        if self.chosen {
            ui.painter().rect_filled(rect, 6.0, pal().active);
        } else if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 6.0, pal().hover);
        }
        let (ink, quiet) = if self.chosen {
            (pal().active_ink, pal().active_ink)
        } else {
            (pal().ink, pal().muted)
        };
        let (name_font, small) = (FontId::proportional(13.0), FontId::proportional(12.0));
        let name = |ui: &Ui, at: egui::Pos2, width: f32| {
            let galley = cut(ui, self.name, name_font.clone(), width);
            let at = at - vec2(0.0, galley.size().y / 2.0);
            let painter = ui.painter();
            if self.chosen {
                let again = at + vec2(0.5, 0.0);
                painter.galley_with_override_text_color(again, std::sync::Arc::clone(&galley), ink);
            }
            painter.galley_with_override_text_color(at, galley, ink);
        };
        if let Some(letters) = self.letters {
            let square = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(28.0, 28.0));
            badge(ui, square, letters, self.chosen);
            let left = rect.left() + 46.0;
            let width = rect.right() - 8.0 - left;
            name(ui, pos2(left, rect.top() + 14.0), width);
            let detail = cut(ui, self.detail, small, width);
            let at = pos2(left, rect.top() + 32.0 - detail.size().y / 2.0);
            ui.painter()
                .galley_with_override_text_color(at, detail, quiet);
        } else {
            let detail = cut(ui, self.detail, small, rect.width() * 0.4);
            let left = rect.right() - 11.0 - detail.size().x;
            let middle = rect.center().y;
            let at = pos2(left, middle - detail.size().y / 2.0);
            ui.painter()
                .galley_with_override_text_color(at, detail, quiet);
            let start = rect.left() + 8.0;
            name(ui, pos2(start, middle), left - 8.0 - start);
        }
        response
    }
}

/// A caption of a list with a button that adds to it.
fn list_header(ui: &mut Ui, caption: &str, add: &str, chosen: bool) -> Response {
    let full = vec2(ui.available_width(), 24.0);
    let (rect, _) = ui.allocate_exact_size(full, Sense::hover());
    let text = rect.with_min_x(rect.left() + 8.0);
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(caption)
            .max_rect(text)
            .layout(Layout::right_to_left(Align::Center)),
    );
    let response = glyph(&mut child, "+", add, chosen);
    let mut left = ui.new_child(
        UiBuilder::new()
            .id_salt((caption, "text"))
            .max_rect(text)
            .layout(Layout::left_to_right(Align::Center)),
    );
    group_caption(&mut left, caption);
    ui.add_space(6.0);
    response
}

impl Editor {
    /// Draws the tab. Returns what the person did in it.
    pub(super) fn show(&mut self, ui: &mut Ui, shared: &Shared<'_>) -> Option<Action> {
        let mut action = self.close_question(ui.ctx());
        action = action.or(self.remove_question(ui.ctx()));
        egui::Panel::left("runs-lists")
            .exact_size(232.0)
            .resizable(false)
            .frame(Frame::new().fill(pal().side).inner_margin(12.0))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let config = self.config_list(ui);
                        ui.add_space(14.0);
                        let target = self.target_list(ui, shared);
                        action = action.take().or(config).or(target);
                    });
            });
        // In a narrow pane the page scrolls sideways rather than fold up.
        egui::ScrollArea::both()
            .id_salt("runs-page")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let margin = egui::Margin {
                    left: 40,
                    right: 40,
                    top: 20,
                    bottom: 28,
                };
                Frame::new().inner_margin(margin).show(ui, |ui| {
                    let width = ui.available_width().clamp(NARROWEST, COLUMN);
                    ui.set_max_width(width);
                    ui.set_min_width(width);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let done = match self.page.clone() {
                        Page::Config(index) if index < self.drafts.len() => {
                            let key = ("config", self.config_key(index));
                            ui.push_id(key, |ui| self.config_page(ui, index, shared))
                                .inner
                        }
                        Page::Target(id) if self.target(&id).is_some() => {
                            ui.push_id(("target", &id), |ui| self.target_page(ui, &id, shared))
                                .inner
                        }
                        Page::New => self.new_page(ui, shared),
                        _ => self.local_page(ui),
                    };
                    action = action.take().or(done);
                });
            });
        action
    }

    fn close_question(&mut self, ctx: &Context) -> Option<Action> {
        if !self.closing {
            return None;
        }
        let mut action = None;
        let dialog = egui::Modal::new(egui::Id::unique("runs-close")).show(ctx, |ui| {
            ui.set_width(388.0);
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add_space(6.0);
            ui.label(RichText::new(t!("runs.close.title")).size(15.0).strong());
            ui.add_space(6.0);
            ui.label(t!("runs.close.text"));
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary(ui, &t!("common.save"), true).clicked() {
                    action = Some(Action::Close { save: true });
                }
                if button(ui, &t!("runs.editor.discard")).clicked() {
                    action = Some(Action::Close { save: false });
                }
                if button(ui, &t!("common.cancel")).clicked() {
                    action = Some(Action::KeepOpen);
                }
            });
        });
        if dialog.should_close() {
            action = action.or(Some(Action::KeepOpen));
        }
        action
    }

    /// Names what uses a target before it is deleted.
    fn remove_question(&self, ctx: &Context) -> Option<Action> {
        let id = self.removing.as_ref()?;
        let name = &self.target(id)?.saved.name;
        let (targets, configs) = self.users(id);
        let mut action = None;
        let dialog = egui::Modal::new(egui::Id::unique("target-remove")).show(ctx, |ui| {
            ui.set_width(388.0);
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add_space(6.0);
            let title = RichText::new(t!("targets.remove.title", name = name));
            ui.label(title.size(15.0).strong());
            ui.add_space(6.0);
            for (names, key) in [
                (&targets, "targets.remove.targets"),
                (&configs, "targets.remove.configurations"),
            ] {
                if !names.is_empty() {
                    ui.label(t!(key, names = names.join(", ")));
                }
            }
            ui.label(RichText::new(t!("targets.remove.text")).color(pal().muted));
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary(ui, &t!("targets.remove.confirm"), true).clicked() {
                    action = Some(Action::Remove(true));
                }
                if button(ui, &t!("common.cancel")).clicked() {
                    action = Some(Action::Remove(false));
                }
            });
        });
        if dialog.should_close() {
            action = action.or(Some(Action::Remove(false)));
        }
        action
    }

    fn config_list(&self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        let add = list_header(ui, &t!("runs.editor.caption"), &t!("runs.add"), false);
        Popup::menu(&add).show(|ui| {
            for (index, (name, ..)) in TEMPLATES.iter().enumerate() {
                if ui.button(template_name(name)).clicked() {
                    action = Some(Action::Template(index));
                }
            }
        });
        for index in 0..self.own() {
            action = self.config_entry(ui, index).or(action);
        }
        let hidden: Vec<_> = self.hidden().collect();
        if self.drafts.is_empty() {
            ui.label(RichText::new(t!("runs.editor.empty")).color(pal().muted))
                .on_hover_text(t!("runs.editor.add_hint"));
        }
        if self.drafts.len() > self.own() || !hidden.is_empty() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                group_caption(ui, &t!("runs.editor.detected"));
            });
            ui.add_space(4.0);
        }
        for index in self.own()..self.drafts.len() {
            action = self.config_entry(ui, index).or(action);
        }
        if !hidden.is_empty() {
            action = hidden_menu(ui, &hidden).or(action);
        }
        action
    }

    fn config_entry(&self, ui: &mut Ui, index: usize) -> Option<Action> {
        let mut action = None;
        let config = &self.drafts[index];
        let unnamed = t!("runs.editor.unnamed");
        let name = config.name.trim();
        let entry = Entry {
            name: if name.is_empty() { &unnamed } else { name },
            detail: &self.where_short(config),
            letters: None,
            chosen: self.page == Page::Config(index),
        };
        let response = ui.push_id(self.config_key(index), |ui| entry.show(ui));
        let response = response.inner;
        if response.clicked() {
            action = Some(Action::Open(Page::Config(index)));
        }
        let detected = index >= self.own();
        response.context_menu(|ui| {
            action = config_menu(ui, index, detected).or(action.take());
        });
        action
    }

    /// Stays the same while detected configurations come and go, so that the field being typed
    /// in keeps the focus.
    fn config_key(&self, index: usize) -> (Option<String>, usize) {
        match &self.drafts[index].detected {
            Some(id) if index >= self.own() => (Some(id.clone()), 0),
            _ => (None, index),
        }
    }

    /// Where a configuration runs, for the list.
    fn where_short(&self, config: &RunConfig) -> String {
        match &config.target {
            None => t!("targets.local.short").into_owned(),
            Some(id) => self.target(id).map_or_else(
                || t!("runs.where.missing").into_owned(),
                |target| target.saved.name.clone(),
            ),
        }
    }

    pub(super) fn letters(&self, target: &Target) -> String {
        self.session.kind(target).map_or_else(
            || initial(&target.saved.kind_name),
            |kind| kind.badge.clone(),
        )
    }

    /// The kind of a target with what it runs through, or what the plugin says about it.
    fn kind_line(&self, target: &Target) -> String {
        let kind = self.session.kind(target);
        let name = kind.map_or(&target.saved.kind_name, |kind| &kind.name);
        let short = kind.and_then(|kind| kind.short_name.as_ref());
        let short = short.unwrap_or(name);
        if let Some(through) = self.through(target) {
            let through = t!("targets.through", name = through.saved.name);
            return format!("{short} · {through}");
        }
        match self.session.summary(&target.saved.id) {
            Some(summary) if !summary.variant.is_empty() => {
                format!("{short} · {}", summary.variant)
            }
            _ => name.clone(),
        }
    }

    fn target_list(&self, ui: &mut Ui, shared: &Shared<'_>) -> Option<Action> {
        let mut action = None;
        let new = self.page == Page::New;
        let caption = t!("targets.caption");
        if list_header(ui, &caption, &t!("targets.add"), new).clicked() {
            action = Some(Action::Open(Page::New));
        }
        let local = Entry {
            name: &t!("targets.local"),
            detail: &t!("targets.this_computer"),
            letters: Some(&initial(&t!("targets.local"))),
            chosen: self.page == Page::Local,
        };
        if local.show(ui).clicked() {
            action = Some(Action::Open(Page::Local));
        }
        for target in &self.targets {
            let id = &target.saved.id;
            let entry = Entry {
                name: &target.saved.name,
                detail: &self.kind_line(target),
                letters: Some(&self.letters(target)),
                chosen: matches!(&self.page, Page::Target(chosen) if chosen == id),
            };
            let response = ui.push_id(("target", id), |ui| entry.show(ui)).inner;
            let problem = shared.launcher.plugins.problem(&target.saved);
            let response = match problem {
                Some(problem) => response.on_hover_text(problem),
                None => response,
            };
            if response.clicked() {
                action = Some(Action::Open(Page::Target(id.clone())));
            }
        }
        action
    }

    /// The save button, and before it what is not saved, on the right of a header.
    pub(super) fn save_buttons(&self, ui: &mut Ui, main: bool) -> Option<Action> {
        let dirty = self.dirty() && self.saving.is_none();
        let mut action = None;
        let clicked = if main {
            primary(ui, &t!("common.save"), dirty).clicked()
        } else {
            ui.add_enabled_ui(dirty, |ui| button(ui, &t!("common.save")))
                .inner
                .clicked()
        };
        if clicked {
            action = Some(Action::Save);
        }
        action
    }

    pub(super) fn unsaved(&self, ui: &mut Ui) -> Option<Action> {
        if self.saving.is_some() {
            let note = RichText::new(t!("runs.editor.saving"));
            ui.label(note.size(12.0).color(pal().muted));
            return None;
        }
        if !self.dirty() {
            return None;
        }
        let discard = link(ui, &t!("runs.editor.discard")).clicked();
        let note = RichText::new(t!("runs.editor.unsaved"));
        ui.label(note.size(12.0).color(pal().amber));
        discard.then_some(Action::Discard)
    }

    /// Why saving did not work.
    pub(super) fn save_error(&self, ui: &mut Ui) {
        if let Some(error) = &self.error {
            frame(true).show(ui, |ui| {
                ui.set_width(ui.available_width());
                bare_text(ui, error, pal().ink);
            });
            ui.add_space(14.0);
        }
    }

    fn config_page(&mut self, ui: &mut Ui, index: usize, shared: &Shared<'_>) -> Option<Action> {
        let config = &self.drafts[index];
        let name = config.name.trim().to_owned();
        let name = if name.is_empty() {
            t!("runs.editor.unnamed").into_owned()
        } else {
            name
        };
        let gone = |id: &String| self.target(id).is_none();
        let gone = config.target.as_ref().is_some_and(gone);
        let place = config.target.as_ref().map(|_| self.where_short(config));
        let detected = index >= self.own();
        let subtitle = match place {
            None if detected => t!("runs.subtitle.detected"),
            None => t!("runs.subtitle.local"),
            Some(_) if gone => t!("runs.subtitle.gone"),
            Some(place) => t!("runs.subtitle.target", name = place),
        };
        let mut action = None;
        let header = Header {
            crumbs: &[&t!("tools.runs"), &name],
            title: &name,
            subtitle: &subtitle,
            badge: None,
        };
        header.show(ui, |ui| {
            if primary(ui, &t!("runs.run"), self.saving.is_none()).clicked() {
                action = Some(Action::Run(index));
            }
            let save = self.save_buttons(ui, false);
            let more = glyph(ui, "⋯", &t!("runs.more"), false);
            Popup::menu(&more).show(|ui| {
                action = config_menu(ui, index, detected).or(action.take());
            });
            let discard = self.unsaved(ui);
            action = action.take().or(save).or(discard);
        });
        self.save_error(ui);
        card(ui, &t!("runs.where"), "", |ui| self.where_row(ui, index));
        card(ui, &t!("runs.what"), "", |ui| {
            config_rows(ui, &mut self.drafts[index], &self.make);
        });
        self.command_card(ui, index, shared);
        action
    }

    fn where_row(&mut self, ui: &mut Ui, index: usize) {
        let label = |target: &Target| {
            let kind = self.kind_line(target);
            format!("{} · {kind}", target.saved.name)
        };
        let chosen = self.drafts[index].target.clone();
        let local = t!("targets.local").into_owned();
        let shown = match &chosen {
            None => local.clone(),
            Some(id) => self
                .target(id)
                .map_or_else(|| t!("runs.where.missing").into_owned(), label),
        };
        let choices: Vec<_> = std::iter::once((None, local))
            .chain(
                self.targets
                    .iter()
                    .map(|target| (Some(target.saved.id.clone()), label(target))),
            )
            .collect();
        let mut picked = None;
        let (title, hint) = (t!("runs.where.target"), t!("runs.where.hint"));
        row(ui, &title, Some((&hint, pal().muted)), 32.0, |ui| {
            let width = control_width(ui, FIELD);
            dropdown(ui, "run-target", &shown, width, |ui| {
                for (target, label) in choices {
                    if ui.selectable_label(target == chosen, label).clicked() {
                        picked = Some(target);
                    }
                }
            });
        });
        if let Some(target) = picked {
            self.drafts[index].target = target;
        }
    }

    /// The command that Neruvik will run.
    fn command_card(&mut self, ui: &mut Ui, index: usize, shared: &Shared<'_>) {
        let config = &self.drafts[index];
        let (text, ink) = match &config.target {
            None => match split_args(&config.args) {
                Ok(args) => {
                    let program = config.program.trim().to_owned();
                    let words: Vec<_> = std::iter::once(program).chain(args).collect();
                    (command_line(&words), pal().muted)
                }
                Err(error) => (error, pal().error),
            },
            Some(id) => {
                let (id, config) = (id.clone(), config.clone());
                self.target_command(&id, &config, ui.ctx(), shared)
            }
        };
        let (title, note) = (t!("runs.command"), t!("runs.command.note"));
        card(ui, &title, &note, |ui| {
            Frame::new()
                .inner_margin(egui::Margin {
                    left: 16,
                    right: 16,
                    top: 2,
                    bottom: 14,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let text = RichText::new(text).monospace().size(13.0).color(ink);
                    ui.add(egui::Label::new(text).wrap().selectable(true));
                });
        });
    }

    fn target_command(
        &mut self,
        id: &str,
        config: &RunConfig,
        ctx: &Context,
        shared: &Shared<'_>,
    ) -> (String, crate::Color32) {
        let launcher = self.launcher(shared.launcher);
        let invocation = match invocation(config, &shared.environment) {
            Ok(invocation) => invocation,
            Err(error) => return (error, pal().error),
        };
        if let Some(problem) = launcher.problem(id) {
            return (problem, pal().error);
        }
        let targets: Vec<_> = launcher
            .targets
            .iter()
            .map(|target| (&target.saved, &target.local))
            .collect();
        let key = serde_json::json!([config, shared.environment, targets]).to_string();
        let launcher = || launcher.clone();
        match self.session.preview(key, id, &invocation, launcher, ctx) {
            None => (t!("runs.command.loading").into_owned(), pal().muted),
            Some(Ok(words)) => (command_line(words), pal().muted),
            Some(Err(failure)) => (failure.to_string(), pal().error),
        }
    }

    fn local_page(&self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        let name = t!("targets.local");
        let header = Header {
            crumbs: &[&t!("tools.runs"), &t!("targets.title"), &name],
            title: &name,
            subtitle: &t!("targets.local.subtitle"),
            badge: Some(&initial(&name)),
        };
        header.show(ui, |ui| {
            if self.dirty() {
                action = self.save_buttons(ui, true);
            }
            let discard = self.unsaved(ui);
            action = action.take().or(discard);
        });
        self.save_error(ui);
        action
    }

    /// The kinds of targets that can be added.
    fn new_page(&self, ui: &mut Ui, shared: &Shared<'_>) -> Option<Action> {
        let mut action = None;
        let header = Header {
            crumbs: &[&t!("tools.runs"), &t!("targets.new.crumb")],
            title: &t!("targets.add"),
            subtitle: &t!("targets.new.subtitle"),
            badge: None,
        };
        header.show(ui, |ui| action = self.unsaved(ui));
        ui.add_space(4.0);
        let mut installed = Vec::new();
        for plugin in shared.launcher.plugins.iter() {
            installed.extend(self.kind_cards(plugin));
        }
        group_caption(ui, &t!("targets.new.installed"));
        ui.add_space(8.0);
        if installed.is_empty() {
            ui.label(RichText::new(t!("targets.new.none")).color(pal().muted));
            ui.add_space(12.0);
        }
        action = grid(ui, &installed).or(action);
        if !shared.offers.is_empty() {
            ui.add_space(14.0);
            group_caption(ui, &t!("targets.new.to_install"));
            ui.add_space(8.0);
            let offers = shared.offers.iter().map(|offer| KindCard {
                letters: initial(&offer.name),
                name: offer.name.clone(),
                text: offer.summary.clone(),
                bright: false,
                note: String::new(),
                button: Some((
                    t!("targets.install").into_owned(),
                    t!("targets.install_named", name = offer.name).into_owned(),
                    Action::InstallPlugin(offer.id.clone()),
                )),
            });
            action = grid(ui, &offers.collect::<Vec<_>>()).or(action);
        }
        ui.add_space(14.0);
        let more = RichText::new(t!("targets.new.more"));
        let more = egui::Label::new(more.size(12.0).color(pal().muted));
        if ui.add(more.wrap().sense(Sense::click())).clicked() {
            action = Some(Action::Plugins);
        }
        action
    }

    /// The cards of one installed plugin: one for each kind, or one that says why there are none.
    fn kind_cards(&self, plugin: &Plugin) -> Vec<KindCard> {
        let whole = |text: String, button| KindCard {
            letters: initial(&plugin.name),
            name: plugin.name.clone(),
            text,
            bright: false,
            note: String::new(),
            button,
        };
        let id = plugin.id.clone();
        if let Some(absence) = plugin.absence() {
            let button = match absence {
                Absence::Missing | Absence::Starting => None,
                Absence::Stopped => Some((t!("targets.start"), Action::EnablePlugin(id))),
                Absence::Disabled => Some((t!("targets.enable"), Action::EnablePlugin(id))),
                Absence::Waiting => Some((t!("targets.allow_run"), Action::AllowPlugin(id))),
            };
            let button = button.map(|(label, action)| {
                let name = format!("{label}: {}", plugin.name);
                (label.into_owned(), name, action)
            });
            return vec![whole(absence.short(), button)];
        }
        match self.session.kinds(&plugin.id) {
            None => vec![whole(t!("targets.loading").into_owned(), None)],
            Some(Err(error)) => vec![whole(error.clone(), None)],
            Some(Ok(kinds)) => kinds.iter().map(|kind| kind_card(&id, kind)).collect(),
        }
    }
}

/// A detected configuration is hidden instead of deleted: it would be found again.
fn config_menu(ui: &mut Ui, index: usize, detected: bool) -> Option<Action> {
    let duplicate = ui.button(t!("runs.editor.duplicate")).clicked();
    let (label, remove) = if detected {
        (t!("runs.editor.hide"), Action::Hide(index))
    } else {
        (t!("runs.editor.delete"), Action::DeleteConfig(index))
    };
    if ui.button(label).clicked() {
        Some(remove)
    } else {
        duplicate.then_some(Action::Duplicate(index))
    }
}

/// The way back for hidden configurations.
fn hidden_menu(ui: &mut Ui, hidden: &[&RunConfig]) -> Option<Action> {
    let mut action = None;
    ui.add_space(4.0);
    let response = ui.horizontal(|ui| {
        ui.add_space(8.0);
        link(ui, &t!("runs.editor.hidden", n = hidden.len()))
    });
    Popup::menu(&response.inner).show(|ui| {
        for config in hidden {
            let id = config.detected.clone().unwrap_or_default();
            let label = t!("runs.editor.restore", name = config.name);
            if ui.button(label).clicked() {
                action = Some(Action::Restore(id));
            }
        }
    });
    action
}

/// A text of any length in a card.
fn bare_text(ui: &mut Ui, text: &str, ink: crate::Color32) {
    Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 11))
        .show(ui, |ui| {
            let text = RichText::new(text).size(12.0).color(ink);
            ui.add(egui::Label::new(text).wrap());
        });
}

fn config_rows(ui: &mut Ui, config: &mut RunConfig, make: &[String]) {
    let one = 32.0;
    let name = t!("runs.form.name");
    row(ui, &name, None, one, |ui| {
        let width = control_width(ui, FIELD);
        field(ui, &mut config.name, (width, "", &name), Field::Name);
    });
    for (label, text, hint) in [
        (t!("runs.form.program"), &mut config.program, "php"),
        (
            t!("runs.form.args"),
            &mut config.args,
            "bin/phpunit --filter Search",
        ),
        (t!("runs.form.directory"), &mut config.directory, "."),
    ] {
        row(ui, &label, None, one, |ui| {
            let width = control_width(ui, FIELD);
            field(ui, text, (width, hint, &label), Field::Code);
        });
    }
    let (label, hint) = (t!("runs.form.variables"), t!("runs.form.variables.hint"));
    let height = card::lines_height(ui, &config.variables);
    row(ui, &label, None, height, |ui| {
        let width = control_width(ui, FIELD);
        let text = &mut config.variables;
        field(ui, text, (width, &hint, &label), Field::Lines)
            .on_hover_text(t!("runs.form.variables.tooltip"));
    });
    row(ui, &t!("runs.form.before"), None, one, |ui| {
        let width = control_width(ui, FIELD);
        before_picker(ui, &mut config.before, make, width);
    });
    let (label, hint) = (t!("runs.form.several"), t!("runs.form.several.hint"));
    row(ui, &label, Some((&hint, pal().muted)), one, |ui| {
        toggle(ui, &mut config.allow_several, &label);
    });
}

/// The Make target to run first, keeping a target the Makefile no longer has.
fn before_picker(ui: &mut Ui, before: &mut String, targets: &[String], width: f32) {
    let none = t!("runs.form.no_make_target");
    let shown = if before.is_empty() {
        none.clone().into_owned()
    } else {
        format!("make {before}")
    };
    dropdown(ui, "run-before", &shown, width, |ui| {
        ui.selectable_value(before, String::new(), none);
        for target in targets {
            ui.selectable_value(before, target.clone(), format!("make {target}"));
        }
        if !before.is_empty() && !targets.contains(before) {
            let missing = before.clone();
            let label = t!("runs.form.missing_target", target = missing);
            ui.selectable_value(before, missing, label);
        }
    });
}

/// A kind of target, or a plugin, on the page with new targets.
struct KindCard {
    letters: String,
    name: String,
    text: String,
    /// It can be added now.
    bright: bool,
    /// Why it cannot be used, on the right.
    note: String,
    /// The text of the button, its full name and what it does.
    button: Option<(String, String, Action)>,
}

fn kind_card(plugin: &str, kind: &Kind) -> KindCard {
    let add = || {
        let action = Action::Add(plugin.to_owned(), Box::new(kind.clone()));
        let name = t!("targets.new.add_kind", name = kind.name).into_owned();
        (t!("targets.new.add").into_owned(), name, action)
    };
    KindCard {
        letters: kind.badge.clone(),
        name: kind.name.clone(),
        text: kind.description.clone(),
        bright: kind.unavailable.is_none(),
        note: kind.unavailable.clone().unwrap_or_default(),
        button: kind.unavailable.is_none().then(add),
    }
}

/// Cards in two columns, or in one when there is no room.
fn grid(ui: &mut Ui, cards: &[KindCard]) -> Option<Action> {
    const GAP: f32 = 8.0;
    let columns = if ui.available_width() < 620.0 { 1 } else { 2 };
    let width = (ui.available_width() - GAP * (columns as f32 - 1.0)) / columns as f32;
    let mut action = None;
    for cards in cards.chunks(columns) {
        let full = vec2(ui.available_width(), 70.0);
        let (line, _) = ui.allocate_exact_size(full, Sense::hover());
        for (index, card) in cards.iter().enumerate() {
            let left = line.left() + index as f32 * (width + GAP);
            let rect = Rect::from_min_size(pos2(left, line.top()), vec2(width, 70.0));
            action = card.show(ui, rect).or(action);
        }
        ui.add_space(12.0);
    }
    action
}

impl KindCard {
    fn show(&self, ui: &mut Ui, rect: Rect) -> Option<Action> {
        ui.painter().rect(
            rect,
            card::RADIUS,
            pal().rail,
            card::line(),
            egui::StrokeKind::Inside,
        );
        let square = Rect::from_min_size(rect.min + vec2(14.0, 15.0), vec2(40.0, 40.0));
        badge(ui, square, &self.letters, self.bright);
        let mut right = ui.new_child(
            UiBuilder::new()
                .id_salt(("kind", &self.name))
                .max_rect(rect.shrink2(vec2(12.0, 19.0)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        let mut action = None;
        if let Some((text, name, done)) = &self.button {
            let response = button(&mut right, text);
            let id = response.id;
            ui.ctx()
                .accesskit_node_builder(id, |node| node.set_label(name.clone()));
            if response.clicked() {
                action = Some(done.clone());
            }
        }
        let edge = right.min_rect().left().min(rect.right() - 12.0) - 10.0;
        let (font, small) = (FontId::proportional(13.0), FontId::proportional(12.0));
        let note = ui
            .painter()
            .layout_no_wrap(self.note.clone(), small.clone(), pal().muted);
        let left = rect.left() + 68.0;
        let at = pos2(rect.right() - 16.0 - note.size().x, rect.top() + 14.0);
        let name_width = if self.note.is_empty() {
            edge
        } else {
            at.x - 8.0
        } - left;
        ui.painter().galley(at, note, pal().muted);
        let ink = if self.bright { pal().ink } else { pal().muted };
        let at = pos2(left, rect.top() + 22.0);
        if self.bright {
            paint_semibold(ui, at, Align2::LEFT_CENTER, &self.name, font, ink);
        } else {
            let name = cut(ui, &self.name, font, name_width);
            let at = at - vec2(0.0, name.size().y / 2.0);
            ui.painter().galley_with_override_text_color(at, name, ink);
        }
        let text = cut(ui, &self.text, small, edge - left);
        let at = pos2(left, rect.top() + 45.0 - text.size().y / 2.0);
        let area = Rect::from_min_size(at, text.size());
        ui.painter()
            .galley_with_override_text_color(at, text, pal().muted);
        let response = ui.interact(
            area,
            ui.scope_id().with(("text", &self.name)),
            Sense::hover(),
        );
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &self.text));
        response.on_hover_text(&self.text);
        action
    }
}
