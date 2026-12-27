//! The Testy tab of the dock: the project's tests, their results, and the actions.

use super::dock::linked_row;
use crate::output_links::Link;
use crate::testing::{Case, List, Pick, Place, Runner, Status};
use crate::{App, Context, RichText, Ui, pal};
use egui::{Align, Layout, Rect, Role, UiBuilder, WidgetInfo, pos2, vec2};
use std::collections::HashSet;
use std::ops::Range;

/// The heights of the rows. They are fixed, so that only those in view are drawn: a project can
/// have ten thousand tests.
const GROUP: f32 = 24.0;
const TEST: f32 = 24.0;
const LINE: f32 = 16.0;
/// The room for the glyph of a status.
const MARK: [f32; 2] = [14.0, 18.0];
/// How far what belongs to a test is from the edge.
const INDENT: f32 = 22.0;
/// Rows of output that are shown for one test. The rest can be copied.
const MOST_LINES: usize = 2000;

/// A test, or one of its data sets.
type Key = (String, Option<String>);

/// What the person chose in the list.
#[derive(Default)]
pub(crate) struct TestsView {
    filter: String,
    /// Tests whose data sets are all shown.
    sets: HashSet<String>,
    /// Tests and data sets whose output is shown.
    outputs: HashSet<Key>,
    /// What the runner wrote is shown.
    said: bool,
    /// Grows whenever the rows can be other ones.
    changes: u64,
    rows: Rows,
    /// The test to bring into view, such as one that was started from its file.
    pub(crate) reveal: Option<String>,
}

/// The rows as they were laid out for one state of a list.
#[derive(Default)]
struct Rows {
    about: Option<(Runner, u64, u64, String)>,
    all: Vec<Row>,
    /// Where each row starts, and where the last one ends.
    tops: Vec<f32>,
    /// The widest row that was drawn.
    width: f32,
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    /// The suite of this case.
    Suite(usize),
    /// The group of this case.
    Group(usize),
    /// A case, or one of its data sets.
    Test(usize, Option<usize>),
    /// A line of what a test told, as a range of its output.
    Line(usize, Option<usize>, Range<usize>),
}

impl Row {
    fn height(&self) -> f32 {
        match self {
            Self::Suite(_) | Self::Group(_) => GROUP,
            Self::Test(..) => TEST,
            Self::Line(..) => LINE,
        }
    }
}

/// What was clicked in the test list.
enum Click {
    Discover,
    RunAll,
    RunFailed,
    Stop,
    Runner(Runner),
    Place(Place),
    Targets,
    Run(Pick),
    RunSuite(String),
    Open(String),
    Link(Link),
    Fix(Key),
    Sets(String),
    Output(Key),
    Said,
}

impl App {
    pub(super) fn tests_view(&mut self, ui: &mut Ui, ctx: &Context) {
        if self.workspace.is_some() {
            self.open_tests(ctx);
        }
        let mut click = self.tests_toolbar(ui);
        click = self.test_messages(ui).or(click);
        click = self.test_rows(ui).or(click);
        let Some(click) = click else {
            return;
        };
        self.tests.view.changes += 1;
        match click {
            Click::Discover => self.discover_tests(ctx),
            Click::RunAll => self.run_tests(Vec::new(), ctx),
            Click::RunFailed => {
                let failed = self.tests.list().map_or_default(List::failed);
                self.run_tests(failed, ctx);
            }
            Click::Stop => self.stop_tests(),
            Click::Runner(runner) => self.choose_runner(runner, ctx),
            Click::Place(place) => self.choose_test_place(place, ctx),
            Click::Targets => self.open_run_editor(),
            Click::Run(pick) => self.run_tests(vec![pick], ctx),
            Click::RunSuite(name) => {
                let pick = Pick {
                    suite: true,
                    ..Pick::whole(name)
                };
                self.run_tests(vec![pick], ctx);
            }
            Click::Open(id) => self.open_test(&id),
            Click::Link(link) => {
                let runner = self.tests.runner;
                let list = runner.and_then(|runner| self.tests.lists.get_mut(&runner));
                let links = list.and_then(List::links);
                let there = links.is_some_and(|links| links.leads(&link));
                self.open_link(&link, there);
            }
            Click::Fix((id, set)) => self.fix_test(&id, set.as_deref(), ctx),
            Click::Sets(id) => toggle(&mut self.tests.view.sets, id),
            Click::Output(key) => toggle(&mut self.tests.view.outputs, key),
            Click::Said => self.tests.view.said = !self.tests.view.said,
        }
    }

