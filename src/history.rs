use super::{
    App, Color32, Context, Dock, FontId, Frame, Path, PathBuf, RichText, Stroke, Ui, chrome,
    commit, git, mpsc, pal,
};
use crate::button::{ActionButton, IconButton};
use crate::git::Change;
use crate::git::stash::{self, Listing, Rev};
use crate::ui::commit_menu::{Target, commit_menu};
use crate::ui::menu_icons::MenuIcon;
use std::time::{SystemTime, UNIX_EPOCH};

pub const LIMIT: usize = 300;
const LANE: f32 = 14.0;
const ROW: f32 = crate::theme::row::DENSE;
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

/// What a file's history shows of a commit: the lines it changed in that file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileStat {
    pub added: usize,
    pub removed: usize,
    /// The commit renamed the file: it is `before` there and `path` after.
    pub renamed: bool,
    /// The file's name in this commit.
    pub path: PathBuf,
    /// Its name before the commit, when the commit renamed it.
    pub before: Option<PathBuf>,
}

#[derive(Debug, PartialEq)]
pub struct Row {
    pub commit: Commit,
    /// Set in a file's history.
    pub stat: Option<FileStat>,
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
            stat: None,
            column,
            top,
            bottom,
        });
    }
    rows
}

/// A file whose commits are listed.
#[derive(Clone, Debug, PartialEq)]
pub struct FileFilter {
    pub path: PathBuf,
    /// Go on under the file's earlier names.
    pub follow: bool,
}

/// How far back the date filter reaches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Period {
    #[default]
    Any,
    Day,
    Week,
    Month,
    Year,
}

impl Period {
    pub const ALL: [Self; 5] = [Self::Any, Self::Day, Self::Week, Self::Month, Self::Year];

    /// Seconds back from now, none for any time.
    pub fn seconds(self) -> Option<i64> {
        match self {
            Self::Any => None,
            Self::Day => Some(86_400),
            Self::Week => Some(7 * 86_400),
            Self::Month => Some(30 * 86_400),
            Self::Year => Some(365 * 86_400),
        }
    }

    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Any => t!("history.period.any"),
            Self::Day => t!("history.period.day"),
            Self::Week => t!("history.period.week"),
            Self::Month => t!("history.period.month"),
            Self::Year => t!("history.period.year"),
        }
    }
}

/// What the person chose to list in the history. Answers read for another choice are outdated.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub branch: Option<String>,
    pub author: Option<String>,
    pub period: Period,
    pub file: Option<FileFilter>,
}

impl Query {
    /// The filter for git, with the period counted back from now.
    pub fn filter(&self) -> Filter {
        Filter {
            branch: self.branch.clone(),
            author: self.author.clone(),
            since: self.period.seconds().map(|seconds| now() - seconds),
            file: self.file.clone(),
        }
    }
}

/// Which commits the history lists.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    /// One branch, all branches when `None`.
    pub branch: Option<String>,
    pub author: Option<String>,
    /// Commits at or after this time, in seconds since the epoch.
    pub since: Option<i64>,
    pub file: Option<FileFilter>,
}

pub fn load(root: &Path, limit: usize, filter: &Filter) -> Result<(Vec<Row>, Vec<String>), String> {
    let branches = git::branches(root)?;
    let mut filter = filter.clone();
    filter.branch = filter
        .branch
        .filter(|name| branches.iter().any(|known| known == name));
    let output = git::log(root, limit, &filter)?;
    let rows = match &filter.file {
        Some(file) => parse_file_log(&output, &file.path),
        None => layout(parse(&output)),
    };
    Ok((rows, branches))
}

/// The old and the new name in a `--numstat` path: `dir/{old => new}/file` or `old => new`.
fn rename_paths(field: &str) -> Option<(String, String)> {
    let tidy = |path: String| path.replace("//", "/");
    if let (Some(open), Some(close)) = (field.find('{'), field.rfind('}'))
        && open < close
    {
        let (before, rest) = (&field[..open], &field[open + 1..close]);
        let (old, new) = rest.split_once(" => ")?;
        let after = &field[close + 1..];
        return Some((
            tidy(format!("{before}{old}{after}")),
            tidy(format!("{before}{new}{after}")),
        ));
    }
    let (old, new) = field.split_once(" => ")?;
    Some((old.to_owned(), new.to_owned()))
}

