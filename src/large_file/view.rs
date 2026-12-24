//! Drawing the rows of a large file that are in view, and moving and selecting in them.

use super::{LargeFile, Scroll, Selection, Text};
use crate::open_problem::human_size;
use crate::{MAX_FILE, pal};
use egui::{
    Align2, CursorIcon, Event, EventFilter, FontId, Galley, Key, Modifiers, Pos2, Rect, RichText,
    Sense, Ui, pos2, vec2,
};
use std::path::Path;
use std::sync::Arc;

const PADDING: f32 = 8.0;
const BAR_WIDTH: f32 = 12.0;
/// A handle of the scroll bar that can still be hit in a file of millions of rows.
const MIN_HANDLE: f32 = 24.0;

pub(crate) struct Look {
    pub font: FontId,
    pub row_height: f32,
    pub line_numbers: bool,
    /// The keyboard goes here from now on.
    pub take_focus: bool,
    /// This is the pane that jumps go to.
    pub front: bool,
}

/// Where the text of the rows is on screen.
struct Frame {
    rect: Rect,
    /// The left edge of the text when it is not scrolled.
    text_left: f32,
    row_height: f32,
    char_width: f32,
}

impl Frame {
    fn rows(&self) -> f64 {
        f64::from(self.rect.height() / self.row_height)
    }

    fn width(&self) -> f32 {
        (self.rect.right() - BAR_WIDTH - self.text_left).max(self.char_width)
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "a distance on screen, once the rows above are taken away"
    )]
    fn top_of(&self, row: usize, scroll: Scroll) -> f32 {
        self.rect.top() + (row as f64 - scroll.top) as f32 * self.row_height
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a row number: rounded down and not negative"
    )]
    fn row_at(&self, y: f32, scroll: Scroll, count: usize) -> usize {
        let row = scroll.top + f64::from((y - self.rect.top()) / self.row_height);
        (row.max(0.0) as usize).min(count - 1)
    }
}

impl LargeFile {
    /// Draws the file, and says whether the person tried to type into it.
    pub(crate) fn ui(&mut self, ui: &mut Ui, id: egui::Id, path: &Path, look: &Look) -> bool {
        self.poll(path, ui.ctx());
        let size = self.stamp.map(|(size, _)| human_size(size));
        let notice = t!(
            "large_file.read_only",
            size = size.as_deref().unwrap_or("…"),
            limit = human_size(MAX_FILE)
        );
        egui::Frame::new()
            .fill(pal().amber.gamma_multiply(0.12))
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(notice).size(12.0).color(pal().ink));
            });
        let rect = ui.available_rect_before_wrap();
        ui.advance_cursor_after_rect(rect);
        let response = ui.interact(rect, id, Sense::click_and_drag());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Document, true, crate::name(path))
        });
        if look.take_focus {
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        let Some(content) = &self.content else {
            let text = self
                .failed
                .as_deref()
                .map_or_else(|| t!("large_file.loading"), Into::into);
            let label = egui::Label::new(RichText::new(text).color(pal().muted));
            ui.put(rect, label);
            return false;
        };
        let char_width = ui
            .painter()
            .layout_no_wrap("0".into(), look.font.clone(), pal().ink)
            .size()
            .x;
        let digits = content.line_count().to_string().len().max(3);
        let gutter = if look.line_numbers {
            digits as f32 * char_width + 2.0 * PADDING
        } else {
            0.0
        };
        let frame = Frame {
            rect,
            text_left: rect.left() + gutter + PADDING,
            row_height: look.row_height,
            char_width,
        };
        let mut scroll = self.scrolls.get(&id).copied().unwrap_or_default();
        scroll_bar(ui, id, &frame, content.rows.len(), &mut scroll);
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(rect));
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));

        let before = self.selection;
        pointer(
            ui,
            (id, &response),
            (&frame, look),
            (content, &mut self.selection),
            &mut scroll,
        );
        let typed = ui.memory(|memory| memory.has_focus(id))
            && keyboard(ui, id, &frame, content, &mut self.selection);
        let keys_moved = self.selection != before && !response.is_pointer_button_down_on();
        if keys_moved || (look.front && std::mem::take(&mut self.reveal)) {
            reveal(
                ui,
                (&frame, look),
                content,
                self.selection.head,
                &mut scroll,
            );
        }
        clamp(&frame, content.rows.len(), &mut scroll);
        rows(
            ui,
            id,
            (&frame, look),
            (content, self.selection),
            &mut scroll,
        );
        self.scrolls.insert(id, scroll);
        typed
    }
}