    fn tests_toolbar(&mut self, ui: &mut Ui) -> Option<Click> {
        let mut click = None;
        let busy = self.tests.busy();
        let failed = self.tests.list().map_or(0, |list| list.counts().1);
        ui.horizontal_wrapped(|ui| {
            click = self.runner_choice(ui);
            click = self.place_choice(ui).or(click.take());
            let known = self.tests.runner.is_some();
            if ui
                .add_enabled(!busy && known, egui::Button::new(t!("tests_panel.run_all")))
                .clicked()
            {
                click = Some(Click::RunAll);
            }
            if ui
                .add_enabled(
                    !busy && failed > 0,
                    egui::Button::new(t!("tests_panel.run_failed", count = failed)),
                )
                .clicked()
            {
                click = Some(Click::RunFailed);
            }
            if ui
                .add_enabled(!busy, egui::Button::new(t!("tests_panel.refresh")))
                .clicked()
            {
                click = Some(Click::Discover);
            }
            if busy {
                ui.spinner();
                if self.tests.running() != self.tests.runner
                    && let Some(runner) = self.tests.running()
                {
                    ui.label(t!("tests_panel.running", runner = runner.name()));
                }
                if self.tests.stopping() {
                    ui.label(RichText::new(t!("tests_panel.stopping")).color(pal().muted));
                }
                if ui.button(t!("common.stop")).clicked() {
                    click = Some(Click::Stop);
                }
            }
            if let Some(list) = self.tests.list() {
                counts(ui, list.counts());
            }
            ui.add(
                crate::theme::input(&mut self.tests.view.filter)
                    .hint_text(t!("tests_panel.filter.hint"))
                    .desired_width(180.0),
            );
        });
        ui.add_space(4.0);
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
    fn test_messages(&self, ui: &mut Ui) -> Option<Click> {
        let mut click = None;
        let list = self.tests.list();
        let error = list.and_then(|list| list.error.as_ref());
        if let Some(error) = error.or(self.tests.error.as_ref()) {
            warning_text(ui, "tests-error", error);
        }
        // What the list does not have stays said after runs too. In a low panel only its
        // heading shows at first, so that the tests can be seen.
        if let Some(note) = list.and_then(|list| list.note.as_ref()) {
            egui::CollapsingHeader::new(t!("tests_panel.note"))
                .default_open(ui.available_height() > 300.0)
                .show(ui, |ui| warning_text(ui, "tests-note", note));
        }
        let said = list.map_or_default(|list| list.said.trim());
        let runner = self.tests.runner?;
        if said.is_empty() || !runner.travels() {
            return None;
        }
        let shown = self.tests.view.said;
        let label = t!("tests_panel.said", runner = runner.name());
        if fold(ui, shown, &label, &label).clicked() {
            click = Some(Click::Said);
        }
        if shown {
            egui::ScrollArea::both()
                .id_salt("tests-said")
                .max_height(140.0)
                .show(ui, |ui| {
                    let text = RichText::new(said).monospace().size(11.5);
                    ui.add(egui::Label::new(text).selectable(true).extend());
                });
        }
        click
    }

    fn test_rows(&mut self, ui: &mut Ui) -> Option<Click> {
        let runner = self.tests.runner?;
        let busy = self.tests.busy();
        let there = self.test_place(runner) != Place::Local;
        let waits = !busy && (there || !self.tests.entered());
        let tests = &mut self.tests;
        let list = tests.lists.get_mut(&runner);
        if list.as_ref().is_none_or(|list| list.cases.is_empty()) {
            let known = list.as_ref().is_some_and(|list| list.loaded);
            if !busy && list.is_none_or(|list| list.error.is_none()) {
                let button = t!("tests_panel.refresh");
                let text = match (waits && !known, there) {
                    (true, true) => t!("tests_panel.ask", button = button),
                    (true, false) => t!("tests_panel.ask_here", button = button),
                    (false, _) => t!("tests_panel.empty"),
                };
                ui.label(RichText::new(text).color(pal().muted));
            }
            return None;
        }
        let list = list?;
        let view = &mut tests.view;
        let about = (runner, list.changes, view.changes, view.filter.clone());
        if view.rows.about.as_ref() != Some(&about) {
            let width = view.rows.width;
            let rows = rows(&list.cases, view);
            view.rows = Rows::new(rows, about, width);
        }
        let mut click = None;
        egui::ScrollArea::both()
            .id_salt("tests-list")
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                let start = ui.max_rect().min;
                let width = view.rows.width.max(viewport.width());
                if let Some(id) = view.reveal.take() {
                    let shown = |row: &Row| {
                        matches!(row, Row::Test(case, None) if list.cases[*case].id == id)
                    };
                    if let Some(row) = view.rows.all.iter().position(shown) {
                        let top = start.y + view.rows.tops[row];
                        let place = Rect::from_x_y_ranges(start.x..=start.x, top..=top + TEST);
                        ui.scroll_to_rect(place, Some(Align::Center));
                    }
                }
                ui.set_min_size(vec2(width, view.rows.height()));
                for index in view.rows.within(viewport.y_range()) {
                    let row = view.rows.all[index].clone();
                    let rect = Rect::from_min_size(
                        pos2(start.x, start.y + view.rows.tops[index]),
                        vec2(width, row.height()),
                    );
                    let place = UiBuilder::new()
                        .id_salt(("test-row", index))
                        .max_rect(rect)
                        .layout(Layout::left_to_right(Align::Center));
                    let mut ui = ui.new_child(place);
                    click = draw(&mut ui, list, view, &row, (index, busy)).or(click.take());
                    let used = ui.min_rect().right() - start.x;
                    view.rows.width = view.rows.width.max(used);
                }
            });
        click
    }
}