/// The commits of `git log --numstat -- <path>`, newest first. Each record starts with a
/// record separator and holds the commit line, then the counts of the file.
pub fn parse_file_log(output: &str, path: &Path) -> Vec<Row> {
    let mut current = path.to_path_buf();
    output
        .split('\x1e')
        .filter(|record| !record.trim().is_empty())
        .filter_map(|record| {
            let (head, stats) = record.split_once('\n').unwrap_or((record, ""));
            let commit = parse(&format!("{head}\x1e")).pop()?;
            let mut stat = FileStat {
                path: current.clone(),
                ..FileStat::default()
            };
            if let Some(line) = stats.lines().find(|line| line.matches('\t').count() == 2) {
                let mut fields = line.splitn(3, '\t');
                stat.added = fields.next()?.parse().unwrap_or_default();
                stat.removed = fields.next()?.parse().unwrap_or_default();
                if let Some((old, new)) = rename_paths(fields.next()?) {
                    stat.renamed = true;
                    stat.path = PathBuf::from(new);
                    stat.before = Some(PathBuf::from(&old));
                    current = PathBuf::from(old);
                }
            }
            Some(Row {
                commit,
                stat: Some(stat),
                column: 0,
                top: Vec::new(),
                bottom: Vec::new(),
                width: 0,
            })
        })
        .collect()
}

/// The checked-out branch and how many of the loaded commits it holds: with every
/// branch in the graph, the count a forge shows for that branch.
pub fn on_head(rows: &[Row]) -> Option<(String, usize)> {
    let (head, seen) = head_ancestry(rows)?;
    Some((head, seen.len()))
}

/// The loaded commits that HEAD contains, itself included.
pub fn head_line(rows: &[Row]) -> std::collections::HashSet<String> {
    head_ancestry(rows).map_or_default(|(_, seen)| seen)
}

