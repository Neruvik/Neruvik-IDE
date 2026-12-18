use super::{App, Color32, Context, FontId, Path, RichText, Stroke, Ui, chrome, git, pal, tools};
use std::time::{SystemTime, UNIX_EPOCH};

pub const LIMIT: usize = 300;
const LANE: f32 = 14.0;
const ROW: f32 = 26.0;
const MAX_LANES: usize = 16;
const COLORS: [Color32; 6] = [
    Color32::from_rgb(130, 170, 255),
    Color32::from_rgb(195, 150, 235),
    Color32::from_rgb(125, 207, 190),
    Color32::from_rgb(240, 160, 110),
    Color32::from_rgb(236, 130, 170),
    Color32::from_rgb(170, 210, 120),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub refs: Vec<String>,
    pub author: String,
    pub time: i64,
    pub subject: String,
}

#[derive(Debug, PartialEq)]
pub struct Row {
    pub commit: Commit,
    pub column: usize,
    pub top: Vec<(usize, usize)>,
    pub bottom: Vec<(usize, usize)>,
    pub width: usize,
}

pub fn parse(output: &str) -> Vec<Commit> {
    output
        .split('\x1e')
        .filter_map(|record| {
            let mut fields = record.trim_start_matches('\n').split('\x1f');
            let hash = fields.next().filter(|hash| !hash.is_empty())?.to_owned();
            let parents = fields
                .next()?
                .split_whitespace()
                .map(str::to_owned)
                .collect();
            let refs = fields
                .next()?
                .split(", ")
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect();
            let author = fields.next()?.to_owned();
            let time = fields.next()?.parse().unwrap_or_default();
            let subject = fields.next().unwrap_or_default().trim_end().to_owned();
            Some(Commit {
                hash,
                parents,
                refs,
                author,
                time,
                subject,
            })
        })
        .collect()
}

pub fn layout(commits: Vec<Commit>) -> Vec<Row> {
    let mut lanes: Vec<Option<String>> = Vec::new();
    let mut rows = Vec::with_capacity(commits.len());
    for commit in commits {
        let hash = Some(commit.hash.as_str());
        let column = lanes
            .iter()
            .position(|lane| lane.as_deref() == hash)
            .or_else(|| lanes.iter().position(Option::is_none))
            .unwrap_or(lanes.len());
        if column == lanes.len() {
            lanes.push(None);
        }
        let mut top = Vec::new();
        for (index, lane) in lanes.iter().enumerate() {
            match lane.as_deref() {
                Some(expected) if Some(expected) == hash => top.push((index, column)),
                Some(_) => top.push((index, index)),
                None => {}
            }
        }
        let before = lanes.len();
        for lane in &mut lanes {
            if lane.as_deref() == hash {
                *lane = None;
            }
        }
        let mut bottom: Vec<_> = (0..lanes.len())
            .filter(|&index| lanes[index].is_some())
            .map(|index| (index, index))
            .collect();
        for (number, parent) in commit.parents.iter().enumerate() {
            let existing = lanes.iter().position(|lane| lane.as_ref() == Some(parent));
            let target = match existing {
                Some(existing) if number > 0 || lanes[column].is_some() => existing,
                _ => {
                    let free = if number == 0 && lanes[column].is_none() {
                        column
                    } else {
                        lanes
                            .iter()
                            .position(Option::is_none)
                            .unwrap_or(lanes.len())
                    };
                    if free == lanes.len() {
                        lanes.push(None);
                    }
                    lanes[free] = Some(parent.clone());
                    free
                }
            };
            bottom.push((column, target));
        }
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
        rows.push(Row {
            width: before.max(lanes.len()).max(column + 1),
            commit,
            column,
            top,
            bottom,
        });
    }
    rows
}

