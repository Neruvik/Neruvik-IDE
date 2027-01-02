//! The panel with the open pull requests, in groups by what they wait for.

use super::model::{Ci, PullRequest, ago, ci};
use super::{App, Context, gitlab};
use crate::button::{ActionButton, IconButton, paint_spinner};
use crate::chrome::text_cell;
use crate::empty_state::EmptyState;
use crate::list_row::ListRow;
use crate::message::Message;
use crate::section::SectionHeader;
use crate::text_field::TextField;
use crate::theme::{control, row, text};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::{Ui, pal};
use egui::{FontId, Rect, Response, Stroke, pos2, vec2};
use std::borrow::Cow;

/// What a pull request waits for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Group {
    Awaiting,
    Changes,
    Approved,
    Drafts,
}

impl Group {
    const ALL: [Self; 4] = [Self::Awaiting, Self::Changes, Self::Approved, Self::Drafts];

    fn of(pull: &PullRequest) -> Self {
        match &*pull.review_decision {
            _ if pull.is_draft => Self::Drafts,
            "CHANGES_REQUESTED" => Self::Changes,
            "APPROVED" => Self::Approved,
            _ => Self::Awaiting,
        }
    }

    fn title(self) -> Cow<'static, str> {
        match self {
            Self::Awaiting => t!("review.decision.required"),
            Self::Changes => t!("review.decision.changes_requested"),
            Self::Approved => t!("review.decision.approved"),
            Self::Drafts => t!("review.group.drafts"),
        }
    }
}

/// Whether what was typed is in the number, the title, the author or the branch.
fn matches(pull: &PullRequest, search: &str) -> bool {
    let search = search.trim().to_lowercase();
    let number = search.trim_start_matches(['#', '!']);
    [&pull.title, &pull.author.login, &pull.head_ref_name]
        .iter()
        .any(|text| text.to_lowercase().contains(&search))
        || (!number.is_empty() && pull.number.to_string().starts_with(number))
}

/// The checks as a shape of their own: a circle with a tick or a cross, one that turns, or one of
/// dashes for a draft and where there are none.
fn mark(ui: &Ui, at: egui::Pos2, pull: &PullRequest) {
    let icon = |icon, color| {
        let place = Rect::from_center_size(at, vec2(control::ICON, control::ICON));
        menu_icons::paint(ui, place, icon, color);
    };
    match ci(&pull.status_check_rollup) {
        _ if pull.is_draft => dashes(ui, at),
        Ci::Passed => icon(MenuIcon::CircleCheck, pal().green),
        Ci::Failed => icon(MenuIcon::CircleX, pal().error),
        Ci::Running => paint_spinner(ui, at, pal().accent),
        Ci::None => dashes(ui, at),
    }
}

fn dashes(ui: &Ui, at: egui::Pos2) {
    let circle: Vec<_> = (0..=32)
        .map(|step| at + egui::Vec2::angled(step as f32 / 32.0 * std::f32::consts::TAU) * 6.0)
        .collect();
    let stroke = Stroke::new(1.4_f32, pal().muted);
    ui.painter()
        .extend(egui::Shape::dashed_line(&circle, stroke, 3.0, 2.3));
}

fn pull_row(ui: &mut Ui, pull: &PullRequest, sign: &str, chosen: bool) -> Response {
    let look = ListRow::new().height(row::TALL).selected(chosen);
    let checks = ci(&pull.status_check_rollup).label().0;
    let name = format!("{sign}{} {}", pull.number, pull.title);
    let (rect, response) = look.show(ui, &format!("{name}, {checks}"));
    mark(ui, pos2(rect.left() + 16.0, rect.top() + 14.0), pull);
    let (left, right) = (rect.left() + 32.0, rect.right() - 8.0);
    let line = |top: f32| {
        Rect::from_x_y_ranges(rect.x_range(), rect.top() + top..=rect.top() + top + 18.0)
    };
    let title = (&*pull.title, FontId::proportional(text::BODY), look.ink());
    let cut = text_cell(ui, line(5.0), (left, right - left), title);
    let small = FontId::proportional(text::SMALL);
    let ink = if chosen {
        pal().active_ink
    } else {
        pal().muted
    };
    let when = ago(&pull.updated_at);
    let when = ui.painter().layout_no_wrap(when, small.clone(), ink);
    let room = right - left - when.size().x - 8.0;
    let below = line(23.0);
    let at = pos2(
        right - when.size().x,
        below.center().y - when.size().y / 2.0,
    );
    ui.painter().galley(at, when, ink);
    let about = format!(
        "{sign}{} \u{b7} {} \u{b7} {}",
        pull.number, pull.author.login, pull.head_ref_name
    );
    let shorter = text_cell(ui, below, (left, room), (&about, small, ink));
    if cut || shorter {
        return response.on_hover_text(format!("{}\n{about}", pull.title));
    }
    response
}

