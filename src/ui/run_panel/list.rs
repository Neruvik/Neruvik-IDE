//! The list of what can be run. It is one stop of the Tab key; in it the arrows choose, Enter
//! runs, Space pins and F4 shows where it is written.

use super::items::{Item, Place, Row};
use super::{Act, State, find_pressed};
use crate::button::{ActionButton, IconButton, focus_ring_in, paint_spinner};
use crate::history::{ago, now};
use crate::list_row::ListRow;
use crate::theme::{control, radius, row, text};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::ui::parts;
use crate::ui::results::{run_time, whole_time};
use crate::{App, Key as Press, Ui, chrome, menu, pal};
use egui::{FontId, Pos2, Rect, Role, Sense, TextFormat, WidgetInfo, pos2, vec2};

/// The height of a row and of a caption between the sections.
const ROW: f32 = row::DENSE + 2.0;
const CAPTION: f32 = 24.0;
/// Where the name begins.
const NAME: f32 = 38.0;
/// A narrower list has no descriptions.
const DESCRIBED: f32 = 360.0;
/// The room at both sides of a row.
const SIDE: f32 = 4.0;

/// The mark of a state, or a triangle for what never ran. Each has its own shape, so that the
/// color is not all there is.
pub(super) fn mark(ui: &Ui, at: Pos2, item: &Item, lit: bool) {
    let icon = |icon, color| {
        let place = Rect::from_center_size(at, vec2(control::ICON, control::ICON));
        menu_icons::paint(ui, place, icon, color);
    };
    match item.outcome() {
        None => {
            let ink = if lit { pal().green } else { pal().muted };
            chrome::paint_play(ui, at, 0.75, ink);
        }
        Some(State::Running) => paint_spinner(ui, at, pal().accent),
        Some(State::Stopping) => paint_spinner(ui, at, pal().amber),
        Some(State::Passed) => icon(MenuIcon::CircleCheck, pal().green),
        Some(State::Failed) => icon(MenuIcon::CircleX, pal().error),
        Some(State::Stopped) => {
            let stroke = egui::Stroke::new(1.4_f32, pal().muted);
            ui.painter().circle_stroke(at, 6.0, stroke);
            let square = Rect::from_center_size(at, vec2(4.5, 4.5));
            ui.painter().rect_filled(square, 1.0, pal().muted);
        }
    }
}

/// What is at the end of a row: how long it runs or ran, or when it failed.
fn note(item: &Item) -> Option<(String, egui::Color32)> {
    let when = || {
        let at = item.past.last().map(|past| past.at)?;
        Some(ago(at, now()))
    };
    let took = || {
        let past = item.past.last().map(crate::runs::Past::took);
        item.time.or(past).map(run_time)
    };
    match item.outcome()? {
        State::Running | State::Stopping => Some((whole_time(item.time?), pal().accent)),
        State::Passed => Some((took()?, pal().muted)),
        State::Failed => Some((when()?, pal().error)),
        State::Stopped => Some((when()?, pal().muted)),
    }
}

