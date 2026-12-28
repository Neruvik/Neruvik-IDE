//! The row above the results: what can be done, what is shown, and how the run goes.

use super::marks;
use super::tree::{Counts, Grouping};
use super::{Act, Facts, ResultsView, run_time, whole_time};
use crate::button::IconButton;
use crate::testing::{List, Page, Status};
use crate::theme::control;
use crate::ui::menu_icons::{self, MenuIcon};
use crate::{Color32, Stroke, Ui, pal};
use egui::{Align, FontId, Layout, Rect, Role, Sense, WidgetInfo, pos2, vec2};

/// The height of a row of buttons.
const HEIGHT: f32 = 42.0;
/// A bar that is narrower has the filters and the search in a second row.
const ROOMY: f32 = 860.0;
/// Below this the choice of groups is only an icon, and nothing is said in words.
const NARROW: f32 = 520.0;
/// A panel that is lower has all in one row, with less said in words.
const LOW: f32 = 260.0;

/// How a run goes or how it ended: in a color, and what is said beside it.
pub(super) struct Summary {
    pub text: String,
    pub color: Color32,
    pub rest: String,
}

/// Which part of a run is done, and which failed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Progress {
    pub failed: f32,
    pub done: f32,
}

pub(super) fn progress(list: &List, counts: Counts, facts: &Facts) -> Option<Progress> {
    let part = |some: usize, all: usize| some as f32 / all.max(1) as f32;
    let (done, all) = list.progress();
    let settled = counts.passed + counts.failed + counts.skipped;
    if facts.running || list.stopped || list.missing > 0 {
        // Without a known end there is nothing to measure.
        let known = !facts.running && list.missing > 0;
        let all = all.or(known.then_some(settled + list.missing))?;
        let failed = counts.failed.min(done);
        return Some(Progress {
            failed: part(failed, all),
            done: part(done, all).min(1.0),
        });
    }
    (settled > 0).then(|| Progress {
        failed: part(counts.failed, settled),
        done: 1.0,
    })
}

impl Summary {
    pub(super) fn of(list: &List, counts: Counts, facts: &Facts) -> Option<Self> {
        let time = list.time()?;
        let mut rest = vec![run_time(time), facts.place.clone()];
        let (done, all) = list.progress();
        let settled = counts.passed + counts.failed + counts.skipped;
        let (text, color) = if facts.running {
            rest[0] = whole_time(time);
            let text = if let Some(all) = all {
                t!("results.done_of", done = done, all = all)
            } else {
                t!("results.done", done = done)
            };
            (text.into_owned(), pal().accent)
        } else if list.stopped {
            let known = (list.missing > 0).then_some(settled + list.missing);
            let text = if let Some(all) = all.or(known) {
                t!("results.stopped", done = done, all = all)
            } else {
                t!("results.stopped_at", done = done)
            };
            (text.into_owned(), pal().amber)
        } else if settled == 0 {
            if let Some(code) = list.code {
                rest.insert(0, t!("results.code", code = code).into_owned());
            }
            (t!("results.not_started").into_owned(), pal().error)
        } else if counts.failed > 0 {
            let all = counts.all();
            let text = if counts.errored == counts.failed {
                t!("results.errored_of", failed = counts.failed, all = all)
            } else {
                t!("results.failed_of", failed = counts.failed, all = all)
            };
            (text.into_owned(), pal().error)
        } else if list.missing > 0 {
            let text = crate::i18n::plural("results.missing", list.missing);
            (text, pal().amber)
        } else {
            if counts.skipped > 0 {
                let skipped = crate::i18n::plural("results.skipped", counts.skipped);
                rest.insert(0, skipped);
            }
            let text = crate::i18n::plural("results.passed", counts.passed);
            (text, pal().green)
        };
        Some(Self {
            text,
            color,
            rest: rest.join(" · "),
        })
    }

