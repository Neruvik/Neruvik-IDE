use super::{
    App, BTreeMap, Context, Job, Path, PathBuf, RichText, Ui, caption, pal, tools, workspace,
};
use workspace::RunConfig;

/// The name a template is shown and saved under; only the blank one is translated.
fn template_name(name: &str) -> String {
    if name == "Custom" {
        t!("runs.template.custom").into_owned()
    } else {
        name.to_owned()
    }
}

pub const TEMPLATES: &[(&str, &str, &str, &str)] = &[
    ("PHPUnit", "php", "vendor/bin/phpunit", "."),
    ("Symfony Console", "php", "bin/console", "."),
    ("Cargo", "cargo", "test", "."),
    ("Pytest", "python", "-m pytest", "."),
    ("npm", "npm", "run test", "."),
    ("Go", "go", "test ./...", "."),
    ("Make", "make", "test", "."),
    ("Custom", "", "", "."),
];

/// A one-off script run. Prefix the project path so even "-c.py" is a file, not a flag.
pub(super) fn script(path: &Path) -> Option<RunConfig> {
    if !path
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    let program = match path.extension()?.to_str()? {
        "php" => "php",
        "js" | "mjs" | "cjs" => "node",
        "py" if cfg!(windows) => "python",
        "py" => "python3",
        "rb" => "ruby",
        "sh" if cfg!(unix) => "sh",
        _ => return None,
    };
    let name = path.to_str()?;
    Some(RunConfig {
        name: name.into(),
        program: program.into(),
        args: quote(&format!("./{name}")),
        directory: ".".into(),
        ..RunConfig::default()
    })
}

pub fn from_task(root: &Path, task: &workspace::Task) -> RunConfig {
    let mut parts = task.args.iter().map(|arg| quote(&arg.to_string_lossy()));
    let directory = task
        .directory
        .strip_prefix(root)
        .ok()
        .filter(|relative| !relative.as_os_str().is_empty())
        .map_or_else(|| ".".into(), |relative| relative.display().to_string());
    RunConfig {
        name: task.label.clone(),
        program: parts.next().unwrap_or_default(),
        args: parts.collect::<Vec<_>>().join(" "),
        directory,
        ..RunConfig::default()
    }
}

pub fn configurations(
    root: &Path,
    plugins: &[(&'static workspace::Plugin, PathBuf)],
    settings: &workspace::Settings,
) -> Vec<RunConfig> {
    if settings.run_configurations.is_empty() {
        workspace::tasks(root, plugins, settings)
            .iter()
            .map(|task| from_task(root, task))
            .collect()
    } else {
        settings.run_configurations.clone()
    }
}

pub fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"', '\'', '\\']) {
        return arg.into();
    }
    format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn split_args(text: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(next @ ('"' | '\\')) => current.push(next),
                            Some(next) => {
                                current.push('\\');
                                current.push(next);
                            }
                            None => return Err(t!("runs.error.unclosed_quote").into_owned()),
                        },
                        Some(other) => current.push(other),
                        None => return Err(t!("runs.error.unclosed_quote").into_owned()),
                    }
                }
            }
            '\'' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(other) => current.push(other),
                        None => return Err(t!("runs.error.unclosed_apostrophe").into_owned()),
                    }
                }
            }
            c if c.is_whitespace() => {
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                started = true;
                current.push(c);
            }
        }
    }
    if started {
        args.push(current);
    }
    Ok(args)
}

