//! Plans: Markdown files in `.neruvik/specs` with a goal and a list of tasks, which the agent
//! carries out here or in the background.

use super::{App, Context, Path, PathBuf, RunConfig, agent, fs, name, workspace};
use crate::preview::Answer;
use std::collections::HashMap;
use std::time::SystemTime;

const DIR: &str = ".neruvik/specs";
/// The heading of the tasks section, in either interface language, as it is parsed.
const HEADINGS: [&str; 2] = ["## Tasks", "## Zadania"];
/// The same for what the plan is for.
const GOALS: [&str; 2] = ["## Goal", "## Cel"];

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub line: usize,
    pub done: bool,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct TaskRef {
    pub spec: PathBuf,
    pub line: usize,
    pub text: String,
}

pub fn tasks(text: &str) -> Vec<Task> {
    text.lines()
        .enumerate()
        .filter_map(|(line, content)| {
            let rest = content.trim_start().strip_prefix("- [")?;
            let (mark, text) = rest.split_at_checked(1)?;
            let text = text.strip_prefix("] ")?;
            let done = match mark {
                " " => false,
                "x" | "X" => true,
                _ => return None,
            };
            Some(Task {
                line,
                done,
                text: text.trim().to_owned(),
            })
        })
        .collect()
}

pub fn mark(text: &str, line: usize, done: bool) -> String {
    text.split_inclusive('\n')
        .enumerate()
        .map(|(index, content)| {
            let indent = content.len() - content.trim_start().len();
            let rest = &content[indent..];
            if index != line || !rest.starts_with("- [") || !rest.is_char_boundary(5) {
                return content.to_owned();
            }
            let mark = if done { 'x' } else { ' ' };
            format!("{}- [{mark}]{}", &content[..indent], &rest[5..])
        })
        .collect()
}

pub fn add_tasks(text: &str, new: &[String]) -> String {
    let items: String = new
        .iter()
        .map(|task| format!("- [ ] {}\n", task.trim()))
        .collect();
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let Some(heading) = lines.iter().position(|line| {
        HEADINGS
            .iter()
            .any(|heading| line.trim().eq_ignore_ascii_case(heading))
    }) else {
        let mut result = text.trim_end().to_owned();
        if !result.is_empty() {
            result.push_str("\n\n");
        }
        return format!("{result}{}\n\n{items}", t!("specs.heading"));
    };
    let mut end = lines[heading + 1..]
        .iter()
        .position(|line| line.starts_with("## "))
        .map_or(lines.len(), |offset| heading + 1 + offset);
    while end > heading + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    let mut result: String = lines[..end].concat();
    if !result.ends_with('\n') {
        result.push('\n');
    }
    if end == heading + 1 {
        result.push('\n');
    }
    result.push_str(&items);
    let rest = lines[end..]
        .iter()
        .position(|line| !line.trim().is_empty())
        .map(|offset| end + offset);
    if let Some(rest) = rest {
        result.push('\n');
        result.push_str(&lines[rest..].concat());
    }
    result
}

/// The lines of the task at `line`, with those that are set in below it.
fn block(lines: &[&str], line: usize) -> std::ops::Range<usize> {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let own = indent(lines[line]);
    let below = lines[line + 1..]
        .iter()
        .take_while(|other| !other.trim().is_empty() && indent(other) > own)
        .count();
    line..line + 1 + below
}

/// Takes the task at `line` out, with what is set in below it.
pub fn remove(text: &str, line: usize) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    if line >= lines.len() {
        return text.to_owned();
    }
    let gone = block(&lines, line);
    let (before, after) = (&lines[..gone.start], &lines[gone.end..]);
    [before, after].concat().concat()
}

/// Moves the task at `line` before the one at `before`, or below the last one.
pub fn move_task(text: &str, line: usize, before: Option<usize>) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let Some(last) = tasks(text).last().map(|task| task.line) else {
        return text.to_owned();
    };
    if line.max(before.unwrap_or(0)) > last {
        return text.to_owned();
    }
    let moved = block(&lines, line);
    let to = before.unwrap_or_else(|| block(&lines, last).end);
    if (moved.start..=moved.end).contains(&to) {
        return text.to_owned();
    }
    if !text.ends_with('\n') {
        // The last line would run into the one that comes after it.
        let moved = move_task(&format!("{text}\n"), line, before);
        return moved.trim_end_matches('\n').to_owned();
    }
    let part = lines[moved.clone()].concat();
    let mut result = String::with_capacity(text.len());
    for (index, content) in lines.iter().enumerate() {
        if index == to {
            result.push_str(&part);
        }
        if !moved.contains(&index) {
            result.push_str(content);
        }
    }
    if to == lines.len() {
        result.push_str(&part);
    }
    result
}

