//! Merge conflicts: a 3-way merge editor with Local, Result and Incoming side by side, and, for
//! a file that was deleted on one side and changed on the other, the choice to keep or delete it.
//! A file is written and staged as resolved when the person applies the result.

use crate::diff_view::Whitespace;
use crate::git::operation::{self, Conflict, Conflicted};
use crate::merge::{Merge, Side, Which};
use crate::{App, Context, Path, PathBuf, git, name, read_text, tools, workspace};

mod columns;
mod deletion;
mod editor;

use columns::Editor;
use deletion::Deletion;

/// A piece of a file with conflict markers: text both sides agree on, or a conflict.
#[derive(Clone, Debug, PartialEq)]
pub enum Segment {
    Plain(String),
    Conflict,
}

/// Whether the text still has conflict markers: `Some` with its pieces when it does.
pub fn parse(text: &str) -> Option<Vec<Segment>> {
    enum Part {
        Plain,
        Conflict,
    }
    let mut segments = Vec::new();
    let mut plain = String::new();
    let mut part = Part::Plain;
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        match part {
            Part::Plain => {
                if marker(bare, '<') {
                    segments.push(Segment::Plain(std::mem::take(&mut plain)));
                    part = Part::Conflict;
                } else {
                    plain.push_str(line);
                }
            }
            Part::Conflict => {
                if marker(bare, '>') {
                    segments.push(Segment::Conflict);
                    part = Part::Plain;
                }
            }
        }
    }
    if matches!(part, Part::Conflict) {
        // An unfinished conflict: better to leave the file to the person.
        return None;
    }
    segments.push(Segment::Plain(plain));
    segments.retain(|segment| !matches!(segment, Segment::Plain(text) if text.is_empty()));
    segments
        .iter()
        .any(|segment| matches!(segment, Segment::Conflict))
        .then_some(segments)
}

/// A conflict marker of seven `kind` characters, with or without a label.
fn marker(line: &str, kind: char) -> bool {
    line.strip_prefix(&kind.to_string().repeat(7))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

/// What the two sides are called above their columns.
#[derive(Clone, Debug, Default)]
struct Labels {
    local: String,
    local_hash: String,
    incoming: String,
    incoming_hash: String,
}

impl Labels {
    /// `Local · main`, or just `Local` when the side has no name.
    fn title(side: &str, label: &str) -> String {
        if label.is_empty() {
            side.to_owned()
        } else {
            format!("{side} \u{b7} {label}")
        }
    }

    /// `read-only · 6716a23`.
    fn note(hash: &str) -> String {
        if hash.is_empty() {
            t!("conflicts.note.read_only").into_owned()
        } else {
            t!("conflicts.note.read_only_at", hash = hash).into_owned()
        }
    }
}

/// A count of rows or characters that fit in a distance, at least `least`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a count of rows or characters that fit in a visible area"
)]
fn fit(room: f32, least: f32) -> usize {
    room.max(least).floor() as usize
}

/// Cut a label to about `chars` characters.
fn shorten(text: &str, chars: f32) -> String {
    let max = fit(chars, 8.0);
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        let head: String = text.chars().take(max.saturating_sub(1)).collect();
        format!("{head}\u{2026}")
    }
}

enum Body {
    Text(Box<Editor>),
    Deletion(Box<Deletion>),
}

/// The conflicted file being resolved.
pub struct View {
    /// The repository the file is in: the project, or a background task's checkout.
    root: PathBuf,
    /// The background task whose merge stopped on this file.
    task: Option<u64>,
    pub path: PathBuf,
    kind: Conflict,
    labels: Labels,
    crlf: bool,
    body: Body,
}

impl View {
    /// How many conflicts of the file are decided, and how many it has.
    pub fn progress(&self) -> (usize, usize) {
        match &self.body {
            Body::Text(editor) => {
                let total = editor.merge.conflict_count();
                (total - editor.merge.unresolved_count(), total)
            }
            Body::Deletion(deletion) => (usize::from(deletion.chosen()), 1),
        }
    }

