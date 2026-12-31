//! The results of tests, for the Tests panel and for a run configuration: a tree on the left, and
//! what is known about the chosen test beside it, or below it in a narrow panel.

mod bar;
mod details;
mod marks;
mod tree;

use crate::chrome;
use crate::list_row::ListRow;
use crate::output_links::{Link, Links};
use crate::testing::{List, Pick, Runner, Status};
use crate::theme::control;
use crate::theme::text;
use crate::ui::menu_icons::{self, MenuIcon};
use crate::{Key as Press, RichText, Ui, pal};
use bar::{Progress, paint_progress};
use details::Details;
use egui::{FontId, Rect, Response, Role, Sense, WidgetInfo, pos2, vec2};
use std::time::{Duration, Instant};
pub(crate) use tree::Key;
use tree::{Grouping, Item, Row, Shown, Tree};

/// The height of a row. It is fixed, so that only those in view are drawn: a project can have ten
/// thousand tests.
const ROW: f32 = crate::theme::row::DENSE;
/// How far a level is from the one above it.
const INDENT: f32 = 18.0;
/// The room for the triangle that opens a group, and for the mark of a state.
const ARROW: f32 = 18.0;
const MARK: f32 = 20.0;
/// A panel that is narrower has the details below the tree.
const WIDE: f32 = 640.0;
/// One that is this low has them beside the tree, unless it is narrower than the least width.
const LOW: f32 = 260.0;
const LEAST: f32 = 460.0;

/// What the person asks for.
#[derive(Debug, PartialEq)]
pub(crate) enum Act {
    RunAll,
    RunFailed,
    Stop,
    Run(Vec<Pick>),
    Open(String),
    Link(Link),
    Fix(Key),
    CopyConsole,
}

/// What the view has to know besides the results.
pub(crate) struct Facts {
    pub runner: Runner,
    /// Nothing else can be started now.
    pub busy: bool,
    /// These tests run now.
    pub running: bool,
    /// They were asked to end.
    pub stopping: bool,
    /// Where they run, for the person.
    pub place: String,
}

/// What the keys and the details are about.
#[derive(Clone, Debug, PartialEq)]
enum Chosen {
    Group(String),
    Test(Key),
}

#[derive(Default)]
pub(crate) struct ResultsView {
    search: String,
    shown: Shown,
    grouping: Grouping,
    chosen: Option<Chosen>,
    /// The person chose it. Otherwise the first failure is chosen.
    by_person: bool,
    /// Bring the chosen row into view.
    reveal: bool,
    /// Grows whenever other rows can be shown.
    changes: u64,
    laid: Laid,
    details: Details,
}

/// The rows as they were laid out for one state of the list.
#[derive(Default)]
struct Laid {
    about: Option<(Runner, u64, u64)>,
    tree: Tree,
    rows: Vec<Row>,
    at: Option<Instant>,
    took: Duration,
}

impl ResultsView {
    /// What was laid out belongs to another list.
    pub(crate) fn changed(&mut self) {
        self.laid = Laid::default();
        self.changes += 1;
    }

    /// Chooses a test, such as one that was started from its file.
    pub(crate) fn choose(&mut self, id: String, set: Option<String>) {
        self.chosen = Some(Chosen::Test((id, set)));
        self.by_person = true;
        self.reveal = true;
    }

    /// Lays the rows out again when something changed.
    fn lay_out(&mut self, ui: &Ui, list: &List, links: Option<&Links>, facts: &Facts) {
        let about = (facts.runner, list.changes, self.changes);
        if self.laid.about == Some(about) {
            return;
        }
        // Many results come one after another. The time for the rows stays a small part of all.
        let same = matches!(self.laid.about, Some((runner, _, changes))
            if (runner, changes) == (facts.runner, self.changes));
        let wait = self.laid.took * 10;
        if let Some(at) = self.laid.at.filter(|_| same && facts.running)
            && at.elapsed() < wait
        {
            ui.ctx().request_repaint_after(wait);
            return;
        }
        let start = Instant::now();
        let tree = Tree::new(list, facts.runner, self.grouping, links);
        if !self.by_person {
            self.choose_failure(&tree, list);
        }
        let rows = self.shown.rows(&tree, &list.cases);
        self.laid = Laid {
            about: Some(about),
            tree,
            rows,
            at: Some(Instant::now()),
            took: start.elapsed(),
        };
    }