pub fn load(
    root: &Path,
    limit: usize,
    branch: Option<&str>,
) -> Result<(Vec<Row>, Vec<String>), String> {
    let branches = git::branches(root)?;
    let branch = branch.filter(|name| branches.iter().any(|known| known == name));
    let output = git::log(root, limit, branch)?;
    Ok((layout(parse(&output)), branches))
}

/// The checked-out branch and how many of the loaded commits it holds: with every
/// branch in the graph, the count a forge shows for that branch.
pub fn on_head(rows: &[Row]) -> Option<(String, usize)> {
    let head = rows.iter().find_map(|row| {
        row.commit.refs.iter().find_map(|name| {
            let name = name.trim();
            name.strip_prefix("HEAD -> ")
                .map(|branch| (branch.to_owned(), row.commit.hash.as_str()))
                .or_else(|| (name == "HEAD").then(|| ("HEAD".to_owned(), row.commit.hash.as_str())))
        })
    })?;
    let parents: std::collections::HashMap<&str, &[String]> = rows
        .iter()
        .map(|row| (row.commit.hash.as_str(), row.commit.parents.as_slice()))
        .collect();
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![head.1];
    while let Some(hash) = stack.pop() {
        if seen.insert(hash)
            && let Some(next) = parents.get(hash)
        {
            stack.extend(next.iter().map(String::as_str));
        }
    }
    Some((
        head.0,
        seen.iter()
            .filter(|hash| parents.contains_key(*hash))
            .count(),
    ))
}

/// Whether a commit matches the graph search: hash prefix, subject, author or reference.
pub fn matches(commit: &Commit, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || commit.hash.starts_with(&query)
        || commit.subject.to_lowercase().contains(&query)
        || commit.author.to_lowercase().contains(&query)
        || commit
            .refs
            .iter()
            .any(|name| name.to_lowercase().contains(&query))
}

pub fn ago(time: i64, now: i64) -> String {
    let seconds = (now - time).max(0);
    match seconds {
        0..60 => t!("history.ago.now").into_owned(),
        60..3600 => t!("history.ago.minutes", n = seconds / 60).into_owned(),
        3600..86_400 => t!("history.ago.hours", n = seconds / 3600).into_owned(),
        86_400..172_800 => t!("history.ago.yesterday").into_owned(),
        172_800..604_800 => t!("history.ago.days", n = seconds / 86_400).into_owned(),
        _ => date(time),
    }
}

fn date(time: i64) -> String {
    let days = time.div_euclid(86_400);
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Seconds since the Unix epoch, as git reports commit times.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}

fn lane_x(rect: egui::Rect, lane: usize) -> f32 {
    rect.left() + 12.0 + lane.min(MAX_LANES) as f32 * LANE
}

fn color(lane: usize) -> Color32 {
    COLORS[lane % COLORS.len()]
}

fn paint_graph(ui: &Ui, rect: egui::Rect, row: &Row, lines: bool) {
    let painter = ui.painter_at(rect.expand2(egui::vec2(0.0, 1.0)));
    let middle = rect.center().y;
    let (top, bottom): (&[_], &[_]) = if lines {
        (&row.top, &row.bottom)
    } else {
        (&[], &[])
    };
    let segment = |from: (f32, f32), to: (f32, f32), lane: usize| {
        painter.line_segment(
            [egui::pos2(from.0, from.1), egui::pos2(to.0, to.1)],
            Stroke::new(1.6_f32, color(lane)),
        );
    };
    for &(from, to) in top {
        segment(
            (lane_x(rect, from), rect.top()),
            (lane_x(rect, to), middle),
            from,
        );
    }
    for &(from, to) in bottom {
        segment(
            (lane_x(rect, from), middle),
            (lane_x(rect, to), rect.bottom()),
            to,
        );
    }
    let node = egui::pos2(lane_x(rect, row.column), middle);
    painter.circle(
        node,
        4.5,
        if row.commit.parents.len() > 1 {
            pal().terminal
        } else {
            color(row.column)
        },
        Stroke::new(1.6_f32, color(row.column)),
    );
}

