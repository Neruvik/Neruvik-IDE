//! The Compare tab: the two sides to compare, the files that differ and the diff of each.

use super::{
    Action, App, Change, Click, Context, FontId, Glyph, Look, Path, RichText, Side, Status, Stroke,
    Ui, ago, caption, file_list, mpsc, paint_folder, paint_glyph, pal, stash,
};
use crate::diff_view::bars::menu_row;
use crate::git::Diff;
use crate::history;
use stash::Rev;

/// Height of the card that shows one side of the comparison.
const CARD: f32 = 48.0;
/// Room under the file list for the hint and the export buttons.
const FOOTER: f32 = 92.0;
/// Commits a revision picker lists at most.
const COMMITS: usize = 40;

/// Which of the two pickers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    From,
    To,
}

impl Which {
    fn id(self) -> &'static str {
        match self {
            Self::From => "git-compare-from",
            Self::To => "git-compare-to",
        }
    }
}

impl App {
    /// Open the Compare tab for two sides: what the commit menu and the branch actions do.
    pub(crate) fn compare_sides(&mut self, from: Rev, to: Rev) {
        self.panels.show(crate::Sidebar::Git);
        self.git.tab = super::Tab::Compare;
        self.git.compare_from = Some(from);
        self.git.compare_to = to;
        self.git.compare_files = None;
        self.git.compare_stale = true;
        self.git.wanted = true;
    }

    /// Open the Compare tab from a commit, with the picker for the other side already open.
    pub(crate) fn compare_with_another(&mut self, from: Rev) {
        self.compare_sides(from, Rev::Work);
        self.git.compare_pick = true;
    }

    pub(super) fn compare_tab(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        status: &Status,
        busy: bool,
    ) -> Option<Action> {
        let from = self
            .git
            .compare_from
            .get_or_insert_with(|| {
                Rev::Ref(status.upstream.clone().unwrap_or_else(|| "HEAD".to_owned()))
            })
            .clone();
        let to = self.git.compare_to.clone();
        let mut changed = false;
        caption(ui, &t!("git.compare.base"));
        if let Some(rev) = self.rev_picker(ui, Which::From, &from) {
            self.git.compare_from = Some(rev);
            changed = true;
        }
        if swap_button(ui).clicked() {
            self.git.compare_from = Some(to.clone());
            self.git.compare_to = from.clone();
            changed = true;
        }
        caption(ui, &t!("git.compare.with"));
        if let Some(rev) = self.rev_picker(ui, Which::To, &to) {
            self.git.compare_to = rev;
            changed = true;
        }
        if (from == Rev::Work || to == Rev::Work)
            && ui
                .checkbox(&mut self.git.compare_untracked, t!("git.compare.untracked"))
                .changed()
        {
            changed = true;
        }
        if changed {
            self.git.compare_files = None;
            // A listing on its way is of what was compared before.
            self.git.compare_stale = true;
        }
        self.compare_listing(ui, ctx, busy);
        None
    }

