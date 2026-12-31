//! Run configurations: the programs of a project, and how they start.

pub(crate) mod card;
pub(crate) mod detect;
mod editor;
mod findings;
pub(crate) mod follow;
mod memory;
pub(crate) mod start;
mod target_view;
mod view;

pub(crate) use editor::Editor;
pub(crate) use findings::{Problem, address, problem};
pub(crate) use memory::{Memory, Outcome, Past, name_of, usual};
#[cfg(feature = "marketplace")]
pub(crate) use view::PluginOffer;

use super::{BTreeMap, Context, Job, Path, workspace};
use crate::output_links::Links;
use crate::run_targets::Launcher;
use crate::run_targets::engine::Invocation;
use crate::testing::{self, Pick, RunTests};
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
    ("Cargo build", "cargo", "build", "."),
    ("Cargo check", "cargo", "check", "."),
    ("Cargo run", "cargo", "run", "."),
    ("Pytest", "python", "-m pytest", "."),
    ("npm", "npm", "run test", "."),
    ("Go", "go", "test ./...", "."),
    ("Go build", "go", "build ./...", "."),
    ("Composer", "composer", "run-script test", "."),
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
        detected: Some(task.id.clone()),
        ..RunConfig::default()
    }
}

/// What the project has to run, as it is on disk now.
pub(crate) fn detected(
    root: &Path,
    plugins: &[neruvik_framework::Detected],
    disabled: &[String],
) -> Vec<RunConfig> {
    workspace::tasks(root, plugins, disabled)
        .iter()
        .map(|task| from_task(root, task))
        .collect()
}

/// Whether two configurations start the same thing in the same way, whatever they are called and
/// however many of them may run at once.
fn same_run(one: &RunConfig, other: &RunConfig) -> bool {
    let directory = |config: &RunConfig| {
        let parts = config.directory.trim().split(['/', '\\']);
        let parts: Vec<_> = parts.filter(|part| !matches!(*part, "" | ".")).collect();
        parts.join("/")
    };
    one.program.trim() == other.program.trim()
        && split_args(&one.args) == split_args(&other.args)
        && directory(one) == directory(other)
        && one.variables.trim() == other.variables.trim()
        && one.before.trim() == other.before.trim()
        && one.target == other.target
}

/// The list of configurations: those of the person first, as they are, then the detected ones
/// that none of those takes the place of and that are not hidden.
pub(crate) fn compose(
    own: &[RunConfig],
    detected: &[RunConfig],
    hidden: &[String],
) -> Vec<RunConfig> {
    let mut list = own.to_vec();
    for config in detected {
        let id = config.detected.as_ref();
        let replaced = own
            .iter()
            .any(|mine| (id.is_some() && mine.detected.as_ref() == id) || same_run(mine, config));
        if replaced || id.is_some_and(|id| hidden.contains(id)) {
            continue;
        }
        let names = list.iter().map(|other| other.name.as_str());
        let name = unique_name(&names, &config.name);
        list.push(RunConfig {
            name,
            ..config.clone()
        });
    }
    list
}

/// `base`, or `base` with the first number that makes it free.
pub(crate) fn unique_name<'a>(
    taken: &(impl Iterator<Item = &'a str> + Clone),
    base: &str,
) -> String {
    let fallback = t!("runs.new_name");
    let base = if base.trim().is_empty() {
        &*fallback
    } else {
        base.trim()
    };
    // Among one more candidates than there are names, at least one is free.
    (1..=taken.clone().count() + 1)
        .map(|n| {
            if n == 1 {
                base.to_owned()
            } else {
                format!("{base} {n}")
            }
        })
        .find(|name| taken.clone().all(|other| other != name))
        .unwrap_or_default()
}

/// Which configuration is meant, so that it is found again after the list changed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Chosen {
    pub name: String,
    pub detected: Option<String>,
}

impl Chosen {
    pub(crate) fn of(config: &RunConfig) -> Self {
        Self {
            name: config.name.clone(),
            detected: config.detected.clone(),
        }
    }

    /// Whether both mean the same one, when it is in no list.
    pub(crate) fn is(&self, other: &Self) -> bool {
        match (&self.detected, &other.detected) {
            (Some(one), Some(two)) => one == two,
            _ => self.name == other.name,
        }
    }

    pub(crate) fn position(&self, list: &[RunConfig]) -> Option<usize> {
        let by_id = self.detected.as_ref().and_then(|id| {
            list.iter()
                .position(|config| config.detected.as_ref() == Some(id))
        });
        by_id.or_else(|| list.iter().position(|config| config.name == self.name))
    }
}

/// What became of `old[at]` in the list that was saved over the old one. A name that is gone was
/// changed: to that of a new one that runs the same, or else of a new one in the same place.
pub(crate) fn successor<'a>(
    old: &[RunConfig],
    new: &'a [RunConfig],
    at: usize,
) -> Option<&'a RunConfig> {
    let before = &old[at];
    if let Some(kept) = Chosen::of(before).position(new) {
        return Some(&new[kept]);
    }
    let known = |config: &RunConfig| old.iter().any(|other| other.name == config.name);
    let mut fresh = new.iter().filter(|config| !known(config));
    let same = fresh.find(|config| same_run(config, before));
    let place = || {
        let config = new.get(at).filter(|_| old.len() == new.len())?;
        (!known(config)).then_some(config)
    };
    same.or_else(place)
}