    /// Draws it from the right, as much of it as fits.
    fn show(&self, ui: &mut Ui, room: f32) {
        let layout = |text: &str, color| {
            let font = FontId::proportional(12.5);
            ui.painter().layout_no_wrap(text.to_owned(), font, color)
        };
        let text = layout(&self.text, self.color);
        let rest = layout(&self.rest, pal().muted);
        let gap = 8.0;
        let whole = text.size().x + gap + rest.size().x;
        let shows_rest = whole <= room;
        let width = if shows_rest { whole } else { text.size().x };
        if width > room {
            return;
        }
        let (rect, response) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
        let name = format!("{} {}", self.text, self.rest);
        response.widget_info(|| WidgetInfo::labeled(Role::Status, true, &name));
        response.on_hover_text(&name);
        let y = |galley: &egui::Galley| rect.center().y - galley.size().y / 2.0;
        let next = rect.left() + text.size().x + gap;
        let at = pos2(rect.left(), y(&text));
        ui.painter().galley(at, text, self.color);
        if shows_rest {
            let at = pos2(next, y(&rest));
            ui.painter().galley(at, rest, pal().muted);
        }
    }
}

/// Lays out one row of the bar.
fn row(ui: &mut Ui, layout: Layout, add: impl FnOnce(&mut Ui)) {
    let size = vec2(ui.available_width(), HEIGHT);
    // The least width of a panel at a side has room for all buttons too.
    let gap = if size.x < NARROW { 1.0 } else { 4.0 };
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.add_space(8.0);
        add(ui);
    });
}

fn line(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, 18.0), Sense::hover());
    let stroke = Stroke::new(1.0_f32, pal().line);
    ui.painter().vline(rect.center().x, rect.y_range(), stroke);
}

/// The two pages of a run that runs tests.
fn pages(ui: &mut Ui, shown: Page) -> Option<Page> {
    let mut chosen = None;
    let font = FontId::proportional(12.5);
    let names = [
        (Page::Tests, t!("results.page.tests")),
        (Page::Console, t!("results.page.console")),
    ];
    let texts = names.map(|(page, name)| {
        let ink = if page == shown {
            pal().active_ink
        } else {
            pal().muted
        };
        let galley = ui
            .painter()
            .layout_no_wrap(name.to_string(), font.clone(), ink);
        (page, name, galley, ink)
    });
    let widths = texts.iter().map(|(_, _, galley, _)| galley.size().x + 20.0);
    let size = vec2(widths.sum::<f32>() + 4.0, 28.0);
    let (whole, _) = ui.allocate_exact_size(size, Sense::hover());
    let stroke = Stroke::new(1.0_f32, pal().line);
    let inside = egui::StrokeKind::Inside;
    ui.painter().rect(whole, 6.0, pal().rail, stroke, inside);
    let mut left = whole.left() + 2.0;
    for (page, name, galley, ink) in texts {
        let size = vec2(galley.size().x + 20.0, 24.0);
        let rect = Rect::from_min_size(pos2(left, whole.top() + 2.0), size);
        left = rect.right();
        let id = ui.scope_id().with(("page", name.as_ref()));
        let response = ui.interact(rect, id, Sense::click());
        let label = t!("results.page", page = name);
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, page == shown, &*label));
        if page == shown {
            ui.painter().rect_filled(rect, 5.0, pal().active);
        }
        if response.has_focus() || response.hovered() && page != shown {
            let stroke = Stroke::new(1.0_f32, pal().accent_line);
            ui.painter().rect_stroke(rect, 5.0, stroke, inside);
        }
        let at = rect.center() - galley.size() / 2.0;
        ui.painter().galley(at, galley, ink);
        if response.clicked() {
            chosen = Some(page);
        }
    }
    chosen
}

