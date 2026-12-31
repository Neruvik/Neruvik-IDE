//! The page with the changes: the files at the left, and a card for each one with its lines and
//! what belongs to them.

use super::files::{File, Item};
use super::kept::Spot;
use super::model::{LineComment, Side, threads};
use super::parts::muted;
use super::{Act, Jump, Review, Scene, What, boxes};
use crate::button::IconButton;
use crate::checkbox::{self, Checkbox};
use crate::diff_view::{Layout, ROW, Rows};
use crate::empty_state::EmptyState;
use crate::list_row::ListRow;
use crate::message::Message;
use crate::theme::{control, radius, row, text};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::{Ui, pal};
use egui::{
    Align, Align2, CornerRadius, FontId, Rect, Role, Sense, Stroke, StrokeKind, UiBuilder,
    WidgetInfo, pos2, vec2,
};

/// The files at the left, and the page that is too narrow for them.
const FILES: f32 = 220.0;
const WITH_FILES: f32 = 700.0;
/// The top of a card.
const HEAD: f32 = 34.0;
/// Below the last line of a card, inside its round corners.
const FOOT: f32 = 6.0;
const GAP: f32 = 16.0;
/// Where the boxes between the lines begin, and what is free at their right.
const BOX: f32 = 88.0;
const BOX_END: f32 = 24.0;
/// A card that is narrower gives its boxes all the room.
const BOX_LEAST: f32 = 560.0;
/// About how high a box is, before it was drawn.
const USUAL_BOX: f32 = 140.0;
/// About how wide a character of the code is, to know how far the lines go.
const CHARACTER: f32 = 8.0;

/// Something between the lines, after the item it belongs to.
#[derive(Clone, Copy)]
enum Between {
    Thread(usize),
    Pending(usize),
    Draft(usize),
    Write,
}

pub(super) fn page(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>) {
    match &review.diff {
        None => {
            EmptyState::loading(t!("review.changes.loading")).show(ui);
            return;
        }
        Some(Err(error)) => {
            EmptyState::failed(t!("review.changes.failed"))
                .about(error)
                .show(ui);
            return;
        }
        Some(Ok(_)) if review.files.is_empty() => {
            EmptyState::new(MenuIcon::FileDiff, t!("review.changes.empty")).show(ui);
            return;
        }
        Some(Ok(_)) => {}
    }
    // The files leave the review while they are drawn, so that both can change.
    let mut files = std::mem::take(&mut review.files);
    let whole = ui.available_rect_before_wrap();
    let mut cards = whole;
    if whole.width() >= WITH_FILES {
        let (left, right) = whole.split_left_right_at_x(whole.left() + FILES);
        cards = right;
        ui.painter().rect_filled(left, 0.0, pal().side);
        let mut side = ui.new_child(UiBuilder::new().max_rect(left));
        column(&mut side, &files, review, scene);
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter().vline(left.right(), left.y_range(), line);
    }
    let mut inner = ui.new_child(UiBuilder::new().max_rect(cards));
    all(&mut inner, &mut files, review, scene);
    ui.allocate_rect(whole, Sense::hover());
    review.files = files;
}

/// The files, and how many were viewed.
fn column(ui: &mut Ui, files: &[File], review: &mut Review, scene: &mut Scene<'_>) {
    let viewed = files.iter().filter(|file| review.viewed(file)).count();
    let margin = egui::Margin::symmetric(14, 12);
    egui::Frame::new().inner_margin(margin).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            let caption = t!("review.files").to_uppercase();
            let format = text::weighted(text::CAPTION, text::SEMIBOLD, pal().muted);
            let caption = crate::ui::parts::text(ui, &caption, format, f32::INFINITY);
            ui.add(egui::Label::new(caption));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let count = t!("review.files.viewed", n = viewed, all = files.len());
                ui.label(muted(count));
            });
        });
        let size = vec2(ui.available_width(), 4.0);
        let (track, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter().rect_filled(track, 2.0, pal().line);
        let part = viewed as f32 / files.len().max(1) as f32;
        let done = track.with_max_x(track.left() + track.width() * part);
        ui.painter().rect_filled(done, 2.0, pal().green);
    });
    let said = said(&review.comments);
    egui::ScrollArea::vertical()
        .id_salt(("review-files", review.pull.number))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(vec2(6.0, 0.0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (at, file) in files.iter().enumerate() {
                        let talk = said.contains(&file.path)
                            || review.kept.pending.iter().any(|p| p.spot.path == file.path);
                        file_row(ui, (at, file, talk, files), review, scene);
                    }
                });
        });
}

