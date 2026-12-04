//! The background tasks in the Zadania side panel: a list to paste, how many run at
//! once, and a card per task with its state, questions and answers.

use crate::{
    caption, guard, pal, permission,
    tasks::{self, Action, Outcome, State, Task},
    workspace, App, Context, Frame, RichText, Stroke, Ui,
};

impl App {
    /// The background section: the form, the queue notice and the cards.
    pub(crate) fn background_tasks(&mut self, ui: &mut Ui, ctx: &Context) {
        let running = self.tasks.running();
        let title = if running > 0 {
            format!("W TLE · pracuje {running}")
        } else {
            format!("W TLE · {}", self.tasks.tasks.len())
        };
        let mut clicks = Vec::new();
        egui::CollapsingHeader::new(RichText::new(title).size(11.0).strong().color(pal().muted))
            .id_salt("background-tasks")
            .default_open(true)
            .show(ui, |ui| {
                self.paste_form(ui);
                if let Some(notice) = &self.tasks.notice {
                    ui.label(RichText::new(notice).color(pal().amber).size(11.5));
                }
                if self.tasks.tasks.iter().any(|task| task.state.finished())
                    && ui.small_button("Usuń zakończone z listy").clicked()
                {
                    clicks.extend(
                        self.tasks
                            .tasks
                            .iter()
                            .filter(|task| task.state.finished())
                            .map(|task| (task.id, Action::Remove)),
                    );
                }
                egui::ScrollArea::vertical()
                    .id_salt("background-cards")
                    .max_height(ui.ctx().screen_rect().height() * 0.45)
                    .show(ui, |ui| {
                        for task in &mut self.tasks.tasks {
                            if let Some(action) = card(ui, task) {
                                clicks.push((task.id, action));
                            }
                            ui.add_space(6.0);
                        }
                    });
            });
        for (id, action) in clicks {
            self.task_action(id, action, ctx);
        }
    }