/// The title of a plan: its first heading.
fn title(text: &str) -> Option<&str> {
    let title = text.lines().find_map(|line| line.strip_prefix("# "))?;
    Some(title.trim()).filter(|title| !title.is_empty())
}

/// What the plan is for, as it is written.
pub fn goal(text: &str) -> String {
    let named = |line: &&str| {
        let line = line.trim();
        GOALS.iter().any(|goal| line.eq_ignore_ascii_case(goal))
    };
    let lines = text.lines().skip_while(|line| !named(line)).skip(1);
    let goal: Vec<&str> = lines.take_while(|line| !line.starts_with("## ")).collect();
    goal.join("\n").trim().to_owned()
}

/// A new plan. Without a goal it says where to write one.
pub fn template(title: &str, goal: &str) -> String {
    let goal = match goal.trim() {
        "" => t!("specs.template.goal"),
        goal => std::borrow::Cow::Borrowed(goal),
    };
    t!("specs.template", title = title, goal = goal).into_owned()
}

fn file_name(title: &str) -> String {
    let slug: String = title
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let slug = slug
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    format!(
        "{}.md",
        if slug.is_empty() {
            t!("specs.file_name")
        } else {
            std::borrow::Cow::Borrowed(slug.as_str())
        }
    )
}

pub fn plan_prompt(spec: &str) -> String {
    format!(
        "Based on the specification below, prepare an implementation plan for this project. Look through the code so that the steps fit the existing structure. \
Answer only with a JSON array of 3-10 short tasks written in {language}, in the order of execution. Each task must be possible to carry out and check on its own, \
e.g. [\"Add a Discount model in src/discount.rs\", \"Include the discount in the cart total\"]. Skip tasks that are already on the list.\n\nSpecification:\n{spec}",
        language = crate::i18n::answer_language()
    )
}

pub fn task_prompt(spec: &str, task: &str) -> String {
    format!(
        "Carry out one task from the specification in the project: {task}\n\n\
Change only what this task requires, and do not start the next ones. Do not run commands: Neruvik will run the tests itself. \
At the end, summarize the changes in 1-3 sentences in {language}.\n\nSpecification (checked tasks are already done):\n{spec}",
        language = crate::i18n::answer_language()
    )
}

/// A plan that is being named in the dialog.
#[derive(Default)]
pub struct New {
    pub title: String,
    pub goal: String,
}

#[derive(Default)]
pub struct Panel {
    /// Tasks that run here are checked with the run configuration.
    pub verify: bool,
    /// The panel shows the plans and not the tasks in the background.
    pub shown: bool,
    pub new: Option<New>,
    /// The task being typed below the list of a plan.
    pub task: String,
    /// The row of a plan that has the buttons, by its line.
    pub at: Option<usize>,
    /// The goal as it is drawn.
    pub goal: Answer,
    /// The plans that have a tab. A place stays that of its plan.
    opened: Vec<PathBuf>,
    /// The texts of the plans, with when their files changed.
    texts: HashMap<PathBuf, (Option<SystemTime>, String)>,
}

impl Panel {
    pub fn new() -> Self {
        Self {
            verify: true,
            ..Self::default()
        }
    }

    pub fn opened(&self, at: usize) -> Option<&Path> {
        self.opened.get(at).map(PathBuf::as_path)
    }

    /// The place of the tab of this plan.
    pub fn open(&mut self, spec: &Path) -> usize {
        let known = self.opened.iter().position(|other| other == spec);
        known.unwrap_or_else(|| {
            self.opened.push(spec.to_path_buf());
            self.opened.len() - 1
        })
    }

    /// The title that a plan has in its text, or the name of its file.
    pub fn title_of(&self, spec: &Path) -> String {
        let text = self.texts.get(spec).map(|(_, text)| text.as_str());
        text.and_then(title).map_or_else(
            || {
                let stem = spec.file_stem().unwrap_or_default();
                stem.to_string_lossy().into_owned()
            },
            str::to_owned,
        )
    }
}

impl App {
    pub(crate) fn spec_text(&mut self, spec: &Path) -> Option<String> {
        let root = self.workspace.as_ref()?.root().to_path_buf();
        let full = root.join(spec);
        let stamp = fs::metadata(&full).and_then(|meta| meta.modified()).ok();
        if let Some((cached, text)) = self.specs.texts.get(spec)
            && *cached == stamp
            && stamp.is_some()
        {
            return Some(text.clone());
        }
        let text = fs::read_to_string(&full).ok()?;
        let kept = (stamp, text.clone());
        self.specs.texts.insert(spec.to_path_buf(), kept);
        Some(text)
    }