pub fn quote(arg: &str) -> String {
    // Everything that `split_args` splits at or reads as a quote.
    let plain = |c: char| !c.is_whitespace() && !matches!(c, '"' | '\'' | '\\');
    if !arg.is_empty() && arg.chars().all(plain) {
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
    /// Its results, when it runs tests that can be followed.
    pub tests: Option<RunTests>,
}

/// Starts a configuration, in its target if it has one. Nothing falls back to this computer. With
/// `picks` only these of its tests run.
pub(crate) fn launch(
    launcher: &Launcher,
    config: &RunConfig,
    environment: &BTreeMap<String, String>,
    picks: &[Pick],
    ctx: &Context,
) -> Result<Run, String> {
    let steps = steps(launcher, config, environment)?;
    let directory = config.directory.trim();
    let links = match &config.target {
        Some(target) => Links::there(launcher, target, directory_in_target(directory)?, ctx),
        None => Links::here(&launcher.root, directory, ctx),
    };
    let Some(plan) = testing::plan(&launcher.root, config, picks) else {
        return Ok(Run {
            job: workspace::run_prepared(steps, ctx),
            links,
            tests: None,
        });
    };
    let programs = plan
        .configs(config)
        .iter()
        .map(|config| self::steps(launcher, config, environment))
        .collect::<Result<Vec<_>, _>>()?;
    let (job, tests) = plan.start(programs, config.target.is_some(), ctx);
    Ok(Run {
        job,
        links,
        tests: Some(tests),
    })
}

/// What a configuration starts, or why it cannot. Nothing runs yet.
fn steps(
    launcher: &Launcher,
    config: &RunConfig,
    environment: &BTreeMap<String, String>,
) -> Result<Vec<Step>, String> {
    if config.before.trim().starts_with('-') {
        return Err(t!("runs.error.make_dash").into_owned());
    }
    match &config.target {
        Some(target) => steps_in_target(launcher, target, config, environment),
        None => steps_here(&launcher.root, config, environment),
    }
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
                launch(&Launcher::local(&root), &run, &BTreeMap::new(), &[], &ctx).is_err(),
                "{directory}"
            );
        }
        let mut run = config("x", "true", "");
        run.before = "-f/etc/passwd".into();
        assert!(launch(&Launcher::local(&root), &run, &BTreeMap::new(), &[], &ctx).is_err());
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
    fn quoted_arguments_stay_one_argument() {
        let words = [
            "plain",
            "",
            "a b",
            "new\nline",
            "tab\there",
            "no\u{a0}break",
            "it's \"x\"",
            r"back\slash",
            "$(c);|&",
            "-x",
        ];
        for word in words {
            assert_eq!(split_args(&quote(word)).unwrap(), [word], "{word:?}");
        }
    }

    #[test]
    fn a_script_name_is_one_argument_here_and_in_a_target() -> Result<(), String> {
        let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
        let name = r#"a b "c" 'd' ; $(e) && f\g"#;
        let manifest = serde_json::json!({ "scripts": { name: "x" } });
        fs::write(temp.path().join("composer.json"), manifest.to_string())
            .map_err(|error| error.to_string())?;
        let listed = detected(temp.path(), &[], &[]);
        // Windows leaves the name out: `cmd.exe` would read it again.
        if cfg!(windows) {
            assert_eq!(listed, []);
            return Ok(());
        }
        let run = invocation(&listed[0], &BTreeMap::new())?;
        assert_eq!(run.program, "composer");
        assert_eq!(run.args, ["run-script", name]);
        Ok(())
    }

    fn found(id: &str, name: &str, args: &str) -> RunConfig {
        RunConfig {
            detected: Some(id.into()),
            ..config(name, "npm", args)
        }
    }

    #[test]
    fn detected_configurations_follow_the_saved_ones_and_none_appears_twice() {
        let detected = [
            found("a", "a", "run a"),
            found("b", "b", "run b"),
            found("c", "c", "run c"),
            found("d", "d", "run d"),
        ];
        // Saved by an older version, changed by this one, and one that only shares a name.
        let own = [
            config("Old copy", "npm", "run  a"),
            RunConfig {
                variables: "X=1".into(),
                ..found("b", "mine", "run b")
            },
            config("c", "make", "build"),
        ];
        let list = compose(&own, &detected, &["d".into()]);
        assert_eq!(list[..3], own);
        let rest: Vec<_> = list[3..].iter().map(|c| c.name.as_str()).collect();
        assert_eq!(rest, ["c 2"]);
        // The same program with other variables, or in a target, is not the same run.
        let other = RunConfig {
            target: Some("t1".into()),
            ..config("In a target", "npm", "run a")
        };
        assert_eq!(compose(&[other], &detected[..1], &[]).len(), 2);
    }

    #[test]
    fn the_chosen_one_is_found_by_what_it_was_detected_from_then_by_name() {
        let list = [config("build", "make", ""), found("x", "build 2", "run x")];
        let chosen = |name: &str, detected: Option<&str>| Chosen {
            name: name.into(),
            detected: detected.map(str::to_owned),
        };
        assert_eq!(chosen("build", Some("x")).position(&list), Some(1));
        assert_eq!(chosen("build", Some("gone")).position(&list), Some(0));
        assert_eq!(chosen("build 2", None).position(&list), Some(1));
        assert_eq!(chosen("gone", Some("gone")).position(&list), None);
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
            &[],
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
            &[],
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