/// The files with comments on lines that the changes have.
fn said(comments: &[LineComment]) -> std::collections::HashSet<String> {
    let placed = comments.iter().filter(|comment| comment.line.is_some());
    placed.map(|comment| comment.path.clone()).collect()
}

fn file_row(
    ui: &mut Ui,
    (at, file, talk, files): (usize, &File, bool, &[File]),
    review: &mut Review,
    scene: &mut Scene<'_>,
) {
    let viewed = review.viewed(file);
    let look = ListRow::new()
        .height(row::DENSE + 4.0)
        .selected(review.top == at)
        .quiet(viewed);
    let (rect, response) = look.show(ui, &file.path);
    let y = rect.center().y;
    let square = Rect::from_center_size(pos2(rect.left() + 14.0, y), vec2(24.0, 24.0));
    let id = ui.scope_id().with(("review-viewed", at));
    let name = t!("review.viewed.name", path = file.path);
    if checkbox::box_at(ui, (id, square), square.center(), (viewed, true), &name).clicked() {
        review.view(file, !viewed);
        scene.acts.push(Act::Keep);
    }
    let small = FontId::monospace(text::CAPTION);
    let count = |sign: char, count: usize| (count > 0).then(|| format!("{sign}{count}"));
    let counts = [count('+', file.added), count('\u{2212}', file.removed)];
    let counts: Vec<String> = counts.into_iter().flatten().collect();
    let counts = ui
        .painter()
        .layout_no_wrap(counts.join(" "), small, pal().muted);
    let mut right = rect.right() - 8.0 - counts.size().x;
    let place = pos2(right, y - counts.size().y / 2.0);
    ui.painter().galley(place, counts, pal().muted);
    if talk {
        right -= 22.0;
        speech(ui, pos2(right + 7.0, y), pal().muted);
    }
    let (name, directory) = file.name();
    let same = files.iter().filter(|other| other.name().0 == name).count() > 1;
    let left = rect.left() + 30.0;
    let ink = if viewed && review.top != at {
        pal().muted
    } else {
        look.ink()
    };
    let font = FontId::proportional(text::BODY);
    let room = right - left - 8.0;
    let shown = crate::chrome::cut_text(ui, name, room, font, ink);
    let width = shown.size().x;
    ui.painter()
        .galley(pos2(left, y - shown.size().y / 2.0), shown, ink);
    if same {
        // The same name twice: the directory tells them apart.
        let small = FontId::proportional(text::CAPTION);
        let place = (left + width + 6.0, room - width - 6.0);
        crate::chrome::text_cell(ui, rect, place, (directory, small, pal().muted));
    }
    if response.on_hover_text(&file.path).clicked() {
        review.jump = Some(Jump::to(at, None));
    }
}

/// A speech bubble: somebody commented on this file.
fn speech(ui: &Ui, center: egui::Pos2, ink: egui::Color32) {
    let stroke = Stroke::new(1.2_f32, ink);
    let body = Rect::from_center_size(center - vec2(0.0, 1.0), vec2(11.0, 8.5));
    ui.painter()
        .rect_stroke(body, 2.0, stroke, StrokeKind::Middle);
    let foot = body.left_bottom() + vec2(2.0, 0.0);
    let points = vec![foot, foot + vec2(0.0, 3.0), foot + vec2(3.0, 0.0)];
    ui.painter().add(egui::Shape::line(points, stroke));
}

