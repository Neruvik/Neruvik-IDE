use super::*;
use workspace::RunConfig;

pub const TEMPLATES: &[(&str, &str, &str, &str)] = &[
    ("PHPUnit", "php", "vendor/bin/phpunit", "."),
    ("Symfony Console", "php", "bin/console", "."),
    ("Cargo", "cargo", "test", "."),
    ("Pytest", "python", "-m pytest", "."),
    ("npm", "npm", "run test", "."),
    ("Go", "go", "test ./...", "."),
    ("Make", "make", "test", "."),
    ("Własna", "", "", "."),
];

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

fn quote(arg: &str) -> String {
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
                            None => return Err("Niezamknięty cudzysłów w argumentach".into()),
                        },
                        Some(other) => current.push(other),
                        None => return Err("Niezamknięty cudzysłów w argumentach".into()),
                    }
                }
            }
            '\'' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(other) => current.push(other),
                        None => return Err("Niezamknięty apostrof w argumentach".into()),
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
            return Err(format!(
                "Wiersz {} zmiennych: wpisz NAZWA=wartość",
                index + 1
            ));
        };
        variables.insert(key.trim().to_owned(), value.trim().to_owned());
    }
    Ok(variables)
}

pub fn make_targets(root: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(root.join("Makefile")) else {
        return Vec::new();
    };
    let mut targets = Vec::new();
    for line in text.lines() {
        if line.starts_with(['\t', ' ', '#', '.']) {
            continue;
        }
        let Some((head, rest)) = line.split_once(':') else {
            continue;
        };
        if rest.starts_with('=') || head.contains(['=', '$', '%']) {
            continue;
        }
        for name in head.split_whitespace() {
            if !targets.iter().any(|target| target == name) {
                targets.push(name.to_owned());
            }
        }
    }
    targets
}