    /// The first failure, unless one is chosen already.
    fn choose_failure(&mut self, tree: &Tree, list: &List) {
        if tree.counts.failed == 0 {
            self.chosen = None;
            return;
        }
        let failures = Shown::failures(tree, &list.cases);
        let kept = failures
            .iter()
            .any(|(key, _)| self.chosen.as_ref() == Some(&Chosen::Test(key.clone())));
        if !kept && let Some((key, above)) = failures.into_iter().next() {
            self.chosen = Some(Chosen::Test(key));
            self.open(above);
            self.reveal = true;
        }
    }

    fn open(&mut self, keys: Vec<String>) {
        for key in keys {
            self.shown.folds.insert(key, true);
        }
    }

    /// Goes to the failure before or after the chosen test.
    fn step(&mut self, list: &List, forward: bool) {
        let failures = Shown::failures(&self.laid.tree, &list.cases);
        let at = failures
            .iter()
            .position(|(key, _)| self.chosen.as_ref() == Some(&Chosen::Test(key.clone())));
        let count = failures.len();
        let next = match (at, forward) {
            (Some(at), true) => (at + 1) % count.max(1),
            (Some(at), false) => (at + count - 1) % count,
            (None, true) => 0,
            (None, false) => count.saturating_sub(1),
        };
        if let Some((key, above)) = failures.into_iter().nth(next) {
            self.open(above);
            self.chosen = Some(Chosen::Test(key));
            self.by_person = true;
            self.reveal = true;
            // A failure that a filter hides could not be seen.
            self.shown.hides.failed = false;
            self.search.clear();
            self.shown.search.clear();
            self.changes += 1;
        }
    }

    /// The line with the progress, the tree and the details.
    pub(crate) fn body(
        &mut self,
        ui: &mut Ui,
        list: &List,
        links: Option<&mut Links>,
        facts: &Facts,
    ) -> Option<Act> {
        self.lay_out(ui, list, links.as_deref(), facts);
        let progress: Option<Progress> = bar::progress(list, self.laid.tree.counts, facts);
        ui.spacing_mut().item_spacing.y = 0.0;
        paint_progress(ui, progress);
        let rect = ui.available_rect_before_wrap();
        ui.painter().rect_filled(rect, 0.0, pal().base);
        let least = if rect.height() < LOW { LEAST } else { WIDE };
        let wide = rect.width() >= least;
        let id = ui.scope_id().with(("result-tree", wide));
        let line = egui::Stroke::new(1.0_f32, pal().line);
        let mut act = None;
        if wide {
            let tree = egui::Panel::left(id)
                .frame(egui::Frame::new())
                .show_separator_line(false)
                .resizable(true)
                .default_size((rect.width() * 0.37).min(440.0))
                .size_range(180.0..=rect.width() - 260.0)
                .show(ui, |ui| act = self.tree(ui, list, facts));
            let edge = tree.response.rect;
            ui.painter().vline(edge.right(), edge.y_range(), line);
        } else {
            let tree = egui::Panel::top(id)
                .frame(egui::Frame::new())
                .show_separator_line(false)
                .resizable(true)
                .default_size(rect.height() * 0.58)
                .size_range(60.0..=(rect.height() - 70.0).max(61.0))
                .show(ui, |ui| act = self.tree(ui, list, facts));
            let edge = tree.response.rect;
            ui.painter().hline(edge.x_range(), edge.bottom(), line);
        }
        let margin = egui::Margin {
            left: if wide { 18 } else { 14 },
            right: 8,
            top: if wide { 10 } else { 6 },
            bottom: 4,
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(margin))
            .show(ui, |ui| self.chosen_details(ui, list, links, facts))
            .inner
            .or(act)
    }