/// The cards, one below the other. One that is out of view only takes its room.
fn all(ui: &mut Ui, files: &mut [File], review: &mut Review, scene: &mut Scene<'_>) {
    let comments = std::mem::take(&mut review.comments);
    let threads = threads(&comments);
    let (mut between, lost) = arrange(files, &threads, review);
    let widest = files.iter().map(|file| file.widest).max().unwrap_or(0);
    let area = ui.available_rect_before_wrap();
    let reach = (widest as f32 * CHARACTER - (area.width() - 160.0)).max(0.0);
    if ui.rect_contains_pointer(area) {
        let delta = ui.input(|input| input.smooth_scroll_delta.x);
        review.aside -= delta;
    }
    review.aside = review.aside.clamp(0.0, reach);
    let mut top = None;
    let scroll = egui::ScrollArea::vertical()
        .id_salt(("review-cards", review.pull.number))
        .auto_shrink([false, false]);
    let jump = review.jump;
    let scrolled = scroll.show(ui, |ui| {
        egui::Frame::new().inner_margin(GAP).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for index in lost {
                misplaced(ui, review, scene, index);
            }
            for (at, file) in files.iter_mut().enumerate() {
                let rect = card(ui, (at, file), review, scene, (&threads, &mut between[at]));
                if top.is_none() && rect.bottom() > ui.clip_rect().top() + GAP {
                    top = Some(at);
                }
                ui.add_space(GAP);
            }
        });
    });
    let offset = scrolled.state.clamped_offset().y;
    if let Some(jump) = jump {
        review.held = Some((jump.file, offset));
    }
    review
        .held
        .take_if(|(_, held)| (*held - offset).abs() > 1.0);
    review.top = review.held.map_or(top.unwrap_or(0), |(file, _)| file);
    drop(threads);
    review.comments = comments;
}

type Threads<'a> = [(&'a LineComment, Vec<&'a LineComment>)];

/// What stands between the lines of each file, in order, and the comments that wait but whose
/// lines the changes no longer have.
fn arrange(
    files: &mut [File],
    threads: &Threads<'_>,
    review: &Review,
) -> (Vec<Vec<(usize, Between)>>, Vec<usize>) {
    for file in files.iter_mut() {
        file.lay_out(review.layout);
    }
    let names: std::collections::HashMap<&str, usize> = files
        .iter()
        .enumerate()
        .map(|(at, file)| (&*file.path, at))
        .collect();
    let place = |path: &str, side, line: Option<u32>| {
        let file = *names.get(path)?;
        Some((file, files[file].place(side, line?)?))
    };
    let mut between: Vec<Vec<(usize, Between)>> = files.iter().map(|_| Vec::new()).collect();
    for (at, (root, _)) in threads.iter().enumerate() {
        let side = root.side.unwrap_or_default();
        if let Some((file, item)) = place(&root.path, side, root.line) {
            between[file].push((item, Between::Thread(at)));
        }
    }
    let mut lost = Vec::new();
    for (at, pending) in review.kept.pending.iter().enumerate() {
        let spot = &pending.spot;
        match place(&spot.path, spot.side, Some(spot.line)) {
            Some((file, item)) => between[file].push((item, Between::Pending(at))),
            None => lost.push(at),
        }
    }
    for (at, draft) in review.assist.drafts.iter().enumerate() {
        if let Some((file, item)) = place(&draft.path, Side::Right, Some(draft.line)) {
            between[file].push((item, Between::Draft(at)));
        }
    }
    if let Some(What::New(spot)) = review.writing.as_ref().map(|writing| &writing.what)
        && let Some((file, item)) = place(&spot.path, spot.side, Some(spot.line))
    {
        between[file].push((item, Between::Write));
    }
    for boxes in &mut between {
        boxes.sort_by_key(|(item, _)| *item);
    }
    (between, lost)
}

/// A comment that waits and lost its line: it can be read and removed, and not sent.
fn misplaced(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>, index: usize) {
    let Some(pending) = review.kept.pending.get(index) else {
        return;
    };
    let place = format!("{}:{}", pending.spot.path, pending.spot.line);
    Message::warning(t!("review.pending.lost", place = place)).show(ui);
    ui.add_space(6.0);
    boxes::pending(ui, review, scene, index);
    ui.add_space(GAP);
}