pub fn validate(configs: &[RunConfig]) -> Result<(), (usize, String)> {
    for (index, config) in configs.iter().enumerate() {
        let fail = |message: String| Err((index, message));
        if config.name.trim().is_empty() {
            return fail("Podaj nazwę konfiguracji".into());
        }
        if configs[..index]
            .iter()
            .any(|other| other.name.trim() == config.name.trim())
        {
            return fail(format!("Nazwa „{}” się powtarza", config.name.trim()));
        }
        if config.program.trim().is_empty() {
            return fail("Podaj program lub interpreter".into());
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
    let directory = root.join(config.directory.trim());
    if !directory.is_dir() {
        return Err(format!(
            "Katalog roboczy {} nie istnieje",
            config.directory.trim()
        ));
    }
    let mut steps = Vec::new();
    let before = config.before.trim();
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
    let base = if base.trim().is_empty() {
        "Nowa konfiguracja"
    } else {
        base.trim()
    };
    (1..)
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
            &workspace.root().join(".kern/config.json"),
            &workspace.settings,
        )
        .map_err(|error| error.to_string())?;
        workspace.runs = editor.drafts.clone();
        editor.saved = editor.drafts.clone();
        self.task = current
            .and_then(|name| workspace.runs.iter().position(|config| config.name == name))
            .unwrap_or(editor.selected.min(workspace.runs.len().saturating_sub(1)));
        self.persist_session();
        self.status = "Zapisano konfiguracje uruchamiania".into();
        Ok(())
    }

    pub(super) fn run_editor_window(&mut self, ctx: &Context) {
        if self.run_editor.is_none() {
            return;
        }
        let mut open = true;
        let mut save = false;
        let mut close = false;
        egui::Window::new("Konfiguracje uruchamiania")
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .fixed_size([736.0, 360.0])
            .collapsible(false)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(chrome::PANEL)
                    .corner_radius(12.0)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .inner_margin(12.0),
            )
            .show(ctx, |ui| {
                let Some(editor) = &mut self.run_editor else {
                    return;
                };
                let body = egui::vec2(736.0, 300.0);
                ui.allocate_ui_with_layout(
                    body,
                    egui::Layout::left_to_right(egui::Align::TOP),
                    |ui| {
                        ui.set_min_size(body);
                        ui.vertical(|ui| {
                            ui.set_width(210.0);
                            caption(ui, "LISTA KONFIGURACJI");
                            egui::ScrollArea::vertical()
                                .id_salt("run-list")
                                .max_height(230.0)
                                .show(ui, |ui| {
                                    for (index, config) in editor.drafts.iter().enumerate() {
                                        let label = if config.name.trim().is_empty() {
                                            "(bez nazwy)"
                                        } else {
                                            config.name.as_str()
                                        };
                                        if ui
                                            .add_sized(
                                                [ui.available_width(), 24.0],
                                                egui::SelectableLabel::new(
                                                    editor.selected == index,
                                                    label,
                                                ),
                                            )
                                            .clicked()
                                        {
                                            editor.selected = index;
                                        }
                                    }
                                    if editor.drafts.is_empty() {
                                        ui.label(RichText::new("Brak konfiguracji").color(MUTED));
                                    }
                                });
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.menu_button("Nowa…", |ui| {
                                    for (name, program, args, directory) in TEMPLATES {
                                        if ui.button(*name).clicked() {
                                            let config = RunConfig {
                                                name: unique_name(&editor.drafts, name),
                                                program: (*program).into(),
                                                args: (*args).into(),
                                                directory: (*directory).into(),
                                                ..RunConfig::default()
                                            };
                                            editor.drafts.push(config);
                                            editor.selected = editor.drafts.len() - 1;
                                            ui.close_menu();
                                        }
                                    }
                                });
                                let selected = editor.drafts.get(editor.selected).cloned();
                                if ui
                                    .add_enabled(selected.is_some(), egui::Button::new("Duplikuj"))
                                    .clicked()
                                {
                                    if let Some(mut copy) = selected.clone() {
                                        copy.name = unique_name(&editor.drafts, &copy.name);
                                        editor.drafts.insert(editor.selected + 1, copy);
                                        editor.selected += 1;
                                    }
                                }
                                if ui
                                    .add_enabled(selected.is_some(), egui::Button::new("Usuń"))
                                    .clicked()
                                {
                                    editor.drafts.remove(editor.selected);
                                    editor.selected =
                                        editor.selected.min(editor.drafts.len().saturating_sub(1));
                                }
                            });
                        });
                        ui.separator();
                        ui.vertical(|ui| {
                            let targets = editor.targets.clone();
                            let Some(config) = editor.drafts.get_mut(editor.selected) else {
                                ui.label(
                                    RichText::new("Dodaj konfigurację przyciskiem Nowa…")
                                        .color(MUTED),
                                );
                                return;
                            };
                            egui::Grid::new("run-form")
                                .num_columns(2)
                                .spacing([12.0, 8.0])
                                .show(ui, |ui| {
                                    let width = 390.0;
                                    ui.label("Nazwa");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut config.name)
                                            .desired_width(width),
                                    );
                                    ui.end_row();
                                    ui.label("Program lub interpreter");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut config.program)
                                            .font(egui::TextStyle::Monospace)
                                            .hint_text("php")
                                            .desired_width(width),
                                    );
                                    ui.end_row();
                                    ui.label("Argumenty");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut config.args)
                                            .font(egui::TextStyle::Monospace)
                                            .hint_text("bin/phpunit --filter Search")
                                            .desired_width(width),
                                    );
                                    ui.end_row();
                                    ui.label("Katalog roboczy");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut config.directory)
                                            .font(egui::TextStyle::Monospace)
                                            .hint_text(".")
                                            .desired_width(width),
                                    );
                                    ui.end_row();
                                    ui.label("Zmienne środowiskowe");
                                    ui.add(
                                        egui::TextEdit::multiline(&mut config.variables)
                                            .font(egui::TextStyle::Monospace)
                                            .hint_text("NAZWA=wartość")
                                            .desired_rows(3)
                                            .desired_width(width),
                                    )
                                    .on_hover_text("Wpisz każdą zmienną w formacie NAZWA=wartość");
                                    ui.end_row();
                                    ui.label("Przed uruchomieniem");
                                    egui::ComboBox::from_id_salt("run-before")
                                        .width(width)
                                        .selected_text(if config.before.is_empty() {
                                            "Brak celu Make".to_owned()
                                        } else {
                                            format!("make {}", config.before)
                                        })
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut config.before,
                                                String::new(),
                                                "Brak celu Make",
                                            );
                                            for target in &targets {
                                                ui.selectable_value(
                                                    &mut config.before,
                                                    target.clone(),
                                                    format!("make {target}"),
                                                );
                                            }
                                            if !config.before.is_empty()
                                                && !targets.contains(&config.before)
                                            {
                                                let missing = config.before.clone();
                                                ui.selectable_value(
                                                    &mut config.before,
                                                    missing.clone(),
                                                    format!("Brak celu {missing} w Makefile"),
                                                );
                                            }
                                        });
                                    ui.end_row();
                                });
                        });
                    },
                );
                ui.add_space(8.0);
                ui.separator();
                ui.horizontal(|ui| {
                    let dirty = editor.drafts != editor.saved;
                    if let Some(error) = &editor.error {
                        ui.label(RichText::new(error).color(ERROR));
                    } else if dirty {
                        ui.label(RichText::new("Niezapisane zmiany").color(AMBER));
                    } else {
                        ui.label(
                            RichText::new("Zapis w .kern/config.json")
                                .size(11.0)
                                .color(MUTED),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(dirty, egui::Button::new("Zapisz")).clicked() {
                            save = true;
                        }
                        if ui
                            .button(if dirty { "Odrzuć zmiany" } else { "Zamknij" })
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
            });
        if save {
            let result = self.save_run_configurations();
            if let Some(editor) = &mut self.run_editor {
                editor.error = result.err();
            }
        }
        if close || !open {
            self.run_editor = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let settings: workspace::Settings = workspace::read_json(&root.join(".kern/config.json"))?;
        assert!(settings.run_configurations.is_empty());

        editor.run_editor.as_mut().unwrap().drafts[1].name = "Make test".into();
        editor.save_run_configurations().unwrap();
        let settings: workspace::Settings = workspace::read_json(&root.join(".kern/config.json"))?;
        let names: Vec<_> = settings
            .run_configurations
            .iter()
            .map(|config| config.name.as_str())
            .collect();
        assert_eq!(names, ["Cargo · Testy", "Make test"]);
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
        assert_eq!(configs, [config("Cargo · Testy", "cargo", "test")]);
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
        assert!(status.ends_with(": 0"), "{status}: {output}");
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
        assert!(!status.ends_with(": 0"), "{status}");
        assert!(!output.contains("local:mine:"), "{output}");
    }
}
