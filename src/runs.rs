//! Run configurations: the programs of a project, and how they start.

pub(crate) mod card;
mod editor;
mod target_view;
mod view;

pub(crate) use editor::Editor;
#[cfg(feature = "marketplace")]
pub(crate) use view::PluginOffer;

use super::{BTreeMap, Context, Job, Path, workspace};
use crate::output_links::Links;
use crate::run_targets::Launcher;
use crate::run_targets::engine::Invocation;
use neruvik_plugin_api::targets::Directory;
use workspace::{RunConfig, Step};

/// The name a template is shown and saved under; only the blank one is translated.
pub(crate) fn template_name(name: &str) -> String {
    if name == "Custom" {
        t!("runs.template.custom").into_owned()
    } else {
        name.to_owned()
    }
}

pub const TEMPLATES: &[(&str, &str, &str, &str)] = &[
    ("PHPUnit", "php", "vendor/bin/phpunit", "."),
    ("Codeception", "php", "vendor/bin/codecept run", "."),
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
    plugins: &[neruvik_framework::Detected],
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

/// Whether a path leads into a directory of the project.
fn inside_project(path: &Path) -> bool {
    use std::path::Component::{CurDir, Normal};
    path.components()
        .all(|part| matches!(part, Normal(_) | CurDir))
}

/// Where a configuration starts in a target: a path in the project, or an absolute one there.
fn directory_in_target(directory: &str) -> Result<Directory, String> {
    let drive = directory.as_bytes().get(1) == Some(&b':');
    if directory.starts_with('/') || drive {
        return Ok(Directory::Absolute(directory.into()));
    }
    if !inside_project(Path::new(directory)) {
        return Err(t!("runs.error.directory_relative").into_owned());
    }
    let parts: Vec<_> = directory
        .split(['/', '\\'])
        .filter(|part| !matches!(*part, "" | "."))
        .collect();
    Ok(Directory::Project(if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    }))
}

/// The program that a configuration runs in a target.
pub(crate) fn invocation(
    config: &RunConfig,
    environment: &BTreeMap<String, String>,
) -> Result<Invocation, String> {
    let mut variables = environment.clone();
    variables.extend(parse_variables(&config.variables)?);
    Ok(Invocation {
        program: config.program.trim().to_owned(),
        args: split_args(&config.args)?,
        directory: directory_in_target(config.directory.trim())?,
        variables,
    })
}

/// A program and its arguments as one line.
pub(crate) fn command_line(words: &[String]) -> String {
    let mut words = words.iter();
    let program = words.next().cloned();
    let words: Vec<_> = program
        .into_iter()
        .chain(words.map(|word| quote(word)))
        .collect();
    words.join(" ")
}

/// A program of the project that was started, and what its output leads to.
pub(crate) struct Run {
    pub job: Job,
    pub links: Links,
}

/// Starts a configuration, in its target if it has one. Nothing falls back to this computer.
pub(crate) fn launch(
    launcher: &Launcher,
    config: &RunConfig,
    environment: &BTreeMap<String, String>,
    ctx: &Context,
) -> Result<Run, String> {
    let before = config.before.trim();
    if before.starts_with('-') {
        return Err(t!("runs.error.make_dash").into_owned());
    }
    let directory = config.directory.trim();
    let (steps, links) = if let Some(target) = &config.target {
        let steps = steps_in_target(launcher, target, config, environment)?;
        let directory = directory_in_target(directory)?;
        (steps, Links::there(launcher, target, directory, ctx))
    } else {
        let steps = steps_here(&launcher.root, config, environment)?;
        (steps, Links::here(&launcher.root, directory, ctx))
    };
    Ok(Run {
        job: workspace::run_prepared(steps, ctx),
        links,
    })
}

fn steps_in_target(
    launcher: &Launcher,
    target: &str,
    config: &RunConfig,
    environment: &BTreeMap<String, String>,
) -> Result<Vec<Step>, String> {
    if let Some(problem) = launcher.problem(target) {
        return Err(problem);
    }
    let program = invocation(config, environment)?;
    let before = config.before.trim();
    let make = (!before.is_empty()).then(|| Invocation {
        program: "make".into(),
        args: vec![before.into()],
        directory: Directory::Project(".".into()),
        variables: program.variables.clone(),
    });
    let steps = make.into_iter().chain([program]);
    Ok(steps
        .map(|invocation| launcher.step(target, invocation))
        .collect())
}

fn steps_here(
    root: &Path,
    config: &RunConfig,
    environment: &BTreeMap<String, String>,
) -> Result<Vec<Step>, String> {
    let args = split_args(&config.args)?;
    let mut variables = environment.clone();
    variables.extend(parse_variables(&config.variables)?);
    let relative = Path::new(config.directory.trim());
    if !inside_project(relative) {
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
    if !before.is_empty() {
        let mut make = workspace::tool("make");
        make.arg(before).current_dir(root).envs(&variables);
        steps.push(Step::from((Some(format!("make {before}")), make)));
    }
    let program = config.program.trim();
    let mut command = workspace::tool(program);
    command.args(&args).current_dir(&directory).envs(&variables);
    let words: Vec<_> = std::iter::once(program.to_owned()).chain(args).collect();
    steps.push(Step::from((Some(command_line(&words)), command)));
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;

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
                launch(&Launcher::local(&root), &run, &BTreeMap::new(), &ctx).is_err(),
                "{directory}"
            );
        }
        let mut run = config("x", "true", "");
        run.before = "-f/etc/passwd".into();
        assert!(launch(&Launcher::local(&root), &run, &BTreeMap::new(), &ctx).is_err());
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
        let job = launch(
            &Launcher::local(root),
            &run,
            &environment,
            &Context::default(),
        )
        .unwrap()
        .job;
        let mut output = String::new();
        let status = loop {
            match job.events.recv_timeout(Duration::from_secs(10)).unwrap() {
                workspace::JobEvent::Output(text) | workspace::JobEvent::Errors(text) => {
                    output.push_str(&text);
                }
                workspace::JobEvent::Done(status) => break status,
            }
        };
        assert!(status.success(), "{status}: {output}");
        let prepared = output.find("prepared").expect("make output");
        let shown = output.find("local:mine:").expect("program output");
        assert!(prepared < shown, "{output}");
        assert!(output.contains("› make prepare"), "{output}");

        run.before = "missing".into();
        let job = launch(
            &Launcher::local(root),
            &run,
            &environment,
            &Context::default(),
        )
        .unwrap()
        .job;
        let mut output = String::new();
        let status = loop {
            match job.events.recv_timeout(Duration::from_secs(10)).unwrap() {
                workspace::JobEvent::Output(text) | workspace::JobEvent::Errors(text) => {
                    output.push_str(&text);
                }
                workspace::JobEvent::Done(status) => break status,
            }
        };
        assert!(!status.success(), "{status}");
        assert!(!output.contains("local:mine:"), "{output}");
    }
}