impl App {
    /// Draws the rows. `chosen` is the place among the items.
    pub(super) fn run_list(
        &mut self,
        ui: &mut Ui,
        items: &[Item],
        rows: &[Row],
        chosen: Option<usize>,
    ) -> Option<Act> {
        let rect = ui.available_rect_before_wrap();
        let id = ui.scope_id().with("run-rows");
        let focus = ui.interact(rect, id, Sense::focusable_noninteractive());
        let current = chosen.map(|at| items[at].name.clone());
        focus.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::ListBox, true, t!("run_panel.list"));
            info.current_text_value.clone_from(&current);
            info
        });
        let searching = ui.memory(|memory| memory.has_focus(Self::search_id()));
        let mut act = None;
        if focus.has_focus() || searching {
            if focus.has_focus() {
                let arrows = egui::EventFilter {
                    vertical_arrows: true,
                    escape: true,
                    ..egui::EventFilter::default()
                };
                ui.memory_mut(|memory| memory.set_focus_lock_filter(id, arrows));
            }
            act = self.run_keys(ui, items, rows, (chosen, searching));
        }
        let mut area = egui::ScrollArea::vertical()
            .id_salt("run-rows")
            .auto_shrink([false, false]);
        if let Some(chosen) = chosen
            && std::mem::take(&mut self.run_panel.reveal)
        {
            let height = |row: &Row| match row {
                Row::Caption(..) => CAPTION,
                Row::Item(_) => ROW,
            };
            let above = rows.iter().take_while(|row| **row != Row::Item(chosen));
            let top = 6.0 + above.map(height).sum::<f32>();
            let offset: f32 = ui.data(|data| data.get_temp(id)).unwrap_or_default();
            if top < offset + CAPTION {
                area = area.vertical_scroll_offset((top - CAPTION).max(0.0));
            } else if top + ROW > offset + rect.height() {
                area = area.vertical_scroll_offset(top + ROW - rect.height());
            }
        }
        let names = items.iter().map(|item| {
            let font = FontId::monospace(text::BODY);
            let name = item.name.clone();
            ui.painter().layout_no_wrap(name, font, pal().ink).size().x
        });
        let longest = names.fold(0.0, f32::max);
        let output = area.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(6.0);
            for line in rows {
                match line {
                    Row::Caption(title, count) => caption(ui, title, *count),
                    Row::Item(at) => {
                        let state = (chosen == Some(*at), focus.has_focus());
                        let pressed = self.run_row(ui, &items[*at], longest, state);
                        if pressed.is_some() {
                            ui.memory_mut(|memory| memory.request_focus(id));
                            act = pressed;
                        }
                    }
                }
            }
            ui.add_space(6.0);
        });
        ui.data_mut(|data| data.insert_temp(id, output.state.clamped_offset().y));
        act
    }

    fn run_keys(
        &mut self,
        ui: &Ui,
        items: &[Item],
        rows: &[Row],
        (chosen, searching): (Option<usize>, bool),
    ) -> Option<Act> {
        let listed: Vec<usize> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Item(at) => Some(*at),
                Row::Caption(..) => None,
            })
            .collect();
        let pressed = |key| ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
        if !searching && find_pressed(ui) {
            ui.memory_mut(|memory| memory.request_focus(Self::search_id()));
        }
        if !self.run_panel.search.is_empty() && pressed(Press::Escape) {
            self.run_panel.search.clear();
            self.run_panel.reveal = true;
        }
        let last = listed.len().checked_sub(1)?;
        let at = listed
            .iter()
            .position(|at| chosen == Some(*at))
            .unwrap_or(0);
        let mut to = None;
        for (key, place) in [
            (Press::ArrowDown, (at + 1).min(last)),
            (Press::ArrowUp, at.saturating_sub(1)),
        ] {
            if pressed(key) {
                to = Some(place);
            }
        }
        if !searching {
            for (key, place) in [(Press::Home, 0), (Press::End, last)] {
                if pressed(key) {
                    to = Some(place);
                }
            }
        }
        if let Some(to) = to {
            self.run_panel.reveal = true;
            let item = &items[listed[to]];
            return Some(Act::Choose(item.key.clone(), item.run));
        }
        let item = &items[chosen?];
        // The field that searches loses the focus with Enter, before the list sees the key.
        if pressed(Press::Enter) {
            return start(item);
        }
        if searching {
            return None;
        }
        if pressed(Press::Space) && item.place != Place::Gone {
            return Some(Act::Pin(item.id.clone()));
        }
        if pressed(Press::F4)
            && let Some(act) = definition(item)
        {
            return Some(act);
        }
        None
    }

    fn run_row(
        &self,
        ui: &mut Ui,
        item: &Item,
        longest: f32,
        (chosen, focused): (bool, bool),
    ) -> Option<Act> {
        let size = vec2(ui.available_width(), ROW);
        let (whole, _) = ui.allocate_exact_size(size, Sense::hover());
        let rect = whole.shrink2(vec2(SIDE, 0.0));
        let id = ui.scope_id().with(("run-row", &item.id, item.run));
        let id = if item.place == Place::Gone {
            id
        } else {
            ui.scope_id().with(&item.id)
        };
        // Tab goes to the list, not to each row.
        let response = ui.interact(rect, id, Sense::CLICK);
        let state = item.state_name();
        let spoken = match &state {
            Some(state) => t!("dock.run.tab", name = item.name, state = state).into_owned(),
            None => item.name.clone(),
        };
        response.widget_info(|| WidgetInfo::selected(Role::ListBoxOption, true, chosen, &spoken));
        if !ui.is_rect_visible(whole) {
            return None;
        }
        let hovered = ui.rect_contains_pointer(rect);
        ListRow::new()
            .selected(chosen)
            .fill(ui, rect, hovered && !chosen);
        if chosen && focused {
            focus_ring(ui, rect);
        }
        focus_ring_in(ui, &response, rect, radius::SMALL);
        let y = rect.center().y;
        mark(ui, pos2(rect.left() + 20.0, y), item, hovered || chosen);
        let mut end = rect.right() - 10.0;
        let mut act = None;
        if hovered {
            let (left, pressed) = quick(ui, item, rect, id);
            end = left;
            act = pressed;
        } else {
            if item.asks {
                let place = Rect::from_center_size(pos2(end - 8.0, y), vec2(14.0, 14.0));
                menu_icons::paint(ui, place, MenuIcon::ShieldCheck, pal().muted);
                end -= 22.0;
            }
            if let Some((note, ink)) = note(item) {
                let note = parts::plain(ui, &note, text::SMALL, ink);
                end -= note.size().x;
                parts::paint_text(ui, &note, end, y);
                end -= 8.0;
            }
        }
        let left = rect.left() + NAME;
        let described = rect.width() >= DESCRIBED && !item.about.is_empty();
        let column = (longest + 16.0).clamp(90.0, (rect.width() * 0.36).max(90.0));
        let room = if described { column - 8.0 } else { end - left };
        self.paint_name(ui, item, (left, y), room.min(end - left), chosen);
        if described {
            let at = left + column;
            let format = text::weighted(text::SMALL, text::NORMAL, pal().muted);
            let about = parts::text(ui, &item.about, format, end - at);
            parts::paint_text(ui, &about, at, y);
        }
        menu::context(&response).show(|ui| {
            if let Some(pressed) = entries(ui, item) {
                act = Some(pressed);
            }
        });
        if act.is_some() {
            return act;
        }
        if response.double_clicked() {
            return start(item);
        }
        let chooses = response.clicked() || response.secondary_clicked();
        chooses.then(|| Act::Choose(item.key.clone(), item.run))
    }

    /// The name, with what was searched for on a color.
    fn paint_name(&self, ui: &Ui, item: &Item, (left, y): (f32, f32), width: f32, chosen: bool) {
        let ink = if chosen { pal().active_ink } else { pal().ink };
        let format = TextFormat::simple(FontId::monospace(text::BODY), ink);
        let search = self.run_panel.search.trim().to_lowercase();
        let lower = item.name.to_lowercase();
        // Lowercase letters can be longer than the others.
        let same = lower.len() == item.name.len();
        let found = lower.find(&search).filter(|_| same && !search.is_empty());
        let mut job = egui::text::LayoutJob::default();
        if let Some(at) = found.filter(|at| item.name.is_char_boundary(*at + search.len())) {
            let end = at + search.len();
            job.append(&item.name[..at], 0.0, format.clone());
            let lit = TextFormat {
                background: pal().amber.gamma_multiply(0.3),
                ..format.clone()
            };
            job.append(&item.name[at..end], 0.0, lit);
            job.append(&item.name[end..], 0.0, format);
        } else {
            job.append(&item.name, 0.0, format);
        }
        job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
        let galley = ui.painter().layout_job(job);
        parts::paint_text(ui, &galley, left, y);
    }
}