fn reference_label(name: &str) -> (String, Color32) {
    if let Some(branch) = name.strip_prefix("HEAD -> ") {
        (branch.to_owned(), pal().green)
    } else if let Some(tag) = name.strip_prefix("tag: ") {
        (tag.to_owned(), pal().amber)
    } else if name == "HEAD" {
        ("HEAD".into(), pal().green)
    } else {
        (name.to_owned(), pal().accent)
    }
}

impl App {
    /// Branch, search, commit count and refresh; true when the history must reload.
    fn history_toolbar(&mut self, ui: &mut Ui) -> bool {
        let mut refresh = false;
        ui.horizontal(|ui| {
            let branch = self.git.history_branch.clone();
            let mut picked = None;
            chrome::picker(
                ui,
                "history-branch",
                190.0,
                branch
                    .as_deref()
                    .map_or_else(|| t!("history.all_branches").into_owned(), str::to_owned)
                    .as_str(),
                None,
                |ui| {
                    if ui
                        .selectable_label(branch.is_none(), t!("history.all_branches"))
                        .clicked()
                    {
                        picked = Some(None);
                    }
                    ui.separator();
                    for name in &self.git.branches {
                        if ui
                            .selectable_label(branch.as_ref() == Some(name), name)
                            .clicked()
                        {
                            picked = Some(Some(name.clone()));
                        }
                    }
                },
            )
            .on_hover_text(t!("history.branch.tooltip"));
            if let Some(choice) = picked.filter(|choice| *choice != branch) {
                self.git.history_branch = choice;
                self.git.history_limit = LIMIT;
                refresh = true;
            }
            ui.add_space(4.0);
            chrome::search_field(
                ui,
                self.icon_atlas.as_ref(),
                egui::TextEdit::singleline(&mut self.git.history_search)
                    .hint_text(t!("history.search.hint"))
                    .font(FontId::proportional(12.5)),
                egui::vec2(230.0, 30.0),
            );
            ui.add_space(4.0);
            let count = self.git.history.len();
            let limit = self.git.history_limit.max(LIMIT);
            let all = branch.is_none();
            let commits = crate::i18n::plural("history.commits", count);
            let summary = match (count >= limit, all) {
                (true, true) => t!("history.summary.recent_all", count = commits).into_owned(),
                (true, false) => t!("history.summary.recent", count = commits).into_owned(),
                (false, false) => t!("history.summary.count", n = count).into_owned(),
                (false, true) => match on_head(&self.git.history) {
                    Some((head, own)) if own < count => t!(
                        "history.summary.count_all",
                        n = count,
                        head = head,
                        own = own
                    )
                    .into_owned(),
                    _ => t!("history.summary.count", n = count).into_owned(),
                },
            };
            ui.label(RichText::new(summary).color(pal().muted).size(12.0))
                .on_hover_text(if all {
                    t!("history.summary.all_tooltip")
                } else {
                    t!("history.summary.branch_tooltip")
                });
            refresh |= ui
                .add_enabled(!self.git.busy(), egui::Button::new(t!("history.refresh")))
                .clicked();
            if self.git.busy() {
                ui.spinner();
            }
        });
        refresh
    }