fn card(
    ui: &mut Ui,
    (at, file): (usize, &mut File),
    review: &mut Review,
    scene: &mut Scene<'_>,
    (threads, between): (&Threads<'_>, &mut Vec<(usize, Between)>),
) -> Rect {
    let open = !review.folded(file);
    let start = ui.cursor().min;
    let width = ui.available_width();
    let jump = review.jump.filter(|jump| jump.file == at);
    let height = if open {
        file.height.unwrap_or_else(|| {
            let rows = file.items.len().max(1) as f32 * ROW;
            HEAD + rows + FOOT + between.len() as f32 * USUAL_BOX
        })
    } else {
        HEAD
    };
    let guess = Rect::from_min_size(start, vec2(width, height));
    if jump.is_none() && !ui.is_rect_visible(guess) {
        ui.allocate_rect(guess, Sense::hover());
        return guess;
    }
    if open {
        file.color(scene.syntax, scene.theme);
    }
    ui.painter().rect_filled(guess, radius::CONTROL, pal().base);
    let (head, _) = ui.allocate_exact_size(vec2(width, HEAD), Sense::hover());
    card_head(ui, (at, file, head, open), review, scene);
    if let Some(Jump { item: None, .. }) = jump {
        jump_to(ui, head.expand(GAP), Align::TOP, review);
    }
    if open {
        lines(ui, (at, file), review, scene, (threads, between));
        ui.add_space(FOOT);
    }
    let rect = Rect::from_min_max(start, pos2(start.x + width, ui.cursor().top()));
    let line = Stroke::new(1.0_f32, pal().line);
    ui.painter()
        .rect_stroke(rect, radius::CONTROL, line, StrokeKind::Inside);
    if open {
        if file.height != Some(rect.height()) {
            ui.ctx().request_repaint();
        }
        file.height = Some(rect.height());
    }
    rect
}

/// Brings a place into view. Cards that were never drawn are as high as was guessed, so it takes
/// a second frame to be right.
fn jump_to(ui: &Ui, rect: Rect, align: Align, review: &mut Review) {
    let none = egui::style::ScrollAnimation::none();
    ui.scroll_to_rect_animation(rect, Some(align), none);
    ui.ctx().request_repaint();
    review.jump = review.jump.and_then(Jump::again);
}

fn card_head(
    ui: &mut Ui,
    (at, file, rect, open): (usize, &File, Rect, bool),
    review: &mut Review,
    scene: &mut Scene<'_>,
) {
    let round = CornerRadius::same(radius::CONTROL);
    let corners = if open {
        CornerRadius {
            sw: 0,
            se: 0,
            ..round
        }
    } else {
        round
    };
    ui.painter().rect_filled(rect, corners, pal().rail);
    let y = rect.center().y;
    let id = ui.scope_id().with(("review-card", at));
    let (icon, name) = if open {
        (
            MenuIcon::ChevronDown,
            t!("review.file.fold", path = file.path),
        )
    } else {
        (
            MenuIcon::ChevronRight,
            t!("review.file.unfold", path = file.path),
        )
    };
    let square = Rect::from_center_size(pos2(rect.left() + 16.0, y), vec2(24.0, 24.0));
    if IconButton::new(icon, name)
        .row()
        .show_at(ui, id.with("fold"), square)
        .clicked()
    {
        review.unfold(file, !open);
    }
    let mut viewed = review.viewed(file);
    let mut end = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.with_max_x(rect.right() - 12.0))
            .layout(egui::Layout::right_to_left(Align::Center)),
    );
    // The name says which file, as every card has the same text.
    let label = t!("review.viewed");
    let text = end.add(egui::Label::new(muted(&*label)).sense(Sense::CLICK));
    let name = t!("review.viewed.card", path = file.path);
    let square = Checkbox::without_text(&mut viewed, name);
    if end.add(square).changed() || text.clicked() {
        let now = !review.viewed(file);
        review.view(file, now);
        scene.acts.push(Act::Keep);
    }
    let end = end.min_rect().left() - 12.0;
    let icon = Rect::from_center_size(
        pos2(rect.left() + 38.0, y),
        vec2(control::ICON, control::ICON),
    );
    menu_icons::paint(ui, icon, MenuIcon::OpenFile, pal().muted);
    let mut left = rect.left() + 52.0;
    let name = match &file.old_path {
        Some(old) => format!("{old} \u{2192} {}", file.path),
        None => file.path.clone(),
    };
    let font = FontId::monospace(text::SMALL);
    let room = (end - left - 90.0).max(40.0);
    let shown = crate::chrome::cut_text(ui, &name, room, font.clone(), pal().ink);
    let place = Rect::from_min_size(pos2(left, y - shown.size().y / 2.0), shown.size());
    let label = ui.interact(place, id.with("path"), Sense::hover());
    label.widget_info(|| WidgetInfo::labeled(Role::Label, true, &name));
    if shown.elided {
        label.on_hover_text(&name);
    }
    ui.painter()
        .galley(place.min, std::sync::Arc::clone(&shown), pal().ink);
    left += shown.size().x + 12.0;
    for (sign, count, color) in [
        ('+', file.added, pal().green),
        ('\u{2212}', file.removed, pal().error),
    ] {
        let text = format!("{sign}{count}");
        let drawn = ui.painter().text(
            pos2(left, y),
            Align2::LEFT_CENTER,
            text,
            font.clone(),
            color,
        );
        left = drawn.right() + 8.0;
    }
}