impl ResultsView {
    /// Draws the bar. A run configuration has two pages, and the chosen one is changed here.
    pub(crate) fn bar(
        &mut self,
        ui: &mut Ui,
        list: &List,
        facts: &Facts,
        mut page: Option<&mut Page>,
    ) -> Option<Act> {
        let counts = self.laid.tree.counts;
        let console = page.as_deref() == Some(&Page::Console);
        let width = ui.available_width();
        let tight = (NARROW..ROOMY).contains(&width) && ui.available_height() < LOW;
        let roomy = width >= ROOMY || console || tight;
        let in_words = width >= NARROW && !tight;
        let summary = Summary::of(list, counts, facts);
        let mut act = None;
        row(ui, Layout::right_to_left(Align::Center), |ui| {
            if let Some(page) = &mut page
                && let Some(chosen) = pages(ui, **page)
            {
                **page = chosen;
            }
            ui.add_space(8.0);
            // What the buttons on the left need.
            let left = match (console, roomy) {
                (true, _) => 170.0,
                (false, true) if tight => 480.0,
                (false, true) => 600.0,
                (false, false) if width >= NARROW => 330.0,
                (false, false) => 210.0,
            };
            if let Some(summary) = &summary {
                summary.show(ui, ui.available_width() - left);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(8.0);
                act = Self::runs(ui, list, facts);
                if console {
                    line(ui);
                    if ui
                        .add(IconButton::new(MenuIcon::Copy, t!("common.copy")))
                        .clicked()
                    {
                        act = Some(Act::CopyConsole);
                    }
                    return;
                }
                line(ui);
                self.steps(ui, list);
                line(ui);
                if roomy {
                    self.filters(ui, list, facts);
                    line(ui);
                }
                self.groups(ui, in_words);
                if roomy {
                    ui.add_space(4.0);
                    let room = ui.available_width().min(190.0);
                    self.find(ui, room);
                }
            });
        });
        if !roomy {
            row(ui, Layout::left_to_right(Align::Center), |ui| {
                self.filters(ui, list, facts);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(8.0);
                    let room = ui.available_width().min(190.0);
                    self.find(ui, room);
                });
            });
        }
        act
    }

    fn runs(ui: &mut Ui, list: &List, facts: &Facts) -> Option<Act> {
        let mut act = None;
        let failed = list.counts().1;
        let free = !facts.busy;
        let run = t!("tests_panel.run_all");
        if ui
            .add(
                IconButton::new(MenuIcon::Play, run)
                    .tint(pal().green)
                    .enabled(free),
            )
            .clicked()
        {
            act = Some(Act::RunAll);
        }
        let again = t!("tests_panel.run_failed", count = failed);
        if ui
            .add(
                IconButton::new(MenuIcon::PlayFailed, again)
                    .tint(pal().error)
                    .enabled(free && failed > 0),
            )
            .clicked()
        {
            act = Some(Act::RunFailed);
        }
        let stops = facts.running && !facts.stopping;
        if ui
            .add(
                IconButton::new(MenuIcon::Stop, t!("results.stop"))
                    .tint(pal().error)
                    .enabled(stops),
            )
            .clicked()
        {
            act = Some(Act::Stop);
        }
        act
    }

    fn steps(&mut self, ui: &mut Ui, list: &List) {
        let failed = self.laid.tree.counts.failed > 0;
        if ui
            .add(IconButton::new(MenuIcon::ArrowUp, t!("results.previous_failure")).enabled(failed))
            .clicked()
        {
            self.step(list, false);
        }
        if ui
            .add(IconButton::new(MenuIcon::ArrowDown, t!("results.next_failure")).enabled(failed))
            .clicked()
        {
            self.step(list, true);
        }
    }

    /// Shows or hides results by their state, with how many there are.
    fn filters(&mut self, ui: &mut Ui, list: &List, facts: &Facts) {
        let counts = self.laid.tree.counts;
        let hides = &mut self.shown.hides;
        let mut changed = false;
        let failure = if counts.failed > 0 && counts.failed == counts.errored {
            Status::Errored
        } else {
            Status::Failed
        };
        let mut chip = |ui: &mut Ui, status: Status, count: usize, hidden: &mut bool| {
            let shown = !*hidden && count > 0;
            let ink = if shown { pal().ink } else { pal().muted };
            let font = FontId::proportional(12.5);
            let galley = ui.painter().layout_no_wrap(count.to_string(), font, ink);
            let size = vec2(galley.size().x + 34.0, 26.0);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let name = t!("results.filter", state = status.name(), count = count);
            response.widget_info(|| WidgetInfo::selected(Role::Button, true, !*hidden, &*name));
            let fill = match (shown, response.hovered()) {
                (_, true) => pal().hover,
                (true, false) => pal().card,
                (false, false) => Color32::TRANSPARENT,
            };
            let line = if response.has_focus() {
                pal().accent
            } else {
                pal().line
            };
            let stroke = Stroke::new(1.0_f32, line);
            let inside = egui::StrokeKind::Inside;
            ui.painter().rect(rect, 6.0, fill, stroke, inside);
            let color = if *hidden {
                pal().muted
            } else {
                marks::color(status)
            };
            let mark = rect.left_center() + vec2(14.0, 0.0);
            marks::paint(ui, mark, 0.9, status, color);
            let at = pos2(rect.left() + 25.0, rect.center().y - galley.size().y / 2.0);
            ui.painter().galley(at, galley, ink);
            if response.on_hover_text(&*name).clicked() {
                *hidden = !*hidden;
                changed = true;
            }
        };
        chip(ui, failure, counts.failed, &mut hides.failed);
        chip(ui, Status::Passed, counts.passed, &mut hides.passed);
        chip(ui, Status::Skipped, counts.skipped, &mut hides.skipped);
        let ended = !facts.running && list.time().is_some();
        if ended && counts.unknown > 0 || hides.unknown {
            chip(ui, Status::Unknown, counts.unknown, &mut hides.unknown);
        }
        if changed {
            self.changes += 1;
        }
    }

    /// By what the tests are grouped.
    fn groups(&mut self, ui: &mut Ui, in_words: bool) {
        let names = [
            (
                Grouping::Structure,
                t!("results.group.structure"),
                MenuIcon::Structure,
            ),
            (
                Grouping::Directory,
                t!("results.group.directory"),
                MenuIcon::Directory,
            ),
        ];
        let shown = names
            .iter()
            .find(|(grouping, ..)| *grouping == self.grouping);
        let Some((_, name, icon)) = shown else {
            return;
        };
        let font = FontId::proportional(12.5);
        let text = if in_words { name.as_ref() } else { "" };
        let galley = ui
            .painter()
            .layout_no_wrap(text.to_owned(), font, pal().ink);
        let size = vec2(galley.size().x + if in_words { 46.0 } else { 28.0 }, 28.0);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let label = t!("results.group");
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::ComboBox, true, &*label);
            info.current_text_value = Some(name.to_string());
            info
        });
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 6.0, pal().hover);
        }
        let place = rect.left_center() + vec2(14.0, 0.0);
        menu_icons::paint(
            ui,
            Rect::from_center_size(place, vec2(control::ICON, control::ICON)),
            *icon,
            pal().muted,
        );
        let at = pos2(rect.left() + 27.0, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(at, galley, pal().ink);
        if in_words {
            super::paint_arrow(ui, rect.right_center() - vec2(10.0, 0.0), true, false);
        }
        let mut chosen = None;
        egui::Popup::menu(&response).show(|ui| {
            for (grouping, name, _) in &names {
                let current = *grouping == self.grouping;
                if ui.selectable_label(current, &**name).clicked() {
                    chosen = Some(*grouping);
                }
            }
        });
        response.on_hover_text(&*label);
        if let Some(grouping) = chosen.filter(|grouping| *grouping != self.grouping) {
            self.grouping = grouping;
            self.reveal = true;
            self.changes += 1;
        }
    }

    fn find(&mut self, ui: &mut Ui, width: f32) {
        let field = egui::TextEdit::singleline(&mut self.search)
            .font(FontId::proportional(12.5))
            .hint_text(t!("tests_panel.filter.hint"))
            .margin(egui::Margin {
                left: 26,
                right: 8,
                top: 5,
                bottom: 5,
            })
            .min_size(vec2(0.0, 28.0))
            .align(egui::Align2::LEFT_CENTER)
            .desired_width(width.max(60.0));
        let response = ui.add(field);
        let place = response.rect.left_center() + vec2(14.0, 0.0);
        menu_icons::paint(
            ui,
            Rect::from_center_size(place, vec2(control::ICON, control::ICON)),
            MenuIcon::Search,
            pal().muted,
        );
        if response.changed() {
            self.shown.search = self.search.trim().to_lowercase();
            self.changes += 1;
        }
    }
}

/// The line below the bar: red for what failed, and then green up to what is done.
pub(super) fn paint_progress(ui: &mut Ui, progress: Option<Progress>) {
    let size = vec2(ui.available_width(), 3.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, 0.0, pal().soft_line);
    let Some(progress) = progress else {
        return;
    };
    response.widget_info(|| {
        let mut info = WidgetInfo::new(Role::ProgressIndicator);
        info.value = Some(f64::from(progress.done * 100.0));
        info
    });
    let part = |from: f32, to: f32, color| {
        let x = |part: f32| rect.left() + rect.width() * part;
        let rect = Rect::from_x_y_ranges(x(from)..=x(to), rect.y_range());
        ui.painter().rect_filled(rect, 0.0, color);
    };
    // A single failure among thousands can still be seen.
    let least = if progress.failed > 0.0 {
        (4.0 / rect.width().max(4.0)).min(progress.done)
    } else {
        0.0
    };
    let failed = progress.failed.max(least);
    part(0.0, failed, pal().error);
    part(failed, progress.done.max(failed), pal().green);
}
