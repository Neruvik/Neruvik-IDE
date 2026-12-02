use super::editor::editor_id;
use crate::chrome::paint_icon;
use crate::{
    agent, byte_at, chrome, language, name, pal, proposal, App, Attachment, Context, Frame, Key,
    RichText, Stream, Stroke, Ui,
};

impl App {
    pub(crate) fn agent_panel(&mut self, ctx: &Context) {
        egui::SidePanel::right("agent")
            .default_width((ctx.screen_rect().width() * 0.234).clamp(292.0, 360.0))
            .width_range(285.0..=550.0)
            .frame(
                Frame::new()
                    .fill(pal().agent)
                    .stroke(Stroke::new(1.0_f32, pal().line)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let header = Frame::new()
                    .inner_margin(egui::Margin::symmetric(15, 9))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (icon, _) = ui
                                .allocate_exact_size(egui::vec2(27.0, 27.0), egui::Sense::hover());
                            ui.painter().rect_filled(icon, 11.0, pal().active);
                            paint_icon(
                                ui,
                                self.icon_atlas.as_ref(),
                                7,
                                icon.center(),
                                16.0,
                                pal().accent,
                            );
                            ui.label(RichText::new("Agent").strong().size(15.0));
                            ui.add_space(6.0);
                            self.agent_picker(ui);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if chrome::icon_button(
                                        ui,
                                        self.icon_atlas.as_ref(),
                                        11,
                                        "Ukryj panel Agenta",
                                        false,
                                    )
                                    .clicked()
                                    {
                                        self.agent = false;
                                    }
                                    if chrome::icon_button(
                                        ui,
                                        self.icon_atlas.as_ref(),
                                        9,
                                        "Nowa rozmowa",
                                        false,
                                    )
                                    .clicked()
                                    {
                                        self.agent_session += 1;
                                        self.agent_chips.clear();
                                        self.attachment = None;
                                        self.agent_activity = false;
                                    }
                                },
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            if chrome::tab(ui, None, None, "Rozmowa", !self.agent_activity, None)
                                .clicked()
                            {
                                self.agent_activity = false;
                            }
                            if chrome::tab(ui, None, None, "Aktywność", self.agent_activity, None)
                                .clicked()
                            {
                                self.agent_activity = true;
                            }
                        });
                    });
                chrome::bottom_border(ui, header.response.rect, pal().line);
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
                                if self.agent_turns.is_empty() {
                                    ui.label(RichText::new("Brak uruchomień agenta.").color(pal().muted));
                                }
                                for turn in self.agent_turns.iter().rev() {
                                    ui.label(RichText::new(&turn.prompt).strong());
                                    ui.label(
                                        RichText::new(format!(
                                            "{} · {}",
                                            turn.engine,
                                            match turn.access {
                                                agent::Access::Edit => "zmienia pliki",
                                                agent::Access::Execute => "zmienia pliki i uruchamia build",
                                                agent::Access::Read => "tylko odczyt",
                                            }
                                        ))
                                        .size(11.5)
                                        .color(pal().muted),
                                    );
                                    ui.label(
                                        RichText::new(turn.result.as_deref().map_or(
                                            "W trakcie",
                                            |status| {
                                                if status.ends_with(": 0") {
                                                    "Zakończono"
                                                } else {
                                                    status
                                                }
                                            },
                                        ))
                                        .color(pal().muted),
                                    );
                                    if let Some(path) = &turn.attachment {
                                        ui.label(
                                            RichText::new(path.display().to_string())
                                                .monospace()
                                                .small(),
                                        );
                                    }
                                    ui.add_space(12.0);
                                }
                            } else {
                                let session = self.agent_session;
                                if self.agent_turns.iter().all(|turn| turn.session != session)
                                    && self.proposal.is_none()
                                {
                                    ui.add_space(7.0);
                                    ui.label(
                                        RichText::new(
                                            "Zapytaj o kod, rozpisz plan albo poproś o propozycję zmiany. Kolejne pytania w tej rozmowie pamiętają poprzednie.",
                                        )
                                        .color(pal().muted),
                                    );
                                }
                                for turn in self
                                    .agent_turns
                                    .iter()
                                    .filter(|turn| turn.session == session)
                                {
                                    let proposal = matches!(turn.purpose, agent::Purpose::Propose(_));
                                    ui.add_space(7.0);
                                    Frame::new()
                                        .fill(pal().card)
                                        .corner_radius(10.0)
                                        .stroke(Stroke::new(1.0_f32, pal().line))
                                        .inner_margin(10.0)
                                        .show(ui, |ui| {
                                            ui.add(
                                                egui::Label::new(&turn.prompt)
                                                    .selectable(true)
                                                    .wrap(),
                                            );
                                        });
                                    ui.add_space(15.0);
                                    ui.label(RichText::new(turn.engine).strong());
                                    ui.add_space(5.0);
                                    if !turn.steps.is_empty() {
                                        let running = turn.result.is_none();
                                        let shown = if running {
                                            &turn.steps[turn.steps.len().saturating_sub(6)..]
                                        } else {
                                            &turn.steps[..]
                                        };
                                        let id = ui.make_persistent_id(("agent-steps", turn.prompt.as_str(), turn.steps.len().min(1)));
                                        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, running)
                                            .show_header(ui, |ui| {
                                                ui.label(RichText::new(format!("Kroki · {}", turn.steps.len())).size(12.0).color(pal().muted));
                                            })
                                            .body(|ui| {
                                                for step in shown {
                                                    ui.add(egui::Label::new(RichText::new(step).monospace().size(11.5).color(pal().muted)).truncate());
                                                }
                                            });
                                        ui.add_space(5.0);
                                    }
                                    if proposal && turn.result.is_none() {
                                        ui.label(
                                            RichText::new("Przygotowuje propozycję zmiany…")
                                                .color(pal().muted),
                                        );
                                    } else if proposal {
                                    } else if !turn.answer.is_empty() {
                                        ui.add(
                                            egui::Label::new(turn.answer.trim())
                                                .selectable(true)
                                                .wrap(),
                                        );
                                    }
                                    if turn.result.is_none() {
                                        ui.spinner();
                                    }
                                    if let Some(status) = turn
                                        .result
                                        .as_deref()
                                        .filter(|status| !status.ends_with(": 0"))
                                    {
                                        ui.label(RichText::new(status).color(pal().amber));
                                        if turn.answer.contains("Not logged in") {
                                            ui.label(
                                                RichText::new(if turn.engine == "Codex" {
                                                    "Codex nie jest zalogowany. Otwórz terminal, uruchom „codex login”, potem wyślij pytanie jeszcze raz.".to_owned()
                                                } else {
                                                    format!("{} nie jest zalogowany. Otwórz terminal, uruchom „claude” i wpisz /login, potem wyślij pytanie jeszcze raz.", turn.engine)
                                                })
                                                .size(12.0)
                                                .color(pal().muted),
                                            );
                                        }
                                    }
                                    ui.add_space(14.0);
                                }
                                self.work_card(ui);
                                self.proposal_card(ui, ctx);
                            }
                        });
                });
            });
    }

    fn agent_composer(&mut self, ui: &mut Ui, ctx: &Context) {
        egui::TopBottomPanel::bottom("agent-input")
            .frame(Frame::new().inner_margin(egui::Margin::symmetric(12, 10)))
            .show_separator_line(false)
            .show_inside(ui, |ui| {
                Frame::new()
                    .fill(pal().card)
                    .corner_radius(14.0)
                    .stroke(Stroke::new(1.0_f32, pal().line))
                    .inner_margin(9.0)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        if let Some(attachment) = &self.attachment {
                            let summary = format!(
                                "{} · {}–{}",
                                name(&attachment.path),
                                attachment.first_line,
                                attachment.last_line
                            );
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(summary).color(pal().accent).size(12.0));
                                if ui
                                    .small_button("×")
                                    .on_hover_text("Odłącz fragment")
                                    .clicked()
                                {
                                    self.attachment = None;
                                }
                            });
                        }
                        let mut remove = None;
                        if !self.agent_chips.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                for (index, chip) in self.agent_chips.iter().enumerate() {
                                    let label = match chip {
                                        agent::Chip::File(path) => name(path),
                                        agent::Chip::Output => "Ostatni wynik".into(),
                                    };
                                    Frame::new()
                                        .fill(pal().active)
                                        .corner_radius(8.0)
                                        .inner_margin(egui::Margin::symmetric(7, 2))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(label).size(12.0).color(pal().ink),
                                            );
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("×").size(12.0),
                                                    )
                                                    .frame(false),
                                                )
                                                .on_hover_text("Usuń z kontekstu")
                                                .clicked()
                                            {
                                                remove = Some(index);
                                            }
                                        });
                                }
                            });
                        }
                        if let Some(index) = remove {
                            self.agent_chips.remove(index);
                        }
                        let prompt_id = egui::Id::new("agent-prompt");
                        let submit = ui.memory(|memory| memory.has_focus(prompt_id))
                            && ui.input_mut(|input| {
                                input.consume_key(egui::Modifiers::NONE, Key::Enter)
                            });
                        if submit
                            && !self.prompt.trim().is_empty()
                            && self.agent_job.is_none()
                            && self.workspace.is_some()
                        {
                            self.send_agent(ctx);
                        }
                        ui.add(
                            egui::TextEdit::multiline(&mut self.prompt)
                                .id(prompt_id)
                                .frame(false)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .hint_text(self.agent_mode.hint()),
                        );
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for mode in agent::Mode::ALL {
                                if ui
                                    .selectable_label(
                                        self.agent_mode == mode,
                                        RichText::new(mode.title()).size(12.0),
                                    )
                                    .clicked()
                                {
                                    self.agent_mode = mode;
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            if let Some(index) = self.active {
                                if ui
                                    .add(egui::Button::new("Fragment").frame(false))
                                    .on_hover_text("Dołącz zaznaczenie z edytora")
                                    .clicked()
                                {
                                    self.attach_editor(ctx, index);
                                }
                                let file = agent::Chip::File(self.tabs[index].relative.clone());
                                if !self.agent_chips.contains(&file)
                                    && ui
                                        .add(egui::Button::new("Plik").frame(false))
                                        .on_hover_text("Dodaj aktywny plik do kontekstu")
                                        .clicked()
                                {
                                    self.agent_chips.push(file);
                                }
                            }
                            if !self.execution.log(Stream::Output).trim().is_empty()
                                && !self.agent_chips.contains(&agent::Chip::Output)
                                && ui
                                    .add(egui::Button::new("Wynik").frame(false))
                                    .on_hover_text("Dodaj ostatni wynik uruchomienia do kontekstu")
                                    .clicked()
                            {
                                self.agent_chips.push(agent::Chip::Output);
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if self.agent_job.is_some() {
                                        if ui.button("Przerwij").clicked() {
                                            self.agent_job = None;
                                            self.fix = None;
                                            if let Some(turn) = self.agent_turns.last_mut() {
                                                turn.result = Some("Przerwano.".into());
                                            }
                                            self.review_work();
                                        }
                                    } else if ui
                                        .add_enabled(
                                            !self.prompt.trim().is_empty()
                                                && self.workspace.is_some(),
                                            egui::Button::new(
                                                RichText::new("↑").size(17.0).color(pal().base),
                                            )
                                            .fill(pal().accent)
                                            .min_size(egui::vec2(30.0, 30.0)),
                                        )
                                        .on_hover_text(
                                            "Wyślij do agenta (Enter, nowa linia: Shift+Enter)",
                                        )
                                        .clicked()
                                    {
                                        self.send_agent(ctx);
                                    }
                                },
                            );
                        });
                    });
                ui.add_space(6.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} · {}",
                            self.engine_label,
                            self.agent_mode.footer()
                        ))
                        .size(11.0)
                        .color(pal().muted),
                    );
                });
            });
    }

    pub(super) fn attach_editor(&mut self, ctx: &Context, index: usize) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let tab = &self.tabs[index];
        let id = editor_id(Some(workspace.root()), &tab.relative);
        let state = egui::TextEdit::load_state(ctx, id);
        let selection = state
            .and_then(|state| state.cursor.char_range())
            .filter(|range| range.primary.index != range.secondary.index);
        let Some(range) = selection else {
            self.status = "Zaznacz kod, który chcesz dołączyć do Agenta.".into();
            return;
        };
        let [start, end] = range.sorted();
        let fragment = &tab.text[byte_at(&tab.text, start.index)..byte_at(&tab.text, end.index)];
        let text: String = fragment.chars().take(12_000).collect();
        let first_line = language::position(&tab.text, start.index).line + 1;
        let last_line = first_line + text.bytes().filter(|byte| *byte == b'\n').count();
        self.attachment = Some(Attachment {
            path: tab.relative.clone(),
            text,
            first_line,
            last_line,
        });
        self.agent = true;
        self.agent_activity = false;
    }

    pub(crate) fn send_agent(&mut self, ctx: &Context) {
        if self.workspace.is_none() {
            return;
        }
        let prompt = std::mem::take(&mut self.prompt);
        let attachment = self.attachment.take();
        let context = agent::context(&self.agent_chips, self.execution.log(Stream::Output));
        let engine = self
            .workspace
            .as_ref()
            .and_then(|workspace| agent::choose(&workspace.settings.agent).ok())
            .map_or("", agent::Engine::name);
        let history = agent::conversation(&self.agent_turns, self.agent_session, engine);
        let request = attachment.as_ref().map_or_else(
            || prompt.clone(),
            |attachment| {
                format!(
                    "{prompt}\n\nZaznaczenie z {} (wiersze {}–{}):\n{}",
                    attachment.path.display(),
                    attachment.first_line,
                    attachment.last_line,
                    attachment.text
                )
            },
        );
        let path = attachment.map(|item| item.path);
        let request = format!("{history}{request}{context}");
        let (request, purpose) = match self.agent_mode {
            agent::Mode::Ask => (request, agent::Purpose::Chat),
            agent::Mode::Plan => (
                format!(
                    "{request}\n\nRozpisz plan pracy jako listę numerowanych kroków: co i w których plikach trzeba zmienić oraz jak to sprawdzić. Nie zmieniaj plików."
                ),
                agent::Purpose::Steps,
            ),
            agent::Mode::Propose => (proposal::prompt(&request), agent::Purpose::Propose(request)),
            agent::Mode::Execute => {
                if self.start_work(prompt.clone(), &request, ctx) {
                    if let Some(turn) = self.agent_turns.last_mut() {
                        turn.attachment = path;
                    }
                } else {
                    self.prompt = prompt;
                }
                return;
            }
        };
        if self.start_agent(prompt, request, agent::Access::Read, purpose, ctx) {
            if let Some(turn) = self.agent_turns.last_mut() {
                turn.attachment = path;
            }
        }
    }
}