    /// The files that differ, or what went wrong, and the footer under them.
    fn compare_listing(&mut self, ui: &mut Ui, ctx: &Context, busy: bool) {
        let wanted = self.git.compare_files.is_none() || self.git.compare_stale;
        if wanted && self.git.side_job.is_none() {
            self.git.compare_stale = false;
            self.request_compare(ctx);
        }
        let listing = match &self.git.compare_files {
            Some(Ok(listing)) => listing.clone(),
            Some(Err(error)) => {
                ui.add(egui::Label::new(RichText::new(error).color(pal().error).size(12.0)).wrap());
                return;
            }
            None => {
                ui.spinner();
                return;
            }
        };
        let summary = (
            crate::i18n::plural("common.files", listing.files.len()),
            listing.totals(),
        );
        self.list_toolbar(ui, &[], Some(&summary), None);
        if listing.files.is_empty() {
            let (from, to) = self.compare_pair();
            ui.label(
                RichText::new(t!(
                    "git.compare.empty",
                    from = rev_name(&from).as_str(),
                    to = rev_name(&to).as_str()
                ))
                .color(pal().muted)
                .size(12.0),
            );
            return;
        }
        let selected = self.git.diff.as_ref().and_then(|diff| diff.path.clone());
        let mut click = None;
        let height = (ui.available_height() - FOOTER).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt("git-compare")
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let look = Look {
                    tree: self.preferences.git_tree,
                    scope: "compare",
                    selected: selected.as_deref(),
                    picked: None,
                    checks: None,
                    can_discard: false,
                    busy,
                    stats: Some(&listing.stats),
                };
                click = file_list(ui, &listing.files, &look, &self.git.collapsed);
            });
        match click {
            Some(Click::Fold(key)) => {
                if !self.git.collapsed.remove(&key) {
                    self.git.collapsed.insert(key);
                }
            }
            Some(Click::Open(change, _)) => self.open_compare_diff(change, ctx),
            _ => {}
        }
        self.compare_footer(ui, ctx, &listing.files);
    }

    /// The changed files in the order the list shows them: in the tree, the files of a
    /// directory come after its subdirectories.
    fn compare_order(&self) -> Vec<Change> {
        let Some(Ok(listing)) = &self.git.compare_files else {
            return Vec::new();
        };
        let mut files = listing.files.clone();
        if self.preferences.git_tree {
            files.sort_by_cached_key(|change| {
                let parts: Vec<_> = change.path.components().collect();
                let last = parts.len().saturating_sub(1);
                parts
                    .iter()
                    .enumerate()
                    .map(|(index, part)| (index == last, part.as_os_str().to_owned()))
                    .collect::<Vec<_>>()
            });
        }
        files
    }

    /// Where the open comparison diff's file is in the list of changed files, and how many there are.
    pub(in crate::git) fn compare_position(&self, path: Option<&Path>) -> Option<(usize, usize)> {
        let files = self.compare_order();
        let at = files
            .iter()
            .position(|change| Some(change.path.as_path()) == path)?;
        Some((at, files.len()))
    }

    /// Open the file before or after the one in the diff tab; `arrive` starts at its edge change.
    pub(in crate::git) fn compare_step(&mut self, step: isize, neighbor: bool, ctx: &Context) {
        let path = self.git.diff.as_ref().and_then(|diff| diff.path.clone());
        let files = self.compare_order();
        let Some(at) = files
            .iter()
            .position(|change| Some(&change.path) == path.as_ref())
        else {
            return;
        };
        let Some(next) = at
            .checked_add_signed(step)
            .and_then(|index| files.get(index))
            .cloned()
        else {
            return;
        };
        if neighbor {
            self.git.view.arrive = Some(step < 0);
        }
        self.open_compare_diff(next, ctx);
    }

    fn compare_pair(&self) -> (Rev, Rev) {
        (
            self.git.compare_from.clone().unwrap_or_else(Rev::head),
            self.git.compare_to.clone(),
        )
    }

    /// The hint and the buttons that take the differences out of the panel as a patch.
    fn compare_footer(&mut self, ui: &mut Ui, ctx: &Context, files: &[Change]) {
        ui.add_space(4.0);
        ui.horizontal_top(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 16.0), egui::Sense::hover());
            ui.painter()
                .circle_stroke(rect.center(), 6.0, Stroke::new(1.0_f32, pal().muted));
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "i",
                FontId::proportional(9.0),
                pal().muted,
            );
            ui.add(
                egui::Label::new(
                    RichText::new(t!("git.compare.hint"))
                        .size(11.5)
                        .color(pal().muted),
                )
                .wrap(),
            );
        });
        ui.add_space(4.0);
        let mut export = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding = egui::vec2(10.0, 6.0);
            let wide = (ui.available_width() - 34.0 - ui.spacing().item_spacing.x - 1.0).max(80.0);
            let button = ui.add_sized([wide, 30.0], egui::Button::new(t!("git.compare.export")));
            egui::Popup::menu(&button).show(|ui| {
                if ui.button(t!("git.compare.copy_patch")).clicked() {
                    export = Some(false);
                    ui.close();
                }
                if ui.button(t!("git.compare.save_patch")).clicked() {
                    export = Some(true);
                    ui.close();
                }
            });
            if copy_button(ui).clicked() {
                export = Some(false);
            }
        });
        if let Some(save) = export {
            self.export_compare(files, save, ctx);
        }
    }

    /// Copy the differences as a patch, or save them to a file the person chooses.
    fn export_compare(&mut self, files: &[Change], save: bool, ctx: &Context) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let (from, to) = self.compare_pair();
        let patch = match stash::compare_patch(&root, &from, &to, files) {
            Ok(patch) => patch,
            Err(error) => {
                self.git.error = Some(error);
                return;
            }
        };
        if !save {
            ctx.copy_text(patch);
            self.status = t!("git.compare.copied").into_owned();
            return;
        }
        let Some(target) = rfd::FileDialog::new()
            .add_filter("patch", &["patch", "diff"])
            .set_file_name("changes.patch")
            .save_file()
        else {
            return;
        };
        self.status = match std::fs::write(&target, patch) {
            Ok(()) => t!("git.compare.saved", path = target.display()).into_owned(),
            Err(error) => t!("git.compare.save_failed", error = error).into_owned(),
        };
    }

    /// One side: a card with what it is, and the menu to choose another.
    fn rev_picker(&mut self, ui: &mut Ui, which: Which, rev: &Rev) -> Option<Rev> {
        let (title, subtitle) = self.rev_text(rev);
        let response = card(ui, which.id(), rev, &title, &subtitle);
        let popup = ui.make_persistent_id(("git-compare-menu", which.id()));
        if which == Which::To && std::mem::take(&mut self.git.compare_pick) {
            egui::Popup::open_id(ui.ctx(), popup);
        }
        let mut picked = None;
        egui::Popup::from_toggle_button_response(&response)
            .id(popup)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(response.rect.width())
            .show(|ui| {
                picked = rev_menu(
                    ui,
                    &mut self.git.compare_filter,
                    &self.git.bases,
                    &self.git.history,
                    rev,
                );
                if picked.is_some() {
                    self.git.compare_filter.clear();
                    ui.close();
                }
            });
        picked
    }

    /// The two lines of a card: what the revision is and, for a commit, what it did and when.
    fn rev_text(&self, rev: &Rev) -> (String, String) {
        match rev {
            Rev::Work => (
                t!("git.compare.working").into_owned(),
                t!("git.compare.working_hint").into_owned(),
            ),
            Rev::Ref(spec) => match self.git.compare_infos.get(spec) {
                Some(info) => (
                    rev_title(spec, &info.short),
                    format!("{} \u{b7} {}", info.subject, ago(info.time)),
                ),
                None => (spec.clone(), String::new()),
            },
        }
    }

    /// What the diff tab calls a side: the short hash of a commit, or the working directory.
    fn side_name(&self, rev: &Rev) -> String {
        match rev {
            Rev::Work => t!("git.compare.working").into_owned(),
            Rev::Ref(spec) => self
                .git
                .compare_infos
                .get(spec)
                .map_or_else(|| spec.clone(), |info| info.short.clone()),
        }
    }

    pub(super) fn request_compare(&mut self, ctx: &Context) {
        let (from, to) = self.compare_pair();
        let untracked = self.git.compare_untracked;
        self.spawn_side(ctx, move |root| {
            let infos = [&from, &to]
                .into_iter()
                .filter_map(|rev| match rev {
                    Rev::Ref(spec) => stash::rev_info(root, spec).map(|info| (spec.clone(), info)),
                    Rev::Work => None,
                })
                .collect();
            Side::Compare {
                files: stash::compare_listing(root, &from, &to, untracked),
                bases: stash::bases(root).unwrap_or_default(),
                infos,
                from,
                to,
            }
        });
    }

    /// Show one file's difference between the two sides in the diff tab.
    pub(in crate::git) fn open_compare_diff(&mut self, change: Change, ctx: &Context) {
        let (from, to) = self.compare_pair();
        let sides = (self.side_name(&from), self.side_name(&to));
        let title = t!("git.diff.compare", base = sides.0.as_str()).into_owned();
        self.open_rev_diff(from, to, (sides, title), change, ctx);
    }

    /// Show one file's difference between two sides in the diff tab: `names` are the two sides'
    /// names and the title of the diff.
    pub(crate) fn open_rev_diff(
        &mut self,
        from: Rev,
        to: Rev,
        names: ((String, String), String),
        change: Change,
        ctx: &Context,
    ) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let (sides, title) = names;
        let note = |rev: &Rev| {
            if *rev == Rev::Work {
                t!("git.compare.note.work").into_owned()
            } else {
                t!("git.compare.note.read_only").into_owned()
            }
        };
        let labels = ((sides.0.clone(), note(&from)), (sides.1.clone(), note(&to)));
        let unsaved = (to == Rev::Work && change.mark != 'D')
            .then(|| {
                self.tabs
                    .iter()
                    .find(|tab| tab.relative == change.path && tab.dirty())
                    .map(|tab| tab.text.clone())
            })
            .flatten();
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = compare_text(&root, &from, &to, &change, unsaved.as_deref()).map(|text| {
                let mut diff = Diff::new(change.path.clone(), &title, &text);
                diff.sides = Some(sides);
                diff.labels = Some(labels);
                diff.unsaved = unsaved.is_some();
                diff.texts = crate::git::diff::compared_texts(
                    &root,
                    (&from, &to),
                    &change,
                    unsaved.as_deref(),
                );
                diff.source = Some(Box::new(crate::git::Source::Compare {
                    from: from.clone(),
                    to: to.clone(),
                    change: change.clone(),
                }));
                diff
            });
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.git.diff_job = Some(receiver);
        self.git.diff_quiet = false;
    }
}