    /// Take both sides of every conflict, the incoming one first, as a person would by clicking
    /// the arrows.
    #[cfg(test)]
    pub fn resolve_with_both(&mut self) {
        if let Body::Text(editor) = &mut self.body {
            let chunks: Vec<usize> = editor.merge.conflicts().map(|(chunk, _)| chunk).collect();
            for chunk in chunks {
                editor.change(|merge| merge.apply(chunk, Side::Incoming));
                editor.change(|merge| merge.apply(chunk, Side::Local));
            }
        }
    }
}

/// What the screen needs to know about the application.
pub(crate) struct Info {
    pub agent_available: bool,
    pub agent_idle: bool,
    /// Where the file is among the conflicted files, and how many there are.
    pub file: Option<(usize, usize)>,
}

/// What the person did this frame.
pub(crate) enum Click {
    Apply(usize, Side),
    Revert(usize, Side),
    ApplyPlain(Which),
    Accept(Side),
    Whitespace(Whitespace),
    ToggleBase,
    /// To the next or previous conflict of the file.
    Step(isize),
    /// To the next or previous conflicted file.
    File(isize),
    Save,
    Agent,
    /// Choose to keep (`true`) or delete the file.
    Choose(bool),
    OpenBase,
    CompareBase,
    KeepUntracked,
}

