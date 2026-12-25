//! The page of a run target: the way a command takes, the settings that its plugin describes, and
//! the mapped paths.

use super::card::{Field, bare_row, card, control_width, dot, field, frame, glyph, link, row};
use super::editor::{Action, Editor, Page, PathDraft};
use super::view::{Header, Shared};
use crate::preferences::widgets::{button, dropdown};
use crate::run_targets::Target;
use crate::run_targets::engine::{Failure, StepState};
use crate::run_targets::plugins::Absence;
use crate::run_targets::session::Look;
use crate::{Color32, FontId, RichText, Stroke, Ui, pal};
use egui::{Align, Layout, Rect, Role, Sense, WidgetInfo, pos2, vec2};
use neruvik_plugin_api::targets::{Form, PathPair, Store, valid_project_path};
use neruvik_plugin_api::ui::{Control, ControlKind, Section};

/// The width of one field of a plugin, and of those that share a row.
const FIELD: f32 = 320.0;
const LAST: f32 = 300.0;
const SHORT: f32 = 110.0;
/// How long the person has to stop typing before the plugin hears of it.
const TYPING: f64 = 0.5;

/// A step on the way of a command.
struct Pill {
    name: String,
    detail: String,
    state: StepState,
}

impl Pill {
    fn color(&self) -> Color32 {
        match self.state {
            StepState::Ok(_) => pal().green,
            StepState::Failed(_) => pal().error,
            StepState::Checking => pal().amber,
            StepState::Unknown | StepState::Skipped => pal().muted,
        }
    }

    fn label(&self) -> String {
        let name = &self.name;
        match self.state {
            StepState::Ok(_) => t!("targets.state.ok", name = name),
            StepState::Failed(_) => t!("targets.state.failed", name = name),
            StepState::Checking => t!("targets.state.checking", name = name),
            StepState::Unknown | StepState::Skipped => t!("targets.state.unknown", name = name),
        }
        .into_owned()
    }

    fn show(&self, ui: &mut Ui) {
        let layout = |text: &str, size, ink| {
            let font = FontId::proportional(size);
            ui.painter().layout_no_wrap(text.to_owned(), font, ink)
        };
        let name = layout(&self.name, 13.0, pal().ink);
        let detail = layout(&self.detail, 12.0, pal().muted);
        let gap = if self.detail.is_empty() { 0.0 } else { 7.0 };
        let width = 25.0 + name.size().x + gap + detail.size().x + 11.0;
        let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
        let label = self.label();
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &label));
        let failed = matches!(self.state, StepState::Failed(_));
        let line = if failed { pal().error } else { pal().line };
        let stroke = Stroke::new(1.0_f32, line);
        ui.painter()
            .rect(rect, 15.0, pal().card, stroke, egui::StrokeKind::Inside);
        let middle = rect.center().y;
        dot(ui, pos2(rect.left() + 15.0, middle), self.color());
        let at = pos2(rect.left() + 25.0, middle - name.size().y / 2.0);
        let end = at.x + name.size().x + gap;
        ui.painter().galley(at, name, pal().ink);
        let at = pos2(end, middle - detail.size().y / 2.0);
        ui.painter().galley(at, detail, pal().muted);
        let text = match &self.state {
            StepState::Ok(detail) if !detail.is_empty() => detail.clone(),
            _ => label,
        };
        response.on_hover_text(text);
    }
}

fn arrow(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 30.0), Sense::hover());
    paint_arrow(ui, rect.center());
}

fn paint_arrow(ui: &Ui, center: egui::Pos2) {
    let stroke = Stroke::new(1.1_f32, pal().muted);
    let tip = center + vec2(4.5, 0.0);
    let painter = ui.painter();
    painter.line_segment([center - vec2(4.5, 0.0), tip], stroke);
    painter.line_segment([tip - vec2(3.0, 3.0), tip], stroke);
    painter.line_segment([tip - vec2(3.0, -3.0), tip], stroke);
}

/// What went wrong with a target, and what can be done about it.
struct Problem {
    text: String,
    link: Option<(String, Action)>,
}