/// The patch of one file, from the text of an open tab when it has unsaved changes.
fn compare_text(
    root: &Path,
    from: &Rev,
    to: &Rev,
    change: &Change,
    unsaved: Option<&str>,
) -> Result<String, String> {
    if let (Some(text), Rev::Ref(spec), Rev::Work) = (unsaved, from, to) {
        let before = change.original.as_deref().unwrap_or(&change.path);
        let base = crate::git::version_text(root, before, spec)?;
        return Ok(crate::proposal::unified(&base, text).join("\n"));
    }
    stash::compare_diff(root, from, to, change)
}

/// The name of a side in a sentence.
fn rev_name(rev: &Rev) -> String {
    match rev {
        Rev::Work => t!("git.compare.working_lower").into_owned(),
        Rev::Ref(spec) => spec.clone(),
    }
}

/// `6716a23 · main` for a branch or tag, just the hash for a commit.
fn rev_title(spec: &str, short: &str) -> String {
    if spec.len() >= 4 && spec.chars().all(|c| c.is_ascii_hexdigit()) {
        short.to_owned()
    } else {
        format!("{short} \u{b7} {spec}")
    }
}

/// The card of one side. The popup that opens from it is the caller's.
fn card(ui: &mut Ui, id: &str, rev: &Rev, title: &str, subtitle: &str) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), CARD), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, title));
    let open = egui::Popup::is_id_open(ui.ctx(), ui.make_persistent_id(("git-compare-menu", id)));
    let border = if open || response.hovered() {
        pal().accent_line
    } else {
        pal().line
    };
    let fill = if open { pal().active } else { pal().side };
    ui.painter().rect(
        rect,
        9.0,
        fill,
        Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    let icon = egui::pos2(rect.left() + 20.0, rect.center().y);
    match rev {
        Rev::Work => paint_folder(ui, icon),
        Rev::Ref(_) => paint_commit(ui, icon),
    }
    let left = rect.left() + 38.0;
    let right = rect.right() - 26.0;
    let clip = ui.painter().with_clip_rect(egui::Rect::from_min_max(
        rect.min,
        egui::pos2(right, rect.max.y),
    ));
    let two_lines = !subtitle.is_empty();
    clip.text(
        egui::pos2(left, rect.center().y - if two_lines { 8.0 } else { 0.0 }),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(13.0),
        pal().ink,
    );
    if two_lines {
        clip.text(
            egui::pos2(left, rect.center().y + 9.0),
            egui::Align2::LEFT_CENTER,
            subtitle,
            FontId::proportional(11.5),
            pal().muted,
        );
    }
    let arrow = egui::pos2(rect.right() - 14.0, rect.center().y);
    ui.painter().add(egui::Shape::line(
        vec![
            arrow + egui::vec2(-3.5, -1.5),
            arrow + egui::vec2(0.0, 2.5),
            arrow + egui::vec2(3.5, -1.5),
        ],
        Stroke::new(1.0_f32, pal().muted),
    ));
    response
}