pub fn parse_variables(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut variables = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let valid = line.split_once('=').filter(|(key, _)| {
            let key = key.trim();
            key.chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        let Some((key, value)) = valid else {
            return Err(t!("runs.error.variable_line", line = index + 1).into_owned());
        };
        variables.insert(key.trim().to_owned(), value.trim().to_owned());
    }
    Ok(variables)
}

pub fn make_targets(root: &Path) -> Vec<String> {
    crate::make::targets(root)
        .into_iter()
        .map(|target| target.name)
        .collect()
}

pub fn validate(configs: &[RunConfig]) -> Result<(), (usize, String)> {
    for (index, config) in configs.iter().enumerate() {
        let fail = |message: String| Err((index, message));
        if config.name.trim().is_empty() {
            return fail(t!("runs.error.name_required").into_owned());
        }
        if configs[..index]
            .iter()
            .any(|other| other.name.trim() == config.name.trim())
        {
            return fail(t!("runs.error.name_duplicate", name = config.name.trim()).into_owned());
        }
        if config.program.trim().is_empty() {
            return fail(t!("runs.error.program_required").into_owned());
        }
        if let Err(message) = split_args(&config.args) {
            return fail(message);
        }
        if let Err(message) = parse_variables(&config.variables) {
            return fail(message);
        }
    }
    Ok(())
}

pub fn launch(
    root: &Path,
    config: &RunConfig,
    environment: &BTreeMap<String, String>,
    ctx: &Context,
) -> Result<Job, String> {
    let args = split_args(&config.args)?;
    let mut variables = environment.clone();
    variables.extend(parse_variables(&config.variables)?);
    let relative = Path::new(config.directory.trim());
    if relative.is_absolute()
        || relative.components().any(|part| {
            !matches!(
                part,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
    {
        return Err(t!("runs.error.directory_relative").into_owned());
    }
    let directory = root.join(relative);
    if !directory.is_dir() {
        return Err(t!(
            "runs.error.directory_missing",
            directory = config.directory.trim()
        )
        .into_owned());
    }
    let mut steps = Vec::new();
    let before = config.before.trim();
    if before.starts_with('-') {
        return Err(t!("runs.error.make_dash").into_owned());
    }
    if !before.is_empty() {
        let mut make = workspace::tool("make");
        make.arg(before).current_dir(root).envs(&variables);
        steps.push((Some(format!("make {before}")), make));
    }
    let program = config.program.trim();
    let mut command = workspace::tool(program);
    command.args(&args).current_dir(&directory).envs(&variables);
    let line = std::iter::once(program.to_owned())
        .chain(args.iter().map(|arg| quote(arg)))
        .collect::<Vec<_>>()
        .join(" ");
    steps.push((Some(line), command));
    Ok(workspace::run_steps(steps, None, ctx))
}

pub struct Editor {
    pub drafts: Vec<RunConfig>,
    pub saved: Vec<RunConfig>,
    pub selected: usize,
    pub error: Option<String>,
    targets: Vec<String>,
}

fn unique_name(configs: &[RunConfig], base: &str) -> String {
    let fallback = t!("runs.new_name");
    let base = if base.trim().is_empty() {
        &*fallback
    } else {
        base.trim()
    };
    // Among len + 1 candidates at least one is free.
    (1..=configs.len() + 1)
        .map(|n| {
            if n == 1 {
                base.to_owned()
            } else {
                format!("{base} {n}")
            }
        })
        .find(|name| configs.iter().all(|config| &config.name != name))
        .unwrap_or_default()
}

impl App {
    pub(super) fn open_run_editor(&mut self) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        self.run_editor = Some(Editor {
            drafts: workspace.runs.clone(),
            saved: workspace.runs.clone(),
            selected: self.task.min(workspace.runs.len().saturating_sub(1)),
            error: None,
            targets: make_targets(workspace.root()),
        });
        self.show_tool(tools::Tool::Runs);
    }

    pub(super) fn save_run_configurations(&mut self) -> Result<(), String> {
        let (Some(workspace), Some(editor)) = (&mut self.workspace, &mut self.run_editor) else {
            return Ok(());
        };
        if let Err((index, message)) = validate(&editor.drafts) {
            editor.selected = index;
            return Err(message);
        }
        let current = workspace
            .runs
            .get(self.task)
            .map(|config| config.name.clone());
        workspace.settings.run_configurations = editor.drafts.clone();
        workspace::write_json(
            &workspace.root().join(".neruvik/config.json"),
            &workspace.settings,
        )
        .map_err(|error| error.to_string())?;
        workspace.runs = editor.drafts.clone();
        editor.saved = editor.drafts.clone();
        self.task = current
            .and_then(|name| workspace.runs.iter().position(|config| config.name == name))
            .unwrap_or(editor.selected.min(workspace.runs.len().saturating_sub(1)));
        self.persist_session();
        self.status = t!("runs.status.saved").into_owned();
        Ok(())
    }

    pub(super) fn run_editor_window(&mut self, ctx: &Context) {
        if self.run_editor.is_none() {
            return;
        }
        let Some(window) = self.tool_window(tools::Tool::Runs) else {
            return;
        };
        let mut action = None;
        window.show(ctx, |ui| {
            let Some(editor) = &mut self.run_editor else {
                return;
            };
            editor.body(ui);
            ui.add_space(8.0);
            ui.separator();
            action = editor.footer(ui);
        });
        match action {
            Some(Footer::Save) => {
                let result = self.save_run_configurations();
                if let Some(editor) = &mut self.run_editor {
                    editor.error = result.err();
                }
            }
            Some(Footer::Close) => self.run_editor = None,
            None => {}
        }
    }
}

enum Footer {
    Save,
    Close,
}

impl Editor {
    fn body(&mut self, ui: &mut Ui) {
        let width = ui.available_width();
        let narrow = width < 620.0;
        let layout = if narrow {
            egui::Layout::top_down(egui::Align::Min)
        } else {
            egui::Layout::left_to_right(egui::Align::TOP)
        };
        egui::ScrollArea::vertical()
            .id_salt("run-form-scroll")
            .max_height((ui.available_height() - 55.0).max(100.0))
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(egui::vec2(width, 300.0), layout, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(if narrow { width } else { 210.0 });
                        self.list(ui, if narrow { 100.0 } else { 230.0 });
                    });
                    ui.separator();
                    ui.vertical(|ui| match self.drafts.get_mut(self.selected) {
                        Some(config) => {
                            let reserved = if narrow { 16.0 } else { 390.0 };
                            let field_width = (width - reserved).clamp(100.0, 390.0);
                            config_form(ui, config, &self.targets, field_width, narrow);
                        }
                        None => {
                            ui.label(RichText::new(t!("runs.editor.add_hint")).color(pal().muted));
                        }
                    });
                });
            });
    }

    /// The configurations to pick from, and New, Duplicate and Delete below them.
    fn list(&mut self, ui: &mut Ui, max_height: f32) {
        caption(ui, &t!("runs.editor.caption"));
        egui::ScrollArea::vertical()
            .id_salt("run-list")
            .max_height(max_height)
            .show(ui, |ui| {
                for (index, config) in self.drafts.iter().enumerate() {
                    let label = if config.name.trim().is_empty() {
                        t!("runs.editor.unnamed")
                    } else {
                        config.name.as_str().into()
                    };
                    if ui
                        .add_sized(
                            [ui.available_width(), 24.0],
                            egui::Button::selectable(self.selected == index, label),
                        )
                        .clicked()
                    {
                        self.selected = index;
                    }
                }
                if self.drafts.is_empty() {
                    ui.label(RichText::new(t!("runs.editor.empty")).color(pal().muted));
                }
            });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.menu_button(t!("runs.editor.new"), |ui| {
                for (name, program, args, directory) in TEMPLATES {
                    let name = template_name(name);
                    if ui.button(&name).clicked() {
                        let config = RunConfig {
                            name: unique_name(&self.drafts, &name),
                            program: (*program).into(),
                            args: (*args).into(),
                            directory: (*directory).into(),
                            ..RunConfig::default()
                        };
                        self.drafts.push(config);
                        self.selected = self.drafts.len() - 1;
                        ui.close();
                    }
                }
            });
            let selected = self.drafts.get(self.selected).cloned();
            if ui
                .add_enabled(
                    selected.is_some(),
                    egui::Button::new(t!("runs.editor.duplicate")),
                )
                .clicked()
                && let Some(mut copy) = selected.clone()
            {
                copy.name = unique_name(&self.drafts, &copy.name);
                self.drafts.insert(self.selected + 1, copy);
                self.selected += 1;
            }
            if ui
                .add_enabled(
                    selected.is_some(),
                    egui::Button::new(t!("runs.editor.delete")),
                )
                .clicked()
            {
                self.drafts.remove(self.selected);
                self.selected = self.selected.min(self.drafts.len().saturating_sub(1));
            }
        });
    }

    /// Where the configurations are saved, or an error; Save and Close on the right.
    fn footer(&self, ui: &mut Ui) -> Option<Footer> {
        let mut action = None;
        ui.horizontal(|ui| {
            let dirty = self.drafts != self.saved;
            if let Some(error) = &self.error {
                ui.label(RichText::new(error).color(pal().error));
            } else if dirty {
                ui.label(RichText::new(t!("runs.editor.unsaved")).color(pal().amber));
            } else {
                ui.label(
                    RichText::new(t!("runs.editor.saved_in"))
                        .size(11.0)
                        .color(pal().muted),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        dirty,
                        crate::theme::primary(egui::Button::new(t!("common.save"))),
                    )
                    .clicked()
                {
                    action = Some(Footer::Save);
                }
                if ui
                    .button(if dirty {
                        t!("runs.editor.discard")
                    } else {
                        t!("common.close")
                    })
                    .clicked()
                {
                    action = Some(Footer::Close);
                }
            });
        });
        action
    }
}

