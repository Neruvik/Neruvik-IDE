//! Merge conflicts, block by block: each `<<<<<<< / ======= / >>>>>>>` region is shown
//! with both sides, and the person keeps theirs, ours or both. When every block is
//! decided, the file is written without markers and staged as resolved.

use std::borrow::Cow;

use crate::{
    App, Context, Frame, Path, PathBuf, RichText, Stroke, git, name, pal, read_text, tools,
    workspace,
};

/// A piece of a conflicted file: text both sides agree on, or a conflict.
#[derive(Clone, Debug, PartialEq)]
pub enum Segment {
    Plain(String),
    Conflict(Conflict),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    /// What the markers call each side, such as `HEAD` and a branch name.
    pub ours_label: String,
    pub theirs_label: String,
    pub ours: String,
    /// The common ancestor, with `merge.conflictStyle = diff3`.
    pub base: Option<String>,
    pub theirs: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    Ours,
    Theirs,
    OursThenTheirs,
    TheirsThenOurs,
}

/// What the two sides are called: in a background task's merge, git's "ours" is the
/// project and "theirs" the task's work, which "mine" and "theirs" would turn around.
#[derive(Clone, Copy)]
struct Sides {
    task: bool,
}

const MERGE_SIDES: Sides = Sides { task: false };
const TASK_SIDES: Sides = Sides { task: true };

impl Sides {
    fn ours(self) -> Cow<'static, str> {
        if self.task {
            t!("conflicts.side.project")
        } else {
            t!("conflicts.side.mine")
        }
    }

    fn theirs(self) -> Cow<'static, str> {
        if self.task {
            t!("conflicts.side.task")
        } else {
            t!("conflicts.side.theirs")
        }
    }

    fn choices(self) -> [(Choice, String); 4] {
        let (ours, theirs) = (self.ours(), self.theirs());
        [
            (Choice::Ours, ours.to_string()),
            (Choice::Theirs, theirs.to_string()),
            (
                Choice::OursThenTheirs,
                t!("conflicts.choice.both", first = ours, second = theirs).into_owned(),
            ),
            (
                Choice::TheirsThenOurs,
                t!("conflicts.choice.both", first = theirs, second = ours).into_owned(),
            ),
        ]
    }
}

/// The file split into agreed text and conflicts; `None` when it has no markers.
pub fn parse(text: &str) -> Option<Vec<Segment>> {
    enum Part {
        Plain,
        Ours,
        Base,
        Theirs,
    }
    let mut segments = Vec::new();
    let mut plain = String::new();
    let mut part = Part::Plain;
    let mut current = Conflict {
        ours_label: String::new(),
        theirs_label: String::new(),
        ours: String::new(),
        base: None,
        theirs: String::new(),
    };
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        match part {
            Part::Plain => {
                if let Some(label) = marker(bare, '<') {
                    segments.push(Segment::Plain(std::mem::take(&mut plain)));
                    current.ours_label = label.to_owned();
                    part = Part::Ours;
                } else {
                    plain.push_str(line);
                }
            }
            Part::Ours | Part::Base if bare == "=======" => part = Part::Theirs,
            Part::Ours if marker(bare, '|').is_some() => {
                current.base = Some(String::new());
                part = Part::Base;
            }
            Part::Ours => current.ours.push_str(line),
            Part::Base => {
                if let Some(base) = &mut current.base {
                    base.push_str(line);
                }
            }
            Part::Theirs => {
                if let Some(label) = marker(bare, '>') {
                    current.theirs_label = label.to_owned();
                    segments.push(Segment::Conflict(std::mem::replace(
                        &mut current,
                        Conflict {
                            ours_label: String::new(),
                            theirs_label: String::new(),
                            ours: String::new(),
                            base: None,
                            theirs: String::new(),
                        },
                    )));
                    part = Part::Plain;
                } else {
                    current.theirs.push_str(line);
                }
            }
        }
    }
    if !matches!(part, Part::Plain) {
        // An unfinished conflict: better to leave the file to the person.
        return None;
    }
    segments.push(Segment::Plain(plain));
    segments.retain(|segment| !matches!(segment, Segment::Plain(text) if text.is_empty()));
    segments
        .iter()
        .any(|segment| matches!(segment, Segment::Conflict(_)))
        .then_some(segments)
}