/// The square button that copies the patch.
fn copy_button(ui: &mut Ui) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(34.0, 30.0), egui::Sense::click());
    let label = t!("git.compare.copy_patch");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label.as_ref()));
    let line = if response.hovered() {
        pal().accent_line
    } else {
        pal().line
    };
    ui.painter().rect(
        rect,
        8.0,
        pal().side,
        Stroke::new(1.0_f32, line),
        egui::StrokeKind::Inside,
    );
    paint_glyph(ui, Glyph::Copy, rect.center(), pal().muted);
    response.on_hover_text(label)
}

/// A commit: a ring with a short line through it.
fn paint_commit(ui: &Ui, center: egui::Pos2) {
    let stroke = Stroke::new(1.3_f32, pal().accent);
    ui.painter().circle_stroke(center, 3.5, stroke);
    for side in [-1.0_f32, 1.0] {
        ui.painter().line_segment(
            [
                center + egui::vec2(side * 3.5, 0.0),
                center + egui::vec2(side * 7.0, 0.0),
            ],
            stroke,
        );
    }
}

/// The round button between the two cards, with a rule on each side.
fn swap_button(ui: &mut Ui) -> egui::Response {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::hover());
    let button = egui::Rect::from_center_size(rect.center(), egui::vec2(26.0, 26.0));
    let response = ui.interact(
        button,
        ui.scope_id().with("git-compare-swap"),
        egui::Sense::click(),
    );
    let label = t!("git.compare.swap");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label.as_ref()));
    let rule = Stroke::new(1.0_f32, pal().line);
    for (from, to) in [
        (rect.left() + 4.0, button.left() - 12.0),
        (button.right() + 12.0, rect.right() - 4.0),
    ] {
        ui.painter().line_segment(
            [
                egui::pos2(from, rect.center().y),
                egui::pos2(to, rect.center().y),
            ],
            rule,
        );
    }
    let hovered = response.hovered();
    ui.painter().circle(
        button.center(),
        13.0,
        if hovered { pal().hover } else { pal().side },
        Stroke::new(
            1.0_f32,
            if hovered {
                pal().accent_line
            } else {
                pal().line
            },
        ),
    );
    let ink = Stroke::new(1.3_f32, if hovered { pal().accent } else { pal().muted });
    for (x, up) in [(-3.0_f32, true), (3.0, false)] {
        let at = button.center() + egui::vec2(x, 0.0);
        let sign = if up { -1.0 } else { 1.0 };
        let tip = at + egui::vec2(0.0, sign * 5.0);
        let tail = at - egui::vec2(0.0, sign * 5.0);
        ui.painter().line_segment([tail, tip], ink);
        ui.painter()
            .line_segment([tip, tip + egui::vec2(-2.5, -sign * 2.5)], ink);
        ui.painter()
            .line_segment([tip, tip + egui::vec2(2.5, -sign * 2.5)], ink);
    }
    response.on_hover_text(label)
}