    pub(crate) fn write_spec(&mut self, spec: &Path, text: &str) -> bool {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return false;
        };
        if let Some(tab) = self.tabs.iter().find(|tab| tab.relative == spec)
            && (tab.dirty() || tab.saving())
        {
            self.status = t!("specs.save_first", name = name(spec)).into_owned();
            return false;
        }
        if let Err(error) = workspace::write_atomic(&root.join(spec), text.as_bytes()) {
            self.status = format!("{}: {error}", name(spec));
            return false;
        }
        self.specs.texts.remove(spec);
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.relative == spec)
            && let Ok(file) = crate::FileText::from_disk(text.into())
        {
            tab.set_disk_text(file);
        }
        true
    }

    pub(super) fn add_spec_tasks(&mut self, spec: &Path, tasks: &[String]) {
        if let Some(text) = self.spec_text(spec)
            && self.write_spec(spec, &add_tasks(&text, tasks))
        {
            self.status = crate::i18n::plural("specs.added", tasks.len());
        }
    }

    pub(super) fn mark_spec_task(&mut self, task: &TaskRef, done: bool) {
        let Some(text) = self.spec_text(&task.spec) else {
            return;
        };
        let list = self::tasks(&text);
        let line = list
            .iter()
            .find(|item| item.line == task.line && item.text == task.text)
            .or_else(|| list.iter().find(|item| item.text == task.text))
            .map(|item| item.line);
        match line {
            Some(line) => {
                if self.write_spec(&task.spec, &mark(&text, line, done)) && done {
                    self.status = t!("specs.task_done", text = task.text).into_owned();
                }
            }
            None => self.status = t!("specs.task_missing", text = task.text).into_owned(),
        }
    }

    pub(super) fn verification(&self, _task: &TaskRef) -> Option<RunConfig> {
        if !self.specs.verify {
            return None;
        }
        self.workspace.as_ref()?.runs.get(self.task).cloned()
    }

    pub(crate) fn spec_files(&self) -> Vec<PathBuf> {
        let Some(workspace) = &self.workspace else {
            return Vec::new();
        };
        let mut files: Vec<_> = fs::read_dir(workspace.root().join(DIR))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
            .filter_map(|path| Some(Path::new(DIR).join(path.file_name()?)))
            .collect();
        files.sort();
        files
    }

    /// Makes the plan of the dialog and shows it. A plan with the same name is shown as it is.
    pub(crate) fn create_spec(&mut self, new: &New) {
        let title = new.title.trim();
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        if title.is_empty() {
            return;
        }
        let relative = Path::new(DIR).join(file_name(title));
        let full = root.join(&relative);
        if full.exists() {
            self.status = t!("specs.exists", path = relative.display()).into_owned();
        } else if let Err(error) = fs::create_dir_all(root.join(DIR))
            .and_then(|()| workspace::write_atomic(&full, template(title, &new.goal).as_bytes()))
        {
            self.status = error.to_string();
            return;
        }
        self.open_plan(&relative);
    }

    pub(crate) fn open_plan(&mut self, spec: &Path) {
        // The tab has the title of the plan, which is in its text.
        let _ = self.spec_text(spec);
        self.specs.at = None;
        let at = self.specs.open(spec);
        self.show_tool(crate::tools::Tool::Plan(at));
    }

    /// The agent reads the plan and the code, and adds tasks.
    pub(crate) fn plan_with_agent(&mut self, spec: &Path, text: &str, ctx: &Context) {
        self.start_agent(
            t!("specs.plan.label", name = name(spec)).into_owned(),
            plan_prompt(text),
            agent::Access::Read,
            agent::Purpose::Plan(spec.to_path_buf()),
            ctx,
        );
    }

    /// The agent carries out one task in the project itself.
    pub(crate) fn run_spec_task(&mut self, task: TaskRef, text: &str, ctx: &Context) {
        self.start_agent(
            t!("specs.task.label", task = task.text).into_owned(),
            task_prompt(text, &task.text),
            agent::Access::Edit,
            agent::Purpose::Task(task),
            ctx,
        );
    }

    /// Whether the agent is doing this task or the fix loop is checking it.
    pub(crate) fn task_busy(&self, text: &str) -> bool {
        let running = self.agent_job.is_some()
            && self.agent_turns.last().is_some_and(
                |turn| matches!(&turn.purpose, agent::Purpose::Task(task) if task.text == text),
            );
        let verifying = self
            .fix
            .as_ref()
            .and_then(|fix| fix.task.as_ref())
            .is_some_and(|task| task.text == text);
        running || verifying
    }
}

