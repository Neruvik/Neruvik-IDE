use super::{
    App, Context, Key, Path, PathBuf, RichText, RunConfig, Ui, agent, caption, chrome, fs, name,
    pal, workspace,
};
use crate::button::{ActionButton, IconButton};
use crate::checkbox::Checkbox;
use crate::empty_state::{EmptyState, open_project};
use crate::text_field::TextField;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use std::time::SystemTime;

const DIR: &str = ".neruvik/specs";
/// The heading of the tasks section, in either interface language, as it is parsed.
const HEADINGS: [&str; 2] = ["## Tasks", "## Zadania"];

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

pub fn template(title: &str) -> String {
    t!("specs.template", title = title).into_owned()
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

#[derive(Default)]
pub struct Panel {
    pub selected: Option<PathBuf>,
    pub verify: bool,
    title: String,
    cache: Option<(PathBuf, Option<SystemTime>, String)>,
}

impl Panel {
    pub fn new() -> Self {
        Self {
            verify: true,
            ..Self::default()
        }
    }
}

impl App {
    fn spec_text(&mut self, spec: &Path) -> Option<String> {
        let root = self.workspace.as_ref()?.root().to_path_buf();
        let full = root.join(spec);
        let stamp = fs::metadata(&full).and_then(|meta| meta.modified()).ok();
        if let Some((path, cached, text)) = &self.specs.cache
            && path == spec
            && *cached == stamp
            && stamp.is_some()
        {
            return Some(text.clone());
        }
        let text = fs::read_to_string(&full).ok()?;
        self.specs.cache = Some((spec.to_path_buf(), stamp, text.clone()));
        Some(text)
    }

    fn write_spec(&mut self, spec: &Path, text: &str) -> bool {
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
        self.specs.cache = None;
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
            self.status = format!("Dodano zadania: {}", tasks.len());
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

    fn spec_files(&self) -> Vec<PathBuf> {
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

    fn create_spec(&mut self) {
        let title = self.specs.title.trim().to_owned();
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        if title.is_empty() {
            return;
        }
        let relative = Path::new(DIR).join(file_name(&title));
        let full = root.join(&relative);
        if full.exists() {
            self.status = t!("specs.exists", path = relative.display()).into_owned();
        } else if let Err(error) = fs::create_dir_all(root.join(DIR))
            .and_then(|()| workspace::write_atomic(&full, template(&title).as_bytes()))
        {
            self.status = error.to_string();
            return;
        }
        self.specs.title.clear();
        self.specs.selected = Some(relative.clone());
        self.open_tab(&relative);
    }

    pub(super) fn specs_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        self.sidebar_header(ui, crate::Sidebar::Specs, &t!("specs.panel.title"));
        if self.workspace.is_none() {
            if open_project(ui) {
                self.pick_project(ui.ctx());
            }
            return;
        }
        self.background_tasks(ui, ctx);
        ui.add_space(8.0);
        self.new_spec_form(ui);
        ui.add_space(8.0);
        let Some(spec) = self.spec_list(ui) else {
            return;
        };
        let Some(text) = self.spec_text(&spec) else {
            return;
        };
        let list = tasks(&text);
        let idle = self.agent_job.is_none() && self.fix.is_none();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui
                .add(ActionButton::secondary(t!("specs.edit")).toolbar())
                .clicked()
            {
                self.open_tab(&spec);
            }
            if ui
                .add_enabled(idle, ActionButton::secondary(t!("specs.plan")).toolbar())
                .on_hover_text(t!("specs.plan.tooltip"))
                .clicked()
            {
                self.start_agent(
                    t!("specs.plan.label", name = name(&spec)).into_owned(),
                    plan_prompt(&text),
                    agent::Access::Read,
                    agent::Purpose::Plan(spec.clone()),
                    ctx,
                );
            }
            let open = list.iter().filter(|task| !task.done).count();
            if ui
                .add_enabled(
                    open > 0,
                    ActionButton::secondary(t!("specs.all_background")).toolbar(),
                )
                .on_hover_text(t!("specs.all_background.tooltip"))
                .clicked()
            {
                let all = list
                    .iter()
                    .filter(|task| !task.done)
                    .map(|task| background_item(&spec, &text, task))
                    .collect();
                self.queue_tasks(all);
            }
        });
        self.verify_option(ui);
        ui.add_space(6.0);
        caption(
            ui,
            &t!(
                "specs.tasks.caption",
                done = list.iter().filter(|task| task.done).count(),
                total = list.len()
            ),
        );
        if list.is_empty() {
            ui.label(
                RichText::new(t!("specs.tasks.empty"))
                    .color(pal().muted)
                    .size(text::SMALL),
            );
        }
        let mut click = None;
        egui::ScrollArea::vertical()
            .id_salt("spec-tasks")
            .show(ui, |ui| {
                for task in &list {
                    let working = self.task_busy(&task.text);
                    let background = self.tasks.has(&TaskRef {
                        spec: spec.clone(),
                        line: task.line,
                        text: task.text.clone(),
                    });
                    if let Some(clicked) = task_row(ui, task, working || background, idle) {
                        click = Some((task, clicked));
                    }
                    ui.add_space(3.0);
                }
            });
        let Some((task, click)) = click else {
            return;
        };
        let reference = TaskRef {
            spec,
            line: task.line,
            text: task.text.clone(),
        };
        match click {
            TaskClick::Mark(done) => self.mark_spec_task(&reference, done),
            TaskClick::Execute => {
                self.start_agent(
                    t!("specs.task.label", task = task.text).into_owned(),
                    task_prompt(&text, &task.text),
                    agent::Access::Edit,
                    agent::Purpose::Task(reference),
                    ctx,
                );
            }
            TaskClick::Background => {
                let item = background_item(&reference.spec, &text, task);
                self.queue_tasks(vec![item]);
            }
        }
    }

    fn new_spec_form(&mut self, ui: &mut Ui) {
        ui.label(
            RichText::new(t!("specs.new.intro"))
                .color(pal().muted)
                .size(text::SMALL),
        );
        ui.add_space(6.0);
        let input = ui.add(TextField::new(&mut self.specs.title).hint(t!("specs.new.hint")));
        let submit = input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        let named = !self.specs.title.trim().is_empty();
        if (ui
            .add_enabled(
                named,
                ActionButton::primary(t!("specs.new.button")).toolbar(),
            )
            .clicked()
            || submit)
            && named
        {
            self.create_spec();
        }
    }

    /// The specs in .neruvik/specs to pick from; the selected one.
    fn spec_list(&mut self, ui: &mut Ui) -> Option<PathBuf> {
        let files = self.spec_files();
        if files.is_empty() {
            EmptyState::new(MenuIcon::List, t!("specs.list.empty"))
                .inline()
                .show(ui);
            return None;
        }
        if self
            .specs
            .selected
            .as_ref()
            .is_none_or(|selected| !files.contains(selected))
        {
            self.specs.selected = files.first().cloned();
        }
        let style = chrome::TreeStyle {
            atlas: self.icon_atlas.as_ref(),
            depth: 0,
        };
        let mut pick = None;
        for file in &files {
            let selected = self.specs.selected.as_ref() == Some(file);
            if style.file(ui, file, &name(file), selected, None).clicked() {
                pick = Some(file.clone());
            }
        }
        if let Some(file) = pick {
            self.specs.selected = Some(file);
        }
        self.specs.selected.clone()
    }

    /// Whether tasks are checked with the current run configuration, when there is one.
    fn verify_option(&mut self, ui: &mut Ui) {
        let run = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.runs.get(self.task))
            .map(|config| config.name.clone());
        match &run {
            Some(run) => {
                ui.add(Checkbox::new(
                    &mut self.specs.verify,
                    t!("specs.verify", run = run),
                ))
                .on_hover_text(t!("specs.verify.tooltip"));
            }
            None => {
                ui.label(
                    RichText::new(t!("specs.verify.none"))
                        .color(pal().muted)
                        .size(text::SMALL),
                );
            }
        }
    }

    /// Whether the agent is doing this task or the fix loop is checking it.
    fn task_busy(&self, text: &str) -> bool {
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

enum TaskClick {
    Mark(bool),
    Execute,
    /// In its own worktree, next to other tasks.
    Background,
}

/// A spec task as a background task: its title, request and where it came from.
fn background_item(spec: &Path, text: &str, task: &Task) -> (String, String, Option<TaskRef>) {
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

/// A task with its checkbox, and a run button or a spinner while it is worked on.
fn task_row(ui: &mut Ui, task: &Task, working: bool, idle: bool) -> Option<TaskClick> {
    let mut click = None;
    ui.horizontal_top(|ui| {
        let mut done = task.done;
        if ui
            .add(Checkbox::without_text(&mut done, &task.text))
            .changed()
        {
            click = Some(TaskClick::Mark(done));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            if working {
                ui.spinner();
            } else if !task.done
                && ui
                    .add(
                        IconButton::run(t!("specs.task.execute.tooltip"))
                            .row()
                            .enabled(idle),
                    )
                    .clicked()
            {
                click = Some(TaskClick::Execute);
            }
            if !working
                && !task.done
                && ui
                    .add(
                        IconButton::new(
                            MenuIcon::PlayInBackground,
                            t!("specs.task.background.tooltip"),
                        )
                        .row(),
                    )
                    .clicked()
            {
                click = Some(TaskClick::Background);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                let mut label = RichText::new(&task.text).size(text::SMALL);
                if task.done {
                    label = label.color(pal().muted).strikethrough();
                }
                ui.add(egui::Label::new(label).wrap());
            });
        });
    });
    click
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
        let empty = add_tasks(&template("Nowa"), &["Pierwsze".into()]);
        assert!(empty.ends_with("## Tasks\n\n- [ ] Pierwsze\n"));
        let missing = add_tasks("# Bez sekcji\n", &["A".into()]);
        assert_eq!(missing, "# Bez sekcji\n\n## Tasks\n\n- [ ] A\n");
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