fn config_form(ui: &mut Ui, config: &mut RunConfig, targets: &[String], width: f32, narrow: bool) {
    egui::Grid::new("run-form")
        .num_columns(if narrow { 1 } else { 2 })
        .spacing([12.0, 8.0])
        .show(ui, |ui| {
            // TextEdit's desired width excludes its horizontal padding.
            let text_width = width - 18.0;
            let label_row = |ui: &mut Ui, text: std::borrow::Cow<'_, str>| {
                ui.label(text);
                if narrow {
                    ui.end_row();
                }
            };
            label_row(ui, t!("runs.form.name"));
            ui.add(crate::theme::input(&mut config.name).desired_width(text_width));
            ui.end_row();
            for (label, field, hint) in [
                (t!("runs.form.program"), &mut config.program, "php"),
                (
                    t!("runs.form.args"),
                    &mut config.args,
                    "bin/phpunit --filter Search",
                ),
                (t!("runs.form.directory"), &mut config.directory, "."),
            ] {
                label_row(ui, label);
                ui.add(
                    crate::theme::input(field)
                        .font(egui::TextStyle::Monospace)
                        .hint_text(hint)
                        .desired_width(text_width),
                );
                ui.end_row();
            }
            label_row(ui, t!("runs.form.variables"));
            ui.add(
                crate::theme::textarea(&mut config.variables)
                    .font(egui::TextStyle::Monospace)
                    .hint_text(t!("runs.form.variables.hint"))
                    .desired_rows(3)
                    .desired_width(text_width),
            )
            .on_hover_text(t!("runs.form.variables.tooltip"));
            ui.end_row();
            label_row(ui, t!("runs.form.before"));
            before_picker(ui, &mut config.before, targets, width);
            ui.end_row();
        });
}