fn toggle<T: std::hash::Hash + Eq>(set: &mut HashSet<T>, value: T) {
    if !set.remove(&value) {
        set.insert(value);
    }
}

fn counts(ui: &mut Ui, (passed, failed, skipped): (usize, usize, usize)) {
    let mut count = |glyph: &str, count: usize, color, name: std::borrow::Cow<'_, str>| {
        let label = ui.label(RichText::new(format!("{glyph} {count}")).color(color));
        label.on_hover_text(name);
    };
    count("✓", passed, pal().green, t!("tests_panel.status.passed"));
    count("✗", failed, pal().error, t!("tests_panel.status.failed"));
    if skipped > 0 {
        count("○", skipped, pal().muted, t!("tests_panel.status.skipped"));
    }
}

/// A list to choose from, with its name for screen readers.
fn choice(ui: &mut Ui, id: &str, label: &str, shown: &str, add: impl FnOnce(&mut Ui)) {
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

impl Rows {
    fn new(rows: Vec<Row>, about: (Runner, u64, u64, String), width: f32) -> Self {
        let mut tops = Vec::with_capacity(rows.len() + 1);
        let mut top = 0.0;
        tops.push(top);
        for row in &rows {
            top += row.height();
            tops.push(top);
        }
        Self {
            about: Some(about),
            all: rows,
            tops,
            width,
        }
    }

    fn height(&self) -> f32 {
        self.tops.last().copied().unwrap_or_default()
    }

    /// The rows that touch this part.
    fn within(&self, view: egui::Rangef) -> Range<usize> {
        let first = self.tops.partition_point(|top| *top <= view.min);
        let last = self.tops.partition_point(|top| *top < view.max);
        first.saturating_sub(1)..last.min(self.all.len())
    }
}

/// The rows for the cases in the filter.
fn rows(cases: &[Case], view: &TestsView) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut suite = None;
    let mut group = None;
    for (index, case) in visible(cases, &view.filter) {
        if suite != case.suite() {
            suite = case.suite();
            group = None;
            rows.push(Row::Suite(index));
        }
        if group != Some(case.group()) {
            group = Some(case.group());
            rows.push(Row::Group(index));
        }
        rows.push(Row::Test(index, None));
        lines(&mut rows, view, case, (index, None));
        let all = view.sets.contains(&case.id);
        for (at, set) in case.sets.iter().enumerate() {
            if all || set.status.is_failure() {
                rows.push(Row::Test(index, Some(at)));
                lines(&mut rows, view, case, (index, Some(at)));
            }
        }
    }
    rows
}