    fn chosen_details(
        &mut self,
        ui: &mut Ui,
        list: &List,
        links: Option<&mut Links>,
        facts: &Facts,
    ) -> Option<Act> {
        match &self.chosen {
            Some(Chosen::Test((id, set))) => {
                let case = list.case(id)?;
                let label = |set: &String| case.sets.iter().position(|it| it.label == *set);
                let set = set.as_ref().and_then(label);
                self.details.show(ui, case, set, links, facts)
            }
            Some(Chosen::Group(key)) => {
                let mut nodes = self.laid.tree.nodes.iter();
                let at = nodes.position(|node| node.key == *key)?;
                self.group_details(ui, list, at, facts)
            }
            None => self.no_details(ui, list, facts),
        }
    }

    /// Nothing is chosen: how the run ended, and what the person can do.
    fn no_details(&self, ui: &mut Ui, list: &List, facts: &Facts) -> Option<Act> {
        let counts = self.laid.tree.counts;
        if facts.running {
            return None;
        }
        // Some runners do not tell how many tests are left.
        let title = match list.missing {
            0 => list
                .stopped
                .then(|| t!("results.stopped_title").into_owned()),
            missing => Some(crate::i18n::plural("results.missing", missing)),
        };
        if let Some(title) = title {
            let texts = (title.as_str(), &*t!("results.missing.hint"));
            let again = t!("results.again");
            let again = (!facts.busy).then_some(&*again);
            let mark = (Status::Unknown, pal().amber);
            let clicked = details::nothing_chosen(ui, mark, texts, again);
            return clicked.then_some(Act::RunAll);
        }
        let ran = counts.passed > 0 && counts.failed == 0 && counts.unknown == 0;
        let hint = t!("results.details.choose");
        if ran {
            let title = t!("results.all_passed");
            let mark = (Status::Passed, pal().green);
            details::nothing_chosen(ui, mark, (&title, &hint), None);
        } else {
            ui.label(RichText::new(hint).color(pal().muted));
        }
        None
    }