fn focus_ring(ui: &Ui, rect: Rect) {
    let stroke = egui::Stroke::new(control::RING, pal().accent);
    ui.painter()
        .rect_stroke(rect, radius::SMALL, stroke, egui::StrokeKind::Inside);
}

fn caption(ui: &mut Ui, title: &str, count: usize) {
    let size = vec2(ui.available_width(), CAPTION);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Heading, true, title));
    let format = text::weighted(text::CAPTION, text::SEMIBOLD, pal().muted);
    let title = parts::text(ui, &title.to_uppercase(), format, rect.width() - 50.0);
    let left = rect.left() + 12.0;
    let y = rect.center().y;
    parts::paint_text(ui, &title, left, y);
    let count = parts::plain(ui, &count.to_string(), text::CAPTION, pal().muted);
    parts::paint_text(ui, &count, left + title.size().x + 12.0, y);
}

/// Starts it, unless it is ending or the agent repairs it.
pub(super) fn start(item: &Item) -> Option<Act> {
    let free = !item.fixed && item.state != Some(State::Stopping);
    // A row of the project starts what the project has now.
    let run = item.run.filter(|_| item.place == Place::Gone);
    free.then(|| Act::Start(item.key.clone(), run))
}

/// Shows where it is written.
fn definition(item: &Item) -> Option<Act> {
    match item.place {
        Place::Makefile(line) => Some(Act::Definition(line)),
        Place::Configuration(at) => Some(Act::Configure(Some(at))),
        Place::Gone => None,
    }
}