fn head_ancestry(rows: &[Row]) -> Option<(String, std::collections::HashSet<String>)> {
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
    let seen = seen
        .into_iter()
        .filter(|hash| parents.contains_key(hash))
        .map(str::to_owned)
        .collect();
    Some((head.0, seen))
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

/// The empty tree, what a root commit is compared with.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// A commit as the History tab's right side shows it.
#[derive(Debug, PartialEq)]
pub struct Detail {
    pub commit: commit::Commit,
    /// The files the commit changed, with line counts.
    pub files: Listing,
    /// In a file's history: the commit's change to that file.
    pub file: Option<commit::FileDiff>,
}

/// Read a commit's message and what it changed; in a file's history only that file.
pub fn load_detail(root: &Path, hash: &str, stat: Option<&FileStat>) -> Result<Detail, String> {
    let commit = commit::Commit::parse(&git::commit_meta(root, hash)?, "")?;
    if let Some(stat) = stat {
        let paths: Vec<&Path> = std::iter::once(stat.path.as_path())
            .chain(stat.before.as_deref())
            .collect();
        let file = commit::parse_patch(&git::file_patch(root, hash, &paths)?)
            .into_iter()
            .next();
        return Ok(Detail {
            commit,
            files: Listing::default(),
            file,
        });
    }
    let from = if commit.parents.is_empty() {
        EMPTY_TREE.to_owned()
    } else {
        format!("{hash}^")
    };
    let files = stash::compare_listing(root, &Rev::Ref(from), &Rev::Ref(hash.to_owned()), false)?;
    Ok(Detail {
        commit,
        files,
        file: None,
    })
}

/// What a click in the right side asks for.
enum DetailClick {
    CopyHash,
    Tree(bool),
    File(Change),
    Work,
    FileWork,
    FileRevision,
    Menu(CommitChoice),
}

impl App {
    /// The filters, then the commits on the left and the selected commit on the right.
    pub(super) fn history_view(&mut self, ui: &mut Ui, ctx: &Context) {
        // The toolbar can be wider than the panel; the two halves go by the panel's own size.
        let width = ui.max_rect().width();
        let left = ui.max_rect().left();
        let refresh = Frame::new()
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| self.history_toolbar(ui))
            .inner;
        if refresh {
            self.git.wanted = true;
        }
        let height = ui.available_height();
        let id = egui::Id::unique("history-side");
        let stored: Option<f32> = ui.data(|data| data.get_temp(id));
        let side = stored
            .unwrap_or_else(|| (width * 0.38).clamp(280.0, 460.0))
            .clamp(280.0_f32.min(width * 0.5), width * 0.8);
        let spacing = ui.spacing().item_spacing;
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(width - side, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(egui::vec2(width - side, height));
                    ui.set_max_width(width - side);
                    self.history_list(ui, ctx);
                },
            );
            let top = ui.max_rect().top();
            let divider = egui::Rect::from_min_size(
                egui::pos2(left + width - side - 3.0, top),
                egui::vec2(6.0, height),
            );
            let grip = ui.interact(divider, id.with("grip"), egui::Sense::drag());
            if grip.hovered() || grip.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if grip.dragged() {
                let wider = side - grip.drag_delta().x;
                ui.data_mut(|data| {
                    data.insert_temp(id, wider.clamp(280.0_f32.min(width * 0.5), width * 0.8))
                });
            }
            let color = if grip.hovered() || grip.dragged() {
                pal().accent
            } else {
                pal().line
            };
            ui.painter().vline(
                left + width - side,
                top..=top + height,
                Stroke::new(1.0_f32, color),
            );
            ui.allocate_ui_with_layout(
                egui::vec2(side, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(egui::vec2(side, height));
                    ui.set_max_width(side);
                    ui.spacing_mut().item_spacing = spacing;
                    Frame::new()
                        .inner_margin(egui::Margin::symmetric(14, 8))
                        .show(ui, |ui| self.history_details(ui, ctx));
                },
            );
        });
    }

    /// Filters and search; true when the history must reload.
    fn history_toolbar(&mut self, ui: &mut Ui) -> bool {
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            if self.git.history_file.is_some() {
                refresh |= self.file_filters(ui);
            } else {
                refresh |= self.branch_picker(ui);
            }
            refresh |= self.author_picker(ui);
            if self.git.history_file.is_none() {
                refresh |= self.period_picker(ui);
            }
            ui.add_space(4.0);
            chrome::search_field(
                ui,
                self.icon_atlas.as_ref(),
                egui::TextEdit::singleline(&mut self.git.history_search)
                    .hint_text(if self.git.history_file.is_some() {
                        t!("history.file.search_hint")
                    } else {
                        t!("history.search.hint")
                    })
                    .font(FontId::proportional(12.5)),
                egui::vec2(170.0, 30.0),
            );
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new(self.history_summary())
                        .color(pal().muted)
                        .size(12.0),
                )
                .extend(),
            )
            .on_hover_text(if self.git.history_branch.is_none() {
                t!("history.summary.all_tooltip")
            } else {
                t!("history.summary.branch_tooltip")
            });
            let button = ActionButton::secondary(t!("history.refresh")).toolbar();
            refresh |= ui.add(button.enabled(!self.git.busy())).clicked();
            if self.git.busy() {
                ui.spinner();
            }
        });
        refresh
    }

    /// The count of commits in the toolbar.
    fn history_summary(&self) -> String {
        let count = self.git.history.len();
        let limit = self.git.history_limit.max(LIMIT);
        let commits = crate::i18n::plural("history.commits", count);
        if self.git.history_file.is_some() {
            return t!("history.file.count", count = commits).into_owned();
        }
        let all = self.git.history_branch.is_none();
        match (count >= limit, all) {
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
        }
    }

    /// The chip of the file whose history this is and "Follow renames".
    fn file_filters(&mut self, ui: &mut Ui) -> bool {
        let Some(file) = self.git.history_file.clone() else {
            return false;
        };
        let mut refresh = false;
        let chip = Frame::new()
            .fill(pal().active)
            .stroke(Stroke::new(1.0_f32, pal().accent))
            .corner_radius(15)
            .inner_margin(egui::Margin::symmetric(10, 4))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(t!("history.file.chip", path = file.path.display()))
                        .size(12.5)
                        .strong()
                        .color(pal().ink),
                );
                ui.add(IconButton::close(t!("history.file.remove")).row())
                    .clicked()
            });
        if chip.inner {
            self.git.history_file = None;
            self.reset_history();
            return true;
        }
        let mut follow = file.follow;
        if ui
            .checkbox(&mut follow, t!("history.file.follow"))
            .on_hover_text(t!("history.file.follow_tooltip"))
            .changed()
        {
            self.git.history_file = Some(FileFilter { follow, ..file });
            self.reset_history();
            refresh = true;
        }
        refresh
    }

    fn branch_picker(&mut self, ui: &mut Ui) -> bool {
        let branch = self.git.history_branch.clone();
        let mut picked = None;
        chrome::picker(
            ui,
            "history-branch",
            150.0,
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
        let Some(choice) = picked.filter(|choice| *choice != branch) else {
            return false;
        };
        self.git.history_branch = choice;
        self.git.history_limit = LIMIT;
        true
    }

    fn author_picker(&mut self, ui: &mut Ui) -> bool {
        let author = self.git.history_author.clone();
        let mut picked = None;
        chrome::picker(
            ui,
            "history-author",
            120.0,
            author
                .as_deref()
                .map_or_else(|| t!("history.author").into_owned(), str::to_owned)
                .as_str(),
            None,
            |ui| {
                if ui
                    .selectable_label(author.is_none(), t!("history.all_authors"))
                    .clicked()
                {
                    picked = Some(None);
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(260.0)
                    .show(ui, |ui| {
                        for name in &self.git.history_authors {
                            if ui
                                .selectable_label(author.as_ref() == Some(name), name)
                                .clicked()
                            {
                                picked = Some(Some(name.clone()));
                            }
                        }
                    });
            },
        )
        .on_hover_text(t!("history.author.tooltip"));
        let Some(choice) = picked.filter(|choice| *choice != author) else {
            return false;
        };
        self.git.history_author = choice;
        self.git.history_limit = LIMIT;
        true
    }

    fn period_picker(&mut self, ui: &mut Ui) -> bool {
        let period = self.git.history_period;
        let mut picked = None;
        chrome::picker(
            ui,
            "history-date",
            120.0,
            &if period == Period::Any {
                t!("history.date").into_owned()
            } else {
                period.label().into_owned()
            },
            None,
            |ui| {
                for choice in Period::ALL {
                    if ui
                        .selectable_label(period == choice, choice.label())
                        .clicked()
                    {
                        picked = Some(choice);
                    }
                }
            },
        )
        .on_hover_text(t!("history.date.tooltip"));
        let Some(choice) = picked.filter(|choice| *choice != period) else {
            return false;
        };
        self.git.history_period = choice;
        self.git.history_limit = LIMIT;
        true
    }

    /// The commits: the graph, or a file's history with its line counts.
    fn history_list(&mut self, ui: &mut Ui, ctx: &Context) {
        let selected = self.git.history_selected.clone();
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
        let file_mode = self.git.history_file.is_some();
        let rows: Vec<&Row> = self
            .git
            .history
            .iter()
            .filter(|row| matches(&row.commit, &self.git.history_search))
            .collect();
        let more = self.git.history.len() >= self.git.history_limit.max(LIMIT);
        if rows.is_empty() {
            let loaded = self.git.loaded && !self.git.history_loading;
            let message = if searching && loaded {
                t!("history.no_match")
            } else if loaded {
                t!("history.empty")
            } else {
                t!("history.loading")
            };
            ui.label(RichText::new(message).color(pal().muted));
            let older = ActionButton::secondary(t!("history.load_older")).toolbar();
            if more && loaded && ui.add(older).clicked() {
                self.git.history_limit = self.git.history_limit.max(LIMIT) + LIMIT;
                self.git.wanted = true;
            }
            return;
        }
        let lanes = rows
            .iter()
            .map(|row| row.width)
            .max()
            .unwrap_or(1)
            .min(MAX_LANES + 1);
        let graph = if file_mode {
            0.0
        } else {
            12.0 + lanes as f32 * LANE
        };
        let now = now();
        let (mut open, mut older) = (None, false);
        let mut menu = None;
        let busy = self.git_blocked();
        let head_line = &self.git.history_head_line;
        let area = egui::ScrollArea::vertical()
            .id_salt("git-history")
            .auto_shrink([false, false]);
        crate::chrome::show_rows(
            ui,
            area,
            ROW,
            rows.len() + usize::from(more),
            |ui, range| {
                for index in range {
                    let Some(row) = rows.get(index) else {
                        ui.allocate_ui(egui::vec2(ui.available_width(), ROW), |ui| {
                            ui.horizontal_centered(|ui| {
                                ui.add_space(graph + 12.0);
                                let button =
                                    ActionButton::secondary(t!("history.load_older")).row();
                                older = ui.add(button.enabled(!self.git.busy())).clicked();
                            });
                        });
                        continue;
                    };
                    let shown = selected.as_deref() == Some(row.commit.hash.as_str());
                    let response = if file_mode {
                        file_row(ui, row, shown, now)
                    } else {
                        commit_row(ui, row, graph, shown, !searching, now)
                    };
                    let response = response
                        .on_hover_text(format!("{}\n{}", row.commit.hash, row.commit.subject));
                    if response.clicked() {
                        open = Some(row.commit.hash.clone());
                    }
                    response.context_menu(|ui| {
                        let target = Target {
                            commit: &row.commit,
                            on_branch: !file_mode && head_line.contains(&row.commit.hash),
                            busy,
                        };
                        if let Some(choice) = commit_menu(ui, &target) {
                            menu = Some(choice);
                        }
                    });
                }
            },
        );
        if let Some((hash, choice)) = menu {
            self.apply_commit_menu(&hash, choice, ctx);
        }
        if older {
            self.git.history_limit = self.git.history_limit.max(LIMIT) + LIMIT;
            self.git.wanted = true;
        }
        if let Some(hash) = open {
            self.select_history_commit(&hash, ctx);
        }
    }

    /// Show the selected commit's message and files, or its change to the file.
    fn history_details(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(hash) = self.git.history_selected.clone() else {
            ui.label(RichText::new(t!("history.select")).color(pal().muted));
            return;
        };
        let split = self.preferences.diff.layout == crate::diff_view::Layout::Split;
        let mut clicks = Vec::new();
        let busy = self.git_blocked();
        match &self.git.history_detail {
            None => {
                ui.spinner();
            }
            Some(Err(error)) => {
                ui.label(RichText::new(error).color(pal().error));
            }
            Some(Ok(detail)) if self.git.history_file.is_some() => {
                file_detail(ui, detail, split, &mut clicks);
            }
            Some(Ok(detail)) => {
                let on_branch = self.git.history_file.is_none()
                    && self.git.history_head_line.contains(&detail.commit.hash);
                detail_pane(
                    ui,
                    detail,
                    self.git.history_tree,
                    (on_branch, busy),
                    &mut clicks,
                );
            }
        }
        for click in clicks {
            self.apply_detail_click(&hash, click, ctx);
        }
    }

    fn apply_detail_click(&mut self, hash: &str, click: DetailClick, ctx: &Context) {
        match click {
            DetailClick::CopyHash => {
                ctx.copy_text(hash.to_owned());
                self.status = t!("commit.hash_copied").into_owned();
            }
            DetailClick::Tree(tree) => self.git.history_tree = tree,
            DetailClick::Menu(choice) => self.apply_commit_menu(hash, choice, ctx),
            DetailClick::Work => self.apply_commit_menu(hash, CommitChoice::Work, ctx),
            DetailClick::File(change) => self.open_commit_file_diff(hash, change, ctx),
            DetailClick::FileWork | DetailClick::FileRevision => {
                let Some(file) = self.git.history_file.as_ref().map(|file| file.path.clone())
                else {
                    return;
                };
                let at = self
                    .git
                    .history
                    .iter()
                    .find(|row| row.commit.hash == hash)
                    .and_then(|row| row.stat.as_ref())
                    .map_or_else(|| file.clone(), |stat| stat.path.clone());
                if matches!(click, DetailClick::FileRevision) {
                    self.open_compare(&at, crate::compare::Version::Commit(hash.to_owned()));
                    return;
                }
                let change = Change {
                    original: (at != file).then_some(at),
                    path: file,
                    mark: 'M',
                };
                let short = hash.get(..7).unwrap_or(hash).to_owned();
                let work = t!("git.compare.working").into_owned();
                let title = t!("git.diff.compare", base = short.as_str()).into_owned();
                self.open_rev_diff(
                    Rev::Ref(hash.to_owned()),
                    Rev::Work,
                    ((short, work), title),
                    change,
                    ctx,
                );
            }
        }
    }

    /// One file of a commit, against the commit's first parent, in the diff tab.
    fn open_commit_file_diff(&mut self, hash: &str, change: Change, ctx: &Context) {
        let root_commit = matches!(&self.git.history_detail,
            Some(Ok(detail)) if detail.commit.parents.is_empty());
        let short = hash.get(..7).unwrap_or(hash).to_owned();
        let (from, before) = if root_commit {
            (
                Rev::Ref(EMPTY_TREE.to_owned()),
                t!("history.root").into_owned(),
            )
        } else {
            (Rev::Ref(format!("{hash}^")), format!("{short}^"))
        };
        let subject = self
            .git
            .history
            .iter()
            .find(|row| row.commit.hash == hash)
            .map_or_default(|row| row.commit.subject.clone());
        let title = t!(
            "history.diff.title",
            hash = short.as_str(),
            subject = subject
        )
        .into_owned();
        self.open_rev_diff(
            from,
            Rev::Ref(hash.to_owned()),
            ((before, short), title),
            change,
            ctx,
        );
    }

    /// Select a commit and read what it changed.
    pub(crate) fn select_history_commit(&mut self, hash: &str, ctx: &Context) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let stat = self
            .git
            .history
            .iter()
            .find(|row| row.commit.hash == hash)
            .and_then(|row| row.stat.clone());
        self.git.history_selected = Some(hash.to_owned());
        self.git.history_detail = None;
        let (sender, receiver) = mpsc::channel();
        let (ctx, owned) = (ctx.clone(), hash.to_owned());
        std::thread::spawn(move || {
            let result = load_detail(&root, &owned, stat.as_ref());
            let _ = sender.send((owned, result));
            ctx.request_repaint();
        });
        self.git.history_detail_job = Some(receiver);
    }

    /// Forget the listed commits and the selected one, so the first one of the new list is
    /// shown. The commits of a file and those of the project are different rows: none of the
    /// old ones may be clicked or selected while the new ones are read.
    fn reset_history(&mut self) {
        self.git.history.clear();
        self.git.history_head_line.clear();
        self.git.history_loading = true;
        self.git.history_selected = None;
        self.git.history_detail = None;
        self.git.history_detail_job = None;
        self.git.history_limit = LIMIT;
        self.git.wanted = true;
    }

    /// Open the History tab with the commits that touched `path`.
    pub(crate) fn open_file_history(&mut self, path: &Path) {
        self.git.history_file = Some(FileFilter {
            path: path.to_path_buf(),
            follow: true,
        });
        self.git.history_author = None;
        self.git.history_search.clear();
        self.reset_history();
        self.panels.show(Dock::History);
    }

    /// Take what a finished detail job read, and select the first commit when none is selected.
    pub(super) fn poll_history_detail(&mut self, ctx: &Context) {
        let reply = self
            .git
            .history_detail_job
            .as_ref()
            .and_then(|job| job.try_recv().ok());
        if let Some((hash, result)) = reply {
            self.git.history_detail_job = None;
            if self.git.history_selected.as_deref() == Some(hash.as_str()) {
                self.git.history_detail = Some(result);
            }
        }
        let known = |hash: &str| self.git.history.iter().any(|row| row.commit.hash == hash);
        let keep = self.git.history_selected.as_deref().is_some_and(known);
        if !keep
            && self.git.loaded
            && self.git.history_detail_job.is_none()
            && let Some(first) = self.git.history.first().map(|row| row.commit.hash.clone())
        {
            self.select_history_commit(&first, ctx);
        }
    }
}