    fn group_details(&self, ui: &mut Ui, list: &List, at: usize, facts: &Facts) -> Option<Act> {
        let node = &self.laid.tree.nodes[at];
        let mut act = None;
        let size = vec2(ui.available_width(), 36.0);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(size, layout, |ui| {
            let (text, name) = (t!("results.run"), t!("results.run_chosen_group"));
            let free = !facts.busy;
            let button = marks::button(ui, (MenuIcon::Play, &text, &name), free, true);
            if button.clicked() {
                act = Some(Act::Run(self.picks(list, Item::Group(at))));
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                marks::show(ui, node.counts.status());
                let name = RichText::new(&node.label).size(text::HEADING).strong();
                ui.add(egui::Label::new(name.color(pal().ink)).truncate());
            });
        });
        let counts = node.counts;
        let parts = [
            (counts.failed, "results.count.failed"),
            (counts.passed, "results.count.passed"),
            (counts.skipped, "results.count.skipped"),
            (counts.running, "results.count.running"),
            (counts.unknown, "results.count.unknown"),
        ];
        let parts = parts.into_iter().filter(|(count, _)| *count > 0);
        let mut parts: Vec<_> = parts
            .map(|(count, key)| t!(key, count = count).into_owned())
            .collect();
        parts.extend(node.time.filter(|time| !time.is_zero()).map(group_time));
        let text = RichText::new(parts.join(" · ")).size(text::SMALL);
        ui.label(text.color(pal().muted));
        act
    }

    /// The tests of a row, to run them.
    fn picks(&self, list: &List, item: Item) -> Vec<Pick> {
        let at = match item {
            Item::Test(at, set) => {
                let case = list.cases.get(at);
                let pick = case.map(|case| {
                    let set = set.and_then(|set| case.sets.get(set));
                    details::pick(case, set.map(|set| set.label.clone()))
                });
                return pick.into_iter().collect();
            }
            Item::Group(at) => at,
        };
        if let Some(suite) = &self.laid.tree.nodes[at].suite {
            return vec![Pick::suite(suite)];
        }
        let cases = self.laid.tree.cases(at).into_iter();
        let cases = cases.filter_map(|case| list.cases.get(case));
        cases.map(|case| details::pick(case, None)).collect()
    }

    fn position(&self, list: &List) -> Option<usize> {
        let chosen = self.chosen.as_ref()?;
        self.laid
            .rows
            .iter()
            .position(|row| self.is(list, chosen, row))
    }

    fn is(&self, list: &List, chosen: &Chosen, row: &Row) -> bool {
        match (chosen, row.item) {
            (Chosen::Group(key), Item::Group(at)) => self.laid.tree.nodes[at].key == *key,
            (Chosen::Test((id, set)), Item::Test(at, own)) => {
                let Some(case) = list.cases.get(at).filter(|case| case.id == *id) else {
                    return false;
                };
                let own = own.and_then(|own| case.sets.get(own));
                own.map(|own| &own.label) == set.as_ref()
            }
            _ => false,
        }
    }

    /// Chooses what a row shows.
    fn choose_row(&mut self, list: &List, at: usize) {
        let Some(row) = self.laid.rows.get(at) else {
            return;
        };
        self.chosen = match row.item {
            Item::Group(at) => Some(Chosen::Group(self.laid.tree.nodes[at].key.clone())),
            Item::Test(at, set) => list.cases.get(at).map(|case| {
                let set = set.and_then(|set| case.sets.get(set));
                Chosen::Test((case.id.clone(), set.map(|set| set.label.clone())))
            }),
        };
        self.by_person = true;
        self.reveal = true;
    }

    /// Opens or closes what is below a row.
    fn fold_row(&mut self, list: &List, at: usize) {
        let Some(row) = self.laid.rows.get(at) else {
            return;
        };
        let key = match row.item {
            Item::Group(at) => self.laid.tree.nodes[at].key.clone(),
            Item::Test(at, _) => list.cases[at].id.clone(),
        };
        if let Some(open) = row.open {
            self.shown.folds.insert(key, !open);
            self.changes += 1;
        }
    }

    /// Does what the keys ask for. Returns a test to open.
    fn keys(&mut self, ui: &Ui, list: &List, page: usize) -> Option<Act> {
        let last = self.laid.rows.len().checked_sub(1)?;
        let at = self.position(list);
        let pressed = |key| ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
        let steps = [
            (Press::ArrowDown, at.map_or(0, |at| at + 1)),
            (Press::ArrowUp, at.map_or(last, |at| at.saturating_sub(1))),
            (Press::PageDown, at.unwrap_or(0) + page),
            (Press::PageUp, at.unwrap_or(0).saturating_sub(page)),
            (Press::Home, 0),
            (Press::End, last),
        ];
        for (key, to) in steps {
            if pressed(key) {
                self.choose_row(list, to.min(last));
                return None;
            }
        }
        let at = at?;
        let row = self.laid.rows[at];
        if pressed(Press::ArrowRight) {
            match row.open {
                Some(false) => self.fold_row(list, at),
                Some(true) => self.choose_row(list, (at + 1).min(last)),
                None => {}
            }
        }
        if pressed(Press::ArrowLeft) {
            if row.open == Some(true) {
                self.fold_row(list, at);
            } else if let Some(parent) = self.laid.rows[..at]
                .iter()
                .rposition(|above| above.depth < row.depth)
            {
                self.choose_row(list, parent);
            }
        }
        if pressed(Press::Enter) {
            if let Item::Test(case, _) = row.item {
                return Some(Act::Open(list.cases.get(case)?.id.clone()));
            }
            self.fold_row(list, at);
        }
        None
    }

    fn tree(&mut self, ui: &mut Ui, list: &List, facts: &Facts) -> Option<Act> {
        let rect = ui.available_rect_before_wrap();
        // One stop for the Tab key; inside, the arrows move.
        let id = ui.scope_id().with("results-tree");
        let focus = ui.interact(rect, id, Sense::focusable_noninteractive());
        let mut act = None;
        if focus.has_focus() {
            let arrows = egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                ..egui::EventFilter::default()
            };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(id, arrows));
            act = self.keys(ui, list, chrome::whole(rect.height() / ROW).max(1));
        }
        let position = self.position(list);
        let current = position.map(|at| self.row_name(list, self.laid.rows[at]));
        focus.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::Tree, true, t!("results.tree"));
            info.current_text_value.clone_from(&current);
            info
        });
        if self.laid.rows.is_empty() && !list.cases.is_empty() {
            let text = RichText::new(t!("results.nothing_shown"));
            ui.add_space(8.0);
            ui.label(text.color(pal().muted));
        }
        let mut area = egui::ScrollArea::vertical()
            .id_salt("results-rows")
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.reveal)
            && let Some(at) = position.or_else(|| self.position(list))
        {
            let key = ui.scope_id().with("results-offset");
            let offset: f32 = ui.data(|data| data.get_temp(key)).unwrap_or_default();
            let (top, height) = (at as f32 * ROW, rect.height());
            // Only as far as it is needed.
            if top < offset {
                area = area.vertical_scroll_offset(top);
            } else if top + ROW > offset + height {
                area = area.vertical_scroll_offset(top + ROW - height);
            }
        }
        let mut clicked = None;
        let output = chrome::show_rows(ui, area, ROW, self.laid.rows.len(), |ui, range| {
            for at in range {
                let chosen = position == Some(at);
                clicked = self.row(ui, list, (at, chosen), facts).or(clicked.take());
            }
        });
        let key = ui.scope_id().with("results-offset");
        ui.data_mut(|data| data.insert_temp(key, output.state.clamped_offset().y));
        match clicked {
            Some(Clicked::Fold(at)) => self.fold_row(list, at),
            Some(Clicked::Run(at)) => {
                act = Some(Act::Run(self.picks(list, self.laid.rows[at].item)));
            }
            Some(Clicked::Row(at, twice)) => {
                self.choose_row(list, at);
                self.reveal = false;
                ui.memory_mut(|memory| memory.request_focus(id));
                if twice {
                    match self.laid.rows[at].item {
                        Item::Group(_) => self.fold_row(list, at),
                        Item::Test(case, _) => {
                            act = Some(Act::Open(list.cases.get(case)?.id.clone()));
                        }
                    }
                }
            }
            None => {}
        }
        if focus.has_focus() {
            let border = egui::Stroke::new(1.0_f32, pal().accent_line);
            let inside = egui::StrokeKind::Inside;
            ui.painter().rect_stroke(rect, 0.0, border, inside);
        }
        act
    }

    /// The name of a row for screen readers.
    fn row_name(&self, list: &List, row: Row) -> String {
        match row.item {
            Item::Group(at) => {
                let node = &self.laid.tree.nodes[at];
                let state = if node.counts.failed > 0 {
                    crate::i18n::plural("results.failures", node.counts.failed)
                } else {
                    node.counts.status().name().into_owned()
                };
                format!("{}: {state}", node.label)
            }
            Item::Test(at, set) => {
                let Some(case) = list.cases.get(at) else {
                    return String::new();
                };
                match set.and_then(|set| case.sets.get(set)) {
                    Some(set) => format!("{}: {}", set_label(&set.label), set.status.name()),
                    None => format!("{}: {}", case.name(), case.status.name()),
                }
            }
        }
    }

    fn row(
        &self,
        ui: &mut Ui,
        list: &List,
        (at, chosen): (usize, bool),
        facts: &Facts,
    ) -> Option<Clicked> {
        let row = *self.laid.rows.get(at)?;
        // The keys go to the tree, so a row is no stop of its own.
        let size = vec2(ui.available_width(), ROW);
        let (rect, response) = ui.allocate_exact_size(size, Sense::CLICK);
        let name = self.row_name(list, row);
        response.widget_info(|| WidgetInfo::selected(Role::TreeItem, true, chosen, &name));
        let hovered = ui.rect_contains_pointer(rect);
        let look_of_row = ListRow::new().selected(chosen);
        look_of_row.fill(ui, rect, hovered);
        let mut clicked = None;
        let look = self.look(list, row.item)?;
        let mut left = rect.left() + 8.0 + f32::from(row.depth) * INDENT;
        if let Some(open) = row.open {
            let place = Rect::from_min_size(pos2(left - 2.0, rect.top()), vec2(ARROW, ROW));
            let id = ui.scope_id().with(("fold", at));
            let arrow = ui.interact(place, id, Sense::CLICK);
            let name = if open {
                t!("results.close_group", name = look.label)
            } else {
                t!("results.open_group", name = look.label)
            };
            arrow.widget_info(|| WidgetInfo::labeled(Role::Button, true, &*name));
            paint_arrow(ui, place.center(), open, arrow.hovered());
            if arrow.clicked() {
                clicked = Some(Clicked::Fold(at));
            }
        }
        left += ARROW;
        let mark = pos2(left + 7.0, rect.center().y);
        marks::paint(ui, mark, 1.0, look.status, marks::color(look.status));
        left += MARK;
        let mut right = rect.right() - 12.0;
        let small = FontId::proportional(text::SMALL);
        let mut end = |text: String, color| {
            let galley = ui.painter().layout_no_wrap(text, small.clone(), color);
            right -= galley.size().x;
            let at = pos2(right, rect.center().y - galley.size().y / 2.0);
            ui.painter().galley(at, galley, color);
            right -= 8.0;
        };
        if let Some(time) = look.time.clone() {
            end(time, pal().muted);
        }
        if look.failed > 0 {
            end(look.failed.to_string(), pal().error);
        }
        let place = Rect::from_center_size(pos2(right - 8.0, rect.center().y), vec2(20.0, ROW));
        if self.run_button(ui, (at, hovered), (place, &look), facts) {
            clicked = Some(Clicked::Run(at));
        }
        if hovered {
            right = place.left() - 2.0;
        }
        let ink = look_of_row.ink();
        let text = look.label.replace('\n', "⏎");
        let font = FontId::proportional(text::BODY);
        if chrome::text_cell(ui, rect, (left, right - left), (&text, font, ink)) {
            response.clone().on_hover_text(&text);
        }
        if clicked.is_none() && response.clicked() {
            clicked = Some(Clicked::Row(at, response.double_clicked()));
        }
        clicked
    }

    /// The button that runs what a row shows. It is seen under the pointer.
    fn run_button(
        &self,
        ui: &Ui,
        (at, hovered): (usize, bool),
        (place, look): (Rect, &Look),
        facts: &Facts,
    ) -> bool {
        let row = self.laid.rows[at];
        let suite = match row.item {
            Item::Group(at) => self.laid.tree.nodes[at].suite.is_some(),
            Item::Test(..) => false,
        };
        let name = match row.item {
            Item::Group(_) if suite => t!("tests_panel.run_suite", name = look.label),
            Item::Group(_) => t!("results.run_group", name = look.label),
            Item::Test(..) => t!("tests_panel.run_one", name = look.label),
        };
        let id = ui.scope_id().with(("run", at));
        let sense = if facts.busy {
            Sense::hover()
        } else {
            Sense::CLICK
        };
        let run = ui.interact(place, id, sense);
        run.widget_info(|| WidgetInfo::labeled(Role::Button, !facts.busy, &*name));
        if hovered && !facts.busy {
            let color = if run.hovered() {
                pal().ink
            } else {
                pal().green
            };
            menu_icons::paint(
                ui,
                Rect::from_center_size(place.center(), vec2(control::ICON, control::ICON)),
                MenuIcon::Play,
                color,
            );
        }
        run.on_hover_text(&*name).clicked()
    }

    /// What a row shows.
    fn look(&self, list: &List, item: Item) -> Option<Look> {
        Some(match item {
            Item::Group(at) => {
                let node = &self.laid.tree.nodes[at];
                // A group without a time of its own says nothing.
                let ran = node.counts.passed + node.counts.failed > 0;
                Look {
                    label: node.label.clone(),
                    status: node.counts.status(),
                    failed: node.counts.failed,
                    time: node.time.filter(|_| ran).map(group_time),
                }
            }
            Item::Test(at, None) => {
                let case = list.cases.get(at)?;
                let failed = case.sets.iter().filter(|set| set.status.is_failure());
                Look {
                    label: case.name().to_owned(),
                    status: case.status,
                    failed: failed.count(),
                    time: case.time.map(test_time),
                }
            }
            Item::Test(at, Some(set)) => {
                let set = list.cases.get(at)?.sets.get(set)?;
                Look {
                    label: set_label(&set.label).to_owned(),
                    status: set.status,
                    failed: 0,
                    time: set.time.map(test_time),
                }
            }
        })
    }
}