fn clamp(frame: &Frame, count: usize, scroll: &mut Scroll) {
    // One row of space below the last one, which is often cut by the edge otherwise.
    let last = (count as f64 + 1.0 - frame.rows()).max(0.0);
    scroll.top = scroll.top.clamp(0.0, last);
    scroll.left = scroll.left.max(0.0);
}

fn galley(ui: &Ui, look: &Look, content: &Text, row: usize) -> Arc<Galley> {
    let text = content.content[content.range(row)].to_owned();
    ui.painter()
        .layout_no_wrap(text, look.font.clone(), pal().ink)
}

/// How far from the start of its row a place in the text is drawn.
fn x_of(galley: &Galley, content: &Text, row: usize, offset: usize) -> f32 {
    let range = content.range(row);
    let characters = content.content[range.start..offset.clamp(range.start, range.end)]
        .chars()
        .count();
    galley
        .pos_from_cursor(egui::text::CCursor::new(characters))
        .left()
}

fn offset_at(
    ui: &Ui,
    (frame, look): (&Frame, &Look),
    content: &Text,
    scroll: Scroll,
    at: Pos2,
) -> usize {
    let row = frame.row_at(at.y, scroll, content.rows.len());
    let x = at.x - frame.text_left + scroll.left;
    let column = galley(ui, look, content, row)
        .cursor_from_pos(vec2(x, 0.0))
        .index;
    nth(content, row, column.into())
}

/// The offset of a character of a row, or the end of the row.
fn nth(content: &Text, row: usize, column: usize) -> usize {
    let range = content.range(row);
    content.content[range.clone()]
        .char_indices()
        .nth(column)
        .map_or(range.end, |(at, _)| range.start + at)
}

/// The word around an offset, for a double click.
fn word_at(content: &Text, offset: usize) -> Selection {
    let range = content.range(content.row_of(offset));
    let offset = offset.clamp(range.start, range.end);
    let is_word = |character: char| character.is_alphanumeric() || character == '_';
    let before = &content.content[range.start..offset];
    let after = &content.content[offset..range.end];
    let anchor = before.trim_end_matches(is_word).len() + range.start;
    let head = range.end - after.trim_start_matches(is_word).len();
    Selection { anchor, head }
}

/// The wheel, clicks and dragging a selection.
fn pointer(
    ui: &Ui,
    (id, response): (egui::Id, &egui::Response),
    (frame, look): (&Frame, &Look),
    (content, selection): (&Text, &mut Selection),
    scroll: &mut Scroll,
) {
    if response.contains_pointer() {
        let delta = ui.input(egui::InputState::smooth_scroll_delta);
        scroll.top -= f64::from(delta.y / frame.row_height);
        scroll.left -= delta.x;
        clamp(frame, content.rows.len(), scroll);
        ui.set_cursor_icon(CursorIcon::Text);
    }
    let Some(at) = response.interact_pointer_pos() else {
        return;
    };
    if response.is_pointer_button_down_on() && ui.input(|input| input.pointer.primary_down()) {
        ui.memory_mut(|memory| memory.request_focus(id));
        // Dragging past an edge goes on in that direction.
        let past = (at.y - at.y.clamp(frame.rect.top(), frame.rect.bottom())) / frame.row_height;
        if past != 0.0 {
            scroll.top += f64::from(past * 0.5);
            clamp(frame, content.rows.len(), scroll);
            ui.request_repaint();
        }
        selection.head = offset_at(ui, (frame, look), content, *scroll, at);
        let (pressed, extends) =
            ui.input(|input| (input.pointer.any_pressed(), input.modifiers.shift));
        if pressed && !extends {
            selection.anchor = selection.head;
        }
    }
    if response.double_clicked() {
        *selection = word_at(content, offset_at(ui, (frame, look), content, *scroll, at));
    }
}