impl App {
    /// Open a conflicted file in the merge editor; a file that is not in conflict opens in the
    /// editor.
    pub(super) fn open_conflict(&mut self, path: &Path) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        self.open_conflict_in(&root, path, None);
    }

    /// Open a conflicted file of the repository at `root`; `task` is the background task
    /// whose checkout that is.
    pub(super) fn open_conflict_in(&mut self, root: &Path, path: &Path, task: Option<u64>) {
        let Some(kind) = operation::conflict_of(root, path) else {
            self.open_tab(&self.project_path(root, path));
            if self.status.is_empty() {
                self.status = t!("conflicts.status.no_markers", name = name(path)).into_owned();
            }
            return;
        };
        let crlf = read_text(&root.join(path)).is_ok_and(|(_, crlf)| crlf);
        let operation = operation::operation(root);
        let labels = match (&operation, task) {
            (_, Some(_)) => Labels {
                local: t!("conflicts.side.project").into_owned(),
                incoming: t!("conflicts.side.task").into_owned(),
                ..Labels::default()
            },
            (Some(operation), None) => Labels {
                local: operation.local.clone(),
                local_hash: operation.local_hash.clone(),
                incoming: operation.incoming.clone(),
                incoming_hash: operation.incoming_hash.clone(),
            },
            (None, None) => Labels {
                local: workspace::git_branch(root).unwrap_or_default(),
                ..Labels::default()
            },
        };
        let versions = operation::versions(root, path);
        let body = match kind {
            Conflict::BothDeleted => {
                let conflicted = Conflicted {
                    path: path.to_path_buf(),
                    kind,
                    count: 1,
                };
                match operation::settle_deletion(root, &conflicted, false) {
                    Ok(()) => {
                        self.status =
                            t!("conflicts.status.both_deleted", name = name(path)).into_owned();
                        self.git.settled.push((path.to_path_buf(), 1));
                        self.git.wanted = true;
                    }
                    Err(error) => self.status = format!("{}: {error}", name(path)),
                }
                return;
            }
            Conflict::DeletedByUs | Conflict::DeletedByThem => {
                let conflicted = Conflicted {
                    path: path.to_path_buf(),
                    kind,
                    count: 1,
                };
                let rev = operation
                    .as_ref()
                    .map_or("MERGE_HEAD", |op| op.incoming_ref);
                Body::Deletion(Box::new(Deletion::load(root, conflicted, &versions, rev)))
            }
            _ => {
                let [base, local, incoming] = [versions.base, versions.local, versions.incoming]
                    .map(Option::unwrap_or_default);
                if [&base, &local, &incoming]
                    .iter()
                    .any(|text| text.contains('\0'))
                {
                    self.status = t!("conflicts.status.binary", name = name(path)).into_owned();
                    return;
                }
                let mode = self.git.view.look.whitespace;
                let mut merge = Merge::new(&base, &local, &incoming, mode);
                merge.set_final_newline(local.ends_with('\n') || incoming.ends_with('\n'));
                Body::Text(Box::new(Editor::new(merge, path)))
            }
        };
        let mut view = View {
            root: root.to_path_buf(),
            task,
            path: path.to_path_buf(),
            kind,
            labels,
            crlf,
            body,
        };
        if let Body::Text(editor) = &mut view.body {
            editor.first_open();
        }
        self.conflict = Some(view);
        self.show_tool(tools::Tool::Conflicts);
    }

    /// The file's path in the project, for the editor: a task's file is in its checkout.
    fn project_path(&self, root: &Path, path: &Path) -> PathBuf {
        self.workspace
            .as_ref()
            .and_then(|workspace| root.strip_prefix(workspace.root()).ok())
            .map_or_else(|| path.to_path_buf(), |inside| inside.join(path))
    }

    /// Write the result and stage the file, or stage the person's choice for a deleted file.
    pub(super) fn save_conflict(&mut self) {
        let Some(view) = &self.conflict else {
            return;
        };
        let root = view.root.clone();
        let task = view.task;
        let path = view.path.clone();
        let in_project = self.project_path(&root, &path);
        if self
            .tabs
            .iter()
            .any(|tab| tab.relative == in_project && tab.dirty())
        {
            self.status = t!("conflicts.status.save_first", name = name(&path)).into_owned();
            return;
        }
        let count = view.progress().1;
        let result = match &view.body {
            Body::Text(editor) => {
                if editor.merge.unresolved_count() > 0 {
                    return;
                }
                let text = editor.merge.text();
                let disk = if view.crlf {
                    text.replace('\n', "\r\n")
                } else {
                    text
                };
                let change = git::Change {
                    path: path.clone(),
                    original: None,
                    mark: '!',
                };
                workspace::write_atomic(&root.join(&path), disk.as_bytes())
                    .map_err(|error| error.to_string())
                    .and_then(|()| git::stage(&root, &change))
            }
            Body::Deletion(deletion) => {
                let Some(keep) = deletion.choice else {
                    return;
                };
                operation::settle_deletion(&root, &deletion.conflict, keep)
            }
        };
        match result {
            Ok(()) => {
                self.conflict = None;
                if let Some(id) = task {
                    self.task_file_resolved(id, &root, &path);
                } else {
                    self.status = t!("conflicts.status.resolved", name = name(&path)).into_owned();
                    self.git.settled.push((path.clone(), count));
                    self.git.reload.push(path.clone());
                    self.git.wanted = true;
                    self.open_next_conflict(&path);
                }
            }
            Err(error) => self.status = format!("{}: {error}", name(&path)),
        }
    }

    /// After a file is settled, the next conflicted one opens.
    fn open_next_conflict(&mut self, after: &Path) {
        let next = self.git.status.as_ref().and_then(|status| {
            let left: Vec<&Conflicted> = status
                .conflicts
                .iter()
                .filter(|conflict| {
                    conflict.path != after
                        && !self
                            .git
                            .settled
                            .iter()
                            .any(|(settled, _)| *settled == conflict.path)
                })
                .collect();
            let position = status
                .conflicts
                .iter()
                .position(|conflict| conflict.path == after)
                .unwrap_or(0);
            left.iter()
                .find(|conflict| {
                    status
                        .conflicts
                        .iter()
                        .position(|other| other.path == conflict.path)
                        > Some(position)
                })
                .or_else(|| left.first())
                .map(|conflict| conflict.path.clone())
        });
        if let Some(path) = next {
            self.open_conflict(&path);
        }
    }

    /// The agent resolves every conflict in the file, in the Execute mode, so the result
    /// is reviewed hunk by hunk like any of its work.
    fn conflict_to_agent(&mut self, ctx: &Context) {
        let Some(view) = &self.conflict else {
            return;
        };
        let path = view.path.display().to_string();
        let request = format!(
            "The file {path} has merge conflicts (markers <<<<<<<, =======, >>>>>>>). Resolve all of them: \
read both sides and the code around them, keep the intent of both changes and remove the markers. \
Do not run git add or git commit; change only this file, unless the resolution needs a small change nearby. \
If you can, run a build or the tests to check the result."
        );
        let _ = self.start_work(
            t!("conflicts.work_label", name = name(&view.path)).into_owned(),
            &request,
            crate::agent::Followup::Conflict,
            ctx,
        );
    }

    /// A step of the merge, rebase or cherry-pick finished: the next conflict opens, or the
    /// editor closes when nothing is left.
    pub(super) fn operation_done(&mut self, ctx: &Context) {
        self.reload_open_tabs();
        self.conflict = None;
        self.git.settled.clear();
        let wait = std::time::Instant::now() + std::time::Duration::from_secs(2);
        // The status of the next step is still on its way: open its first conflict when it is
        // there.
        self.git.open_first_conflict = Some(wait);
        ctx.request_repaint();
    }

    /// Open the first conflicted file as soon as the status lists one.
    pub(super) fn open_first_conflict(&mut self) {
        let Some(until) = self.git.open_first_conflict else {
            return;
        };
        let Some(status) = &self.git.status else {
            return;
        };
        if let Some(first) = status.conflicts.first() {
            let path = first.path.clone();
            self.git.open_first_conflict = None;
            self.open_conflict(&path);
        } else if std::time::Instant::now() > until || status.operation.is_none() {
            self.git.open_first_conflict = None;
        }
    }

    pub(super) fn conflict_window(&mut self, ctx: &Context) {
        let Some(window) = self.tool_window_with(tools::Tool::Conflicts, 0.0) else {
            return;
        };
        let Some(mut view) = self.conflict.take() else {
            return;
        };
        let file = self.git.status.as_ref().and_then(|status| {
            let at = status
                .conflicts
                .iter()
                .position(|conflict| conflict.path == view.path)?;
            Some((at + 1, status.conflicts.len()))
        });
        let info = Info {
            agent_available: view.task.is_none() && matches!(view.body, Body::Text(_)),
            agent_idle: self.agent_job.is_none(),
            file,
        };
        let mut clicks = Vec::new();
        window.show(ctx, |ui| view.draw(self, ui, &info, &mut clicks));
        self.conflict = Some(view);
        for click in &clicks {
            self.conflict_click(click, ctx);
        }
    }

    fn conflict_click(&mut self, click: &Click, ctx: &Context) {
        let Some(view) = &mut self.conflict else {
            return;
        };
        let editor = match &mut view.body {
            Body::Text(editor) => Some(editor),
            Body::Deletion(_) => None,
        };
        match *click {
            Click::Apply(chunk, side) => {
                if let Some(editor) = editor {
                    editor.change(|merge| merge.apply(chunk, side));
                }
            }
            Click::Revert(chunk, side) => {
                if let Some(editor) = editor {
                    editor.change(|merge| merge.revert(chunk, side));
                }
            }
            Click::ApplyPlain(which) => {
                if let Some(editor) = editor {
                    editor.change(|merge| merge.apply_plain(which));
                }
            }
            Click::Accept(side) => {
                if let Some(editor) = editor {
                    editor.change(|merge| merge.accept(side));
                }
            }
            Click::Whitespace(mode) => {
                if let Some(editor) = editor {
                    editor.change(|merge| merge.set_mode(mode));
                    editor.current = 0;
                    editor.first_open();
                }
                self.git.view.look.whitespace = mode;
            }
            Click::ToggleBase => {
                if let Some(editor) = editor {
                    editor.toggle_base();
                }
            }
            Click::Step(by) => {
                if let Some(editor) = editor {
                    editor.step(by);
                }
            }
            Click::File(by) => self.step_conflict_file(by),
            Click::Save => self.save_conflict(),
            Click::Agent => self.conflict_to_agent(ctx),
            Click::Choose(keep) => {
                if let Body::Deletion(deletion) = &mut view.body {
                    deletion.choice = Some(keep);
                }
            }
            Click::OpenBase => self.open_conflict_base(),
            Click::CompareBase => self.compare_conflict_with_base(ctx),
            Click::KeepUntracked => self.keep_untracked(),
        }
    }

    /// To the next or previous conflicted file in the list.
    fn step_conflict_file(&mut self, by: isize) {
        let Some(view) = &self.conflict else {
            return;
        };
        let Some(status) = &self.git.status else {
            return;
        };
        let Some(at) = status
            .conflicts
            .iter()
            .position(|conflict| conflict.path == view.path)
        else {
            return;
        };
        let next = at.saturating_add_signed(by).min(status.conflicts.len() - 1);
        if next != at {
            let path = status.conflicts[next].path.clone();
            self.open_conflict(&path);
        }
    }

    /// The base version of the conflicted file, in a tab of its own.
    fn open_conflict_base(&mut self) {
        let Some(view) = &self.conflict else {
            return;
        };
        let versions = operation::versions(&view.root, &view.path);
        let text = versions.base.unwrap_or_default();
        let path = view.path.clone();
        let Some(project) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        // A copy under `.neruvik`, named like the file with `.base` before its extension.
        let stem = path
            .file_stem()
            .map_or_default(|s| s.to_string_lossy().into_owned());
        let extension = path
            .extension()
            .map_or_default(|e| format!(".{}", e.to_string_lossy()));
        let relative = Path::new(".neruvik")
            .join("conflicts")
            .join(format!("{stem}.base{extension}"));
        let written = std::fs::create_dir_all(project.join(&relative).parent().unwrap_or(&project))
            .and_then(|()| std::fs::write(project.join(&relative), text));
        match written {
            Ok(()) => self.open_tab(&relative),
            Err(error) => self.status = format!("{}: {error}", name(&path)),
        }
    }

    fn compare_conflict_with_base(&mut self, _ctx: &Context) {
        let Some(view) = &self.conflict else {
            return;
        };
        let versions = operation::versions(&view.root, &view.path);
        let [base, local, incoming] =
            [versions.base, versions.local, versions.incoming].map(Option::unwrap_or_default);
        let side = match &view.body {
            Body::Deletion(deletion) if deletion.incoming.present => incoming,
            _ => local,
        };
        let title = format!(
            "{} \u{b7} base \u{2192} {}",
            name(&view.path),
            view.labels.incoming
        );
        let diff = git::texts_diff(&view.path, &title, &base, &side);
        self.set_diff(diff);
        self.show_tool(tools::Tool::Diff);
    }

    /// Delete the file from Git but leave the changed copy in the work tree, untracked.
    fn keep_untracked(&mut self) {
        let Some(view) = &self.conflict else {
            return;
        };
        let Body::Deletion(deletion) = &view.body else {
            return;
        };
        let (root, path) = (view.root.clone(), view.path.clone());
        let present = if deletion.incoming.present { 3 } else { 2 };
        let result = operation::untrack(&root, &path, present);
        match result {
            Ok(()) => {
                self.conflict = None;
                self.status = t!("conflicts.status.untracked", name = name(&path)).into_owned();
                self.git.settled.push((path.clone(), 1));
                self.git.wanted = true;
                self.open_next_conflict(&path);
            }
            Err(error) => self.status = format!("{}: {error}", name(&path)),
        }
    }
}