    pub(super) fn history_view(&mut self, ui: &mut Ui, ctx: &Context) {
        let selected = self
            .commit_view
            .as_ref()
            .filter(|_| self.tools.contains(&tools::Tool::Commit))
            .map(|view| view.hash.clone());
        let refresh = self.history_toolbar(ui);
        let mut older = false;
        if refresh {
            self.git.wanted = true;
        }
        ui.add_space(4.0);
        if let Some(error) = &self.git.history_error {
            ui.add(
                egui::Label::new(RichText::new(error).color(pal().error).monospace())
                    .selectable(true)
                    .wrap(),
            );
            return;
        }
        let searching = !self.git.history_search.trim().is_empty();
        let rows: Vec<&Row> = self
            .git
            .history
            .iter()
            .filter(|row| matches(&row.commit, &self.git.history_search))
            .collect();
        let more = self.git.history.len() >= self.git.history_limit.max(LIMIT);
        if rows.is_empty() && searching && self.git.loaded {
            ui.label(RichText::new(t!("history.no_match")).color(pal().muted));
            if more && ui.button(t!("history.load_older")).clicked() {
                self.git.history_limit = self.git.history_limit.max(LIMIT) + LIMIT;
                self.git.wanted = true;
            }
            return;
        }
        if rows.is_empty() {
            let message = if self.git.loaded {
                t!("history.empty")
            } else {
                t!("history.loading")
            };
            ui.label(RichText::new(message).color(pal().muted));
            return;
        }
        let lanes = rows
            .iter()
            .map(|row| row.width)
            .max()
            .unwrap_or(1)
            .min(MAX_LANES + 1);
        let graph = 12.0 + lanes as f32 * LANE;
        let now = now();
        let mut open = None;
        let mut compare = None;
        egui::ScrollArea::vertical()
            .id_salt("git-history")
            .auto_shrink([false, false])
            .show_rows(ui, ROW, rows.len() + usize::from(more), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    let Some(row) = rows.get(index) else {
                        ui.allocate_ui(egui::vec2(ui.available_width(), ROW), |ui| {
                            ui.horizontal_centered(|ui| {
                                ui.add_space(graph + 6.0);
                                older = ui
                                    .add_enabled(
                                        !self.git.busy(),
                                        egui::Button::new(t!("history.load_older")),
                                    )
                                    .clicked();
                            });
                        });
                        continue;
                    };
                    let shown = selected.as_deref() == Some(row.commit.hash.as_str());
                    let response = commit_row(ui, row, graph, shown, !searching, now);
                    let response = response
                        .on_hover_text(format!("{}\n{}", row.commit.hash, row.commit.subject));
                    if response.clicked() {
                        open = Some(row.commit.hash.clone());
                    }
                    response.context_menu(|ui| {
                        if let Some(choice) = commit_menu(ui, &row.commit) {
                            compare = Some(choice);
                        }
                    });
                }
            });
        if let Some((hash, choice)) = compare {
            self.apply_commit_menu(&hash, choice, ctx);
        }
        if older {
            self.git.history_limit = self.git.history_limit.max(LIMIT) + LIMIT;
            self.git.wanted = true;
        }
        if let Some(hash) = open {
            self.show_commit(&hash, ctx);
        }
    }
}

/// What the context menu of a commit asks for.
#[derive(Clone, Copy)]
pub(crate) enum CommitChoice {
    Work,
    Head,
    Another,
    CopyHash,
    CopyPatch,
    SavePatch,
}

fn commit_menu(ui: &mut Ui, commit: &Commit) -> Option<(String, CommitChoice)> {
    let short = commit.hash.get(..7).unwrap_or(&commit.hash);
    ui.label(
        RichText::new(format!("{short}  {}", commit.subject))
            .monospace()
            .size(11.5)
            .color(pal().muted),
    );
    ui.separator();
    let mut choice = None;
    for (item, label) in [
        (CommitChoice::Work, t!("git.compare.menu.work")),
        (CommitChoice::Head, t!("git.compare.menu.head")),
        (CommitChoice::Another, t!("git.compare.menu.commit")),
        (CommitChoice::CopyHash, t!("git.compare.menu.copy_hash")),
        (CommitChoice::SavePatch, t!("git.export.commit_save")),
        (CommitChoice::CopyPatch, t!("git.export.commit_copy")),
    ] {
        if item_is_copy(item) {
            ui.separator();
        }
        if ui.button(label).clicked() {
            choice = Some((commit.hash.clone(), item));
            ui.close();
        }
    }
    choice
}