fn lines(
    ui: &mut Ui,
    (at, file): (usize, &File),
    review: &mut Review,
    scene: &mut Scene<'_>,
    (threads, between): (&Threads<'_>, &[(usize, Between)]),
) {
    if file.items.is_empty() {
        let why = if file.binary {
            t!("commit.binary")
        } else {
            t!("commit.no_content_changes")
        };
        let size = vec2(ui.available_width(), ROW + FOOT);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let place = (rect.left() + 16.0, rect.width() - 32.0);
        let font = FontId::proportional(text::SMALL);
        crate::chrome::text_cell(ui, rect, place, (&*why, font, pal().muted));
        return;
    }
    let mut from = 0;
    for (item, what) in between {
        if from <= *item {
            rows(ui, (at, file), from..item + 1, review, scene);
            from = item + 1;
        }
        let whole = ui.available_rect_before_wrap();
        let (left, end) = if whole.width() < BOX_LEAST {
            (12.0, 12.0)
        } else {
            (BOX, BOX_END)
        };
        ui.add_space(8.0);
        let room = Rect::from_min_max(
            pos2(whole.left() + left, ui.cursor().top()),
            pos2(whole.right() - end, whole.bottom()),
        );
        let builder = UiBuilder::new()
            .max_rect(room)
            .id_salt((&file.path, item, kind(*what)));
        let mut inner = ui.new_child(builder);
        match *what {
            Between::Thread(index) => {
                let (root, replies) = &threads[index];
                boxes::thread(&mut inner, review, scene, (root, replies));
            }
            Between::Pending(index) => boxes::pending(&mut inner, review, scene, index),
            Between::Draft(index) => boxes::draft(&mut inner, review, scene, index),
            Between::Write => boxes::write(&mut inner, review, scene),
        }
        ui.allocate_rect(inner.min_rect(), Sense::hover());
        ui.add_space(8.0);
    }
    rows(ui, (at, file), from..file.items.len(), review, scene);
}

fn kind(between: Between) -> (u8, usize) {
    match between {
        Between::Thread(at) => (0, at),
        Between::Pending(at) => (1, at),
        Between::Draft(at) => (2, at),
        Between::Write => (3, 0),
    }
}

/// Draws the lines that are in view, and takes the room of all.
fn rows(
    ui: &mut Ui,
    (at, file): (usize, &File),
    range: std::ops::Range<usize>,
    review: &mut Review,
    scene: &mut Scene<'_>,
) {
    if range.is_empty() {
        return;
    }
    let size = vec2(ui.available_width(), range.len() as f32 * ROW);
    let (all, _) = ui.allocate_exact_size(size, Sense::hover());
    let place = |item: usize| {
        let top = all.top() + (item - range.start) as f32 * ROW;
        Rect::from_min_size(pos2(all.left(), top), vec2(all.width(), ROW))
    };
    if let Some(Jump {
        item: Some(item), ..
    }) = review.jump.filter(|jump| jump.file == at)
        && range.contains(&item)
    {
        jump_to(ui, place(item), Align::Center, review);
    }
    let clip = ui.clip_rect();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a number of rows that is not negative"
    )]
    let count = |points: f32| (points / ROW).max(0.0) as usize;
    let above = count(clip.top() - all.top());
    let seen = count(clip.bottom() - all.top()) + 1;
    let painter = Rows::new(&file.shown, &file.pairs, review.aside);
    let current = review.current.filter(|(file, _)| *file == at);
    let current = current.map(|(_, first)| file.change(first));
    let first = range.start + above;
    for item in first..(range.start + seen).min(range.end) {
        let rect = place(item);
        match file.items[item] {
            Item::Gap(hunk) => gap(ui, rect, &file.shown[hunk]),
            Item::Line(hunk, line) => {
                painter.paint(ui, rect, (hunk, line));
                if current
                    .as_ref()
                    .is_some_and(|change| change.contains(&item))
                {
                    let stripe = Rect::from_min_size(rect.min, vec2(3.0, ROW));
                    ui.painter().rect_filled(stripe, 0.0, pal().accent);
                }
                if let Some(spot) = line_ui(ui, (at, file, item), rect, review.layout, scene) {
                    review.write_at(spot);
                }
            }
        }
    }
}