/// The mark of an error, in front of a text about it.
pub(crate) fn error_mark(ui: &mut Ui) {
    marks::show(ui, Status::Errored);
}

/// The button that gives something to the agent.
pub(crate) fn agent_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    let button = (MenuIcon::Sparkles, text, text);
    marks::button(ui, button, enabled, true)
}

struct Look {
    label: String,
    status: Status,
    failed: usize,
    time: Option<String>,
}

enum Clicked {
    Fold(usize),
    Run(usize),
    /// A row, and whether it was clicked twice.
    Row(usize, bool),
}

/// A text that begins with a capital letter.
fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(char::to_uppercase);
    first.into_iter().flatten().chain(letters).collect()
}

/// The name of a data set without the signs that a runner puts around it.
fn set_label(label: &str) -> &str {
    let inside = |start, end| label.strip_prefix(start)?.strip_suffix(end);
    inside('"', '"')
        .or_else(|| inside('[', ']'))
        .unwrap_or(label)
}

/// Seconds with this many digits after the point, which is a comma in Polish.
fn seconds(time: Duration, digits: usize) -> String {
    if time.as_secs() >= 60 {
        return format!("{} min {} s", time.as_secs() / 60, time.as_secs() % 60);
    }
    let text = format!("{:.digits$} s", time.as_secs_f64());
    if &*rust_i18n::locale() == "pl" {
        text.replace('.', ",")
    } else {
        text
    }
}