fn item_is_copy(item: CommitChoice) -> bool {
    matches!(item, CommitChoice::CopyHash)
}

impl App {
    pub(crate) fn apply_commit_menu(&mut self, hash: &str, choice: CommitChoice, ctx: &Context) {
        use crate::git::stash::Rev;
        let from = Rev::Ref(hash.to_owned());
        match choice {
            CommitChoice::Work => self.compare_sides(from, Rev::Work),
            CommitChoice::Head => self.compare_sides(from, Rev::head()),
            CommitChoice::Another => self.compare_with_another(from),
            CommitChoice::CopyPatch => {
                self.export_commit(hash, crate::git::export::Target::Clipboard, ctx);
            }
            CommitChoice::SavePatch => {
                self.export_commit(hash, crate::git::export::Target::Patch, ctx);
            }
            CommitChoice::CopyHash => {
                ctx.copy_text(hash.to_owned());
                self.status = t!("commit.hash_copied").into_owned();
            }
        }
    }
}

/// One commit: graph, short hash, branch and tag pills, subject, then author and age.
fn commit_row(
    ui: &mut Ui,
    row: &Row,
    graph: f32,
    shown: bool,
    connected: bool,
    now: i64,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::click());
    if shown {
        ui.painter().rect_filled(rect, 4.0, pal().active);
        ui.painter().rect_filled(
            egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())),
            1.5,
            pal().accent,
        );
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 4.0, pal().card);
    }
    paint_graph(ui, rect, row, connected);
    let painter = ui.painter_at(rect);
    let y = rect.center().y;
    let baseline = y + 4.5;
    let mut x = rect.left() + graph + 6.0;
    let short = &row.commit.hash[..row.commit.hash.len().min(7)];
    x += on_baseline(
        &painter,
        x,
        baseline,
        short,
        FontId::monospace(11.5),
        pal().muted,
    ) + 10.0;
    for name in &row.commit.refs {
        x = reference_pill(&painter, name, x, baseline) + 6.0;
    }
    let meta = format!("{}  ·  {}", row.commit.author, ago(row.commit.time, now));
    let meta = painter.layout_no_wrap(meta, FontId::proportional(12.0), pal().muted);
    let meta_width = meta.size().x;
    let top = baseline - ascent(&meta);
    painter.galley(
        egui::pos2(rect.right() - 10.0 - meta_width, top),
        meta,
        pal().muted,
    );
    let subject = ui.painter().with_clip_rect(egui::Rect::from_min_max(
        egui::pos2(x, rect.top()),
        egui::pos2(rect.right() - meta_width - 24.0, rect.bottom()),
    ));
    on_baseline(
        &subject,
        x + 4.0,
        baseline,
        &row.commit.subject,
        FontId::proportional(13.0),
        pal().ink,
    );
    response
}

/// A branch or tag name in an outlined pill starting at x; returns its right edge.
fn reference_pill(painter: &egui::Painter, name: &str, x: f32, baseline: f32) -> f32 {
    let (label, ink) = reference_label(name);
    let galley = painter.layout_no_wrap(label, FontId::proportional(11.0), ink);
    let pill = egui::Rect::from_min_size(
        egui::pos2(x, baseline - 4.5 - 9.0),
        egui::vec2(galley.size().x + 12.0, 18.0),
    );
    painter.rect_stroke(
        pill,
        9.0,
        Stroke::new(1.0_f32, ink.gamma_multiply(0.6)),
        egui::StrokeKind::Inside,
    );
    let top = baseline - ascent(&galley);
    painter.galley(egui::pos2(pill.left() + 6.0, top), galley, ink);
    pill.right()
}

fn ascent(galley: &egui::Galley) -> f32 {
    galley
        .rows
        .first()
        .and_then(|row| row.glyphs.first())
        .map_or(galley.size().y * 0.8, |glyph| glyph.pos.y)
}