/// Where a key takes the caret.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the rows on a screen"
)]
fn moved(
    content: &Text,
    head: usize,
    (key, modifiers): (Key, Modifiers),
    page: f64,
) -> Option<usize> {
    let row = content.row_of(head);
    let range = content.range(row);
    let to_row = |to: usize| {
        let column = content.content[range.start..head.clamp(range.start, range.end)]
            .chars()
            .count();
        nth(content, to.min(content.rows.len() - 1), column)
    };
    let page = (page as usize).saturating_sub(1).max(1);
    let whole = modifiers.command;
    Some(match key {
        Key::Home if whole => 0,
        Key::End if whole => content.content.len(),
        Key::ArrowUp if modifiers.mac_cmd => 0,
        Key::ArrowDown if modifiers.mac_cmd => content.content.len(),
        Key::Home => range.start,
        Key::ArrowLeft if modifiers.mac_cmd => range.start,
        Key::ArrowRight if modifiers.mac_cmd => range.end,
        Key::ArrowUp if row == 0 => 0,
        Key::ArrowUp => to_row(row - 1),
        Key::ArrowDown if row + 1 == content.rows.len() => range.end,
        Key::ArrowDown => to_row(row + 1),
        Key::PageUp => to_row(row.saturating_sub(page)),
        Key::PageDown => to_row(row + page),
        Key::ArrowLeft if head > range.start => content.content.floor_char_boundary(head - 1),
        Key::ArrowLeft => content.range(row.saturating_sub(1)).end.min(head),
        Key::ArrowRight if head < range.end => content.content.ceil_char_boundary(head + 1),
        Key::ArrowRight if row + 1 < content.rows.len() => content.start(row + 1),
        Key::End | Key::ArrowRight => range.end,
        _ => return None,
    })
}

/// Moving, selecting and copying. True when a key would have changed the text.
fn keyboard(
    ui: &Ui,
    id: egui::Id,
    frame: &Frame,
    content: &Text,
    selection: &mut Selection,
) -> bool {
    let filter = EventFilter {
        horizontal_arrows: true,
        vertical_arrows: true,
        ..EventFilter::default()
    };
    ui.memory_mut(|memory| memory.set_focus_lock_filter(id, filter));
    let mut typed = false;
    for event in ui.input(|input| input.filtered_events(&filter)) {
        match event {
            Event::Copy => {
                let selected = &content.content[selection.range()];
                if !selected.is_empty() {
                    ui.copy_text(selected.replace("\r\n", "\n"));
                }
            }
            Event::Text(_)
            | Event::Paste(_)
            | Event::Cut
            | Event::Key {
                key: Key::Enter | Key::Backspace | Key::Delete,
                pressed: true,
                ..
            } => typed = true,
            Event::Key {
                key: Key::A,
                pressed: true,
                modifiers,
                ..
            } if modifiers.command => {
                *selection = Selection {
                    anchor: 0,
                    head: content.content.len(),
                };
            }
            // Alt with an arrow moves lines in an editor and nothing here.
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if !modifiers.alt => {
                let to = moved(content, selection.head, (key, modifiers), frame.rows());
                if let Some(head) = to {
                    selection.head = head;
                    if !modifiers.shift {
                        selection.anchor = head;
                    }
                }
            }
            _ => {}
        }
    }
    typed
}

/// Scrolls as little as it takes to have the caret in view, or to the middle when it is far.
fn reveal(
    ui: &Ui,
    (frame, look): (&Frame, &Look),
    content: &Text,
    head: usize,
    scroll: &mut Scroll,
) {
    let row = content.row_of(head);
    let (at, rows) = (row as f64, frame.rows());
    if at < scroll.top - rows || at > scroll.top + 2.0 * rows {
        scroll.top = at - rows / 2.0;
    } else {
        scroll.top = scroll.top.min(at).max(at + 1.0 - rows);
    }
    let x = x_of(&galley(ui, look, content, row), content, row, head);
    let margin = 4.0 * frame.char_width;
    if x < scroll.left {
        scroll.left = x - margin;
    } else if x > scroll.left + frame.width() - margin {
        scroll.left = x + margin - frame.width();
    }
}