/// A commit's message, author and files, as a list or a tree of folders.
fn detail_pane(
    ui: &mut Ui,
    detail: &Detail,
    tree: bool,
    (on_branch, busy): (bool, bool),
    clicks: &mut Vec<DetailClick>,
) {
    let commit = &detail.commit;
    ui.add(
        egui::Label::new(
            RichText::new(&commit.subject)
                .size(14.0)
                .strong()
                .color(pal().ink),
        )
        .wrap(),
    );
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!(
                "{} \u{b7} {}",
                commit.author,
                commit::date(commit.time)
            ))
            .size(11.5)
            .color(pal().muted),
        )
        .on_hover_text(&commit.email);
        if ui
            .add(
                egui::Button::new(
                    RichText::new(commit.short())
                        .monospace()
                        .size(11.5)
                        .color(pal().accent),
                )
                .frame(false),
            )
            .on_hover_text(t!("commit.copy_hash.tooltip"))
            .clicked()
        {
            clicks.push(DetailClick::CopyHash);
        }
    });
    if !commit.body.is_empty() {
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("history-body")
            .max_height(76.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(&commit.body).color(pal().muted)).wrap());
            });
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let compare = ActionButton::secondary(t!("history.compare_work")).toolbar();
        if ui.add(compare).clicked() {
            clicks.push(DetailClick::Work);
        }
        let more = ui.add(IconButton::new(MenuIcon::Dots, t!("git.branches.more")));
        egui::Popup::menu(&more).show(|ui| {
            let stub = commit_stub(commit);
            let target = Target {
                commit: &stub,
                on_branch,
                busy,
            };
            if let Some((_, choice)) = commit_menu(ui, &target) {
                clicks.push(DetailClick::Menu(choice));
            }
        });
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(
                crate::i18n::plural("common.files", detail.files.files.len()).to_uppercase(),
            )
            .size(11.0)
            .strong()
            .color(pal().muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.selectable_label(tree, t!("history.view.tree")).clicked() {
                clicks.push(DetailClick::Tree(true));
            }
            if ui
                .selectable_label(!tree, t!("history.view.list"))
                .clicked()
            {
                clicks.push(DetailClick::Tree(false));
            }
        });
    });
    if detail.files.files.is_empty() {
        ui.label(RichText::new(t!("commit.no_files")).color(pal().muted));
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("history-files")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if tree {
                tree_rows(ui, &detail.files, clicks);
            } else {
                for change in &detail.files.files {
                    if let Some(click) = change_row(ui, change, &detail.files, false) {
                        clicks.push(click);
                    }
                }
            }
        });
}

