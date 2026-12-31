//! The dialog that ends a review: a text, a verdict, and the comments that go out with them.

use super::send::Verdict;
use super::{Kept, gitlab};
use crate::button::{ActionButton, IconButton};
use crate::dialog::{PADDING, Surface, footer, from_right, heading};
use crate::message::Message;
use crate::radio::Radio;
use crate::text_field::TextField;
use crate::{Context, RichText, Ui, pal};
use egui::{Id, Margin, Stroke};

const WIDTH: f32 = 420.0;

#[derive(Default)]
pub(super) struct Finish {
    pub verdict: Verdict,
    /// Why it was not sent.
    pub error: Option<String>,
}

/// What came of the dialog in this frame.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Ends {
    Close,
    Send,
}

/// What a verdict still needs, if anything.
pub(super) fn lacks(kept: &Kept, verdict: Verdict, forge: gitlab::Forge) -> Option<String> {
    let says = !kept.body.trim().is_empty();
    let missing = match verdict {
        Verdict::Approve => false,
        Verdict::Comment => !says && kept.pending.is_empty(),
        // GitHub refuses it without a text of its own.
        Verdict::RequestChanges => {
            !says && (forge == gitlab::Forge::GitHub || kept.pending.is_empty())
        }
    };
    missing.then(|| t!("review.finish.needs_text").into_owned())
}

impl Finish {
    /// `lost` is how many comments are on lines that the changes no longer have.
    pub(super) fn show(
        &mut self,
        ctx: &Context,
        kept: &mut Kept,
        (forge, busy, lost): (gitlab::Forge, bool, usize),
    ) -> Option<Ends> {
        let title = t!("review.finish.title");
        let surface = Surface::new("review-finish", WIDTH)
            .name(title.clone())
            .flush()
            .sticky();
        surface.show(ctx, Ends::Close, |ui, form| {
            let mut ends = None;
            ui.spacing_mut().item_spacing.y = 0.0;
            let around = Margin {
                bottom: 12,
                ..Margin::same(PADDING)
            };
            egui::Frame::new().inner_margin(around).show(ui, |ui| {
                ui.horizontal(|ui| {
                    heading(ui, &title);
                    let right = egui::Layout::right_to_left(egui::Align::Center);
                    ui.with_layout(right, |ui| {
                        if ui.add(IconButton::close(t!("common.close"))).clicked() {
                            ends = Some(Ends::Close);
                        }
                    });
                });
                let about = match kept.pending.len() {
                    0 => t!("review.finish.no_comments").into_owned(),
                    count => crate::i18n::plural("review.finish.comments", count),
                };
                ui.label(RichText::new(about).color(pal().muted));
                ui.add_space(12.0);
                let id = Id::unique("review-finish-text");
                let field = TextField::new(&mut kept.body)
                    .id(id)
                    .rows(3)
                    .name(t!("review.summary.title"))
                    .hint(t!("review.summary.hint"));
                let field = ui.add(field);
                form.first(&field);
                ui.add_space(14.0);
                Radio::new(t!("review.verdict"))
                    .option(
                        Verdict::Comment,
                        t!("review.verdict.comment"),
                        t!("review.verdict.comment.about"),
                    )
                    .option(
                        Verdict::RequestChanges,
                        t!("review.verdict.request_changes"),
                        t!("review.verdict.request_changes.about"),
                    )
                    .option(
                        Verdict::Approve,
                        t!("review.verdict.approve"),
                        t!("review.verdict.approve.about"),
                    )
                    .show(ui, &mut self.verdict);
                if lost > 0 {
                    ui.add_space(12.0);
                    let lost = crate::i18n::plural("review.finish.lost", lost);
                    Message::warning(lost).show(ui);
                }
                if let Some(error) = &self.error {
                    ui.add_space(12.0);
                    Message::error(error)
                        .title(t!("review.finish.failed"))
                        .highest(120.0)
                        .show(ui);
                }
            });
            ui.painter().hline(
                ui.max_rect().x_range(),
                ui.cursor().top(),
                Stroke::new(1.0_f32, pal().line),
            );
            footer(ui, |ui| {
                let lacks = lacks(kept, self.verdict, forge);
                let ready = lacks.is_none() && lost == 0 && !busy;
                ends = buttons(ui, (ready, busy), lacks.as_deref()).or(ends);
            });
            ends
        })
    }
}

fn buttons(ui: &mut Ui, (ready, busy): (bool, bool), lacks: Option<&str>) -> Option<Ends> {
    let mut ends = None;
    let keys = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Enter);
    let keys = ui.ctx().format_shortcut(&keys);
    ui.label(super::parts::muted(t!("review.finish.keys", keys = keys)));
    let right = egui::Layout::right_to_left(egui::Align::Center);
    ui.with_layout(right, |ui| {
        for sends in from_right(ui.ctx(), [true, false]) {
            if !sends {
                let cancel = ActionButton::secondary(t!("common.cancel"));
                if ui.add(cancel).clicked() {
                    ends = Some(Ends::Close);
                }
                continue;
            }
            let send = ActionButton::primary(t!("review.finish.send"));
            let mut send = ui.add(send.enabled(ready || busy).busy(busy));
            if let Some(lacks) = lacks {
                send = send.on_disabled_hover_text(lacks);
            }
            let pressed =
                ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
            if ready && (send.clicked() || pressed) {
                ends = Some(Ends::Send);
            }
        }
    });
    ends
}

#[cfg(test)]
mod tests {
    use super::super::Pending;
    use super::*;
    use gitlab::Forge::{GitHub, GitLab};

    #[test]
    fn only_an_approval_needs_no_words() {
        let empty = Kept::default();
        let commented = Kept {
            pending: vec![Pending::default()],
            ..Kept::default()
        };
        let said = Kept {
            body: "Good.".into(),
            ..Kept::default()
        };
        assert!(lacks(&empty, Verdict::Approve, GitHub).is_none());
        assert!(lacks(&empty, Verdict::Comment, GitHub).is_some());
        assert!(lacks(&commented, Verdict::Comment, GitHub).is_none());
        assert!(lacks(&commented, Verdict::RequestChanges, GitHub).is_some());
        assert!(lacks(&commented, Verdict::RequestChanges, GitLab).is_none());
        assert!(lacks(&said, Verdict::RequestChanges, GitHub).is_none());
    }
}