    /// The list to paste, where new tasks' work goes, and how many run at once.
    fn paste_form(&mut self, ui: &mut Ui) {
        ui.add(
            egui::TextEdit::multiline(&mut self.tasks.paste)
                .hint_text(
                    "Wklej listę zadań, po jednym w linii; każde dostanie własny worktree i agenta",
                )
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        let lines = tasks::parse_list(&self.tasks.paste);
        let mut add = false;
        let mut limit = None;
        ui.horizontal_wrapped(|ui| {
            outcome_choice(ui, &mut self.tasks.outcome);
            let current = self
                .workspace
                .as_ref()
                .map_or(0, |workspace| workspace.settings.tasks_parallel);
            let mut value = if current == 0 {
                tasks::DEFAULT_PARALLEL
            } else {
                current
            };
            let response = ui
                .add(
                    egui::DragValue::new(&mut value)
                        .range(1..=tasks::MAX_PARALLEL)
                        .suffix(" naraz"),
                )
                .on_hover_text("Ilu agentów pracuje jednocześnie (każdy buduje i testuje osobno)");
            if response.changed() {
                limit = Some(value);
            }
            add = ui
                .add_enabled(
                    !lines.is_empty(),
                    crate::theme::primary(egui::Button::new(format!(
                        "Do kolejki ({})",
                        lines.len()
                    ))),
                )
                .clicked();
        });
        if let Some(limit) = limit {
            self.set_tasks_parallel(limit);
        }
        if add {
            self.tasks.paste.clear();
            let tasks = lines
                .into_iter()
                .map(|line| {
                    let request = tasks::request(&line);
                    (line, request, None)
                })
                .collect();
            self.queue_tasks(tasks);
        }
    }

    fn set_tasks_parallel(&mut self, limit: usize) {
        let Some(workspace) = &mut self.workspace else {
            return;
        };
        workspace.settings.tasks_parallel = limit;
        let path = workspace.root().join(".neruvik/config.json");
        if let Err(error) = workspace::write_json(&path, &workspace.settings) {
            self.status = format!("Zapis ustawień: {error}");
        }
    }
}

fn outcome_choice(ui: &mut Ui, outcome: &mut Outcome) {
    ui.selectable_value(outcome, Outcome::Merge, "Scal")
        .on_hover_text("Po przeglądzie zmiany trafią prosto do bieżącej gałęzi projektu");
    ui.selectable_value(outcome, Outcome::PullRequest, "PR")
        .on_hover_text("Po przeglądzie Neruvik wypchnie gałąź zadania i otworzy pull request");
}

/// What the task is doing, in words, and its color.
fn state_label(task: &Task) -> (String, egui::Color32) {
    match &task.state {
        State::Queued => ("W kolejce".into(), pal().muted),
        State::Preparing => ("Tworzy worktree…".into(), pal().muted),
        State::Working if task.ask.is_some() => ("Prosi o zgodę".into(), pal().amber),
        State::Working => ("Agent pracuje…".into(), pal().accent),
        State::Committing => ("Zapisuje commit…".into(), pal().muted),
        State::Review if task.reviewed => ("Przejrzane, gotowe".into(), pal().green),
        State::Review => ("Do przeglądu".into(), pal().amber),
        State::Delivering => match task.outcome {
            Outcome::Merge => ("Scala…".into(), pal().muted),
            Outcome::PullRequest => ("Wypycha i otwiera PR…".into(), pal().muted),
        },
        State::Discarding => ("Usuwa worktree…".into(), pal().muted),
        State::Conflicts(files) if files.is_empty() => {
            ("Konflikty rozwiązane, dokończ scalanie".into(), pal().green)
        }
        State::Conflicts(files) => (format!("Konflikty: {} plików", files.len()), pal().amber),
        State::Merged => ("Scalone".into(), pal().green),
        State::Proposed(_) => ("PR otwarty".into(), pal().green),
        State::Failed(reason) => (reason.clone(), pal().error),
        State::Stopped => ("Zatrzymane".into(), pal().muted),
    }
}

/// One task: its state, the agent's question, what went wrong, and the actions.
fn card(ui: &mut Ui, task: &mut Task) -> Option<Action> {
    let mut action = None;
    Frame::new()
        .fill(pal().card)
        .stroke(Stroke::new(1.0_f32, pal().line))
        .corner_radius(6.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                if task.state.running() {
                    ui.spinner();
                }
                ui.add(egui::Label::new(RichText::new(&task.title).strong().size(12.5)).wrap());
            });
            let (label, color) = state_label(task);
            let mut line = label;
            if let Some(place) = &task.place {
                line.push_str(&format!(" · {}", place.branch));
            }
            if task.cost > 0.0 {
                line.push_str(&format!(" · {}", crate::usage::dollars(task.cost)));
            }
            ui.add(egui::Label::new(RichText::new(line).color(color).size(11.5)).wrap());
            if task.state == State::Working {
                if let Some(step) = task.last_step() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(step)
                                .monospace()
                                .size(11.0)
                                .color(pal().muted),
                        )
                        .truncate(),
                    );
                }
            }
            if let Some(ask) = &task.ask {
                ui.add_space(4.0);
                action = permission::view(ui, ask, 120.0).map(Action::Answer);
            }
            if let Some(error) = &task.error {
                ui.add(egui::Label::new(RichText::new(error).color(pal().amber).size(11.5)).wrap());
            }
            details(ui, task);
            ui.add_space(4.0);
            if let Some(clicked) = buttons(ui, task) {
                action = Some(clicked);
            }
        });
    action
}

/// The guard's findings and the agent's answer, folded.
fn details(ui: &mut Ui, task: &Task) {
    if !task.findings.is_empty() && !task.state.running() {
        egui::CollapsingHeader::new(
            RichText::new(format!("Strażnik: {} do sprawdzenia", task.findings.len()))
                .color(pal().amber)
                .size(11.5),
        )
        .id_salt(("task-findings", task.id))
        .show(ui, |ui| guard::list(ui, &task.findings));
    }
    if !task.answer.is_empty() && !task.state.running() {
        egui::CollapsingHeader::new(RichText::new("Odpowiedź agenta").size(11.5))
            .id_salt(("task-answer", task.id))
            .show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(&task.answer).size(12.0)).wrap());
            });
    }
    if let State::Proposed(address) = &task.state {
        if address.contains("://") {
            ui.hyperlink(address);
        }
    }
}