/// A commit with only what the context menu shows.
fn commit_stub(commit: &commit::Commit) -> Commit {
    Commit {
        hash: commit.hash.clone(),
        parents: commit.parents.clone(),
        refs: Vec::new(),
        author: commit.author.clone(),
        time: commit.time,
        subject: commit.subject.clone(),
    }
}

/// The files grouped under their folders, each folder shown once as a heading.
fn tree_rows(ui: &mut Ui, listing: &Listing, clicks: &mut Vec<DetailClick>) {
    let mut folders: std::collections::BTreeMap<String, Vec<&Change>> =
        std::collections::BTreeMap::new();
    for change in &listing.files {
        let folder = change
            .path
            .parent()
            .map_or_default(|dir| dir.to_string_lossy().replace('\\', "/"));
        folders.entry(folder).or_default().push(change);
    }
    for (folder, changes) in folders {
        if !folder.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.label(RichText::new(format!("\u{25be} {folder}")).color(pal().muted));
                ui.label(
                    RichText::new(changes.len().to_string())
                        .size(11.0)
                        .color(pal().muted),
                );
            });
        }
        for change in changes {
            if let Some(click) = change_row(ui, change, listing, !folder.is_empty()) {
                clicks.push(click);
            }
        }
    }
}

/// One changed file: its mark, name, folder (in the list) and line counts.
fn change_row(
    ui: &mut Ui,
    change: &Change,
    listing: &Listing,
    nested: bool,
) -> Option<DetailClick> {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, change.path.to_string_lossy())
    });
    if response.hovered() {
        ui.painter().rect_filled(rect, 4.0, pal().card);
    }
    let painter = ui.painter_at(rect);
    let baseline = rect.center().y + 4.5;
    let mut x = rect.left() + if nested { 22.0 } else { 6.0 };
    x += on_baseline(
        &painter,
        x,
        baseline,
        &change.mark.to_string(),
        FontId::monospace(12.5),
        git::mark_color(change.mark),
    ) + 8.0;
    let name = change
        .path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let (added, removed) = listing.stats.get(&change.path).copied().unwrap_or_default();
    let counts = format!("+{added}  \u{2212}{removed}");
    let counts = painter.layout_no_wrap(counts, FontId::proportional(11.5), pal().muted);
    let counts_width = counts.size().x;
    painter.galley(
        egui::pos2(
            rect.right() - 8.0 - counts_width,
            rect.center().y - counts.size().y / 2.0,
        ),
        counts,
        pal().muted,
    );
    let clipped = painter.with_clip_rect(egui::Rect::from_min_max(
        rect.min,
        egui::pos2(rect.right() - counts_width - 16.0, rect.bottom()),
    ));
    let width = on_baseline(
        &clipped,
        x,
        baseline,
        &name,
        FontId::proportional(13.0),
        pal().ink,
    );
    if !nested
        && let Some(dir) = change
            .path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
    {
        on_baseline(
            &clipped,
            x + width + 8.0,
            baseline,
            &dir.to_string_lossy(),
            FontId::proportional(11.5),
            pal().muted,
        );
    }
    let response = response.on_hover_text(change.path.to_string_lossy());
    response
        .clicked()
        .then(|| DetailClick::File(change.clone()))
}