/// How long a test took: `82 ms` or `1.25 s`.
fn test_time(time: Duration) -> String {
    match time.as_millis() {
        0 => "< 1 ms".into(),
        millis @ 1..1000 => format!("{millis} ms"),
        _ => seconds(time, 2),
    }
}

fn group_time(time: Duration) -> String {
    seconds(time, 2)
}

pub(super) fn run_time(time: Duration) -> String {
    seconds(time, 1)
}

pub(super) fn whole_time(time: Duration) -> String {
    seconds(time, 0)
}

fn paint_arrow(ui: &Ui, center: egui::Pos2, open: bool, lit: bool) {
    let ink = if lit { pal().ink } else { pal().muted };
    let points = if open {
        [(-3.5, -2.0), (0.0, 1.5), (3.5, -2.0)]
    } else {
        [(-1.5, -3.5), (2.0, 0.0), (-1.5, 3.5)]
    };
    let points = points.map(|(x, y)| center + vec2(x, y)).to_vec();
    let stroke = egui::Stroke::new(1.4_f32, ink);
    ui.painter().add(egui::Shape::line(points, stroke));
}

/// A heading that shows or hides what is below it, with a remark behind it.
pub(super) fn fold(ui: &mut Ui, open: bool, text: &str, remark: &str) -> Response {
    let layout = |text: &str| {
        let font = FontId::proportional(text::SMALL);
        ui.painter()
            .layout_no_wrap(text.to_owned(), font, pal().muted)
    };
    let (galley, after) = (layout(text), layout(remark));
    let next = ARROW + galley.size().x + 8.0;
    let size = vec2(next + after.size().x, 22.0);
    // With a remark there is nothing below it.
    let sense = if remark.is_empty() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let lit = response.hovered() && remark.is_empty() || response.has_focus();
    paint_arrow(ui, rect.left_center() + vec2(6.0, 0.0), open, lit);
    let y = rect.center().y - galley.size().y / 2.0;
    let ink = if lit { pal().ink } else { pal().muted };
    let at = pos2(rect.left() + ARROW, y);
    ui.painter()
        .galley_with_override_text_color(at, galley, ink);
    let color = pal().muted.gamma_multiply(0.8);
    let at = pos2(rect.left() + next, y);
    ui.painter()
        .galley_with_override_text_color(at, after, color);
    let enabled = ui.is_enabled();
    let name = format!("{text} {remark}");
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, open, name.trim()));
    if remark.is_empty() {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

#[cfg(test)]
mod tests;
