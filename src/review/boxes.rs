//! What stands between the lines of a file: threads, comments that wait for the verdict, drafts of
//! the agent, and the field in which one is written.

use super::kept::Pending;
use super::model::{LineComment, ago};
use super::parts::{body, byline, indented, muted, strong};
use super::{Act, LineAction, Review, Scene, What, Writing};
use crate::button::ActionButton;
use crate::menu::{self, Item};
use crate::text_field::TextField;
use crate::theme::{control, radius, text};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::{RichText, Ui, pal};
use egui::{Frame, Id, Key, Margin, Modifiers, Sense, Stroke, vec2};

/// The surface of a box. The one of a draft has the color of the agent's work.
pub(super) fn surface<R>(ui: &mut Ui, draft: bool, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let line = if draft { pal().accent } else { pal().line };
    Frame::new()
        .fill(pal().card)
        .stroke(Stroke::new(1.0_f32, line))
        .corner_radius(radius::CONTROL)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(control::GAP, 6.0);
            ui.spacing_mut().interact_size.y = control::ROW;
            contents(ui)
        })
        .inner
}

fn icon(ui: &mut Ui, icon: MenuIcon, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(control::ICON, control::ICON), Sense::hover());
    menu_icons::paint(ui, rect, icon, color);
}

/// Whether the keys that send a text with several lines were pressed in this field.
fn sends(ui: &Ui, field: Id) -> bool {
    ui.memory(|memory| memory.has_focus(field))
        && ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Enter))
}

/// A thread: what was said, and the field that answers. One that is settled is a single line until
/// it is opened.
pub(super) fn thread(
    ui: &mut Ui,
    review: &mut Review,
    scene: &mut Scene<'_>,
    (root, replies): (&LineComment, &[&LineComment]),
) {
    let settled = review.resolved.get(&root.id).cloned();
    let done = settled.as_ref().is_some_and(|(_, done)| *done);
    if done && !review.unfolded.contains(&root.id) {
        surface(ui, false, |ui| {
            ui.horizontal(|ui| {
                icon(ui, MenuIcon::Check, pal().green);
                ui.label(muted(t!("review.comments.resolved")));
                let right = egui::Layout::right_to_left(egui::Align::Center);
                ui.with_layout(right, |ui| {
                    let name = t!("review.thread.show.name", name = root.user.login);
                    let show = ActionButton::quiet(t!("review.thread.show"))
                        .row()
                        .name(name);
                    if ui.add(show).clicked() {
                        review.unfolded.insert(root.id);
                    }
                    let first = root.body.lines().next().unwrap_or_default();
                    let said = RichText::new(format!("{}: {first}", root.user.login));
                    let left = egui::Layout::left_to_right(egui::Align::Center);
                    ui.with_layout(left, |ui| {
                        ui.add(egui::Label::new(said.color(pal().muted)).truncate());
                    });
                });
            });
        });
        return;
    }
    surface(ui, false, |ui| {
        let mut bodies = std::mem::take(&mut review.bodies);
        for (at, comment) in std::iter::once(root)
            .chain(replies.iter().copied())
            .enumerate()
        {
            byline(ui, &comment.user.login, &ago(&comment.created_at), |ui| {
                if at == 0 {
                    thread_buttons(ui, review, scene, (root, replies), settled.as_ref());
                }
            });
            indented(ui, |ui| {
                let key = format!("comment-{}", comment.id);
                body(ui, scene, &mut bodies, (key, &comment.body));
            });
            ui.add_space(4.0);
        }
        review.bodies = bodies;
        reply(ui, review, scene, root.id);
    });
}