impl View {
    fn draw(&mut self, app: &mut App, ui: &mut egui::Ui, info: &Info, clicks: &mut Vec<Click>) {
        match &mut self.body {
            Body::Text(editor) => {
                editor::draw(app, ui, editor, &self.path, &self.labels, info, clicks);
            }
            Body::Deletion(deletion) => {
                deletion::draw(
                    ui,
                    deletion,
                    &self.path,
                    self.kind,
                    &self.labels,
                    info,
                    clicks,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_are_found_and_unfinished_ones_are_not() {
        let file = "fn a() {}\n<<<<<<< HEAD\nlet x = 1;\n=======\nlet x = 2;\n>>>>>>> feature\nfn b() {}\n";
        let segments = parse(file);
        assert!(segments.is_some_and(|segments| segments.len() == 3));
        assert!(parse("fn a() {}\n").is_none());
        assert!(parse("<<<<<<< HEAD\nx\n").is_none(), "unfinished");
        // A line of equals signs inside code is not a marker outside a conflict.
        assert!(parse("=======\n").is_none());
    }

    fn git_in(root: &Path, args: &[&str]) -> Result<(), String> {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .map_err(|e| e.to_string())?
            .status;
        if status.success() || args[0] == "merge" || args[0] == "rebase" {
            Ok(())
        } else {
            Err(format!("git {args:?}"))
        }
    }

    #[test]
    fn a_real_merge_conflict_is_resolved_and_staged() -> Result<(), String> {
        let dir = crate::worktree::tests::repository().map_err(|e| e.to_string())?;
        let root = dir.path();
        git_in(root, &["checkout", "-q", "-b", "feature"])?;
        std::fs::write(root.join("README.md"), "feature\n").map_err(|e| e.to_string())?;
        git_in(root, &["commit", "-qam", "feature"])?;
        git_in(root, &["checkout", "-q", "main"])?;
        std::fs::write(root.join("README.md"), "main\n").map_err(|e| e.to_string())?;
        git_in(root, &["commit", "-qam", "main"])?;
        git_in(root, &["merge", "-q", "feature"])?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        app.open_conflict(Path::new("README.md"));
        let view = app.conflict.as_mut().ok_or("no conflict view")?;
        assert_eq!(view.progress(), (0, 1));
        view.resolve_with_both();
        app.save_conflict();
        assert!(app.conflict.is_none(), "{}", app.status);
        // The incoming side was taken first, then the local one.
        assert_eq!(
            std::fs::read_to_string(root.join("README.md")).map_err(|e| e.to_string())?,
            "feature\nmain\n"
        );
        let status = git::status(root)?.ok_or("no status")?;
        assert_eq!(status.conflicts, []);
        assert!(
            status
                .work
                .iter()
                .all(|change| change.path.starts_with(".neruvik")),
            "{:?}",
            status.work
        );
        assert_eq!(status.staged.len(), 1);
        Ok(())
    }

    /// A rebase of `feature` onto `main` that stops on the given kind of conflict.
    fn stopped_rebase(
        kind: Conflict,
        feature: impl FnOnce(&Path) -> Result<(), String>,
        main: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<tempfile::TempDir, String> {
        let dir = crate::worktree::tests::repository().map_err(|e| e.to_string())?;
        let root = dir.path();
        std::fs::write(root.join("file.txt"), "one\ntwo\nthree\n").map_err(|e| e.to_string())?;
        git_in(root, &["add", "-A"])?;
        git_in(root, &["commit", "-qm", "base"])?;
        git_in(root, &["checkout", "-q", "-b", "feature"])?;
        feature(root)?;
        git_in(root, &["add", "-A"])?;
        git_in(root, &["commit", "-qm", "feature change"])?;
        git_in(root, &["checkout", "-q", "main"])?;
        main(root)?;
        git_in(root, &["add", "-A"])?;
        git_in(root, &["commit", "-qm", "main change"])?;
        git_in(root, &["checkout", "-q", "feature"])?;
        git_in(root, &["rebase", "main"])?;
        assert_eq!(
            operation::conflict_of(root, Path::new("file.txt")),
            Some(kind)
        );
        Ok(dir)
    }

    fn write(root: &Path, text: &str) -> Result<(), String> {
        std::fs::write(root.join("file.txt"), text).map_err(|e| e.to_string())
    }

    #[test]
    fn rebase_conflict_kinds_are_told_apart_and_settled_with_both_choices() -> Result<(), String> {
        // Deleted by us (the project side is `main`), modified by them.
        for keep in [true, false] {
            let dir = stopped_rebase(
                Conflict::DeletedByUs,
                |root| write(root, "one\nTWO\nthree\n"),
                |root| std::fs::remove_file(root.join("file.txt")).map_err(|e| e.to_string()),
            )?;
            let root = dir.path();
            let operation = operation::operation(root).ok_or("no operation")?;
            assert_eq!(operation.kind, operation::Kind::Rebase);
            assert_eq!(operation.step, Some((1, 1)));
            let conflicted = Conflicted {
                path: "file.txt".into(),
                kind: Conflict::DeletedByUs,
                count: 1,
            };
            operation::settle_deletion(root, &conflicted, keep)?;
            let status = git::status(root)?.ok_or("no status")?;
            assert_eq!(status.conflicts, []);
            let staged: Vec<_> = status
                .staged
                .iter()
                .map(|change| (change.path.display().to_string(), change.mark))
                .collect();
            // Keeping the file is the feature commit's change; deleting it leaves nothing to
            // commit for this file.
            if keep {
                assert_eq!(staged, [("file.txt".to_owned(), 'A')], "{staged:?}");
                assert_eq!(
                    std::fs::read_to_string(root.join("file.txt")).map_err(|e| e.to_string())?,
                    "one\nTWO\nthree\n"
                );
            } else {
                assert!(staged.is_empty(), "{staged:?}");
                assert!(!root.join("file.txt").exists());
            }
        }
        // Deleted by them, modified by us.
        for keep in [true, false] {
            let dir = stopped_rebase(
                Conflict::DeletedByThem,
                |root| std::fs::remove_file(root.join("file.txt")).map_err(|e| e.to_string()),
                |root| write(root, "one\nTWO\nthree\n"),
            )?;
            let root = dir.path();
            let conflicted = Conflicted {
                path: "file.txt".into(),
                kind: Conflict::DeletedByThem,
                count: 1,
            };
            operation::settle_deletion(root, &conflicted, keep)?;
            assert_eq!(git::status(root)?.ok_or("no status")?.conflicts, []);
            assert_eq!(root.join("file.txt").exists(), keep);
            if keep {
                assert_eq!(
                    std::fs::read_to_string(root.join("file.txt")).map_err(|e| e.to_string())?,
                    "one\nTWO\nthree\n"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn added_by_both_with_different_content_is_one_conflict_to_resolve() -> Result<(), String> {
        let dir = crate::worktree::tests::repository().map_err(|e| e.to_string())?;
        let root = dir.path();
        git_in(root, &["checkout", "-q", "-b", "feature"])?;
        std::fs::write(root.join("new.txt"), "from feature\n").map_err(|e| e.to_string())?;
        git_in(root, &["add", "-A"])?;
        git_in(root, &["commit", "-qm", "feature"])?;
        git_in(root, &["checkout", "-q", "main"])?;
        std::fs::write(root.join("new.txt"), "from main\n").map_err(|e| e.to_string())?;
        git_in(root, &["add", "-A"])?;
        git_in(root, &["commit", "-qm", "main"])?;
        git_in(root, &["checkout", "-q", "feature"])?;
        git_in(root, &["rebase", "main"])?;
        assert_eq!(
            operation::conflict_of(root, Path::new("new.txt")),
            Some(Conflict::BothAdded)
        );
        let status = git::status(root)?.ok_or("no status")?;
        assert_eq!(status.conflicts.len(), 1);
        assert_eq!(status.conflicts[0].count, 1);
        let versions = operation::versions(root, Path::new("new.txt"));
        assert_eq!(versions.base, None);
        assert_eq!(versions.local.as_deref(), Some("from main\n"));
        assert_eq!(versions.incoming.as_deref(), Some("from feature\n"));
        Ok(())
    }

    #[test]
    fn continue_skip_and_abort_end_a_rebase_that_stopped_on_a_conflict() -> Result<(), String> {
        let stop = || {
            stopped_rebase(
                Conflict::BothModified,
                |root| write(root, "one\nfeature\nthree\n"),
                |root| write(root, "one\nmain\nthree\n"),
            )
        };
        // Abort goes back to the branch as it was.
        let dir = stop()?;
        let root = dir.path();
        operation::run_step(root, operation::Kind::Rebase, operation::Step::Abort)?;
        assert!(operation::operation(root).is_none());
        assert_eq!(
            std::fs::read_to_string(root.join("file.txt")).map_err(|e| e.to_string())?,
            "one\nfeature\nthree\n",
            "the feature branch's own file"
        );
        // Skip drops the commit that conflicted.
        let dir = stop()?;
        let root = dir.path();
        operation::run_step(root, operation::Kind::Rebase, operation::Step::Skip)?;
        assert!(operation::operation(root).is_none());
        assert_eq!(
            std::fs::read_to_string(root.join("file.txt")).map_err(|e| e.to_string())?,
            "one\nmain\nthree\n"
        );
        // Continue needs the conflict resolved, then finishes the rebase.
        let dir = stop()?;
        let root = dir.path();
        assert!(
            operation::run_step(root, operation::Kind::Rebase, operation::Step::Continue).is_err()
        );
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        app.open_conflict(Path::new("file.txt"));
        app.conflict
            .as_mut()
            .ok_or("no conflict view")?
            .resolve_with_both();
        app.save_conflict();
        assert!(app.conflict.is_none(), "{}", app.status);
        operation::run_step(root, operation::Kind::Rebase, operation::Step::Continue)?;
        assert!(operation::operation(root).is_none());
        assert_eq!(
            std::fs::read_to_string(root.join("file.txt")).map_err(|e| e.to_string())?,
            "one\nfeature\nmain\nthree\n"
        );
        Ok(())
    }
}
