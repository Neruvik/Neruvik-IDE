//! The Tests tab of the dock: the tests of the project with their results. It also does what the
//! person asks for in the results of a run configuration, which the Output tab shows.

use super::results::{Act, Facts, fold};
use crate::button::ActionButton;
use crate::testing::{List, Page, Pick, Place, Runner, Source};
use crate::{App, Context, RichText, Ui, pal};
use egui::{Role, WidgetInfo};

/// What was clicked above the results.
enum Click {
    Discover,
    Runner(Runner),
    Place(Place),
    Targets,
    Said,
    Stop,
    Results(Act),
}

impl App {
    pub(super) fn tests_view(&mut self, ui: &mut Ui, ctx: &Context) {
        if self.workspace.is_some() {
            self.open_tests(ctx);
        }
        let mut click = self.tests_toolbar(ui);
        self.test_messages(ui);
        click = self.test_results(ui).or(click);
        match click {
            None => {}
            Some(Click::Discover) => self.discover_tests(ctx),
            Some(Click::Stop) => self.stop_tests(),
            Some(Click::Runner(runner)) => {
                self.tests.view.changed();
                self.choose_runner(runner, ctx);
            }
            Some(Click::Place(place)) => self.choose_test_place(place, ctx),
            Some(Click::Targets) => self.open_run_editor(),
            Some(Click::Said) => self.tests.said = !self.tests.said,
            Some(Click::Results(act)) => self.act_on_tests(Source::Explorer, act, ctx),
        }
    }

    /// Does what the person asked for in the results.
    pub(super) fn act_on_tests(&mut self, source: Source, act: Act, ctx: &Context) {
        match (act, source) {
            (Act::RunAll, Source::Explorer) => self.run_tests(Vec::new(), ctx),
            (Act::RunAll, Source::Run(id)) => self.run_again(id, ctx),
            (Act::RunFailed, _) => {
                let list = match source {
                    Source::Explorer => self.tests.list(),
                    Source::Run(id) => {
                        let tab = self.execution.runs.tab(id);
                        tab.and_then(|tab| Some(&tab.tests.as_ref()?.list))
                    }
                };
                let failed = list.map_or_default(List::failed);
                self.run_picked(source, failed, ctx);
            }
            (Act::Run(picks), _) => self.run_picked(source, picks, ctx),
            (Act::Stop, Source::Explorer) => self.stop_tests(),
            (Act::Stop, Source::Run(id)) => self.execution.runs.stop_for_good(id),
            (Act::Open(id), _) => self.open_test(source, &id),
            (Act::Link(link), _) => {
                let there = match source {
                    Source::Explorer => {
                        let runner = self.tests.runner;
                        let list = runner.and_then(|runner| self.tests.lists.get_mut(&runner));
                        let links = list.and_then(List::links);
                        links.is_some_and(|links| links.leads(&link))
                    }
                    Source::Run(id) => {
                        let tab = self.execution.runs.tab_mut(id);
                        let links = tab.and_then(|tab| tab.console.linked().1);
                        links.is_some_and(|links| links.leads(&link))
                    }
                };
                self.open_link(&link, there);
            }
            (Act::CopyConsole, Source::Explorer) => {}
            (Act::CopyConsole, Source::Run(id)) => {
                if let Some(tab) = self.execution.runs.tab(id) {
                    ctx.copy_text(tab.console.log().to_owned());
                }
            }
            (Act::Fix((id, set)), _) => self.fix_test(source, (&id, set.as_deref()), ctx),
        }
    }

    fn run_picked(&mut self, source: Source, picks: Vec<Pick>, ctx: &Context) {
        // Without any it would run all.
        if picks.is_empty() {
            return;
        }
        match source {
            Source::Explorer => self.run_tests(picks, ctx),
            Source::Run(id) => self.run_picked_again(id, picks, ctx),
        }
    }

    fn explorer_facts(&self) -> Option<Facts> {
        let runner = self.tests.runner?;
        let target = match self.test_place(runner) {
            Place::Local => None,
            Place::Target(id) => Some(id),
        };
        Some(Facts {
            runner,
            busy: self.tests.busy(),
            running: self.tests.running_tests() == Some(runner),
            stopping: self.tests.stopping(),
            place: self.place_name(target.as_deref()),
        })
    }

    /// Where tests run, in one word.
    fn place_name(&self, target: Option<&str>) -> String {
        let Some(id) = target else {
            return t!("targets.local").into_owned();
        };
        let target = self.run_targets.iter().find(|it| it.saved.id == id);
        target.map_or_else(
            || t!("runs.where.missing").into_owned(),
            |target| target.saved.kind_name.clone(),
        )
    }