/// The lines of the output of a test, unless they are hidden.
fn lines(rows: &mut Vec<Row>, view: &TestsView, case: &Case, (index, set): (usize, Option<usize>)) {
    let (output, key) = told(case, set);
    if output.is_empty() || !view.outputs.contains(&key) {
        return;
    }
    let start = output.as_ptr() as usize;
    for line in output.lines().take(MOST_LINES) {
        let at = line.as_ptr() as usize - start;
        rows.push(Row::Line(index, set, at..at + line.len()));
    }
}

/// What a test or a data set told, with its key.
fn told(case: &Case, set: Option<usize>) -> (&str, Key) {
    match set.and_then(|set| case.sets.get(set)) {
        Some(set) => (&set.output, (case.id.clone(), Some(set.label.clone()))),
        None => (&case.output, (case.id.clone(), None)),
    }
}

fn status_of(case: &Case, set: Option<usize>) -> Status {
    set.and_then(|set| case.sets.get(set))
        .map_or(case.status, |set| set.status)
}

/// The cases whose id contains the filter, ignoring case; all of them for an empty one.
fn visible<'a>(cases: &'a [Case], filter: &str) -> impl Iterator<Item = (usize, &'a Case)> {
    let filter = filter.to_lowercase();
    cases
        .iter()
        .enumerate()
        .filter(move |(_, case)| filter.is_empty() || case.id.to_lowercase().contains(&filter))
}

/// The glyph and color that mark a status in the list.
fn status_glyph(status: Status) -> (&'static str, egui::Color32) {
    match status {
        Status::Passed => ("✓", pal().green),
        Status::Warned => ("⚠", pal().amber),
        Status::Risky => ("?", pal().amber),
        Status::Failed => ("✗", pal().error),
        Status::Errored => ("!", pal().error),
        Status::Skipped => ("○", pal().muted),
        Status::Incomplete => ("…", pal().muted),
        Status::Running => ("◌", pal().accent),
        Status::Unknown => ("·", pal().muted),
    }
}

/// A heading that shows or hides what is below it. `name` is for screen readers.
fn fold(ui: &mut Ui, open: bool, text: &str, name: &str) -> egui::Response {
    let font = egui::FontId::proportional(11.5);
    let text = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, pal().muted);
    let arrow = 12.0;
    let size = vec2(
        arrow + text.size().x,
        ui.spacing().interact_size.y.min(18.0),
    );
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let lit = response.hovered() || response.has_focus();
    let ink = if lit { pal().ink } else { pal().muted };
    let center = pos2(rect.left() + 4.0, rect.center().y);
    let tip = if open {
        [(-3.5, -1.5), (3.5, -1.5), (0.0, 2.5)]
    } else {
        [(-1.5, -3.5), (2.5, 0.0), (-1.5, 3.5)]
    };
    let points = tip.map(|(x, y)| center + vec2(x, y)).to_vec();
    let shape = egui::Shape::convex_polygon(points, ink, egui::Stroke::NONE);
    ui.painter().add(shape);
    let at = pos2(rect.left() + arrow, rect.center().y - text.size().y / 2.0);
    ui.painter().galley_with_override_text_color(at, text, ink);
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, open, name));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn draw(
    ui: &mut Ui,
    list: &mut List,
    view: &TestsView,
    row: &Row,
    (index, busy): (usize, bool),
) -> Option<Click> {
    match row {
        Row::Suite(case) => suite_row(ui, list.cases.get(*case)?.suite()?, busy),
        Row::Group(case) => {
            let text = RichText::new(list.cases.get(*case)?.group());
            ui.label(text.size(11.0).color(pal().muted));
            None
        }
        Row::Test(case, set) => test_row(ui, view, list.cases.get(*case)?, *set, busy),
        Row::Line(case, set, range) => {
            let (output, _) = told(list.cases.get(*case)?, *set);
            let line = output.get(range.clone())?.to_owned();
            ui.add_space(INDENT + if set.is_some() { INDENT } else { 0.0 });
            let line = if line.is_empty() { " " } else { &line };
            let links = list.links().and_then(|links| links.of(line));
            let style = ui.style_mut();
            let small = egui::FontId::monospace(11.5);
            style.text_styles.insert(egui::TextStyle::Monospace, small);
            if let Some(links) = links.filter(|links| !links.is_empty()) {
                return linked_row(ui, (index, line), &links).map(Click::Link);
            }
            ui.add(egui::Label::new(RichText::new(line).monospace()).extend());
            None
        }
    }
}