/// The right side of a file's history: the commit, two actions and its change to the file.
fn file_detail(ui: &mut Ui, detail: &Detail, split: bool, clicks: &mut Vec<DetailClick>) {
    let commit = &detail.commit;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(commit.short())
                .monospace()
                .size(11.5)
                .color(pal().accent),
        );
        ui.add(
            egui::Label::new(
                RichText::new(&commit.subject)
                    .size(13.0)
                    .strong()
                    .color(pal().ink),
            )
            .truncate(),
        );
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let compare = ActionButton::secondary(t!("history.file.compare_work")).toolbar();
        if ui.add(compare).clicked() {
            clicks.push(DetailClick::FileWork);
        }
        let open = ActionButton::secondary(t!("history.file.open_revision")).toolbar();
        if ui.add(open).clicked() {
            clicks.push(DetailClick::FileRevision);
        }
    });
    ui.add_space(6.0);
    match &detail.file {
        Some(file) => commit::diff_body(ui, file, split),
        None => {
            ui.label(RichText::new(t!("commit.no_content_changes")).color(pal().muted));
        }
    }
}

/// One commit of a file's history: hash, subject, author, age and the lines it changed.
fn file_row(ui: &mut Ui, row: &Row, shown: bool, now: i64) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &row.commit.subject));
    if shown {
        ui.painter().rect_filled(rect, 0.0, pal().active);
        ui.painter().rect_filled(
            egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())),
            0.0,
            pal().accent,
        );
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, pal().card);
    }
    let painter = ui.painter_at(rect);
    let baseline = rect.center().y + 4.5;
    let stat = row.stat.clone().unwrap_or_default();
    let mut right = rect.right() - 12.0;
    let columns = [
        (format!("\u{2212}{}", stat.removed), 36.0, pal().error),
        (format!("+{}", stat.added), 36.0, pal().green),
        (ago(row.commit.time, now), 84.0, pal().muted),
        (row.commit.author.clone(), 110.0, pal().muted),
    ];
    for (text, width, ink) in columns {
        let galley = painter.layout_no_wrap(text, FontId::proportional(12.0), ink);
        let clip = egui::Rect::from_min_max(
            egui::pos2(right - width, rect.top()),
            egui::pos2(right, rect.bottom()),
        );
        painter.with_clip_rect(clip).galley(
            egui::pos2(
                right - galley.size().x.min(width),
                baseline - ascent(&galley),
            ),
            galley,
            ink,
        );
        right -= width;
    }
    let short = &row.commit.hash[..row.commit.hash.len().min(7)];
    let mut x = rect.left() + 12.0;
    x += on_baseline(
        &painter,
        x,
        baseline,
        short,
        FontId::monospace(11.5),
        pal().muted,
    ) + 14.0;
    if stat.renamed {
        x = pill(&painter, &t!("history.renamed"), pal().accent, x, baseline) + 8.0;
    }
    let subject = painter.with_clip_rect(egui::Rect::from_min_max(
        egui::pos2(x, rect.top()),
        egui::pos2(right - 8.0, rect.bottom()),
    ));
    on_baseline(
        &subject,
        x,
        baseline,
        &row.commit.subject,
        FontId::proportional(13.0),
        pal().ink,
    );
    response
}