/// A conflict marker of seven `kind` characters, with its label.
fn marker(line: &str, kind: char) -> Option<&str> {
    let rest = line.strip_prefix(&kind.to_string().repeat(7))?;
    if rest.is_empty() || rest.starts_with(' ') {
        Some(rest.trim())
    } else {
        None
    }
}

/// The file with every conflict replaced by its choice; `None` while any is undecided.
pub fn resolve(segments: &[Segment], choices: &[Option<Choice>]) -> Option<String> {
    let mut text = String::new();
    let mut choices = choices.iter();
    for segment in segments {
        match segment {
            Segment::Plain(plain) => text.push_str(plain),
            Segment::Conflict(conflict) => match (*choices.next()?)? {
                Choice::Ours => text.push_str(&conflict.ours),
                Choice::Theirs => text.push_str(&conflict.theirs),
                Choice::OursThenTheirs => {
                    text.push_str(&conflict.ours);
                    text.push_str(&conflict.theirs);
                }
                Choice::TheirsThenOurs => {
                    text.push_str(&conflict.theirs);
                    text.push_str(&conflict.ours);
                }
            },
        }
    }
    Some(text)
}

/// The conflicted file being resolved.
pub struct View {
    /// The repository the file is in: the project, or a background task's checkout.
    root: PathBuf,
    /// The background task whose merge stopped on this file.
    task: Option<u64>,
    pub path: PathBuf,
    segments: Vec<Segment>,
    choices: Vec<Option<Choice>>,
    crlf: bool,
}

impl View {
    /// The same choice for every conflict, as clicking it on each would.
    #[cfg(test)]
    pub fn choose_all(&mut self, choice: Choice) {
        self.choices.fill(Some(choice));
    }

    fn conflicts(&self) -> impl Iterator<Item = &Conflict> {
        self.segments.iter().filter_map(|segment| match segment {
            Segment::Conflict(conflict) => Some(conflict),
            Segment::Plain(_) => None,
        })
    }
}

enum Click {
    Choose(usize, Choice),
    Save,
    Agent,
    Edit,
    Close,
}