/// The Make target to run first, keeping a target the Makefile no longer has.
fn before_picker(ui: &mut Ui, before: &mut String, targets: &[String], width: f32) {
    egui::ComboBox::from_id_salt("run-before")
        .width(width)
        .selected_text(if before.is_empty() {
            t!("runs.form.no_make_target").into_owned()
        } else {
            format!("make {before}")
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(before, String::new(), t!("runs.form.no_make_target"));
            for target in targets {
                ui.selectable_value(before, target.clone(), format!("make {target}"));
            }
            if !before.is_empty() && !targets.contains(before) {
                let missing = before.clone();
                ui.selectable_value(
                    before,
                    missing.clone(),
                    t!("runs.form.missing_target", target = missing),
                );
            }
        });
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use std::{fs, io};

    fn config(name: &str, program: &str, args: &str) -> RunConfig {
        RunConfig {
            name: name.into(),
            program: program.into(),
            args: args.into(),
            directory: ".".into(),
            ..RunConfig::default()
        }
    }

    #[test]
    fn script_targets_keep_the_path_in_one_argument() -> Result<(), String> {
        for (file, program) in [("-x.php", "php"), ("src/a b's.js", "node")] {
            let config = script(Path::new(file)).expect("supported script");
            assert_eq!(config.program, program);
            assert_eq!(split_args(&config.args)?, [format!("./{file}")]);
        }
        for file in ["../outside.py", "image.png", "main.rs"] {
            assert!(script(Path::new(file)).is_none());
        }
        Ok(())
    }

    #[test]
    fn launch_refuses_directories_outside_the_project_and_option_targets() {
        let root = std::env::temp_dir();
        let ctx = Context::default();
        for directory in ["..", "a/../../b", "/etc"] {
            let mut run = config("x", "true", "");
            run.directory = directory.into();
            assert!(
                launch(&root, &run, &BTreeMap::new(), &ctx).is_err(),
                "{directory}"
            );
        }
        let mut run = config("x", "true", "");
        run.before = "-f/etc/passwd".into();
        assert!(launch(&root, &run, &BTreeMap::new(), &ctx).is_err());
    }

    #[test]
    fn arguments_split_like_a_shell() {
        assert_eq!(
            split_args(r#"test --filter "Product Search" 'a b' x\y"#).unwrap(),
            ["test", "--filter", "Product Search", "a b", r"x\y"]
        );
        assert_eq!(split_args(r#""" a"#).unwrap(), ["", "a"]);
        assert!(split_args("\"open").is_err());
    }

    #[test]
    fn variables_and_validation_report_the_problem() {
        assert_eq!(
            parse_variables("APP_ENV=test\n# komentarz\n\nURL = http://x?a=b\n").unwrap(),
            BTreeMap::from([
                ("APP_ENV".to_owned(), "test".to_owned()),
                ("URL".to_owned(), "http://x?a=b".to_owned()),
            ])
        );
        assert!(parse_variables("1BAD=x").is_err());
        assert!(parse_variables("missing").is_err());
        let configs = [config("A", "php", ""), config("A", "go", "")];
        assert_eq!(validate(&configs).unwrap_err().0, 1);
        assert_eq!(validate(&[config("", "php", "")]).unwrap_err().0, 0);
        assert_eq!(validate(&[config("A", " ", "")]).unwrap_err().0, 0);
        assert!(validate(&[config("A", "php", "bin/phpunit")]).is_ok());
    }

    #[test]
    fn editor_saves_valid_configurations_to_the_project() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("Cargo.toml"), "[package]\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(root, &ctx);
        editor.open_run_editor();
        let drafts = &mut editor.run_editor.as_mut().unwrap().drafts;
        assert_eq!(drafts.len(), 1);
        drafts.push(config("", "make", "test"));
        assert!(editor.save_run_configurations().is_err());
        assert_eq!(editor.run_editor.as_ref().unwrap().selected, 1);
        let settings: workspace::Settings =
            workspace::read_json(&root.join(".neruvik/config.json"))?;
        assert!(
            settings.run_configurations.is_empty(),
            "{:?}",
            settings.run_configurations
        );

        editor.run_editor.as_mut().unwrap().drafts[1].name = "Make test".into();
        editor.save_run_configurations().unwrap();
        let settings: workspace::Settings =
            workspace::read_json(&root.join(".neruvik/config.json"))?;
        let names: Vec<_> = settings
            .run_configurations
            .iter()
            .map(|config| config.name.as_str())
            .collect();
        assert_eq!(names, ["Cargo · Tests", "Make test"]);
        assert_eq!(editor.workspace.as_ref().unwrap().runs.len(), 2);
        Ok(())
    }

    #[test]
    fn makefile_targets_skip_variables_and_special_rules() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(
            temp.path().join("Makefile"),
            ".PHONY: test\nCC := gcc\nX = 1\nbuild: deps\n\tcc\ntest lint:\n%.o: %.c\n# note:\n",
        )
        .unwrap();
        assert_eq!(make_targets(temp.path()), ["build", "test", "lint"]);
    }

    #[test]
    fn detected_tasks_become_starting_configurations() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("Cargo.toml"), "[package]\n").unwrap();
        let mut settings = workspace::Settings::default();
        let configs = configurations(root, &[], &settings);
        assert_eq!(configs, [config("Cargo · Tests", "cargo", "test")]);
        settings.run_configurations = vec![config("Own", "make", "build")];
        assert_eq!(configurations(root, &[], &settings)[0].name, "Own");
    }

    #[test]
    fn launch_runs_the_make_target_first_with_variables() {
        if workspace::tool("make").arg("--version").output().is_err() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("Makefile"), "prepare:\n\t@echo prepared\n").unwrap();
        fs::create_dir(root.join("sub")).unwrap();
        let mut run = config("Show", "sh", "-c 'echo $STAGE:$OWN:$(basename $PWD)'");
        if cfg!(windows) {
            run = config("Show", "cmd.exe", "/C echo %STAGE%:%OWN%:%CD%");
        }
        run.directory = "sub".into();
        run.variables = "OWN=mine".into();
        run.before = "prepare".into();
        let environment = BTreeMap::from([("STAGE".to_owned(), "local".to_owned())]);
        let job = launch(root, &run, &environment, &Context::default()).unwrap();
        let mut output = String::new();
        let status = loop {
            match job.events.recv_timeout(Duration::from_secs(10)).unwrap() {
                workspace::JobEvent::Output(text) => output.push_str(&text),
                workspace::JobEvent::Done(status) => break status,
            }
        };
        assert!(status.success(), "{status}: {output}");
        let prepared = output.find("prepared").expect("make output");
        let shown = output.find("local:mine:").expect("program output");
        assert!(prepared < shown, "{output}");
        assert!(output.contains("› make prepare"), "{output}");

        run.before = "missing".into();
        let job = launch(root, &run, &environment, &Context::default()).unwrap();
        let mut output = String::new();
        let status = loop {
            match job.events.recv_timeout(Duration::from_secs(10)).unwrap() {
                workspace::JobEvent::Output(text) => output.push_str(&text),
                workspace::JobEvent::Done(status) => break status,
            }
        };
        assert!(!status.success(), "{status}");
        assert!(!output.contains("local:mine:"), "{output}");
    }
}
