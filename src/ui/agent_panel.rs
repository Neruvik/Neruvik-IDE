use super::editor::{editor_selection, view_id};
use crate::button::{ActionButton, IconButton, focus_ring};
use crate::card::Card;
use crate::chip::Chip;
use crate::chrome::paint_icon;
use crate::drop_down::DropDown;
use crate::menu;
use crate::message::Message;
use crate::section::SectionHeader;
use crate::tabs::{self, TabStrip};
use crate::theme::{control, radius};
use crate::tool_windows::Panel;
use crate::ui::menu_icons::{self, MenuIcon};
use crate::{
    AgentTurn, App, Attachment, Context, Frame, Key, RichText, Stroke, Ui, agent, byte_at,
    language, name, pal, proposal, recipes, usage,
};

/// The mode beside the message: with the other buttons it stays in one row of a panel of the
/// usual width.
const MODE_WIDTH: f32 = 108.0;

/// What the Plan mode adds to the request.
fn plan_request() -> String {
    format!(
        "Lay out the work plan as a numbered list of steps: what to change and in which files, and how to check it. Do not change any files. Write the plan in {}.",
        crate::i18n::answer_language()
    )
}

impl App {
    pub(super) fn agent_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let tab = self.agent_header(ui);
        tabs::panel(ui, tab, |ui| {
            if !self.agent_activity {
                self.agent_composer(ui, ctx);
            }
            Frame::new().inner_margin(14.0).show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(if self.agent_activity {
                        "agent-activity"
                    } else {
                        "agent-chat"
                    })
                    .stick_to_bottom(!self.agent_activity)
                    .show(ui, |ui| {
                        if self.agent_activity {
                            activity(ui, &self.agent_turns, &self.usage_today);
                        } else {
                            self.chat(ui, ctx);
                        }
                    });
            });
        });
    }

    /// Title, agent picker, new conversation and hide, then the Chat and Activity tabs. The ID
    /// of the selected one.
    fn agent_header(&mut self, ui: &mut Ui) -> egui::Id {
        // A cheap handle clone, so the closures below can borrow self mutably.
        let atlas = self.icon_atlas.clone();
        let atlas = atlas.as_ref();
        Frame::new()
            .inner_margin(egui::Margin::symmetric(15, 9))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (icon, _) =
                        ui.allocate_exact_size(egui::vec2(27.0, 27.0), egui::Sense::hover());
                    ui.painter().rect_filled(icon, 11.0, pal().active);
                    paint_icon(ui, atlas, 7, icon.center(), 16.0, pal().accent);
                    ui.label(RichText::new("Agent").strong().size(15.0));
                    ui.add_space(6.0);
                    let picker_width = (ui.available_width() - 96.0).clamp(75.0, 150.0);
                    self.agent_picker(ui, picker_width);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if !self.preferences.agent_in_tab {
                            self.panel_buttons(ui, Panel::Agent, &t!("agent_panel.hide"));
                        }
                        if ui
                            .add(IconButton::new(MenuIcon::Plus, t!("agent_panel.new_chat")))
                            .clicked()
                        {
                            self.agent_session += 1;
                            self.agent_chips.clear();
                            self.attachment = None;
                            self.agent_activity = false;
                        }
                    });
                });
            });
        let tabs = [
            (false, t!("agent_panel.tab_chat")),
            (true, t!("agent_panel.tab_activity")),
        ];
        TabStrip::new("Agent", tabs)
            .inset(6.0)
            .show(ui, &mut self.agent_activity)
            .selected
    }

    /// The turns of the current conversation, then the agent's work and proposal to review.
    fn chat(&mut self, ui: &mut Ui, ctx: &Context) {
        let session = self.agent_session;
        if self.agent_turns.iter().all(|turn| turn.session != session) && self.proposal.is_none() {
            ui.add_space(7.0);
            ui.label(RichText::new(t!("agent_panel.intro")).color(pal().muted));
            self.trust_notice(ui);
            if self.workspace.is_some() && self.views.map.is_none() {
                ui.add_space(10.0);
                ui.label(RichText::new(t!("agent_panel.first_time")).strong());
                if ui
                    .add_enabled(
                        self.agent_job.is_none(),
                        ActionButton::secondary(t!("agent_panel.generate_map")).toolbar(),
                    )
                    .on_hover_text(t!("agent_panel.generate_map.tooltip"))
                    .clicked()
                {
                    self.views.map_open = true;
                    self.generate_map(ctx);
                }
            }
        }
        let turns: Vec<_> = self
            .agent_turns
            .iter()
            .filter(|turn| turn.session == session)
            .collect();
        let recent_from = turns.len().saturating_sub(RECENT_TURNS);
        for (at, turn) in turns.into_iter().enumerate() {
            if at < recent_from {
                // Older turns are only laid out when opened.
                let title = turn.prompt.lines().next().unwrap_or_default();
                let title: String = title.chars().take(90).collect();
                let older = ("older-turn", session, at);
                SectionHeader::new(title).fold(ui, older, false, |ui| chat_turn(ui, turn));
            } else {
                chat_turn(ui, turn);
            }
        }
        self.work_card(ui);
        self.proposal_card(ui, ctx);
    }

    /// The project's own Claude settings stay off until the person trusts the project.
    fn trust_notice(&mut self, ui: &mut Ui) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        if workspace.trust.claude_settings || !workspace.claude_settings {
            return;
        }
        ui.add_space(10.0);
        let trust = Message::info(t!("agent_panel.trust_notice"))
            .action(ActionButton::secondary(t!("agent_panel.trust_button")))
            .draw(ui)
            .map(|trust| trust.on_hover_text(t!("agent_panel.trust_button.tooltip")));
        if trust.is_some_and(|trust| trust.clicked()) {
            if let Some(workspace) = &mut self.workspace {
                workspace.trust.claude_settings = true;
            }
            self.save_trust();
        }
    }

    fn agent_composer(&mut self, ui: &mut Ui, ctx: &Context) {
        egui::Panel::bottom("agent-input")
            .frame(Frame::new().inner_margin(egui::Margin::symmetric(12, 10)))
            .show_separator_line(false)
            .show(ui, |ui| {
                let prompt_id = egui::Id::unique("agent-prompt");
                let mut composer = Frame::new()
                    .fill(pal().card)
                    .corner_radius(14)
                    .stroke(Stroke::new(1.0_f32, pal().line))
                    .inner_margin(8)
                    .begin(ui);
                composer.content_ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    self.composer_queue(ui);
                    self.composer_context(ui);
                    self.composer_images(ui);
                    let focused = ui.memory(|memory| memory.has_focus(prompt_id));
                    if focused && crate::images::paste_pressed(ctx) {
                        self.paste_key_image();
                    }
                    let submit = focused
                        && ui.input_mut(|input| {
                            input.consume_key(egui::Modifiers::NONE, Key::Enter)
                        });
                    if submit {
                        // While the agent works, the message joins the queue.
                        self.send_agent(ctx);
                    }
                    self.recipe_suggestions(ui, prompt_id);
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "the frame of the message is around its buttons too"
                    )]
                    let edit = egui::TextEdit::multiline(&mut self.prompt)
                        .id(prompt_id)
                        .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 2)))
                        .desired_rows(2)
                        .min_size(egui::vec2(0.0, 46.0))
                        .desired_width(f32::INFINITY)
                        .hint_text(self.agent_mode.hint());
                    ui.add(edit);
                    self.composer_actions(ui, ctx);
                });
                if ui.memory(|memory| memory.has_focus(prompt_id)) {
                    composer.frame.stroke.color = pal().accent_line;
                }
                composer.end(ui);
                ui.add_space(6.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} · {}{}",
                            self.engine_label,
                            self.agent_mode.footer(),
                            if self.usage_today.runs > 0 {
                                t!(
                                    "agent_panel.today_cost",
                                    cost = usage::dollars(self.usage_today.cost)
                                )
                                .into_owned()
                            } else {
                                String::new()
                            }
                        ))
                        .size(11.0)
                        .color(pal().muted),
                    );
                });
            });
    }

    /// The attached fragment and the context chips above the prompt, each removable.
    fn composer_context(&mut self, ui: &mut Ui) {
        if let Some(attachment) = &self.attachment {
            let summary = if attachment.database {
                format!("MySQL · {}", attachment.path.display())
            } else {
                format!(
                    "{} · {}–{}",
                    name(&attachment.path),
                    attachment.first_line,
                    attachment.last_line
                )
            };
            let mut chip = Chip::new(summary, t!("agent_panel.detach"));
            if attachment.database {
                chip = chip.hint(attachment.text.chars().take(350).collect::<String>());
            }
            if chip.show(ui) {
                self.attachment = None;
            }
        }
        let mut remove = None;
        if !self.agent_chips.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (index, chip) in self.agent_chips.iter().enumerate() {
                    if context_chip(ui, chip) {
                        remove = Some(index);
                    }
                }
            });
        }
        if let Some(index) = remove {
            self.agent_chips.remove(index);
        }
    }

    /// While the prompt is `/` and part of a name, the recipes that match; a click
    /// puts the call in the prompt.
    fn recipe_suggestions(&mut self, ui: &mut Ui, prompt_id: egui::Id) {
        let Some(typed) = typed_recipe(&self.prompt) else {
            return;
        };
        let matches: Vec<(String, String, agent::Mode)> = matching_recipes(self.recipes(), &typed)
            .map(|recipe| (recipe.name.clone(), recipe.title.clone(), recipe.mode))
            .collect();
        if matches.is_empty() {
            ui.label(
                RichText::new(t!("agent_panel.no_recipe"))
                    .size(12.0)
                    .color(pal().muted),
            );
            return;
        }
        let mut chosen = None;
        for (name, title, mode) in &matches {
            let response =
                ui.add(ActionButton::quiet(format!("/{name}  {title}  · {}", mode.title())).row());
            if response.clicked() {
                chosen = Some(name.clone());
            }
        }
        if let Some(name) = chosen {
            self.prompt = format!("/{name} ");
            let mut state = egui::TextEdit::load_state(ui.ctx(), prompt_id).unwrap_or_default();
            let end = egui::text::CCursor::new(self.prompt.chars().count());
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ui.ctx(), prompt_id);
            ui.memory_mut(|memory| memory.request_focus(prompt_id));
        }
    }

    /// The recipes menu: call one, or write a new one.
    fn recipe_menu(&mut self, ui: &mut Ui) {
        let recipes: Vec<(String, String)> = self
            .recipes()
            .iter()
            .map(|recipe| (recipe.name.clone(), recipe.title.clone()))
            .collect();
        let mut chosen = None;
        let mut create = false;
        let recipes_menu = ActionButton::secondary(t!("agent_panel.recipes")).toolbar();
        let opener = recipes_menu.menu(ui, |ui| {
            for (name, title) in &recipes {
                if menu::item(ui, format!("/{name} · {title}")).clicked() {
                    chosen = Some(name.clone());
                    ui.close();
                }
            }
            ui.separator();
            if menu::item(ui, t!("agent_panel.new_recipe"))
                .on_hover_text(t!("agent_panel.new_recipe.tooltip"))
                .clicked()
            {
                create = true;
                ui.close();
            }
        });
        opener.on_hover_text(t!("agent_panel.recipes.tooltip"));
        if let Some(name) = chosen {
            self.prompt = format!("/{name} ");
            ui.memory_mut(|memory| memory.request_focus(egui::Id::unique("agent-prompt")));
        }
        if create {
            self.new_recipe();
        }
    }

    fn composer_actions(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
            self.composer_submit(ui, ctx);
            let wrapped = egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true);
            let row = egui::vec2(ui.available_width(), control::TOOLBAR);
            ui.allocate_ui_with_layout(row, wrapped, |ui| {
                self.composer_context_menu(ui, ctx);
                let modes = agent::Mode::ALL.map(|mode| (mode, mode.title()));
                DropDown::new(t!("agent.mode"), modes)
                    .toolbar()
                    .width(MODE_WIDTH)
                    .show(ui, &mut self.agent_mode);
                if self.workspace.is_some() {
                    self.recipe_menu(ui);
                }
            });
        });
    }

    fn composer_context_menu(&mut self, ui: &mut Ui, ctx: &Context) {
        let attached = |id| self.agent_chips.iter().any(|chip| chip.is_output_of(id));
        let tabs = self.execution.runs.tabs().iter();
        let outputs: Vec<_> = tabs
            .filter(|tab| !tab.console.log().trim().is_empty() && !attached(tab.id))
            .map(|tab| (tab.id, tab.title()))
            .collect();
        ui.add_enabled_ui(self.workspace.is_some(), |ui| {
            let opener = ui.add(IconButton::new(MenuIcon::Plus, t!("agent_panel.context")));
            egui::Popup::menu(&opener).show(|ui| {
                if menu::item(ui, t!("agent_panel.paste_image"))
                    .on_hover_text(t!("agent_panel.paste_image.tooltip"))
                    .clicked()
                {
                    self.paste_image();
                    ui.close();
                }
                if menu::item(ui, t!("agent_panel.attach_image")).clicked() {
                    self.pick_images();
                    ui.close();
                }
                if let Some(index) = self.active {
                    if menu::item(ui, t!("agent_panel.attach_selection")).clicked() {
                        self.attach_editor(ctx, index);
                        ui.close();
                    }
                    let file = agent::Chip::File(self.tabs[index].relative.clone());
                    if !self.agent_chips.contains(&file)
                        && menu::item(ui, t!("agent_panel.attach_file")).clicked()
                    {
                        self.agent_chips.push(file);
                        ui.close();
                    }
                }
                for (run, name) in outputs {
                    let label = t!("agent_panel.attach_output", name = name);
                    if menu::item(ui, label).clicked() {
                        self.agent_chips.push(agent::Chip::Output {
                            run,
                            name,
                            kept: None,
                        });
                        ui.close();
                    }
                }
            });
        });
    }

    fn composer_submit(&mut self, ui: &mut Ui, ctx: &Context) {
        #[expect(
            clippy::disallowed_methods,
            reason = "the design has no primary button with only an icon"
        )]
        let send = egui::Button::new("")
            .small()
            .min_size(egui::Vec2::splat(control::TOOLBAR));
        if self.agent_job.is_some() {
            if ui
                .add(ActionButton::secondary(t!("agent_panel.stop")).toolbar())
                .clicked()
            {
                self.stop_agent(ctx);
            }
            if ui
                .add_enabled(
                    !self.prompt.trim().is_empty(),
                    ActionButton::secondary(t!("agent_panel.queue")).toolbar(),
                )
                .on_hover_text(t!("agent_panel.queue.tooltip"))
                .clicked()
            {
                self.send_agent(ctx);
            }
        } else {
            let ready = !self.prompt.trim().is_empty() && self.workspace.is_some();
            let response = ui.add_enabled(ready, crate::theme::primary(send));
            let name = t!("agent_panel.send");
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, ready, name.as_ref())
            });
            let alpha = if ready { 1.0 } else { control::DISABLED };
            let icon = egui::Vec2::splat(control::ICON);
            let square = egui::Rect::from_center_size(response.rect.center(), icon);
            let ink = pal().on_accent.gamma_multiply(alpha);
            menu_icons::paint(ui, square, MenuIcon::ArrowUp, ink);
            focus_ring(ui, &response, radius::CONTROL);
            let tip = t!("agent_panel.send.tooltip");
            if response.on_hover_text(tip).clicked() {
                self.send_agent(ctx);
            }
        }
    }

    fn stop_agent(&mut self, ctx: &Context) {
        self.agent_job = None;
        self.fix = None;
        self.permission = None;
        self.queue_paused = !self.agent_queue.is_empty();
        if let Some(turn) = self.agent_turns.last_mut() {
            turn.result = Some(crate::workspace::JobResult::Failed(
                t!("job.stopped_sentence").into_owned(),
            ));
        }
        self.review_work(ctx, false);
    }

    pub(super) fn attach_editor(&mut self, ctx: &Context, index: usize) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let tab = &self.tabs[index];
        let id = view_id(Some(workspace.root()), tab);
        let selection =
            editor_selection(ctx, id, &tab.view.folds).filter(|(anchor, head)| anchor != head);
        let Some((anchor, head)) = selection else {
            self.status = t!("agent_panel.select_code").into_owned();
            return;
        };
        let (start, end) = (anchor.min(head), anchor.max(head));
        let fragment = &tab.text[byte_at(&tab.text, start)..byte_at(&tab.text, end)];
        let text: String = fragment.chars().take(12_000).collect();
        let first_line = language::position(&tab.text, start).line + 1;
        let last_line = first_line + text.bytes().filter(|byte| *byte == b'\n').count();
        self.attachment = Some(Attachment {
            path: tab.relative.clone(),
            text,
            first_line,
            last_line,
            database: false,
        });
        self.panels.show(crate::tool_windows::Panel::Agent);
        self.agent_activity = false;
    }

    /// Send what is in the composer, or queue it while the agent is busy.
    pub(crate) fn send_agent(&mut self, ctx: &Context) {
        if self.workspace.is_none() || self.prompt.trim().is_empty() {
            return;
        }
        let item = agent::Queued {
            prompt: std::mem::take(&mut self.prompt),
            mode: self.agent_mode,
            images: std::mem::take(&mut self.agent_images),
            attachment: self.attachment.take(),
        };
        if self.agent_job.is_some() || self.work_job.is_some() {
            self.agent_queue.push(item);
            return;
        }
        if let Err(item) = self.send_prompt(item, ctx) {
            self.restore_composer(*item);
        }
    }

    /// The oldest queued message, once the agent is free and nothing waits for review.
    pub(crate) fn send_queued(&mut self, ctx: &Context) {
        let review = self
            .work
            .as_ref()
            .is_some_and(|work| !work.changes.is_empty());
        if self.agent_queue.is_empty()
            || self.queue_paused
            || self.agent_job.is_some()
            || self.work_job.is_some()
            || self.fix.is_some()
            || self.proposal.is_some()
            || review
        {
            return;
        }
        let item = self.agent_queue.remove(0);
        if let Err(item) = self.send_prompt(item, ctx) {
            // Back in the composer, so a failure does not repeat every frame.
            self.restore_composer(*item);
        }
    }

    pub(crate) fn restore_composer(&mut self, item: agent::Queued) {
        if !self.prompt.trim().is_empty() {
            // The composer is taken: the queue waits, or it would retry every frame.
            self.agent_queue.insert(0, item);
            self.queue_paused = true;
            return;
        }
        self.prompt = item.prompt;
        self.agent_mode = item.mode;
        self.agent_images = item.images;
        self.attachment = item.attachment;
    }

    /// Start the Execute mode on one message. The snapshot is taken on a worker thread, and
    /// the message returns to the composer from there if the agent cannot start.
    fn send_execute(
        &mut self,
        item: agent::Queued,
        request: &str,
        ctx: &Context,
    ) -> Result<(), Box<agent::Queued>> {
        let label = item.prompt.clone();
        let followup = agent::Followup::Prompt(Box::new(item));
        self.start_work(label, request, followup, ctx)
            .map_err(|followup| match followup {
                agent::Followup::Prompt(item) => item,
                _ => unreachable!("start_work hands back the follow-up it was given"),
            })
    }

    /// Start the agent on one message; the message comes back when it could not start.
    fn send_prompt(
        &mut self,
        item: agent::Queued,
        ctx: &Context,
    ) -> Result<(), Box<agent::Queued>> {
        let (body, mode) = match self.expand_recipe(&item.prompt, ctx) {
            None => (item.prompt.clone(), item.mode),
            Some(Ok(expanded)) => expanded,
            Some(Err(error)) => {
                self.status = error;
                return Err(Box::new(item));
            }
        };
        let context = agent::context(&self.agent_chips, |run| {
            Some(self.execution.runs.tab(run)?.console.log())
        });
        let engine = self
            .workspace
            .as_ref()
            .and_then(|workspace| agent::choose(&workspace.settings.agent).ok())
            .map_or("", agent::Engine::name);
        let history = agent::conversation(&self.agent_turns, self.agent_session, engine);
        let request = item.attachment.as_ref().map_or_else(
            || body.clone(),
            |attachment| {
                if attachment.database {
                    format!(
                        "{body}\n\nMySQL context for {}:\n{}",
                        attachment.path.display(),
                        attachment.text
                    )
                } else {
                    format!(
                        "{body}\n\nSelection from {} (lines {}-{}):\n{}",
                        attachment.path.display(),
                        attachment.first_line,
                        attachment.last_line,
                        attachment.text
                    )
                }
            },
        );
        let request = format!("{history}{request}{context}");
        self.outgoing_images = item.images.clone();
        let started = match mode {
            agent::Mode::Execute => return self.send_execute(item, &request, ctx),
            agent::Mode::Ask => self.start_agent(
                item.prompt.clone(),
                request,
                agent::Access::Read,
                agent::Purpose::Chat,
                ctx,
            ),
            agent::Mode::Plan => self.start_agent(
                item.prompt.clone(),
                format!("{request}\n\n{}", plan_request()),
                agent::Access::Read,
                agent::Purpose::Steps,
                ctx,
            ),
            agent::Mode::Propose => self.start_agent(
                item.prompt.clone(),
                proposal::prompt(&request),
                agent::Access::Read,
                agent::Purpose::Propose(request),
                ctx,
            ),
        };
        // Pictures the agent did not take must not ride along with the next job.
        self.outgoing_images.clear();
        if !started {
            return Err(Box::new(item));
        }
        if let Some(turn) = self.agent_turns.last_mut() {
            turn.attachment = item.attachment.map(|attachment| attachment.path);
        }
        Ok(())
    }
}