    /// Which tests are shown, and where they run.
    fn tests_toolbar(&mut self, ui: &mut Ui) -> Option<Click> {
        let mut click = None;
        let busy = self.tests.busy();
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(12, 5))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    click = self.runner_choice(ui);
                    click = self.place_choice(ui).or(click.take());
                    if ui
                        .add_enabled(
                            !busy,
                            ActionButton::secondary(t!("tests_panel.refresh")).toolbar(),
                        )
                        .clicked()
                    {
                        click = Some(Click::Discover);
                    }
                    if self.said_by_runner().is_some()
                        && let Some(runner) = self.tests.runner
                    {
                        let label = t!("tests_panel.said", runner = runner.name());
                        if fold(ui, self.tests.said, &label, "").clicked() {
                            click = Some(Click::Said);
                        }
                    }
                    let facts = self.explorer_facts();
                    // What runs besides the shown tests: a list, or the tests of another runner.
                    if busy && facts.is_none_or(|facts| !facts.running) {
                        ui.spinner();
                        if self.tests.running() != self.tests.runner
                            && let Some(runner) = self.tests.running()
                        {
                            ui.label(t!("tests_panel.running", runner = runner.name()));
                        }
                        if self.tests.stopping() {
                            let text = RichText::new(t!("tests_panel.stopping"));
                            ui.label(text.color(pal().muted));
                        }
                        if ui
                            .add(ActionButton::secondary(t!("common.stop")).toolbar())
                            .clicked()
                        {
                            click = Some(Click::Stop);
                        }
                    }
                });
            });
        click
    }

    /// The name of the runner, or a list to choose from in a project with several.
    fn runner_choice(&self, ui: &mut Ui) -> Option<Click> {
        let shown = self.tests.runner?;
        if self.tests.runners.len() < 2 {
            ui.label(RichText::new(shown.name()).strong());
            return None;
        }
        let mut click = None;
        let label = t!("tests_panel.runner");
        choice(ui, "tests-runner", &label, shown.name(), |ui| {
            for runner in &self.tests.runners {
                if ui
                    .selectable_label(*runner == shown, runner.name())
                    .clicked()
                {
                    click = Some(Click::Runner(*runner));
                }
            }
        });
        click
    }

    /// Where the tests run. Only some runners can run in a target; for the others the panel says
    /// that they stay here when the project has targets.
    fn place_choice(&self, ui: &mut Ui) -> Option<Click> {
        let runner = self.tests.runner?;
        let here = t!("tests_panel.here");
        let place = self.test_place(runner);
        if !runner.travels() || self.run_targets.is_empty() && place == Place::Local {
            if runner.travels() || !self.run_targets.is_empty() {
                ui.label(RichText::new(here).color(pal().muted));
            }
            return None;
        }
        let shown = match &place {
            Place::Local => t!("targets.local").into_owned(),
            Place::Target(id) => {
                let target = self.run_targets.iter().find(|it| it.saved.id == *id);
                target.map_or_else(
                    || t!("runs.where.missing").into_owned(),
                    |target| format!("{} · {}", target.saved.name, target.saved.kind_name),
                )
            }
        };
        let mut click = None;
        let busy = self.tests.busy();
        let label = t!("runs.where.target");
        ui.add_enabled_ui(!busy, |ui| {
            choice(ui, "tests-place", &label, &shown, |ui| {
                let local = place == Place::Local;
                if ui.selectable_label(local, t!("targets.local")).clicked() {
                    click = Some(Click::Place(Place::Local));
                }
                for target in &self.run_targets {
                    let own = Place::Target(target.saved.id.clone());
                    let name = format!("{} · {}", target.saved.name, target.saved.kind_name);
                    if ui.selectable_label(place == own, name).clicked() {
                        click = Some(Click::Place(own));
                    }
                }
                ui.separator();
                if ui
                    .selectable_label(false, t!("tests_panel.targets"))
                    .clicked()
                {
                    click = Some(Click::Targets);
                }
            });
        });
        click
    }

    /// What went wrong, and what the runner wrote.
    fn test_messages(&self, ui: &mut Ui) {
        let list = self.tests.list();
        let error = list.and_then(|list| list.error.as_ref());
        if let Some(error) = error.or(self.tests.error.as_ref()) {
            padded(ui, |ui| warning_text(ui, "tests-error", error));
        }
        // What the list does not have stays said after runs too. In a low panel only its
        // heading shows at first, so that the tests can be seen.
        if let Some(note) = list.and_then(|list| list.note.as_ref()) {
            egui::CollapsingHeader::new(t!("tests_panel.note"))
                .default_open(ui.available_height() > 300.0)
                .show(ui, |ui| warning_text(ui, "tests-note", note));
        }
        if let Some(said) = self.said_by_runner().filter(|_| self.tests.said) {
            padded(ui, |ui| {
                egui::ScrollArea::both()
                    .id_salt("tests-said")
                    .max_height(140.0)
                    .show(ui, |ui| {
                        let text = RichText::new(said).monospace().size(11.5);
                        ui.add(egui::Label::new(text).selectable(true).extend());
                    });
            });
        }
    }

    /// What the runner wrote, for one that writes more than its results.
    fn said_by_runner(&self) -> Option<&str> {
        let said = self.tests.list()?.said.trim();
        (!said.is_empty() && self.tests.runner?.travels()).then_some(said)
    }

    fn test_results(&mut self, ui: &mut Ui) -> Option<Click> {
        let facts = self.explorer_facts()?;
        let there = self.test_place(facts.runner) != Place::Local;
        let waits = !facts.busy && (there || !self.tests.entered());
        let empty = List::default();
        let list = self.tests.lists.get(&facts.runner).unwrap_or(&empty);
        let act = self.tests.view.bar(ui, list, &facts, None);
        if list.cases.is_empty() {
            if !facts.busy && list.error.is_none() {
                let button = t!("tests_panel.refresh");
                let text = match (waits && !list.loaded, there) {
                    (true, true) => t!("tests_panel.ask", button = button),
                    (true, false) => t!("tests_panel.ask_here", button = button),
                    (false, _) => t!("tests_panel.empty"),
                };
                padded(ui, |ui| ui.label(RichText::new(text).color(pal().muted)));
            }
            return act.map(Click::Results);
        }
        let list = self.tests.lists.get_mut(&facts.runner)?;
        // The rows of the list are read while its links are asked.
        let mut linked = list.links.take();
        let links = linked.as_mut().map(|linked| &mut linked.links);
        let act = self.tests.view.body(ui, list, links, &facts).or(act);
        list.links = linked;
        act.map(Click::Results)
    }

    /// The bar and the results of a run that runs tests. Returns the page that is shown; for the
    /// console the output comes below.
    pub(super) fn run_results(&mut self, ui: &mut Ui, ctx: &Context) -> Option<Page> {
        let tab = self.execution.runs.shown()?;
        let (id, active) = (tab.id, tab.console.is_active());
        let runner = tab.tests.as_ref()?.runner;
        let facts = Facts {
            runner,
            busy: active || self.is_being_fixed(id),
            running: active,
            stopping: tab.console.state() == crate::execution::State::Stopping,
            place: self.place_name(tab.what.config.target.as_deref()),
        };
        let tab = self.execution.runs.tab_mut(id)?;
        let tests = tab.tests.as_mut()?;
        let shown = tests.page();
        let mut page = shown;
        let mut act = tests.view.bar(ui, &tests.list, &facts, Some(&mut page));
        if page != shown {
            tests.show(page);
        }
        if shown == Page::Tests {
            if let Some(error) = &tests.list.error {
                padded(ui, |ui| warning_text(ui, "run-tests-error", error));
            }
            if !tests.list.cases.is_empty() {
                let links = tab.console.linked().1;
                act = tests.view.body(ui, &tests.list, links, &facts).or(act);
            } else if active {
                padded(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(t!("results.waiting")).color(pal().muted));
                    });
                });
            } else {
                let text = RichText::new(t!("results.none")).color(pal().muted);
                padded(ui, |ui| ui.label(text));
            }
        }
        if let Some(act) = act {
            self.act_on_tests(Source::Run(id), act, ctx);
        }
        Some(shown)
    }

    /// Why a run has no results, when it ended without any.
    pub(super) fn no_results(&self) -> Option<String> {
        let tab = self.execution.runs.shown()?;
        let tests = tab.tests.as_ref()?;
        if tests.is_active() || tests.list.has_results() || !tab.console.blames_project() {
            return None;
        }
        let log = tab.console.log();
        let unbuilt = [
            "error: could not compile",
            "[build failed]",
            "[setup failed]",
        ];
        let text = if unbuilt.iter().any(|sign| log.contains(sign)) {
            t!("results.not_compiled")
        } else {
            t!("results.ended_early")
        };
        Some(text.into_owned())
    }
}

/// Text that does not reach the edges.
fn padded<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let margin = egui::Margin::symmetric(12, 6);
    let frame = egui::Frame::new().inner_margin(margin);
    frame.show(ui, add).inner
}

/// A list to choose from, with its name for screen readers.
pub(super) fn choice(ui: &mut Ui, id: &str, label: &str, shown: &str, add: impl FnOnce(&mut Ui)) {
    let list = egui::ComboBox::from_id_salt(id)
        .selected_text(RichText::new(shown).strong())
        .show_ui(ui, add);
    let enabled = ui.is_enabled();
    list.response.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::ComboBox, enabled, label);
        info.current_text_value = Some(shown.to_owned());
        info
    });
    list.response.on_hover_text(label);
}

/// Why something did not work, or is not there. It can be long.
fn warning_text(ui: &mut Ui, id: &str, text: &str) {
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(140.0)
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(text)
                        .monospace()
                        .size(11.5)
                        .color(pal().amber),
                )
                .selectable(true)
                .wrap(),
            );
        });
}