/// The menu of a picker: the working directory, HEAD, branches and tags, and recent commits,
/// narrowed by the filter. Gives the side that was chosen.
fn rev_menu(
    ui: &mut Ui,
    filter: &mut String,
    bases: &[String],
    history: &[history::Row],
    current: &Rev,
) -> Option<Rev> {
    ui.set_min_width(260.0);
    let field = ui.add(
        crate::theme::input(filter)
            .hint_text(t!("git.compare.filter"))
            .desired_width(f32::INFINITY),
    );
    if !field.has_focus() && filter.is_empty() {
        field.request_focus();
    }
    let needle = filter.trim().to_lowercase();
    let mut picked = None;
    egui::ScrollArea::vertical()
        .max_height(320.0)
        .show(ui, |ui| {
            let working = t!("git.compare.working");
            if working.to_lowercase().contains(&needle)
                && menu_row(
                    ui,
                    &working,
                    &t!("git.compare.working_hint"),
                    *current == Rev::Work,
                )
            {
                picked = Some(Rev::Work);
            }
            if "head".contains(&needle)
                && menu_row(
                    ui,
                    "HEAD",
                    &t!("git.compare.head_hint"),
                    *current == Rev::head(),
                )
            {
                picked = Some(Rev::head());
            }
            let refs: Vec<&String> = bases
                .iter()
                .filter(|name| name.to_lowercase().contains(&needle))
                .collect();
            if !refs.is_empty() {
                caption(ui, &t!("git.compare.refs").to_uppercase());
            }
            for name in refs {
                let here = *current == Rev::Ref(name.clone());
                if ui.selectable_label(here, name).clicked() {
                    picked = Some(Rev::Ref(name.clone()));
                }
            }
            let commits: Vec<&history::Commit> = history
                .iter()
                .map(|row| &row.commit)
                .filter(|commit| needle.is_empty() || history::matches(commit, &needle))
                .take(COMMITS)
                .collect();
            if !commits.is_empty() {
                caption(ui, &t!("git.compare.commits").to_uppercase());
            }
            for commit in &commits {
                let short = commit.hash.get(..7).unwrap_or(&commit.hash);
                let hint = format!("{short} \u{b7} {}", ago(commit.time));
                let subject: String = commit.subject.chars().take(48).collect();
                let here = *current == Rev::Ref(commit.hash.clone());
                if menu_row(ui, &subject, &hint, here) {
                    picked = Some(Rev::Ref(commit.hash.clone()));
                }
            }
            let typed = filter.trim();
            if commits.is_empty()
                && typed.len() >= 4
                && typed.chars().all(|c| c.is_ascii_hexdigit())
                && menu_row(ui, &t!("git.compare.use", rev = typed), "", false)
            {
                picked = Some(Rev::Ref(typed.to_owned()));
            }
        });
    picked
}