impl Editor {
    pub(super) fn target_page(
        &mut self,
        ui: &mut Ui,
        id: &str,
        shared: &Shared<'_>,
    ) -> Option<Action> {
        let absence = {
            let target = self.target(id)?;
            shared.launcher.plugins.absence(&target.saved.plugin)
        };
        if absence.is_none() {
            let launcher = self.launcher(shared.launcher);
            self.session.open(id, || launcher, ui.ctx());
        }
        let kept = absence.is_some() || self.session.look(id).is_some_and(Look::unknown);
        let mut action = self.target_header(ui, id, kept);
        self.save_error(ui);
        action = self.steps_bar(ui, id, absence).or(action);
        if let Some(problem) = self.problem(id, absence, shared) {
            ui.add_space(10.0);
            action = problem_card(ui, &problem).or(action);
        }
        ui.add_space(14.0);
        if kept {
            self.kept_values(ui, id);
        } else {
            action = self.settings_card(ui, id).or(action);
        }
        self.paths_card(ui, id, shared, kept);
        action.or_else(|| self.typed(id, ui.ctx()))
    }

    /// The badge, the name that can be typed over, and the buttons.
    pub(super) fn target_header(&mut self, ui: &mut Ui, id: &str, kept: bool) -> Option<Action> {
        let target = self.target(id)?;
        let (name, letters) = (target.saved.name.clone(), self.letters(target));
        let form = self.session.look(id).and_then(|look| look.form.as_ref());
        let subtitle = if kept {
            t!("targets.kept").into_owned()
        } else {
            form.map_or_else(String::new, |form| form.summary.title.clone())
        };
        let mut action = None;
        let header = Header {
            crumbs: &[&t!("tools.runs"), &t!("targets.title"), &name],
            title: "",
            subtitle: &subtitle,
            badge: Some(&letters),
        };
        let place = header.show(ui, |ui| {
            if !kept || self.dirty() {
                action = self.save_buttons(ui, true);
            }
            if button(ui, &t!("runs.editor.delete")).clicked() {
                action = Some(Action::DeleteTarget(id.to_owned()));
            }
            let discard = self.unsaved(ui);
            action = action.take().or(discard);
        });
        let target = self.target_mut(id)?;
        let edit = egui::TextEdit::singleline(&mut target.saved.name)
            .font(FontId::proportional(20.0))
            .text_color(pal().ink)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .desired_width(place.width());
        // Drawn over the header, which has its room already.
        let mut over = ui.new_child(egui::UiBuilder::new().id_salt("name").max_rect(place));
        over.spacing_mut().interact_size.y = 0.0;
        let output = over.add(edit);
        if !output.has_focus() {
            // As heavy as the other titles.
            let title = super::view::cut(ui, &name, FontId::proportional(20.0), place.width());
            let at = output.rect.min + vec2(0.5, 0.0);
            ui.painter().galley(at, title, pal().ink);
        }
        let label = t!("targets.name").into_owned();
        ui.ctx()
            .accesskit_node_builder(output.id, |node| node.set_label(label));
        if output.has_focus() || output.hovered() {
            let color = if output.has_focus() {
                pal().accent
            } else {
                pal().line
            };
            let stroke = Stroke::new(1.0_f32, color);
            let below = place.bottom() + 1.0;
            ui.painter().hline(place.x_range(), below, stroke);
        }
        action
    }

