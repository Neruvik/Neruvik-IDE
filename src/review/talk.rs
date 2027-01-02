//! The page with everything that was said, by time: the reviews, the notes and the threads, also
//! those whose lines the changes no longer have.

use super::boxes;
use super::model::{LineComment, Note, ago, decision, seconds, threads};
use super::parts::{body, byline, indented, muted};
use super::{Jump, Page, Review, Scene};
use crate::badge::Badge;
use crate::empty_state::EmptyState;
use crate::link::Link;
use crate::ui::menu_icons::MenuIcon;
use crate::{Ui, pal};

/// Lines of text wider than this are hard to read.
const WIDEST: f32 = 820.0;

/// Whether a note says something: a review can be a verdict without a text, or only the wrapping
/// of its comments.
pub(super) fn speaks(note: &Note) -> bool {
    !note.body.is_empty() || decision(&note.state).is_some()
}

enum Said<'a> {
    Note(usize, &'a Note),
    Thread(&'a LineComment, Vec<&'a LineComment>),
}

pub(super) fn page(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>) {
    let comments = std::mem::take(&mut review.comments);
    let conversation = std::mem::take(&mut review.conversation);
    let notes = conversation.reviews.iter().chain(&conversation.comments);
    let mut said: Vec<(Option<i64>, Said<'_>)> = notes
        .enumerate()
        .filter(|(_, note)| speaks(note))
        .map(|(at, note)| (seconds(&note.created_at), Said::Note(at, note)))
        .chain(
            threads(&comments)
                .into_iter()
                .map(|(root, replies)| (seconds(&root.created_at), Said::Thread(root, replies))),
        )
        .collect();
    said.sort_by_key(|(time, _)| *time);
    if said.is_empty() {
        EmptyState::new(MenuIcon::Pencil, t!("review.comments.empty"))
            .about(t!("review.comments.empty.about"))
            .show(ui);
    }
    let area = egui::ScrollArea::vertical()
        .id_salt(("review-talk", review.pull.number))
        .auto_shrink([false, false]);
    area.show(ui, |ui| {
        let margin = egui::Margin::symmetric(20, 16);
        egui::Frame::new().inner_margin(margin).show(ui, |ui| {
            ui.set_width(ui.available_width().min(WIDEST));
            ui.spacing_mut().item_spacing.y = 6.0;
            for (_, said) in &said {
                match said {
                    Said::Note(at, one) => note(ui, review, scene, (*at, one)),
                    Said::Thread(root, replies) => {
                        place(ui, review, root);
                        boxes::thread(ui, review, scene, (root, replies));
                    }
                }
                ui.add_space(8.0);
            }
        });
    });
    drop(said);
    review.comments = comments;
    review.conversation = conversation;
}

fn note(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>, (at, note): (usize, &Note)) {
    let mut bodies = std::mem::take(&mut review.bodies);
    boxes::surface(ui, false, |ui| {
        byline(ui, &note.author.login, &ago(&note.created_at), |ui| {
            if let Some((verdict, tone)) = decision(&note.state) {
                ui.add(Badge::new(verdict, tone));
            }
        });
        if !note.body.is_empty() {
            indented(ui, |ui| {
                body(ui, scene, &mut bodies, (format!("note-{at}"), &note.body));
            });
        }
    });
    review.bodies = bodies;
}

/// The line that a thread is about, which leads to it.
fn place(ui: &mut Ui, review: &mut Review, root: &LineComment) {
    let line = root.line.or(root.original_line);
    let name = line.map_or_else(|| root.path.clone(), |line| format!("{}:{line}", root.path));
    let to = review.place_of(root);
    ui.horizontal(|ui| {
        if let Some((file, item)) = to {
            if ui.add(Link::new(name).code()).clicked() {
                review.page = Page::Changes;
                review.jump = Some(Jump::to(file, Some(item)));
            }
            return;
        }
        let name = egui::RichText::new(name).monospace();
        ui.label(name.size(crate::theme::text::SMALL).color(pal().muted));
        ui.label(muted(t!("review.comments.outdated")));
    });
}