/// A spec task as a background task: its title, request and where it came from.
pub(crate) fn background_item(
    spec: &Path,
    text: &str,
    task: &Task,
) -> (String, String, Option<TaskRef>) {
    (
        task.text.clone(),
        crate::tasks::spec_request(text, &task.text),
        Some(TaskRef {
            spec: spec.to_path_buf(),
            line: task.line,
            text: task.text.clone(),
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = "# Rabaty\n\n## Cel\n\nRabat w koszyku.\n\n## Zadania\n\n- [x] Model rabatu\n- [ ] Suma koszyka\n  - [ ] Wcięte zadanie\n- [?] nie zadanie\n\n## Notatki\n\nkoniec\n";

    #[test]
    fn marking_an_open_spec_keeps_its_disk_snapshot_current() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = dunce::canonicalize(temp.path())?;
        let file = root.join("spec.md");
        std::fs::write(&file, "## Tasks\r\n- [ ] test\r\n")?;
        let ctx = egui::Context::default();
        let mut app = crate::App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(&root, &ctx);
        app.open_tab(&file);
        let task = super::TaskRef {
            spec: "spec.md".into(),
            line: 1,
            text: "test".into(),
        };
        app.mark_spec_task(&task, true);
        assert_eq!(app.tabs[0].text, "## Tasks\n- [x] test\n");
        app.tabs[0].text.push_str("notes\n");
        app.tabs[0].changes += 1;
        app.save(&ctx);
        assert_eq!(
            std::fs::read_to_string(file)?,
            "## Tasks\r\n- [x] test\r\nnotes\r\n"
        );
        assert!(!app.tabs[0].dirty());
        Ok(())
    }

    #[test]
    fn checklist_items_are_tasks() {
        let list = tasks(SPEC);
        assert_eq!(list.len(), 3);
        assert_eq!(
            list[0],
            Task {
                line: 8,
                done: true,
                text: "Model rabatu".into()
            }
        );
        assert!(!list[1].done && list[2].text == "Wcięte zadanie");
    }

    #[test]
    fn marking_changes_only_that_line() {
        let done = mark(SPEC, 9, true);
        assert!(done.contains("- [x] Suma koszyka"));
        assert!(done.contains("- [ ] Wcięte zadanie"));
        let undone = mark(&done, 8, false);
        assert!(undone.contains("- [ ] Model rabatu"));
        assert_eq!(mark("- [X] A\n", 0, false), "- [ ] A\n");
    }

    #[test]
    fn new_tasks_go_to_the_end_of_the_tasks_section() {
        let result = add_tasks(SPEC, &["Testy rabatu".into()]);
        assert!(result.contains("- [?] nie zadanie\n- [ ] Testy rabatu\n\n## Notatki"));
        let empty = add_tasks(&template("Nowa", ""), &["Pierwsze".into()]);
        assert!(empty.ends_with("## Tasks\n\n- [ ] Pierwsze\n"));
        let missing = add_tasks("# Bez sekcji\n", &["A".into()]);
        assert_eq!(missing, "# Bez sekcji\n\n## Tasks\n\n- [ ] A\n");
    }

    #[test]
    fn a_task_moves_with_what_is_below_it() {
        let text = "## Tasks\n\n- [ ] A\n  - [ ] a\n- [ ] B\n- [x] C\n\nEnd\n";
        assert_eq!(
            move_task(text, 2, None),
            "## Tasks\n\n- [ ] B\n- [x] C\n- [ ] A\n  - [ ] a\n\nEnd\n"
        );
        assert_eq!(
            move_task(text, 5, Some(2)),
            "## Tasks\n\n- [x] C\n- [ ] A\n  - [ ] a\n- [ ] B\n\nEnd\n"
        );
        assert_eq!(move_task(text, 2, Some(4)), text, "it is there already");
        assert_eq!(
            move_task("- [ ] A\n- [ ] B", 1, Some(0)),
            "- [ ] B\n- [ ] A"
        );
        assert_eq!(remove(text, 2), "## Tasks\n\n- [ ] B\n- [x] C\n\nEnd\n");
    }

    #[test]
    fn the_title_and_the_goal_are_read_from_the_text() {
        assert_eq!(title(SPEC), Some("Rabaty"));
        assert_eq!(goal(SPEC), "Rabat w koszyku.");
        assert_eq!(goal("# Only a title\n"), "");
        let new = template("Cart", "Count it.\n");
        assert_eq!((title(&new), &*goal(&new)), (Some("Cart"), "Count it."));
    }

    #[test]
    fn both_task_headings_are_recognized() {
        let english = SPEC.replace("## Zadania", "## Tasks");
        let result = add_tasks(&english, &["Nowe".into()]);
        assert!(result.contains("- [?] nie zadanie\n- [ ] Nowe\n\n## Notatki"));
        assert!(!result.contains("## Zadania"));
        assert_eq!(result.matches("## Tasks").count(), 1);
        let polish = add_tasks("## zadania\n\n- [ ] A\n", &["B".into()]);
        assert_eq!(polish, "## zadania\n\n- [ ] A\n- [ ] B\n");
    }

    #[test]
    fn spec_names_become_file_names() {
        assert_eq!(file_name("Rabaty w koszyku!"), "rabaty-w-koszyku.md");
        assert_eq!(file_name("  "), "spec.md");
    }
}