/// The actions that fit the task's state.
fn buttons(ui: &mut Ui, task: &mut Task) -> Option<Action> {
    let mut action = None;
    let has_place = task.place.is_some();
    let target = task
        .place
        .as_ref()
        .map_or_else(|| "gałęzi".to_owned(), |place| place.target.clone());
    let confirm_id = egui::Id::new(("task-discard", task.id));
    let confirming = ui.data(|data| data.get_temp::<bool>(confirm_id).unwrap_or(false));
    ui.horizontal_wrapped(|ui| match &task.state {
        State::Queued => {
            if ui.small_button("Wstrzymaj").clicked() {
                action = Some(Action::Stop);
            }
        }
        State::Working => {
            if ui.small_button("Zatrzymaj").clicked() {
                action = Some(Action::Stop);
            }
        }
        State::Review => {
            if ui.small_button("Pokaż zmiany").clicked() {
                action = Some(Action::Review);
            }
            let deliver = match task.outcome {
                Outcome::Merge => format!("Scal do {target}"),
                Outcome::PullRequest if task.findings.is_empty() => "Utwórz PR".to_owned(),
                Outcome::PullRequest => "Utwórz PR mimo ostrzeżeń".to_owned(),
            };
            if ui
                .add_enabled(
                    task.reviewed,
                    crate::theme::primary(egui::Button::new(deliver)),
                )
                .on_disabled_hover_text("Najpierw przejrzyj zmiany: „Pokaż zmiany”")
                .clicked()
            {
                action = Some(Action::Deliver);
            }
        }
        State::Stopped | State::Failed(_) if has_place => {
            if ui.small_button("Pokaż zmiany").clicked() {
                action = Some(Action::Review);
            }
        }
        State::Stopped | State::Failed(_) => {
            if ui.small_button("Ponów").clicked() {
                action = Some(Action::Retry);
            }
            if ui.small_button("Usuń").clicked() {
                action = Some(Action::Remove);
            }
        }
        State::Conflicts(files) => {
            ui.vertical(|ui| {
                for (index, file) in files.iter().enumerate() {
                    if ui
                        .link(RichText::new(format!("⚠ {file}")).color(pal().amber))
                        .on_hover_text("Rozwiąż konflikty w tym pliku")
                        .clicked()
                    {
                        action = Some(Action::Resolve(index));
                    }
                }
                ui.horizontal(|ui| {
                    if ui
                        .add(crate::theme::primary(egui::Button::new("Dokończ scalanie")))
                        .on_hover_text(
                            "Pliki bez znaczników konfliktu, także poprawione w edytorze, \
uznaje za rozwiązane",
                        )
                        .clicked()
                    {
                        action = Some(Action::ContinueMerge);
                    }
                    if ui
                        .small_button("Przerwij scalanie")
                        .on_hover_text("Gałąź zadania wraca do stanu sprzed scalania")
                        .clicked()
                    {
                        action = Some(Action::AbortMerge);
                    }
                });
            });
        }
        State::Merged | State::Proposed(_) => {
            if ui.small_button("Usuń z listy").clicked() {
                action = Some(Action::Remove);
            }
        }
        State::Preparing | State::Committing | State::Delivering | State::Discarding => {}
    });
    if has_place && !task.state.running() && !matches!(task.state, State::Conflicts(_)) {
        if let Some(clicked) = rework(ui, task, confirm_id, confirming) {
            action = Some(clicked);
        }
    }
    action
}

/// Where the work goes, a follow-up for the agent, and taking the work away.
fn rework(ui: &mut Ui, task: &mut Task, confirm_id: egui::Id, confirming: bool) -> Option<Action> {
    let mut action = None;
    let mut outcome = task.outcome;
    ui.horizontal(|ui| {
        caption(ui, "WYNIK");
        outcome_choice(ui, &mut outcome);
    });
    if outcome != task.outcome {
        action = Some(Action::Outcome(outcome));
    }
    ui.horizontal(|ui| {
        let input = ui.add(
            egui::TextEdit::singleline(&mut task.follow_up)
                .hint_text("Poprawka dla agenta…")
                .desired_width(ui.available_width() - 70.0),
        );
        let enter = input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        if (ui
            .add_enabled(
                !task.follow_up.trim().is_empty(),
                egui::Button::new("Popraw").small(),
            )
            .clicked()
            || enter)
            && !task.follow_up.trim().is_empty()
        {
            action = Some(Action::FollowUp);
        }
    });
    ui.horizontal(|ui| {
        if confirming {
            ui.label(RichText::new("Usunąć worktree i gałąź z pracą?").size(11.5));
            if ui
                .small_button(RichText::new("Tak, odrzuć").color(pal().error))
                .clicked()
            {
                action = Some(Action::Discard);
                ui.data_mut(|data| data.remove::<bool>(confirm_id));
            }
            if ui.small_button("Nie").clicked() {
                ui.data_mut(|data| data.remove::<bool>(confirm_id));
            }
        } else if ui.small_button("Odrzuć pracę").clicked() {
            ui.data_mut(|data| data.insert_temp(confirm_id, true));
        }
    });
    action
}