/// A line can be commented with a click, and has a menu.
fn line_ui(
    ui: &Ui,
    (at, file, item): (usize, &File, usize),
    rect: Rect,
    layout: Layout,
    scene: &mut Scene<'_>,
) -> Option<Spot> {
    let id = ui.scope_id().with(("review-line", at, item));
    // Tab does not stop at every line.
    let response = ui.interact(rect, id, Sense::CLICK);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, file.text(item)));
    let pointer = ui.input(|input| input.pointer.latest_pos());
    let left = layout == Layout::Split && pointer.is_some_and(|at| at.x < rect.center().x);
    let side = if left { Side::Left } else { Side::Right };
    let spot = file.spot(item, side)?;
    if response.hovered() {
        let half = if layout == Layout::Split && !left {
            rect.center().x
        } else {
            rect.left()
        };
        let square = Rect::from_center_size(pos2(half + 11.0, rect.center().y), vec2(16.0, 16.0));
        ui.painter()
            .rect_filled(square, radius::CHECKBOX, pal().accent);
        menu_icons::paint(ui, square.shrink(2.0), MenuIcon::Plus, pal().on_accent);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let line = (spot.side == Side::Right).then_some(spot.line);
    let asked = boxes::line_menu(&response, (&file.path, line), &mut scene.acts);
    (response.clicked() || asked).then_some(spot)
}

/// Between two hunks: which lines come next, and the function they are in.
fn gap(ui: &Ui, rect: Rect, shown: &crate::diff_view::model::Shown) {
    ui.painter().rect_filled(rect, 0.0, pal().rail);
    let mono = FontId::monospace(text::CAPTION);
    let at = pos2(rect.left() + 16.0, rect.center().y);
    let range = ui.painter().text(
        at,
        Align2::LEFT_CENTER,
        shown.header_range(),
        mono,
        pal().muted,
    );
    let left = range.right() + 10.0;
    let small = FontId::proportional(text::SMALL);
    let room = rect.right() - left - 12.0;
    crate::chrome::text_cell(ui, rect, (left, room), (&shown.section, small, pal().muted));
}
