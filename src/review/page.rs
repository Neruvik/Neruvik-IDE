//! The page of a pull request: what it is about, its two pages, and what can be done with all of
//! it.

use super::finish::Finish;
use super::model::{Side, ci, decision};
use super::parts::{avatar, muted};
use super::send::Verdict;
use super::{Act, Jump, Page, Review, Scene, assist, changes, talk};
use crate::badge::Badge;
use crate::button::{ActionButton, IconButton, SplitButton};
use crate::diff_view::Layout as Look;
use crate::drop_down::DropDown;
use crate::menu::{self, Item};
use crate::message::Message;
use crate::tabs::{self, Tab, TabStrip};
use crate::theme::{control, radius, text};
use crate::ui::menu_icons::MenuIcon;
use crate::ui::parts;
use crate::{Ui, pal};
use egui::{Align, Layout, Rect, Sense, UiBuilder, pos2, vec2};

const HEADER: f32 = 72.0;
/// The room at the sides of the header.
const SIDE: f32 = 20.0;
/// With less room the button to the browser is in the menu, and the branches are not shown.
const ROOMY: f32 = 640.0;
/// With less room beside the tabs, the button for the agent is only an icon.
const NARROW_AGENT: f32 = 210.0;

pub(super) fn show(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    header(ui, review, scene);
    let selected = pages(ui, review, scene);
    notices(ui, review, scene);
    tabs::panel(ui, selected, |ui| match review.page {
        Page::Changes => changes::page(ui, review, scene),
        Page::Comments => talk::page(ui, review, scene),
    });
}

fn header(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>) {
    let size = vec2(ui.available_width(), HEADER);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let roomy = rect.width() >= ROOMY;
    let inside = rect.shrink2(vec2(SIDE, 0.0));
    let mut right = ui.new_child(
        UiBuilder::new()
            .max_rect(inside)
            .layout(Layout::right_to_left(Align::Center)),
    );
    right.spacing_mut().item_spacing.x = control::GAP;
    actions(&mut right, review, scene, roomy);
    let end = right.min_rect().left() - 16.0;
    let line = |top: f32| {
        let rect = Rect::from_min_max(
            pos2(inside.left(), inside.top() + top),
            pos2(end.max(inside.left()), inside.top() + top + 24.0),
        );
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center))
    };
    let pull = &review.pull;
    let mut title = ui.new_child(line(12.0));
    let sign = if scene.lab { "!" } else { "#" };
    let number = parts::plain(
        &title,
        &format!("{sign}{}", pull.number),
        text::HEADING,
        pal().muted,
    );
    let format = text::weighted(text::HEADING, text::SEMIBOLD, pal().ink);
    let room = title.available_width() - number.size().x - 12.0;
    let name = parts::text(&title, &pull.title, format, room);
    let cut = name.elided;
    title.spacing_mut().item_spacing.x = 10.0;
    let name = title.add(egui::Label::new(name));
    if cut {
        name.on_hover_text(&pull.title);
    }
    title.add(egui::Label::new(number));

    let mut below = ui.new_child(line(38.0));
    let ui = &mut below;
    ui.spacing_mut().item_spacing.x = control::GAP;
    avatar(ui, &pull.author.login);
    if roomy && !pull.base_ref_name.is_empty() {
        ui.label(muted(t!("review.header.wants", author = pull.author.login)));
        branches(ui, &pull.head_ref_name, &pull.base_ref_name);
    } else {
        let about = format!("{} \u{b7} {}", pull.author.login, pull.head_ref_name);
        ui.add(egui::Label::new(muted(about)).truncate());
    }
    let (checks, tone) = ci(&pull.status_check_rollup).label();
    ui.add(Badge::new(checks, tone));
    if let Some((verdict, tone)) = decision(&pull.review_decision).filter(|_| roomy) {
        ui.add(Badge::new(verdict, tone));
    }
}

/// `head → base`, as code.
fn branches(ui: &mut Ui, head: &str, base: &str) {
    let font = egui::FontId::monospace(text::SMALL);
    let label = format!("{head} \u{2192} {base}");
    let room = (ui.available_width() * 0.6).max(80.0);
    let name = crate::chrome::cut_text(ui, &label, room, font, pal().ink);
    let size = name.size() + vec2(16.0, 4.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let spoken = t!("review.header.branches", head = head, base = base);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &spoken));
    ui.painter().rect_filled(rect, radius::CHECKBOX, pal().rail);
    let at = rect.center() - name.size() / 2.0;
    let cut = name.elided;
    ui.painter().galley(at, name, pal().ink);
    if cut {
        response.on_hover_text(label);
    }
}