fn thread_buttons(
    ui: &mut Ui,
    review: &mut Review,
    scene: &mut Scene<'_>,
    (root, replies): (&LineComment, &[&LineComment]),
    settled: Option<&(String, bool)>,
) {
    if let Some((thread, done)) = settled {
        let label = if *done {
            t!("review.comments.reopen")
        } else {
            t!("review.comments.resolve")
        };
        let button = ActionButton::quiet(label).row();
        let button = if *done {
            button
        } else {
            button.icon(MenuIcon::Check)
        };
        if ui.add(button).clicked() {
            scene.acts.push(Act::Settle(thread.clone(), !done));
        }
        if *done
            && ui
                .add(ActionButton::quiet(t!("review.thread.hide")).row())
                .clicked()
        {
            review.unfolded.remove(&root.id);
        }
    }
    let Some(line) = root.line else {
        return;
    };
    let fix = ActionButton::quiet(t!("review.comments.fix"))
        .icon(MenuIcon::Agent)
        .row();
    let fix = ui.add(fix).on_hover_text(t!("review.comments.fix.tooltip"));
    if fix.clicked() {
        let notes = std::iter::once(root)
            .chain(replies.iter().copied())
            .map(|comment| format!("{}: {}", comment.user.login, comment.body))
            .collect();
        scene.acts.push(Act::Line(LineAction::Propose {
            path: root.path.clone(),
            line,
            notes,
        }));
    }
}

/// The field for an answer is one line until something is in it or the caret is.
fn reply(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>, root: u64) {
    let id = Id::unique(("review-reply", review.pull.number, root));
    let draft = review.replies.entry(root).or_default();
    let open = !draft.is_empty() || ui.memory(|memory| memory.has_focus(id));
    let field = TextField::new(draft)
        .id(id)
        .rows(if open { 3 } else { 1 })
        .name(t!("review.comment.reply"))
        .hint(t!("review.comment.reply.hint"));
    ui.add(field);
    if !open {
        return;
    }
    let ready = !draft.trim().is_empty();
    let sent = sends(ui, id);
    ui.horizontal(|ui| {
        let send = ActionButton::secondary(t!("review.comment.reply.send")).row();
        let pressed = ui.add(send.enabled(ready && !scene.busy)).clicked();
        if ready && !scene.busy && (pressed || sent) {
            scene.acts.push(Act::Reply(root, draft.trim().to_owned()));
        }
        ui.label(muted(t!("review.comment.reply.about")));
    });
}

/// A comment that goes out with the verdict.
pub(super) fn pending(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>, index: usize) {
    if review.writes(&What::Pending(index)) {
        write(ui, review, scene);
        return;
    }
    let Some(Pending { body: said, .. }) = review.kept.pending.get(index).cloned() else {
        return;
    };
    let mut bodies = std::mem::take(&mut review.bodies);
    surface(ui, false, |ui| {
        ui.horizontal(|ui| {
            icon(ui, MenuIcon::Pencil, pal().accent);
            strong(ui, &t!("review.pending.title"));
            ui.label(muted(t!("review.pending.about")));
        });
        body(ui, scene, &mut bodies, (format!("pending-{index}"), &said));
        ui.horizontal(|ui| {
            if ui
                .add(ActionButton::quiet(t!("review.pending.edit")).row())
                .clicked()
            {
                review.write(What::Pending(index), said.clone());
            }
            if ui
                .add(ActionButton::quiet(t!("review.pending.remove")).row())
                .clicked()
            {
                review.kept.pending.remove(index);
                review.writing = None;
                scene.acts.push(Act::Keep);
            }
        });
    });
    review.bodies = bodies;
}