/// Run or Stop, and the pin, in the row under the pointer. Also where they begin.
fn quick(ui: &mut Ui, item: &Item, rect: Rect, id: egui::Id) -> (f32, Option<Act>) {
    let mut act = None;
    let y = rect.center().y;
    let mut end = rect.right() - 4.0;
    if item.place != Place::Gone {
        let place = Rect::from_center_size(pos2(end - 12.0, y), vec2(24.0, 24.0));
        let name = if item.pinned.is_some() {
            t!("run_panel.unpin")
        } else {
            t!("run_panel.pin")
        };
        let pin = IconButton::new(MenuIcon::Pin, name).selected(item.pinned.is_some());
        if pin.show_aside(ui, id.with("pin"), place).clicked() {
            act = Some(Act::Pin(item.id.clone()));
        }
        end = place.left() - 4.0;
    }
    if item.fixed || item.state == Some(State::Stopping) {
        return (end, act);
    }
    let label = if item.goes() {
        t!("common.stop")
    } else {
        t!("run_panel.run")
    };
    let button = if item.goes() {
        ActionButton::danger_outlined(&*label)
    } else {
        ActionButton::primary(&*label)
    };
    let button = button.name(t!("run_panel.row", action = label, name = item.name));
    let button = button.row();
    let width = button.width(ui);
    let place = Rect::from_min_max(pos2(end - width, y - 12.0), pos2(end, y + 12.0));
    if button.show_at(ui, id.with("run"), place).clicked() {
        act = match item.run.filter(|_| item.goes()) {
            Some(run) => Some(Act::Stop(run)),
            None => start(item),
        };
    }
    (place.left() - 8.0, act)
}

/// The menu of a row, also behind "…" in the details.
pub(super) fn entries(ui: &mut Ui, item: &Item) -> Option<Act> {
    let mut act = None;
    let mut entry = |ui: &mut Ui, entry: menu::Item, what: Option<Act>| {
        if entry.chosen(ui) {
            act = what;
        }
    };
    let new = menu::Item::new;
    let run = new(t!("run_panel.run"))
        .icon(MenuIcon::Play)
        .shortcut("Enter");
    entry(ui, run, start(item));
    if item.here() {
        let terminal = new(t!("run_panel.in_terminal")).icon(MenuIcon::OpenElsewhere);
        entry(ui, terminal, Some(Act::Terminal(item.key.clone())));
    }
    if item.place != Place::Gone {
        let arguments = new(t!("run_panel.with_arguments")).icon(MenuIcon::InsertText);
        entry(ui, arguments, Some(Act::Arguments(item.key.clone())));
        menu::separator(ui);
        let pin = if item.pinned.is_some() {
            t!("run_panel.unpin")
        } else {
            t!("run_panel.pin")
        };
        let pin = new(pin).icon(MenuIcon::Pin).shortcut(t!("run_panel.space"));
        entry(ui, pin, Some(Act::Pin(item.id.clone())));
        let ask = new(t!("run_panel.ask")).option(item.asks);
        entry(ui, ask, Some(Act::Ask(item.id.clone())));
    }
    if matches!(item.place, Place::Makefile(_)) {
        let save = new(t!("run_panel.save")).icon(MenuIcon::Plus);
        entry(ui, save, Some(Act::Save(item.key.clone())));
    }
    if let Some(show) = definition(item) {
        menu::separator(ui);
        let label = if matches!(item.place, Place::Makefile(_)) {
            t!("run_panel.show_makefile")
        } else {
            t!("run_panel.edit")
        };
        let place = new(label).icon(MenuIcon::OpenFile).shortcut("F4");
        entry(ui, place, Some(show));
    }
    if let Some(run) = item.run.filter(|_| !item.goes() && !item.fixed) {
        menu::separator(ui);
        let close = new(t!("run_panel.clear")).icon(MenuIcon::X);
        entry(ui, close, Some(Act::Close(run)));
    }
    act
}