fn suite_row(ui: &mut Ui, name: &str, busy: bool) -> Option<Click> {
    ui.spacing_mut().interact_size.y = 18.0;
    ui.label(RichText::new(name).color(pal().ink).strong());
    let run = ui.add_enabled(!busy, egui::Button::new("▶").small());
    let label = t!("tests_panel.run_suite", name = name);
    run.widget_info(|| WidgetInfo::labeled(Role::Button, !busy, &*label));
    let clicked = run.on_hover_text(&*label).clicked();
    clicked.then(|| Click::RunSuite(name.to_owned()))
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

fn test_row(
    ui: &mut Ui,
    view: &TestsView,
    case: &Case,
    set: Option<usize>,
    busy: bool,
) -> Option<Click> {
    let mut click = None;
    let status = status_of(case, set);
    let (output, key) = told(case, set);
    let name = key.1.as_deref().unwrap_or(case.name()).replace('\n', "⏎");
    if set.is_some() {
        ui.add_space(INDENT);
    }
    let (glyph, color) = status_glyph(status);
    let state = status.name();
    // Small controls keep the middle of a row that is lower than usual ones.
    ui.spacing_mut().interact_size.y = 18.0;
    let glyph = RichText::new(glyph).color(color).strong();
    let label = if status == Status::Running {
        ui.add_sized(MARK, egui::Spinner::new().size(12.0))
    } else {
        ui.add_sized(MARK, egui::Label::new(glyph))
    };
    let enabled = ui.is_enabled();
    label.widget_info(|| WidgetInfo::labeled(Role::Label, enabled, &*state));
    label.on_hover_text(&*state);
    if ui
        .link(RichText::new(&name).color(pal().ink))
        .on_hover_text(t!("tests_panel.open.tooltip", id = case.id))
        .clicked()
    {
        click = Some(Click::Open(case.id.clone()));
    }
    let run = ui.add_enabled(!busy, egui::Button::new("▶").small());
    let label = t!("tests_panel.run_one", name = name);
    run.widget_info(|| WidgetInfo::labeled(Role::Button, !busy, &*label));
    if run
        .on_hover_text(t!("tests_panel.run_one.tooltip"))
        .clicked()
    {
        click = Some(Click::Run(Pick {
            id: case.id.clone(),
            set: key.1.clone(),
            file: case.file.clone(),
            suite: false,
        }));
    }
    if status.is_failure()
        && ui
            .small_button(t!("tests_panel.fix"))
            .on_hover_text(t!("tests_panel.fix.tooltip"))
            .clicked()
    {
        click = Some(Click::Fix(key.clone()));
    }
    // What the glyph alone does not tell.
    if matches!(
        status,
        Status::Errored | Status::Risky | Status::Warned | Status::Incomplete
    ) {
        ui.label(RichText::new(&*state).size(11.5).color(color));
    }
    if set.is_none() && !case.sets.is_empty() {
        let open = view.sets.contains(&case.id);
        let text = crate::i18n::plural("tests_panel.sets", case.sets.len());
        let label = format!("{name}: {text}");
        if fold(ui, open, &text, &label).clicked() {
            click = Some(Click::Sets(case.id.clone()));
        }
    }
    if !output.is_empty() {
        let open = view.outputs.contains(&key);
        let text = t!("tests_panel.output");
        if fold(ui, open, &text, &format!("{name}: {text}")).clicked() {
            click = Some(Click::Output(key));
        }
    }
    click
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(id: &str, status: Status) -> Case {
        Case {
            id: id.into(),
            status,
            ..Case::default()
        }
    }

    fn ids<'a>(cases: impl Iterator<Item = (usize, &'a Case)>) -> Vec<&'a str> {
        cases.map(|(_, case)| case.id.as_str()).collect()
    }

    #[test]
    fn filter_matches_any_part_of_the_id_ignoring_case() {
        let cases = [
            case("parser::reads_numbers", Status::Passed),
            case("Parser::Reads_Strings", Status::Failed),
            case("lexer::skips_comments", Status::Unknown),
        ];
        assert_eq!(ids(visible(&cases, "")).len(), 3);
        assert_eq!(
            ids(visible(&cases, "PARSER::reads")),
            ["parser::reads_numbers", "Parser::Reads_Strings"]
        );
        assert_eq!(ids(visible(&cases, "comments")), ["lexer::skips_comments"]);
        assert_eq!(ids(visible(&cases, "missing")), Vec::<&str>::new());
    }

    #[test]
    fn failed_ids_keep_list_order_and_skip_the_rest() {
        let failed = |cases| {
            let explorer = crate::testing::Explorer::with(Runner::Cargo, cases);
            let picks = explorer.list().map_or_default(List::failed);
            picks.into_iter().map(|pick| pick.id).collect::<Vec<_>>()
        };
        let cases = vec![
            case("a::one", Status::Failed),
            case("a::two", Status::Passed),
            case("b::three", Status::Errored),
            case("b::four", Status::Running),
        ];
        assert_eq!(failed(cases), ["a::one", "b::three"]);
        assert_eq!(failed(Vec::new()), Vec::<String>::new());
    }

    #[test]
    fn rows_have_failed_data_sets_and_open_output() {
        let mut failed = case("A::two", Status::Failed);
        for (label, status) in [("#0", Status::Passed), ("#1", Status::Failed)] {
            failed.sets.push(crate::testing::Set {
                label: label.into(),
                status,
                output: "one\n\nthree\n".into(),
            });
        }
        let cases = [case("A::one", Status::Passed), failed];
        let mut view = TestsView::default();
        let start = [Row::Group(0), Row::Test(0, None), Row::Test(1, None)];
        assert_eq!(rows(&cases, &view)[..3], start);
        assert_eq!(rows(&cases, &view)[3..], [Row::Test(1, Some(1))]);
        view.outputs.insert(("A::two".into(), Some("#1".into())));
        view.sets.insert("A::two".into());
        let line = |range| Row::Line(1, Some(1), range);
        assert_eq!(
            rows(&cases, &view)[3..],
            [
                Row::Test(1, Some(0)),
                Row::Test(1, Some(1)),
                line(0..3),
                line(4..4),
                line(5..10)
            ]
        );
    }

    #[test]
    fn suites_stand_above_their_classes() {
        let of = |suite: &str, class: &str| Case {
            title: Some(crate::testing::Title {
                suite: suite.into(),
                group: class.into(),
                name: "test".into(),
            }),
            ..case(&format!("{suite}::{class}:test"), Status::Unknown)
        };
        let cases = [of("Unit", "A"), of("Unit", "B"), of("Web", "B")];
        assert_eq!(
            rows(&cases, &TestsView::default()),
            [
                Row::Suite(0),
                Row::Group(0),
                Row::Test(0, None),
                Row::Group(1),
                Row::Test(1, None),
                Row::Suite(2),
                Row::Group(2),
                Row::Test(2, None),
            ]
        );
    }

    #[test]
    fn only_rows_in_view_are_drawn() {
        let rows = vec![Row::Test(0, None); 10];
        let rows = Rows::new(rows, (Runner::Cargo, 0, 0, String::new()), 0.0);
        assert_eq!(rows.height(), 10.0 * TEST);
        assert_eq!(rows.within(egui::Rangef::new(0.0, TEST)), 0..1);
        assert_eq!(
            rows.within(egui::Rangef::new(TEST + 1.0, 3.0 * TEST + 1.0)),
            1..4
        );
        assert_eq!(
            rows.within(egui::Rangef::new(9.5 * TEST, 99.0 * TEST)),
            9..10
        );
        let empty = Rows::new(Vec::new(), (Runner::Cargo, 0, 0, String::new()), 0.0);
        assert_eq!(empty.within(egui::Rangef::new(0.0, 100.0)), 0..0);
    }

    #[test]
    fn every_status_has_its_own_glyph() {
        let glyphs: Vec<_> = [
            Status::Passed,
            Status::Warned,
            Status::Risky,
            Status::Failed,
            Status::Errored,
            Status::Skipped,
            Status::Incomplete,
            Status::Running,
            Status::Unknown,
        ]
        .into_iter()
        .map(|status| status_glyph(status).0)
        .collect();
        assert_eq!(glyphs, ["✓", "⚠", "?", "✗", "!", "○", "…", "◌", "·"]);
        assert_eq!(status_glyph(Status::Failed).1, pal().error);
        assert_eq!(status_glyph(Status::Passed).1, pal().green);
    }
}