/// From the right: the verdict, the browser and the rest.
fn actions(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>, roomy: bool) {
    let waits = review.kept.pending.len();
    let label = if waits == 0 {
        t!("review.finish").into_owned()
    } else {
        t!("review.finish.count", count = waits).into_owned()
    };
    // It is as wide as its place: the text with its edges, and the part with the arrow.
    let width = ActionButton::primary(&*label).width(ui) + 34.0;
    let mut verdict = None;
    let mut clear = false;
    ui.allocate_ui(vec2(width, control::HEIGHT), |ui| {
        let button = SplitButton::primary(&*label, t!("review.finish.more"));
        let pressed = button.enabled(!scene.busy).show(ui, |ui| {
            for (label, icon, value) in [
                (
                    t!("review.finish.approve"),
                    MenuIcon::CircleCheck,
                    Verdict::Approve,
                ),
                (
                    t!("review.finish.request_changes"),
                    MenuIcon::CircleX,
                    Verdict::RequestChanges,
                ),
            ] {
                if Item::new(label).icon(icon).chosen(ui) {
                    verdict = Some(value);
                }
            }
            menu::separator(ui);
            let none = (waits == 0).then(|| t!("review.finish.no_comments").into_owned());
            let remove = Item::new(t!("review.finish.clear")).icon(MenuIcon::Trash);
            clear = remove.danger().unless(none).chosen(ui);
        });
        if pressed.clicked() {
            verdict = Some(Verdict::Comment);
        }
    });
    if let Some(verdict) = verdict {
        review.finish = Some(Finish {
            verdict,
            error: None,
        });
    }
    review.clearing |= clear;
    let open = t!("review.header.open_in", forge = scene.forge.name());
    if roomy
        && ui
            .add(ActionButton::secondary(&*open).icon(MenuIcon::OpenElsewhere))
            .clicked()
    {
        scene.acts.push(Act::Web);
    }
    let more = IconButton::new(MenuIcon::Dots, t!("review.header.more"));
    let more = ui.add(more);
    menu::below(&more).show(|ui| {
        if !roomy && Item::new(&*open).icon(MenuIcon::OpenElsewhere).chosen(ui) {
            scene.acts.push(Act::Web);
        }
        let refresh = Item::new(t!("review.header.refresh")).icon(MenuIcon::Refresh);
        if refresh.chosen(ui) {
            scene.acts.push(Act::Refresh);
        }
        // The lines are no stops of Tab, so this is the way to them with the keyboard.
        let spot = review.current.and_then(|(file, item)| {
            let file = review.files.get(file)?;
            file.spot(item, Side::Right)
        });
        let none = spot
            .is_none()
            .then(|| t!("review.header.comment.none").into_owned());
        let comment = Item::new(t!("review.header.comment")).icon(MenuIcon::Pencil);
        if comment.unless(none).chosen(ui)
            && let Some(spot) = spot
        {
            review.page = Page::Changes;
            review.write_at(spot);
        }
        let copy = Item::new(t!("review.header.copy_link")).icon(MenuIcon::Copy);
        if copy.chosen(ui) {
            ui.ctx().copy_text(review.pull.url.clone());
        }
    });
}

/// The strip with the two pages, and at its right what goes with the changes.
fn pages(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>) -> egui::Id {
    let said = review.comments.len()
        + review
            .conversation
            .reviews
            .iter()
            .chain(&review.conversation.comments)
            .filter(|note| talk::speaks(note))
            .count();
    let tabs = [
        Tab::new(Page::Changes, t!("review.page.changes")).count(review.files.len()),
        Tab::new(Page::Comments, t!("review.page.comments")).count(said),
    ];
    let changes = review.page == Page::Changes && !review.files.is_empty();
    // The counts of the tabs change, so that the room is what is left of the buttons.
    let strip = TabStrip::new(t!("review.pages"), tabs)
        .inset(SIDE - 12.0)
        .room(if changes { 320.0 } else { 0.0 });
    let shown = strip.show(ui, &mut review.page);
    if changes {
        let rest = shown.rest.with_max_x(shown.rest.right() - 12.0);
        let mut bar = ui.new_child(
            UiBuilder::new()
                .max_rect(rest)
                .layout(Layout::right_to_left(Align::Center)),
        );
        bar.spacing_mut().item_spacing.x = 6.0;
        tools(&mut bar, review, scene);
    }
    shown.selected
}

fn tools(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>) {
    let looks = [
        (Look::Inline, t!("review.layout.inline")),
        (Look::Split, t!("review.layout.split")),
    ];
    DropDown::new(t!("review.layout"), looks)
        .toolbar()
        .show(ui, &mut review.layout);
    agent(ui, review, scene);
    for (icon, name, by) in [
        (MenuIcon::ChevronUp, t!("review.previous_change"), -1),
        (MenuIcon::ChevronDown, t!("review.next_change"), 1),
    ] {
        if ui.add(IconButton::new(icon, name)).clicked() {
            review.step(by);
        }
    }
}