impl App {
    /// Open a conflicted file in the conflict view; a file without markers opens in the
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
        let (text, crlf) = match read_text(&root.join(path)) {
            Ok(read) => read,
            Err(error) => {
                self.status = format!("{}: {error}", path.display());
                return;
            }
        };
        let Some(segments) = parse(&text) else {
            self.open_tab(&self.project_path(root, path));
            if self.status.is_empty() {
                self.status = t!("conflicts.status.no_markers", name = name(path)).into_owned();
            }
            return;
        };
        let count = segments
            .iter()
            .filter(|segment| matches!(segment, Segment::Conflict(_)))
            .count();
        self.conflict = Some(View {
            root: root.to_path_buf(),
            task,
            path: path.to_path_buf(),
            segments,
            choices: vec![None; count],
            crlf,
        });
        self.show_tool(tools::Tool::Conflicts);
    }

    /// The file's path in the project, for the editor: a task's file is in its checkout.
    fn project_path(&self, root: &Path, path: &Path) -> PathBuf {
        self.workspace
            .as_ref()
            .and_then(|workspace| root.strip_prefix(workspace.root()).ok())
            .map_or_else(|| path.to_path_buf(), |inside| inside.join(path))
    }

    pub(super) fn save_conflict(&mut self) {
        let Some(view) = &self.conflict else {
            return;
        };
        let root = view.root.clone();
        let task = view.task;
        let in_project = self.project_path(&root, &view.path);
        if self
            .tabs
            .iter()
            .any(|tab| tab.relative == in_project && tab.dirty())
        {
            self.status = t!("conflicts.status.save_first", name = name(&view.path)).into_owned();
            return;
        }
        let Some(text) = resolve(&view.segments, &view.choices) else {
            return;
        };
        let disk = if view.crlf {
            text.replace('\n', "\r\n")
        } else {
            text
        };
        let path = view.path.clone();
        let change = git::Change {
            path: path.clone(),
            original: None,
            mark: '!',
        };
        let result = workspace::write_atomic(&root.join(&path), disk.as_bytes())
            .map_err(|error| error.to_string())
            .and_then(|()| git::stage(&root, &change));
        match result {
            Ok(()) => {
                self.conflict = None;
                if let Some(id) = task {
                    self.task_file_resolved(id, &root, &path);
                } else {
                    self.status = t!("conflicts.status.resolved", name = name(&path)).into_owned();
                    self.git.reload.push(path);
                    self.git.wanted = true;
                }
            }
            Err(error) => self.status = format!("{}: {error}", name(&path)),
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

    pub(super) fn conflict_window(&mut self, ctx: &Context) {
        let Some(window) = self.tool_window(tools::Tool::Conflicts) else {
            return;
        };
        let mut click = None;
        window.show(ctx, |ui| click = self.conflict_body(ui));
        match click {
            Some(Click::Choose(index, choice)) => {
                if let Some(slot) = self
                    .conflict
                    .as_mut()
                    .and_then(|view| view.choices.get_mut(index))
                {
                    *slot = Some(choice);
                }
            }
            Some(Click::Save) => self.save_conflict(),
            Some(Click::Agent) => self.conflict_to_agent(ctx),
            Some(Click::Edit) => {
                if let Some(view) = self.conflict.take() {
                    self.open_tab(&self.project_path(&view.root, &view.path));
                }
            }
            Some(Click::Close) => self.conflict = None,
            None => {}
        }
    }

    fn conflict_body(&self, ui: &mut egui::Ui) -> Option<Click> {
        let view = self.conflict.as_ref()?;
        let mut click = None;
        let decided = view
            .choices
            .iter()
            .filter(|choice| choice.is_some())
            .count();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(t!("conflicts.title", path = view.path.display()).into_owned())
                    .strong()
                    .size(15.0),
            );
            ui.label(
                RichText::new(
                    t!(
                        "conflicts.progress",
                        done = decided,
                        total = view.choices.len()
                    )
                    .into_owned(),
                )
                .color(pal().muted),
            );
        });
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    decided == view.choices.len(),
                    crate::theme::primary(egui::Button::new(t!("conflicts.save_resolved"))),
                )
                .on_disabled_hover_text(t!("conflicts.save_resolved.disabled"))
                .clicked()
            {
                click = Some(Click::Save);
            }
            if view.task.is_none()
                && ui
                    .add_enabled(
                        self.agent_job.is_none(),
                        egui::Button::new(t!("conflicts.agent")),
                    )
                    .on_hover_text(t!("conflicts.agent.tooltip"))
                    .clicked()
            {
                click = Some(Click::Agent);
            }
            if ui.button(t!("conflicts.edit_manually")).clicked() {
                click = Some(Click::Edit);
            }
            if ui.button(t!("common.close")).clicked() {
                click = Some(Click::Close);
            }
        });
        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .id_salt("conflicts")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, conflict) in view.conflicts().enumerate() {
                    let sides = if view.task.is_some() {
                        TASK_SIDES
                    } else {
                        MERGE_SIDES
                    };
                    if let Some(choice) =
                        conflict_block(ui, index, conflict, view.choices[index], sides)
                    {
                        click = Some(Click::Choose(index, choice));
                    }
                    ui.add_space(10.0);
                }
            });
        click
    }
}

/// One conflict: both sides next to each other, and the choices.
fn conflict_block(
    ui: &mut egui::Ui,
    index: usize,
    conflict: &Conflict,
    chosen: Option<Choice>,
    sides: Sides,
) -> Option<Choice> {
    let mut choice = None;
    Frame::new()
        .fill(pal().card)
        .stroke(Stroke::new(
            1.0_f32,
            if chosen.is_some() {
                pal().green
            } else {
                pal().amber
            },
        ))
        .corner_radius(6.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(t!("conflicts.block", n = index + 1).into_owned()).strong());
            ui.columns(2, |columns| {
                side(
                    &mut columns[0],
                    &format!("{} · {}", sides.ours(), conflict.ours_label),
                    &conflict.ours,
                    chosen,
                    Choice::Ours,
                );
                side(
                    &mut columns[1],
                    &format!("{} · {}", sides.theirs(), conflict.theirs_label),
                    &conflict.theirs,
                    chosen,
                    Choice::Theirs,
                );
            });
            if let Some(base) = &conflict.base {
                egui::CollapsingHeader::new(RichText::new(t!("conflicts.base")).size(11.5))
                    .id_salt(("conflict-base", index))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(base)
                                .monospace()
                                .size(12.0)
                                .color(pal().muted),
                        );
                    });
            }
            ui.horizontal_wrapped(|ui| {
                for (option, label) in sides.choices() {
                    if ui.selectable_label(chosen == Some(option), label).clicked() {
                        choice = Some(option);
                    }
                }
            });
        });
    choice
}