    /// The steps from this computer to the target, with the state of each one.
    fn steps_bar(&self, ui: &mut Ui, id: &str, absence: Option<Absence>) -> Option<Action> {
        let look = self.session.look(id);
        let gone = absence.is_some();
        let mut pills: Vec<Pill> = self
            .way(id)
            .into_iter()
            .enumerate()
            .map(|(index, target)| self.pill(target, look, index, gone))
            .collect();
        pills.push(Pill {
            name: t!("targets.this_computer").into_owned(),
            detail: String::new(),
            state: StepState::Ok(String::new()),
        });
        let failed = gone || look.is_some_and(|look| look.failure().is_some());
        let mut action = None;
        frame(failed).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let area = ui.available_rect_before_wrap();
            let mut check = None;
            if !gone {
                let end = Rect::from_min_size(area.min, vec2(area.width() - 16.0, 46.0));
                let mut right = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(end)
                        .layout(Layout::right_to_left(Align::Center)),
                );
                check = self.check_link(&mut right, id, failed);
            }
            action = check;
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_max_width((area.width() - 180.0).max(200.0));
                    ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                    ui.spacing_mut().interact_size.y = 30.0;
                    ui.horizontal_wrapped(|ui| {
                        for (index, pill) in pills.iter().rev().enumerate() {
                            if index > 0 {
                                arrow(ui);
                            }
                            pill.show(ui);
                        }
                    });
                });
        });
        action
    }

    fn check_link(&self, ui: &mut Ui, id: &str, failed: bool) -> Option<Action> {
        let look = self.session.look(id);
        if look.is_some_and(Look::checking) {
            let note = RichText::new(t!("targets.checking"));
            ui.label(note.size(12.0).color(pal().muted));
            return None;
        }
        let text = if failed {
            t!("targets.check_again")
        } else {
            t!("targets.check")
        };
        link(ui, &text)
            .clicked()
            .then(|| Action::Check(id.to_owned()))
    }

    /// A step of the way, with its state from the check of the target that is shown.
    fn pill(&self, target: &Target, shown: Option<&Look>, index: usize, gone: bool) -> Pill {
        let kind = self.session.kind(target);
        let own = self
            .session
            .look(&target.saved.id)
            .and_then(|look| look.form.as_ref())
            .map_or("", |form| form.summary.step.as_str());
        let detail = if own.is_empty() {
            kind.map_or(&target.saved.kind_name, |kind| &kind.name)
        } else {
            own
        };
        let gone = gone || index == 0 && shown.is_some_and(Look::unknown);
        let state = if gone {
            StepState::Failed(Failure::Stopped)
        } else {
            shown.map_or(StepState::Unknown, |look| look.step(index))
        };
        Pill {
            name: target.saved.name.clone(),
            detail: detail.to_owned(),
            state,
        }
    }

    /// What is wrong, with the steps that were not checked because of it.
    fn problem(&self, id: &str, absence: Option<Absence>, shared: &Shared<'_>) -> Option<Problem> {
        let target = self.target(id)?;
        let plugins = &shared.launcher.plugins;
        if let Some(absence) = absence {
            let plugin = target.saved.plugin.clone();
            let offered = shared.offers.iter().any(|offer| offer.id == plugin);
            let link = match absence {
                Absence::Disabled => Some((t!("targets.enable"), Action::EnablePlugin(plugin))),
                Absence::Waiting => Some((t!("targets.allow_run"), Action::AllowPlugin(plugin))),
                Absence::Missing if offered => {
                    Some((t!("targets.install"), Action::InstallPlugin(plugin)))
                }
                Absence::Missing => None,
            };
            let problem = plugins.problem(&target.saved)?;
            return Some(Problem {
                text: t!("targets.not_run", problem = problem).into_owned(),
                link: link.map(|(text, action)| (text.into_owned(), action)),
            });
        }
        let look = self.session.look(id)?;
        let Failure::Failed {
            name,
            message,
            offer,
            ..
        } = look.failure()?
        else {
            return None;
        };
        let way = self.way(id);
        let skipped: Vec<&str> = way
            .iter()
            .enumerate()
            .filter(|(index, _)| look.step(*index) == StepState::Skipped)
            .map(|(_, target)| target.saved.name.as_str())
            .collect();
        let text = if look.unknown() {
            let end = if message.ends_with(['.', '!', '?']) {
                ""
            } else {
                "."
            };
            t!("targets.not_run", problem = format!("{message}{end}")).into_owned()
        } else if skipped.is_empty() {
            message.clone()
        } else {
            let names = skipped.join(", ");
            t!("targets.skipped", message = message, names = names).into_owned()
        };
        // The step that failed can be another target, with settings of its own.
        let other = way[1..].iter().find(|step| step.saved.name == *name);
        let link = match (other, offer) {
            (Some(other), _) => Some((
                t!("targets.open", name = name).into_owned(),
                Action::Open(Page::Target(other.saved.id.clone())),
            )),
            (None, Some(offer)) => Some((
                offer.label.clone(),
                Action::Form(id.to_owned(), offer.action.clone()),
            )),
            (None, None) => None,
        };
        Some(Problem { text, link })
    }

    /// The settings of a target whose plugin is not there: only to be read.
    fn kept_values(&self, ui: &mut Ui, id: &str) {
        let Some(target) = self.target(id) else {
            return;
        };
        let note = t!("targets.read_only");
        card(ui, &target.saved.kind_name, &note, |ui| {
            let mut values = target.settings();
            for field in &target.local.secrets {
                values.insert(field.clone(), "••••••••".into());
            }
            for (field, value) in &values {
                row(ui, field, None, 32.0, |ui| {
                    let text = RichText::new(value).monospace().size(13.0);
                    let label = egui::Label::new(text.color(pal().muted));
                    ui.add(label.truncate().selectable(true));
                });
            }
            if values.is_empty() {
                bare_row(ui, 48.0, |ui| {
                    ui.label(RichText::new(t!("targets.no_values")).color(pal().muted));
                });
            }
        });
    }

    /// The controls that the plugin describes, a row for each section.
    fn settings_card(&mut self, ui: &mut Ui, id: &str) -> Option<Action> {
        let target = self.target(id)?;
        let kind = self
            .session
            .kind(target)
            .map_or(&target.saved.kind_name, |kind| &kind.name)
            .clone();
        let look = self.session.look(id);
        let form = look.and_then(|look| look.form.clone());
        let loading = look.is_some_and(Look::loading);
        let note = if loading {
            t!("targets.loading_choices")
        } else {
            t!("targets.from_plugin", name = kind)
        };
        let mut action = None;
        card(ui, &kind, &note, |ui| {
            let Some((form, view)) = form
                .as_ref()
                .and_then(|form| Some((form, form.view.as_ref()?)))
            else {
                bare_row(ui, 48.0, |ui| {
                    ui.label(RichText::new(t!("targets.loading")).color(pal().muted));
                });
                return;
            };
            for section in &view.sections {
                let done = ui.push_id(&section.id, |ui| self.section(ui, id, form, section));
                action = done.inner.or(action.take());
            }
        });
        action
    }

    /// One row of the settings: the title of the section and its controls.
    fn section(&mut self, ui: &mut Ui, id: &str, form: &Form, section: &Section) -> Option<Action> {
        let height = section
            .controls
            .iter()
            .map(|control| match &control.kind {
                ControlKind::Text { rows, .. } if *rows > 1 => f32::from(*rows) * 16.0 + 16.0,
                _ => 32.0,
            })
            .fold(32.0, f32::max);
        let is_field = |control: &&Control| {
            matches!(
                control.kind,
                ControlKind::Text { .. } | ControlKind::Select { .. }
            )
        };
        let fields = section.controls.iter().filter(is_field).count();
        let last = section.controls.iter().rfind(is_field);
        let mut action = None;
        row(ui, &section.title, None, height, |ui| {
            // Laid out from the right, so the last one comes first.
            for control in section.controls.iter().rev() {
                let width = match (fields, last) {
                    (1, _) => FIELD,
                    (_, Some(last)) if last.id == control.id => LAST,
                    _ => SHORT,
                };
                let width = control_width(ui, width);
                let label = &section.title;
                let done = self.control(ui, (id, label), form, control, width);
                action = done.or(action.take());
            }
        });
        action
    }

    fn control(
        &mut self,
        ui: &mut Ui,
        (id, label): (&str, &str),
        form: &Form,
        control: &Control,
        width: f32,
    ) -> Option<Action> {
        let name = &control.id;
        let store = form.stores.get(name).copied().unwrap_or_default();
        match &control.kind {
            ControlKind::Text { hint, .. } if store == Store::Secret => {
                self.secret(ui, (id, name), (label, hint), width);
                None
            }
            ControlKind::Text {
                hint,
                rows,
                initial,
            } => {
                let mut value = self.value(id, name, initial);
                let style = if *rows > 1 { Field::Lines } else { Field::Code };
                let label = if label.is_empty() { name } else { label };
                if field(ui, &mut value, (width, hint, label), style).changed() {
                    self.set(id, name, value);
                    let now = ui.input(|input| input.time);
                    self.typing = Some((id.to_owned(), name.clone(), now));
                }
                None
            }
            ControlKind::Select { options, initial } => {
                let value = self.value(id, name, initial);
                let mut picked = None;
                dropdown(ui, name, &value, width, |ui| {
                    for option in options {
                        if ui.selectable_label(*option == value, option).clicked() {
                            picked = Some(option.clone());
                        }
                    }
                });
                let picked = picked.filter(|picked| *picked != value)?;
                self.set(id, name, picked);
                self.typing = None;
                Some(Action::Changed(id.to_owned(), name.clone()))
            }
            ControlKind::Button { label } => {
                let free = self.session.look(id).is_none_or(|look| !look.loading());
                let clicked = ui
                    .add_enabled_ui(free, |ui| button(ui, label))
                    .inner
                    .clicked();
                clicked.then(|| Action::Form(id.to_owned(), name.clone()))
            }
            // A form with these is refused before it gets here.
            ControlKind::Region { .. } | ControlKind::Tabs { .. } => None,
        }
    }

    fn value(&self, id: &str, name: &str, initial: &str) -> String {
        let settings = self.target(id).map(Target::settings);
        settings
            .and_then(|mut settings| settings.remove(name))
            .unwrap_or_else(|| initial.to_owned())
    }

    /// A secret can be typed and removed, but it is never shown.
    fn secret(
        &mut self,
        ui: &mut Ui,
        (id, name): (&str, &str),
        (label, hint): (&str, &str),
        width: f32,
    ) {
        let key = (id.to_owned(), name.to_owned());
        let saved = self
            .target(id)
            .is_some_and(|target| target.local.secrets.contains(name));
        let typed = self.typed.get(&key).cloned();
        let kept = saved && typed.is_none();
        let mut value = typed.unwrap_or_default();
        if kept {
            let remove = t!("targets.secret.clear", field = label);
            if glyph(ui, "×", &remove, false).clicked() {
                self.typed.insert(key.clone(), String::new());
            }
        }
        let hint = if kept {
            t!("targets.secret.set")
        } else {
            hint.into()
        };
        if field(ui, &mut value, (width, &hint, label), Field::Secret).changed() {
            if value.is_empty() && !saved {
                self.typed.remove(&key);
            } else {
                self.set(id, name, value);
            }
            let now = ui.input(|input| input.time);
            self.typing = Some((id.to_owned(), name.to_owned(), now));
        }
    }

    /// Tells the plugin about what was typed once the person stopped for a moment.
    fn typed(&mut self, id: &str, ctx: &egui::Context) -> Option<Action> {
        let (target, field, since) = self.typing.as_ref()?;
        let left = since + TYPING - ctx.input(|input| input.time);
        if target == id && left > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            return None;
        }
        let action = Action::Changed(target.clone(), field.clone());
        self.typing = None;
        Some(action)
    }

    /// The pairs of the same directory here and there.
    fn paths_card(&mut self, ui: &mut Ui, id: &str, shared: &Shared<'_>, kept: bool) {
        let Some(target) = self.target(id) else {
            return;
        };
        let pairs = target.saved.paths.clone();
        if kept && pairs.is_empty() {
            return;
        }
        let root = short_root(&shared.launcher.root);
        card(ui, &t!("targets.paths"), &t!("targets.paths.note"), |ui| {
            for (index, pair) in pairs.iter().enumerate() {
                let edited = self
                    .path
                    .as_ref()
                    .is_some_and(|path| path.index == Some(index));
                ui.push_id(index, |ui| {
                    if edited && !kept {
                        self.path_fields(ui, id);
                    } else {
                        self.path_row(ui, (id, index), pair, &root, kept);
                    }
                });
            }
            let adding = self.path.as_ref().is_some_and(|path| path.index.is_none());
            if adding && !kept {
                self.path_fields(ui, id);
            } else if !kept {
                bare_row(ui, 36.0, |ui| {
                    if link(ui, &t!("targets.paths.add")).clicked() {
                        self.path = Some(PathDraft {
                            index: None,
                            project: ".".into(),
                            target: String::new(),
                            refused: false,
                        });
                    }
                });
            }
        });
    }

    fn path_row(
        &mut self,
        ui: &mut Ui,
        (id, index): (&str, usize),
        pair: &PathPair,
        root: &str,
        kept: bool,
    ) {
        let project = match pair.project.trim_end_matches('/') {
            "" | "." => root.to_owned(),
            inside => format!("{root}/{inside}"),
        };
        bare_row(ui, 36.0, |ui| {
            let rect = ui.max_rect();
            let half = rect.left() + rect.width() * 0.4;
            let sense = if kept { Sense::hover() } else { Sense::click() };
            let texts = Rect::from_min_max(rect.min, pos2(rect.right() - 170.0, rect.bottom()));
            let response = ui.interact(texts, ui.scope_id().with("path"), sense);
            let label = t!("targets.paths.edit", path = pair.target);
            response.widget_info(|| WidgetInfo::labeled(Role::Button, !kept, &label));
            let ink = if response.hovered() && !kept {
                pal().accent
            } else {
                pal().ink
            };
            let font = FontId::monospace(13.0);
            for (text, left, right) in [
                (&project, rect.left(), half - 8.0),
                (&pair.target, half + 30.0, texts.right()),
            ] {
                let galley = super::view::cut(ui, text, font.clone(), right - left);
                let at = pos2(left, rect.center().y - galley.size().y / 2.0);
                ui.painter()
                    .galley_with_override_text_color(at, galley, ink);
            }
            paint_arrow(ui, pos2(half + 7.0, rect.center().y));
            if response.clicked() {
                self.path = Some(PathDraft {
                    index: Some(index),
                    project: pair.project.clone(),
                    target: pair.target.clone(),
                    refused: false,
                });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let remove = t!("targets.paths.remove", path = pair.target);
                if !kept && glyph(ui, "×", &remove, false).clicked() {
                    self.path = None;
                    if let Some(target) = self.target_mut(id) {
                        target.saved.paths.remove(index);
                    }
                }
                let origin = if pair.origin.is_empty() {
                    t!("targets.paths.by_hand").into_owned()
                } else {
                    pair.origin.clone()
                };
                let origin = RichText::new(origin).size(12.0).color(pal().muted);
                ui.add(egui::Label::new(origin).truncate());
            });
        });
    }

    fn path_fields(&mut self, ui: &mut Ui, id: &str) {
        let Some(mut draft) = self.path.take() else {
            return;
        };
        let (mut done, mut cancel) = (false, false);
        bare_row(ui, 48.0, |ui| {
            let width = (ui.available_width() - 190.0) / 2.0;
            let project = t!("targets.paths.project");
            let text = &mut draft.project;
            field(ui, text, (width, &project, &project), Field::Code);
            let target = t!("targets.paths.target");
            let text = &mut draft.target;
            let typed = field(ui, text, (width, &target, &target), Field::Code);
            let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
            done = typed.lost_focus() && enter;
            done |= button(ui, &t!("targets.paths.done")).clicked();
            cancel = link(ui, &t!("common.cancel")).clicked();
        });
        if draft.refused {
            bare_row(ui, 32.0, |ui| {
                let text = RichText::new(t!("targets.paths.error"));
                ui.label(text.size(12.0).color(pal().error));
            });
        }
        if cancel {
            return;
        }
        if done {
            let (project, target) = (draft.project.trim(), draft.target.trim());
            let drive = target.as_bytes().get(1) == Some(&b':');
            if valid_project_path(project) && (target.starts_with('/') || drive) {
                let pair = PathPair {
                    project: if project.is_empty() { "." } else { project }.into(),
                    target: target.into(),
                    origin: String::new(),
                };
                if let Some(target) = self.target_mut(id) {
                    let paths = &mut target.saved.paths;
                    match draft.index.and_then(|index| paths.get_mut(index)) {
                        Some(old) => *old = pair,
                        None => paths.push(pair),
                    }
                }
                return;
            }
            draft.refused = true;
        }
        self.path = Some(draft);
    }
}

/// The project's directory with `~` for the home directory.
fn short_root(root: &std::path::Path) -> String {
    let home = std::env::home_dir().filter(|home| !home.as_os_str().is_empty());
    match home.and_then(|home| {
        root.strip_prefix(home)
            .ok()
            .map(std::path::Path::to_path_buf)
    }) {
        Some(inside) => format!("~/{}", inside.display()),
        None => root.display().to_string(),
    }
}

fn problem_card(ui: &mut Ui, problem: &Problem) -> Option<Action> {
    let mut action = None;
    frame(true).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(16, 10))
            .show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 18.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let (mark, _) = ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
                    dot(ui, mark.center(), pal().error);
                    ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                        if let Some((text, done)) = &problem.link
                            && link(ui, text).clicked()
                        {
                            action = Some(done.clone());
                        }
                        ui.with_layout(Layout::left_to_right(Align::TOP), |ui| {
                            let text = RichText::new(&problem.text).size(12.0);
                            ui.add(egui::Label::new(text.color(pal().ink)).wrap());
                        });
                    });
                });
            });
    });
    action
}