impl App {
    pub(crate) fn reviews_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        let mut refresh = false;
        let reads = self.reviews.reads_list();
        self.sidebar_header_with(
            ui,
            crate::Sidebar::Reviews,
            &t!("review.panel.title"),
            |ui| {
                let button = IconButton::new(MenuIcon::Refresh, t!("review.panel.refresh"));
                refresh = ui.add(button.enabled(!reads)).clicked();
            },
            |_| {},
        );
        if self.reviews.pulls.is_none() && !reads {
            self.load_pulls(ctx);
        }
        let mut open = None;
        egui::Frame::new()
            .inner_margin(vec2(8.0, 0.0))
            .show(ui, |ui| {
                if let Some(message) = self
                    .reviews
                    .message
                    .as_ref()
                    .filter(|_| self.reviews.review.is_none())
                {
                    Message::error(message).show(ui);
                    ui.add_space(8.0);
                }
                match &self.reviews.pulls {
                    None => {
                        EmptyState::loading(t!("review.panel.loading")).show(ui);
                    }
                    Some(Err(error)) => {
                        let retry = ActionButton::secondary(t!("review.panel.retry"));
                        let failed = EmptyState::failed(t!("review.panel.failed"));
                        refresh |= failed.about(error).action(retry).show(ui);
                    }
                    Some(Ok(pulls)) if pulls.is_empty() => {
                        EmptyState::new(MenuIcon::GitMerge, t!("review.panel.empty")).show(ui);
                    }
                    Some(Ok(_)) => open = self.pull_list(ui),
                }
            });
        if refresh {
            self.load_pulls(ctx);
        }
        if let Some(pull) = open {
            self.open_review(pull, ctx);
        }
    }

    fn pull_list(&mut self, ui: &mut Ui) -> Option<PullRequest> {
        let search = TextField::search(&mut self.reviews.search).hint(t!("review.panel.search"));
        ui.add(search);
        ui.add_space(6.0);
        let sign = match self.reviews.forge {
            Some(gitlab::Forge::GitLab) => "!",
            _ => "#",
        };
        let chosen = self
            .reviews
            .review
            .as_ref()
            .map(|review| review.pull.number);
        let Some(Ok(pulls)) = &self.reviews.pulls else {
            return None;
        };
        let found: Vec<_> = pulls
            .iter()
            .filter(|pull| matches(pull, &self.reviews.search))
            .collect();
        if found.is_empty() {
            let clear = ActionButton::secondary(t!("review.panel.clear"));
            let none = EmptyState::new(MenuIcon::Search, t!("review.panel.no_match"));
            if none.action(clear).show(ui) {
                self.reviews.search.clear();
            }
            return None;
        }
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt("pulls")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for group in Group::ALL {
                    let of = |pull: &&&PullRequest| Group::of(pull) == group;
                    let count = found.iter().filter(of).count();
                    if count == 0 {
                        continue;
                    }
                    let header = SectionHeader::new(group.title()).count(count);
                    header.fold(ui, ("pulls", group as u8), true, |ui| {
                        for pull in found.iter().filter(of) {
                            let chosen = chosen == Some(pull.number);
                            if pull_row(ui, pull, sign, chosen).clicked() {
                                open = Some((*pull).clone());
                            }
                        }
                    });
                    ui.add_space(4.0);
                }
            });
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_is_a_draft_whatever_its_decision_is() {
        let pull = |decision: &str, is_draft| PullRequest {
            review_decision: decision.into(),
            is_draft,
            ..PullRequest::default()
        };
        assert_eq!(Group::of(&pull("", false)), Group::Awaiting);
        assert_eq!(Group::of(&pull("REVIEW_REQUIRED", false)), Group::Awaiting);
        assert_eq!(Group::of(&pull("APPROVED", false)), Group::Approved);
        assert_eq!(Group::of(&pull("APPROVED", true)), Group::Drafts);
    }

    #[test]
    fn the_search_finds_numbers_people_and_branches() {
        let pull = PullRequest {
            number: 128,
            title: "Count discounts".into(),
            head_ref_name: "rebates".into(),
            ..PullRequest::default()
        };
        for search in ["", "#12", "128", "count", "REB"] {
            assert!(matches(&pull, search), "{search}");
        }
        for search in ["28", "ewa", "#"] {
            assert!(!matches(&pull, search), "{search}");
        }
    }
}