/// Paints the rows in view with their numbers, the selection and the caret.
fn rows(
    ui: &Ui,
    id: egui::Id,
    (frame, look): (&Frame, &Look),
    (content, selection): (&Text, Selection),
    scroll: &mut Scroll,
) {
    let count = content.rows.len();
    let first = frame.row_at(frame.rect.top(), *scroll, count);
    let last = frame.row_at(frame.rect.bottom(), *scroll, count);
    let focused = ui.memory(|memory| memory.has_focus(id));
    let selected = selection.range();
    let mut widest = 0.0_f32;
    let text_clip = Rect::from_min_max(
        pos2(frame.text_left - PADDING / 2.0, frame.rect.top()),
        pos2(frame.rect.right() - BAR_WIDTH, frame.rect.bottom()),
    );
    let numbers = ui.painter();
    let painter = numbers.with_clip_rect(text_clip.intersect(ui.clip_rect()));
    let galleys: Vec<_> = (first..=last)
        .map(|row| (row, galley(ui, look, content, row)))
        .collect();
    for (_, galley) in &galleys {
        widest = widest.max(galley.size().x);
    }
    scroll.left = scroll
        .left
        .min((widest + 4.0 * frame.char_width - frame.width()).max(0.0));
    for (row, galley) in galleys {
        let top = frame.top_of(row, *scroll);
        let left = frame.text_left - scroll.left;
        let line = content.rows[row].line;
        let continues = row > 0 && content.rows[row - 1].line == line;
        if look.line_numbers && !continues {
            numbers.text(
                pos2(
                    frame.text_left - 2.0 * PADDING,
                    top + frame.row_height / 2.0,
                ),
                Align2::RIGHT_CENTER,
                line + 1,
                look.font.clone(),
                pal().muted,
            );
        }
        let range = content.range(row);
        if selected.start < content.start(row + 1) && selected.end > range.start {
            let from = x_of(&galley, content, row, selected.start);
            let mut to = x_of(&galley, content, row, selected.end);
            if selected.end > range.end {
                // The line ending is selected too.
                to += frame.char_width / 2.0;
            }
            let rect = Rect::from_min_max(
                pos2(left + from, top),
                pos2(left + to, top + frame.row_height),
            );
            painter.rect_filled(rect, 0.0, ui.visuals().selection.bg_fill);
        }
        if focused && content.row_of(selection.head) == row {
            let x = left + x_of(&galley, content, row, selection.head);
            painter.vline(
                x,
                top..=top + frame.row_height,
                ui.visuals().text_cursor.stroke,
            );
        }
        let text_top = top + (frame.row_height - galley.size().y) / 2.0;
        painter.galley(pos2(left, text_top), galley, pal().ink);
    }
}

/// The bar at the right edge; a drag or a click goes to that part of the file.
fn scroll_bar(ui: &Ui, id: egui::Id, frame: &Frame, count: usize, scroll: &mut Scroll) {
    let last = count as f64 + 1.0 - frame.rows();
    if last <= 0.0 {
        return;
    }
    let mut track = frame.rect;
    track.set_left(track.right() - BAR_WIDTH);
    let response = ui.interact(track, id.with("scroll"), Sense::click_and_drag());
    let shown = frame.rect.height() * frame.rect.height() / (count as f32 * frame.row_height);
    let handle = shown.max(MIN_HANDLE).min(track.height() / 2.0);
    let room = track.height() - handle;
    if let Some(at) = response.interact_pointer_pos() {
        let part = ((at.y - track.top() - handle / 2.0) / room).clamp(0.0, 1.0);
        scroll.top = f64::from(part) * last;
    }
    clamp(frame, count, scroll);
    #[expect(clippy::cast_possible_truncation, reason = "a part between 0 and 1")]
    let part = (scroll.top / last) as f32;
    let top = track.top() + part * room;
    let color = if response.hovered() || response.dragged() {
        pal().muted
    } else {
        pal().line
    };
    let rect = Rect::from_min_size(pos2(track.left() + 3.0, top), vec2(BAR_WIDTH - 6.0, handle));
    ui.painter().rect_filled(rect, 3.0, color);
}