/// The review by the agent: the button that asks for it, that it works, and what it left.
fn agent(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>) {
    let drafts = review.assist.drafts.len();
    if review.assist.busy() {
        let stop = ActionButton::quiet(t!("assist.busy"));
        let stop = stop.toolbar().icon(MenuIcon::Stop).name(t!("assist.stop"));
        if ui.add(stop).on_hover_text(t!("assist.stop")).clicked() {
            scene.acts.push(Act::Assist(assist::Click::Stop));
        }
        return;
    }
    if drafts == 0 && ui.available_width() < NARROW_AGENT {
        let start = IconButton::new(MenuIcon::Agent, t!("assist.start"));
        if ui.add(start).clicked() {
            scene.acts.push(Act::Assist(assist::Click::Start));
        }
        return;
    }
    if drafts == 0 {
        let start = ActionButton::quiet(t!("assist.start"));
        let start = start.toolbar().icon(MenuIcon::Agent);
        if ui
            .add(start)
            .on_hover_text(t!("assist.start.tooltip"))
            .clicked()
        {
            scene.acts.push(Act::Assist(assist::Click::Start));
        }
        return;
    }
    let label = crate::i18n::plural("assist.drafts", drafts);
    let button = ActionButton::quiet(label).toolbar().icon(MenuIcon::Agent);
    button.menu(ui, |ui| {
        if Item::new(t!("assist.next")).chosen(ui) {
            review.next_draft();
        }
        if Item::new(t!("assist.take_all")).chosen(ui) {
            while !review.assist.drafts.is_empty() {
                review.take_draft(0);
            }
            scene.acts.push(Act::Keep);
        }
        if Item::new(t!("assist.again")).chosen(ui) {
            scene.acts.push(Act::Assist(assist::Click::Start));
        }
        menu::separator(ui);
        let discard = Item::new(t!("assist.discard_all")).icon(MenuIcon::Trash);
        if discard.danger().chosen(ui) {
            scene.acts.push(Act::Assist(assist::Click::Discard));
        }
    });
}

/// What to know before reading: that something went wrong, that there are new commits, and what
/// the agent thinks of the whole.
fn notices(ui: &mut Ui, review: &mut Review, scene: &mut Scene<'_>) {
    let around = |ui: &mut Ui, contents: &mut dyn FnMut(&mut Ui)| {
        let margin = egui::Margin {
            left: 16,
            right: 16,
            top: 12,
            bottom: 0,
        };
        egui::Frame::new().inner_margin(margin).show(ui, contents);
    };
    if let Some(error) = &scene.error {
        around(ui, &mut |ui| {
            Message::error(error).highest(80.0).show(ui);
        });
    }
    if let Some(error) = &review.assist.error {
        let title = t!("assist.problem");
        around(ui, &mut |ui| {
            Message::warning(error)
                .title(&*title)
                .highest(80.0)
                .show(ui);
        });
    }
    if review.newer {
        around(ui, &mut |ui| {
            let refresh = ActionButton::secondary(t!("review.header.refresh"));
            let newer = Message::info(t!("review.newer.about")).title(t!("review.newer"));
            if newer.action(refresh).show(ui) {
                scene.acts.push(Act::Refresh);
            }
        });
    }
    if let Some(summary) = review.assist.summary.clone() {
        let mut taken = None;
        around(ui, &mut |ui| {
            let message = Message::info(&*summary)
                .title(t!("assist.summary"))
                .highest(100.0);
            message.show_with(ui, |ui| {
                ui.horizontal(|ui| {
                    let take = ActionButton::secondary(t!("assist.summary.take")).row();
                    let hide = ActionButton::quiet(t!("assist.summary.hide")).row();
                    if ui
                        .add(take)
                        .on_hover_text(t!("assist.summary.take.tooltip"))
                        .clicked()
                    {
                        taken = Some(true);
                    }
                    if ui.add(hide).clicked() {
                        taken = Some(false);
                    }
                });
            });
        });
        if let Some(take) = taken {
            review.assist.summary = None;
            if take {
                let body = &mut review.kept.body;
                if !body.trim().is_empty() {
                    body.push_str("\n\n");
                }
                body.push_str(&summary);
                scene.acts.push(Act::Keep);
            }
        }
    }
}

impl Review {
    /// Goes to the draft of the agent after the one that was shown last.
    fn next_draft(&mut self) {
        let mut places: Vec<_> = self
            .assist
            .drafts
            .iter()
            .filter_map(|draft| self.right_line(&draft.path, draft.line))
            .collect();
        places.sort_unstable();
        let current = self.current;
        let next = places.iter().find(|place| Some(**place) > current);
        if let Some(&(file, item)) = next.or(places.first()) {
            self.current = Some((file, item));
            self.jump = Some(Jump::to(file, Some(item)));
        }
    }
}