/// A comment that the agent wrote. Only the person sees it until they take it over.
pub(super) fn draft(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>, index: usize) {
    if review.writes(&What::Draft(index)) {
        write(ui, review, scene);
        return;
    }
    let Some(said) = review
        .assist
        .drafts
        .get(index)
        .map(|draft| draft.body.clone())
    else {
        return;
    };
    let mut bodies = std::mem::take(&mut review.bodies);
    surface(ui, true, |ui| {
        ui.horizontal(|ui| {
            icon(ui, MenuIcon::Agent, pal().accent);
            let format = text::weighted(text::BODY, text::SEMIBOLD, pal().accent);
            let title = crate::ui::parts::text(ui, &t!("assist.draft"), format, f32::INFINITY);
            ui.add(egui::Label::new(title));
            ui.label(muted(t!("assist.draft.about")));
        });
        body(ui, scene, &mut bodies, (format!("draft-{index}"), &said));
        ui.horizontal(|ui| {
            if ui
                .add(
                    ActionButton::secondary(t!("review.pending.add"))
                        .row()
                        .name(t!("assist.draft.add")),
                )
                .clicked()
            {
                review.take_draft(index);
                scene.acts.push(Act::Keep);
            }
            if ui
                .add(ActionButton::quiet(t!("review.pending.edit")).row())
                .clicked()
            {
                review.write(What::Draft(index), said.clone());
            }
            if ui
                .add(ActionButton::quiet(t!("assist.discard")).row())
                .clicked()
            {
                review.assist.drafts.remove(index);
                review.writing = None;
            }
        });
    });
    review.bodies = bodies;
}

/// The field in which a comment is written, or one that waits is changed.
pub(super) fn write(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>) {
    let Some(mut writing) = review.writing.take() else {
        return;
    };
    let id = Id::unique(("review-writing", review.pull.number));
    let mut open = true;
    surface(ui, matches!(writing.what, What::Draft(_)), |ui| {
        let Writing { what, text, focus } = &mut writing;
        let (name, save) = match what {
            What::New(spot) => (
                t!("review.comment.on_line", path = spot.path, line = spot.line),
                t!("review.pending.add"),
            ),
            _ => (t!("review.pending.title"), t!("common.save")),
        };
        let field = TextField::new(text).id(id).rows(3).name(name);
        let field = ui.add(field.hint(t!("review.comment.hint")));
        if std::mem::take(focus) {
            field.request_focus();
        }
        let ready = !text.trim().is_empty();
        let sent = sends(ui, id);
        let escaped = field.has_focus()
            && !ready
            && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        ui.horizontal(|ui| {
            let add = ActionButton::secondary(save).row().enabled(ready);
            if ui.add(add).clicked() || ready && sent {
                open = false;
            }
            let cancel = ActionButton::quiet(t!("common.cancel")).row();
            if ui.add(cancel).clicked() || escaped {
                open = false;
                text.clear();
            }
        });
    });
    if open {
        review.writing = Some(writing);
        return;
    }
    let said = writing.text.trim().to_owned();
    if said.is_empty() {
        return;
    }
    match writing.what {
        What::New(spot) => review.kept.pending.push(Pending { spot, body: said }),
        What::Pending(index) => {
            if let Some(pending) = review.kept.pending.get_mut(index) {
                pending.body = said;
            }
        }
        What::Draft(index) => {
            if let Some(draft) = review.assist.drafts.get_mut(index) {
                draft.body = said;
            }
        }
    }
    scene.acts.push(Act::Keep);
}

/// What can be done with a line of the diff.
pub(super) fn line_menu(
    response: &egui::Response,
    (path, line): (&str, Option<u32>),
    acts: &mut Vec<Act>,
) -> bool {
    let mut comment = false;
    menu::context(response).show(|ui| {
        comment = Item::new(t!("review.diff.menu.comment")).chosen(ui);
        // A line that is gone is nowhere in the project.
        let gone = line
            .is_none()
            .then(|| t!("review.diff.menu.gone").into_owned());
        let line = line.unwrap_or_default();
        menu::separator(ui);
        for (label, action) in [
            (
                t!("review.diff.menu.open"),
                LineAction::Open(path.to_owned(), line),
            ),
            (
                t!("review.diff.menu.trace"),
                LineAction::Trace(path.to_owned(), line),
            ),
            (
                t!("review.diff.menu.propose"),
                LineAction::Propose {
                    path: path.to_owned(),
                    line,
                    notes: Vec::new(),
                },
            ),
        ] {
            if Item::new(label).unless(gone.clone()).chosen(ui) {
                acts.push(Act::Line(action));
            }
        }
    });
    comment
}