/// The part of a recipe name typed after the slash, lowercase, while the prompt is
/// only `/` and that part.
fn typed_recipe(prompt: &str) -> Option<String> {
    prompt
        .strip_prefix('/')
        .filter(|name| !name.contains(char::is_whitespace))
        .map(str::to_lowercase)
}

/// At most eight recipes whose name starts with `typed` (lowercase) or whose title
/// contains it, ignoring case.
fn matching_recipes<'a>(
    recipes: &'a [recipes::Recipe],
    typed: &'a str,
) -> impl Iterator<Item = &'a recipes::Recipe> {
    recipes
        .iter()
        .filter(move |recipe| {
            recipe.name.to_lowercase().starts_with(typed)
                || recipe.title.to_lowercase().contains(typed)
        })
        .take(8)
}

/// Every agent run, newest first: prompt, engine, access and outcome.
fn activity(ui: &mut Ui, turns: &[AgentTurn], today: &usage::Usage) {
    if today.runs > 0 {
        ui.label(
            RichText::new(t!("agent_panel.today_in_project", usage = today.label()))
                .strong()
                .color(pal().accent),
        );
        ui.add_space(10.0);
    }
    if turns.is_empty() {
        ui.label(RichText::new(t!("agent_panel.no_runs")).color(pal().muted));
    }
    for turn in turns.iter().rev() {
        ui.label(RichText::new(&turn.prompt).strong());
        let access = match turn.access {
            agent::Access::Edit => t!("agent_panel.access_edit"),
            agent::Access::Execute => t!("agent_panel.access_execute"),
            agent::Access::Read => t!("agent_panel.access_read"),
        };
        let cost = turn
            .usage
            .map_or_else(String::new, |usage| format!(" · {}", usage.label()));
        ui.label(
            RichText::new(format!("{} · {access}{cost}", turn.engine))
                .size(11.5)
                .color(pal().muted),
        );
        let outcome = turn.result.as_ref().map_or_else(
            || t!("agent_panel.running").into_owned(),
            |status| {
                if status.success() {
                    t!("agent_panel.finished").into_owned()
                } else {
                    status.to_string()
                }
            },
        );
        ui.label(RichText::new(outcome).color(pal().muted));
        if let Some(path) = &turn.attachment {
            ui.label(
                RichText::new(path.display().to_string())
                    .monospace()
                    .small(),
            );
        }
        ui.add_space(12.0);
    }
}