/// What the context menu of a commit asks for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommitChoice {
    Work,
    Head,
    Another,
    CopyHash,
    CopyPatch,
    SavePatch,
    CherryPick,
    Revert,
    Squash,
    Reword,
    Rebase,
    Drop,
    Reset(crate::git::rewrite::Mode),
    Branch,
    Tag,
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
            CommitChoice::CherryPick
            | CommitChoice::Revert
            | CommitChoice::Squash
            | CommitChoice::Reword
            | CommitChoice::Rebase
            | CommitChoice::Drop
            | CommitChoice::Reset(_)
            | CommitChoice::Branch
            | CommitChoice::Tag => self.start_rewrite(hash, choice, ctx),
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
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &row.commit.subject));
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
    pill(painter, &label, ink, x, baseline)
}

/// A label in an outlined pill starting at x; returns its right edge.
fn pill(painter: &egui::Painter, label: &str, ink: Color32, x: f32, baseline: f32) -> f32 {
    let galley = painter.layout_no_wrap(label.to_owned(), FontId::proportional(11.0), ink);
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
    fn renames_are_read_from_numstat_paths() {
        assert_eq!(
            rename_paths("src/{ui => menu}/tree.rs"),
            Some(("src/ui/tree.rs".into(), "src/menu/tree.rs".into()))
        );
        assert_eq!(
            rename_paths("src/{ => sub}/a.rs"),
            Some(("src/a.rs".into(), "src/sub/a.rs".into()))
        );
        assert_eq!(
            rename_paths("a.rs => b.rs"),
            Some(("a.rs".into(), "b.rs".into()))
        );
        assert_eq!(rename_paths("plain.rs"), None);
    }

    #[test]
    fn a_files_log_tracks_its_names_through_a_rename() {
        let output = "\x1ec3\x1fc2\x1fHEAD -> main\x1fAda\x1f300\x1fEdit new\n\n4\t1\tnew.rs\n\
                      \x1ec2\x1fc1\x1f\x1fAda\x1f200\x1fRename\n\n0\t0\told.rs => new.rs\n\
                      \x1ec1\x1f\x1f\x1fBob\x1f100\x1fAdd old\n\n9\t0\told.rs\n";
        let rows = parse_file_log(output, Path::new("new.rs"));
        let stats: Vec<_> = rows.iter().map(|row| row.stat.clone().unwrap()).collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].commit.refs, ["HEAD -> main"]);
        assert_eq!((stats[0].added, stats[0].removed), (4, 1));
        assert!(!stats[0].renamed && stats[0].path == Path::new("new.rs"));
        assert!(stats[1].renamed && stats[1].before.as_deref() == Some(Path::new("old.rs")));
        assert_eq!(stats[2].path, Path::new("old.rs"));
        assert_eq!(rows[2].commit.author, "Bob");
    }

    fn git_in(root: &Path, author: &str, args: &[&str]) {
        let status = std::process::Command::new("git")
            .current_dir(root)
            .args(["-c", &format!("user.name={author}")])
            .args([
                "-c",
                "user.email=a@example.invalid",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn history_is_filtered_by_author_file_and_read_per_commit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_in(root, "Ada", &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("old.txt"), "1\n2\n3\n4\n5\n").unwrap();
        git_in(root, "Ada", &["add", "."]);
        git_in(root, "Ada", &["commit", "-q", "-m", "add old"]);
        git_in(root, "Bob", &["mv", "old.txt", "new.txt"]);
        git_in(root, "Bob", &["commit", "-q", "-m", "rename"]);
        std::fs::write(root.join("new.txt"), "1\n2\n3\n4\n5\n6\n").unwrap();
        std::fs::write(root.join("other.txt"), "x\n").unwrap();
        git_in(root, "Ada", &["add", "."]);
        git_in(root, "Ada", &["commit", "-q", "-m", "edit"]);

        let all = load(root, 50, &Filter::default()).unwrap().0;
        assert_eq!(all.len(), 3);
        let bob = Filter {
            author: Some("Bob".into()),
            ..Filter::default()
        };
        let rows = load(root, 50, &bob).unwrap().0;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].commit.subject, "rename");
        let recent = Filter {
            since: Some(now() + 3600),
            ..Filter::default()
        };
        assert_eq!(load(root, 50, &recent).unwrap().0.len(), 0);

        let file = |follow| Filter {
            file: Some(FileFilter {
                path: "new.txt".into(),
                follow,
            }),
            ..Filter::default()
        };
        let rows = load(root, 50, &file(true)).unwrap().0;
        let subjects: Vec<_> = rows.iter().map(|row| row.commit.subject.as_str()).collect();
        assert_eq!(subjects, ["edit", "rename", "add old"]);
        assert!(rows[1].stat.as_ref().unwrap().renamed);
        assert_eq!(rows[0].stat.as_ref().map(|stat| stat.added), Some(1));
        assert_eq!(load(root, 50, &file(false)).unwrap().0.len(), 2);

        let detail = load_detail(root, &rows[0].commit.hash, None).unwrap();
        assert_eq!(detail.commit.subject, "edit");
        assert_eq!(detail.files.files.len(), 2);
        let first = load_detail(root, &rows[2].commit.hash, None).unwrap();
        assert_eq!(first.files.files.len(), 1, "a root commit lists its files");
        let one = load_detail(root, &rows[0].commit.hash, rows[0].stat.as_ref()).unwrap();
        assert_eq!(one.file.map(|file| file.added), Some(1));
    }

    #[test]
    fn periods_reach_back_a_fixed_time() {
        assert_eq!(Period::Any.seconds(), None);
        assert_eq!(Period::Week.seconds(), Some(604_800));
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