fn side(ui: &mut egui::Ui, title: &str, text: &str, chosen: Option<Choice>, mine: Choice) {
    let kept = match chosen {
        Some(Choice::Ours | Choice::Theirs) => chosen == Some(mine),
        _ => true,
    };
    ui.label(RichText::new(title).size(11.5).color(pal().muted));
    let color = if kept { pal().ink } else { pal().muted };
    let body = if text.is_empty() {
        t!("conflicts.empty_side")
    } else {
        Cow::Borrowed(text.trim_end_matches('\n'))
    };
    let mut label = RichText::new(body.into_owned())
        .monospace()
        .size(12.0)
        .color(color);
    if !kept {
        label = label.strikethrough();
    }
    ui.add(egui::Label::new(label).wrap());
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "fn a() {}\n<<<<<<< HEAD\nlet x = 1;\n=======\nlet x = 2;\n>>>>>>> feature\nfn b() {}\n<<<<<<< HEAD\none\n||||||| base\nzero\n=======\ntwo\n>>>>>>> feature\n";

    #[test]
    fn conflicts_are_split_from_the_agreed_text() -> Result<(), String> {
        let segments = parse(FILE).ok_or("no conflicts")?;
        assert_eq!(segments.len(), 4);
        let Segment::Conflict(first) = &segments[1] else {
            return Err("second segment is not a conflict".into());
        };
        assert_eq!(first.ours, "let x = 1;\n");
        assert_eq!(first.theirs, "let x = 2;\n");
        assert_eq!(
            (first.ours_label.as_str(), first.theirs_label.as_str()),
            ("HEAD", "feature")
        );
        let Segment::Conflict(second) = &segments[3] else {
            return Err("last segment is not a conflict".into());
        };
        assert_eq!(second.base.as_deref(), Some("zero\n"));
        assert!(parse("fn a() {}\n").is_none());
        assert!(parse("<<<<<<< HEAD\nx\n").is_none(), "unfinished");
        // A line of equals signs inside code is not a marker outside a conflict.
        assert!(parse("=======\n").is_none());
        Ok(())
    }

    #[test]
    fn choices_make_the_file_without_markers() -> Result<(), String> {
        let segments = parse(FILE).ok_or("no conflicts")?;
        assert_eq!(resolve(&segments, &[Some(Choice::Ours), None]), None);
        let text = resolve(
            &segments,
            &[Some(Choice::Theirs), Some(Choice::OursThenTheirs)],
        )
        .ok_or("undecided")?;
        assert_eq!(text, "fn a() {}\nlet x = 2;\nfn b() {}\none\ntwo\n");
        Ok(())
    }

    #[test]
    fn a_real_merge_conflict_is_resolved_and_staged() -> Result<(), String> {
        let dir = crate::worktree::tests::repository().map_err(|e| e.to_string())?;
        let root = dir.path();
        let git = |args: &[&str]| -> Result<(), String> {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(root)
                .output()
                .map_err(|e| e.to_string())?
                .status;
            if status.success() || args[0] == "merge" {
                Ok(())
            } else {
                Err(format!("git {args:?}"))
            }
        };
        git(&["checkout", "-q", "-b", "feature"])?;
        std::fs::write(root.join("README.md"), "feature\n").map_err(|e| e.to_string())?;
        git(&["commit", "-qam", "feature"])?;
        git(&["checkout", "-q", "main"])?;
        std::fs::write(root.join("README.md"), "main\n").map_err(|e| e.to_string())?;
        git(&["commit", "-qam", "main"])?;
        git(&["merge", "-q", "feature"])?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        app.open_conflict(Path::new("README.md"));
        let view = app.conflict.as_mut().ok_or("no conflict view")?;
        view.choices[0] = Some(Choice::TheirsThenOurs);
        app.save_conflict();
        assert!(app.conflict.is_none(), "{}", app.status);
        assert_eq!(
            std::fs::read_to_string(root.join("README.md")).map_err(|e| e.to_string())?,
            "feature\nmain\n"
        );
        let status = git::status(root)?.ok_or("no status")?;
        // Neruvik's own .neruvik folder is new in this repository; the README is done.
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
}