/// One question and the agent's answer, with its steps and any failure.
/// Turns of a conversation drawn in full; earlier ones start collapsed.
const RECENT_TURNS: usize = 20;

fn chat_turn(ui: &mut Ui, turn: &AgentTurn) {
    let proposal = matches!(
        turn.purpose,
        agent::Purpose::Propose(_) | agent::Purpose::Annotate
    );
    ui.add_space(7.0);
    Card::new().dense().frame().show(ui, |ui| {
        ui.add(egui::Label::new(&turn.prompt).selectable(true).wrap());
        if turn.images > 0 {
            ui.label(
                RichText::new(t!("agent_panel.images", n = turn.images))
                    .size(11.5)
                    .color(pal().muted),
            );
        }
    });
    ui.add_space(15.0);
    ui.label(RichText::new(turn.engine).strong());
    ui.add_space(5.0);
    if !turn.steps.is_empty() {
        steps(ui, turn);
        ui.add_space(5.0);
    }
    if proposal {
        // The proposal card below shows the result.
        if turn.result.is_none() {
            let text = if turn.purpose == agent::Purpose::Annotate {
                t!("agent_panel.annotating")
            } else {
                t!("agent_panel.proposing")
            };
            ui.label(RichText::new(text).color(pal().muted));
        } else if turn.purpose == agent::Purpose::Annotate {
            ui.label(RichText::new(t!("agent_panel.descriptions_in_review")).color(pal().muted));
        }
    } else if !turn.answer.is_empty() {
        ui.add(egui::Label::new(turn.answer.trim()).selectable(true).wrap());
    }
    if turn.result.is_none() {
        ui.spinner();
    }
    if let Some(usage) = turn.usage {
        ui.add_space(4.0);
        ui.label(RichText::new(usage.label()).size(11.0).color(pal().muted))
            .on_hover_text(t!(
                "agent_panel.tokens_in_out",
                input = usage.input,
                output = usage.output
            ));
    }
    if let Some(status) = turn.result.as_ref().filter(|status| !status.success()) {
        ui.add_space(4.0);
        let message = if turn.answer.contains("Not logged in") {
            let help = if turn.engine == "Codex" {
                t!("agent_panel.codex_login")
            } else {
                t!("agent_panel.claude_login", engine = turn.engine)
            };
            Message::warning(help).title(status.to_string())
        } else {
            Message::warning(status.to_string())
        };
        message.show(ui);
    }
    ui.add_space(14.0);
}