fn on_baseline(
    painter: &egui::Painter,
    x: f32,
    baseline: f32,
    text: &str,
    font: FontId,
    color: Color32,
) -> f32 {
    let galley = painter.layout_no_wrap(text.to_owned(), font, color);
    let width = galley.size().x;
    let top = baseline - ascent(&galley);
    painter.galley(egui::pos2(x, top), galley, color);
    width
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(hash: &str, parents: &[&str]) -> Commit {
        Commit {
            hash: hash.into(),
            parents: parents.iter().map(|&parent| parent.into()).collect(),
            refs: Vec::new(),
            author: String::new(),
            time: 0,
            subject: String::new(),
        }
    }

    #[test]
    fn the_checked_out_branch_counts_only_its_own_commits() {
        // main: m2 -> m1; a feature branch f1 -> m1, not merged.
        let mut head = commit("m2", &["m1"]);
        head.refs = vec!["HEAD -> main".into(), "origin/main".into()];
        let rows = layout(vec![commit("f1", &["m1"]), head, commit("m1", &[])]);
        assert_eq!(on_head(&rows), Some(("main".into(), 2)));
        assert_eq!(on_head(&layout(vec![commit("x", &[])])), None);
    }

    #[test]
    fn log_records_are_parsed() {
        let output = "a1\x1fb2 c3\x1fHEAD -> main, origin/main, tag: v1\x1fAla\x1f1700000000\x1fMerge branch\n\x1e\nb2\x1f\x1f\x1fOla\x1f1600000000\x1fFirst\x1e\n";
        let commits = parse(output);
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].parents, ["b2", "c3"]);
        assert_eq!(commits[0].refs, ["HEAD -> main", "origin/main", "tag: v1"]);
        assert_eq!(commits[0].subject, "Merge branch");
        assert!(commits[1].parents.is_empty() && commits[1].refs.is_empty());
    }

    #[test]
    fn a_branch_and_its_merge_use_a_second_lane() {
        // m merges f into b; f branches from a, like `git log --topo-order`.
        let rows = layout(vec![
            commit("m", &["b", "f"]),
            commit("f", &["a"]),
            commit("b", &["a"]),
            commit("a", &[]),
        ]);
        let columns: Vec<_> = rows.iter().map(|row| row.column).collect();
        assert_eq!(columns, [0, 1, 0, 0]);
        assert_eq!(rows[0].bottom, [(0, 0), (0, 1)]);
        assert_eq!(rows[1].top, [(0, 0), (1, 1)]);
        assert_eq!(rows[1].bottom, [(0, 0), (1, 1)]);
        assert_eq!(rows[2].bottom, [(1, 1), (0, 0)]);
        assert_eq!(rows[3].top, [(0, 0), (1, 0)]);
        assert!(rows[3].bottom.is_empty(), "{:?}", rows[3].bottom);
        assert_eq!(rows.iter().map(|row| row.width).max(), Some(2));
    }

    #[test]
    fn search_matches_subject_author_hash_and_refs() {
        let mut found = commit("abc123", &[]);
        found.subject = "Fix search".into();
        found.author = "Ada".into();
        found.refs = vec!["tag: v1.0".into()];
        assert!(matches(&found, ""));
        assert!(matches(&found, "SEARCH"));
        assert!(matches(&found, "ada"));
        assert!(matches(&found, "abc1"));
        assert!(matches(&found, "v1.0"));
        assert!(!matches(&found, "bc1"));
    }

    #[test]
    fn relative_times_and_dates() {
        assert_eq!(ago(1000, 1030), "just now");
        assert_eq!(ago(0, 7200), "2 h ago");
        assert_eq!(ago(0, 90_000), "yesterday");
        assert_eq!(ago(1_700_000_000, 1_800_000_000), "2023-11-14");
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(951_782_400), "2000-02-29");
    }
}