/// The files the agent read and changed and the commands it ran: the latest six while it
/// works, all of them, collapsed, once it is done.
fn steps(ui: &mut Ui, turn: &AgentTurn) {
    let running = turn.result.is_none();
    let shown = if running {
        &turn.steps[turn.steps.len().saturating_sub(6)..]
    } else {
        &turn.steps[..]
    };
    let id = ("agent-steps", turn.prompt.as_str(), turn.steps.len().min(1));
    SectionHeader::new(t!("agent_panel.steps"))
        .count(turn.steps.len())
        .fold(ui, id, running, |ui| {
            for step in shown {
                ui.add(
                    egui::Label::new(
                        RichText::new(step)
                            .monospace()
                            .size(11.5)
                            .color(pal().muted),
                    )
                    .truncate(),
                );
            }
        });
}

/// A file or output in the agent's context; true when it was removed.
fn context_chip(ui: &mut Ui, chip: &agent::Chip) -> bool {
    let label = match chip {
        agent::Chip::File(path) => name(path),
        agent::Chip::Output { name, .. } => t!("agent_panel.output", name = name).into_owned(),
    };
    let remove = t!("agent_panel.remove_context.name", name = label).into_owned();
    Chip::new(label, remove)
        .hint(t!("agent_panel.remove_context"))
        .show(ui)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(name: &str, title: &str) -> recipes::Recipe {
        recipes::Recipe {
            name: name.into(),
            title: title.into(),
            mode: agent::Mode::Ask,
            body: String::new(),
            path: None,
        }
    }

    #[test]
    fn a_recipe_is_typed_only_while_the_prompt_is_a_bare_call() {
        assert_eq!(typed_recipe("/Rev").as_deref(), Some("rev"));
        assert_eq!(typed_recipe("/").as_deref(), Some(""));
        assert_eq!(typed_recipe("/review src/lib.rs"), None);
        assert_eq!(typed_recipe("review"), None);
        assert_eq!(typed_recipe(""), None);
    }

    #[test]
    fn recipes_match_by_name_prefix_or_title() {
        let list = [
            recipe("review", "Review the changes"),
            recipe("tests", "Write tests"),
            recipe("explain", "Explain a review comment"),
            recipe("Deploy", "Ship the build"),
        ];
        let names = |typed: &str| -> Vec<String> {
            matching_recipes(&list, typed)
                .map(|recipe| recipe.name.clone())
                .collect()
        };
        assert_eq!(names("rev"), ["review", "explain"]);
        assert_eq!(names("write"), ["tests"]);
        assert_eq!(names("view"), ["review", "explain"]);
        assert_eq!(names("dep"), ["Deploy"]);
        assert_eq!(names(""), ["review", "tests", "explain", "Deploy"]);
        assert_eq!(names("release"), Vec::<String>::new());
    }

    #[test]
    fn at_most_eight_recipes_are_suggested() {
        let list: Vec<_> = (0..12)
            .map(|index| recipe(&format!("task{index}"), "A task"))
            .collect();
        assert_eq!(matching_recipes(&list, "task").count(), 8);
    }
}
