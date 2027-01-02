//! The variables of a `.http` file's environment: `http-client.env.json`, its private
//! twin, and `.env` files, each found next to the file or in a parent folder.
//!
//! Nothing here touches the editor, so the module can move into a plugin.

use super::dotenv;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

/// The public environment file.
pub const PUBLIC_FILE: &str = "http-client.env.json";
/// The environment file for values that stay out of version control.
pub const PRIVATE_FILE: &str = "http-client.private.env.json";

/// What the selector above a `.http` file says about its environment.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Choice {
    /// "No environment": only the file's own variables and the files that need no name.
    #[default]
    None,
    /// "Select environment before run": every send asks which one to use.
    Ask,
    Named(String),
}

impl Choice {
    /// The environment to read, when one is chosen.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Named(name) => Some(name),
            Self::None | Self::Ask => None,
        }
    }
}

/// Where a variable's value came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Read from the response of the named request, kept in memory.
    Captured(String),
    /// An `@name = value` line of the `.http` file.
    File,
    /// `http-client.private.env.json`, as a path relative to the project.
    Private(PathBuf),
    /// `http-client.env.json`, as a path relative to the project.
    Public(PathBuf),
    /// A `.env` file, as a path relative to the project.
    DotEnv(PathBuf),
    /// The variables of the project's own environment in its settings.
    Project,
    /// A secret kept in the system's credential store, never in a file.
    Secret,
}

impl Source {
    /// A short description for the editor.
    pub fn label(&self) -> String {
        match self {
            Self::Captured(request) => t!("http.source.captured", request = request).into_owned(),
            Self::File => t!("http.source.file").into_owned(),
            Self::Private(path) => t!("http.source.private", path = path.display()).into_owned(),
            Self::Public(path) => t!("http.source.public", path = path.display()).into_owned(),
            Self::DotEnv(path) => t!("http.source.dotenv", path = path.display()).into_owned(),
            Self::Project => t!("http.source.project").into_owned(),
            Self::Secret => t!("http.source.secret").into_owned(),
        }
    }

    /// Whether the value should stay out of anything that is saved: the private file,
    /// the `.env` files that are not committed, and what a response returned.
    pub fn is_private(&self) -> bool {
        match self {
            Self::Captured(_) | Self::Private(_) | Self::Secret => true,
            Self::DotEnv(path) => is_local(path),
            Self::File | Self::Public(_) | Self::Project => false,
        }
    }
}

/// The scheme and the host of a web address, without what can be private in it.
fn address(text: &str) -> Option<String> {
    let (scheme, rest) = text.split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?;
    (!host.is_empty()).then(|| format!("{scheme}://{host}"))
}

/// `.env.local` and `.env.*.local`: the files that are not committed.
fn is_local(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.starts_with(".env")
                && Path::new(name)
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("local"))
        })
}

/// A value and where it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub text: String,
    pub source: Source,
}

impl Value {
    fn new(text: impl Into<String>, source: Source) -> Self {
        Self {
            text: text.into(),
            source,
        }
    }
}

type Variables = BTreeMap<String, Value>;

/// Everything read from disk for one `.http` file and one environment name.
#[derive(Clone, Debug, Default)]
pub struct Environment {
    /// The environments the files define, sorted.
    pub names: Vec<String>,
    /// Secrets from the credential store, filled in by the application.
    pub secret: Variables,
    pub private: Variables,
    pub public: Variables,
    pub dotenv: Variables,
    pub project: Variables,
    /// Files that could not be read, and `.env` lines that could not be parsed.
    pub problems: Vec<Problem>,
    /// Files with values that must stay out of version control, relative to the project.
    pub keep_private: Vec<PathBuf>,
}

/// A file of the environment that could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The file, relative to the project.
    pub file: PathBuf,
    /// The line, counted from one, when the problem is in one line.
    pub line: Option<usize>,
    /// What could not be done: `Cannot read .env.dev`.
    pub title: String,
    /// Why it could not.
    pub detail: String,
}

/// The folders from the project root down to `directory`, the farthest first.
fn chain(directory: &Path, root: &Path) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    let mut current = Some(directory);
    while let Some(folder) = current {
        folders.push(folder.to_path_buf());
        if folder == root || !folder.starts_with(root) {
            break;
        }
        current = folder.parent();
    }
    folders.reverse();
    folders
}

/// Puts the scalars and arrays of `object` into `into`, naming those inside nested objects
/// `outer.inner`.
fn flatten(
    prefix: &str,
    object: &serde_json::Map<String, Json>,
    into: &mut BTreeMap<String, String>,
) {
    for (key, value) in object {
        if prefix.is_empty() && key == super::network::SSL_KEY {
            continue;
        }
        let name = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match value {
            Json::Object(inner) => flatten(&name, inner, into),
            Json::String(text) => {
                into.insert(name, text.clone());
            }
            Json::Null => {}
            other => {
                into.insert(name, other.to_string());
            }
        }
    }
}

type Environments = BTreeMap<String, Variables>;

/// Merges the environments of one JSON file into `into`; a variable already there is
/// replaced, because the files are read from the farthest to the nearest.
fn read_json(
    path: &Path,
    relative: &Path,
    source: &dyn Fn(PathBuf) -> Source,
    into: &mut Environments,
    problems: &mut Vec<Problem>,
) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let name = relative.display();
    let parsed: Json = match serde_json::from_str(&text) {
        Ok(parsed) => parsed,
        Err(error) => {
            problems.push(Problem {
                file: relative.to_path_buf(),
                line: None,
                title: t!("http.env.error.file", file = name).into_owned(),
                detail: t!("http.env.error.json", error = error).into_owned(),
            });
            return;
        }
    };
    let Json::Object(environments) = parsed else {
        problems.push(Problem {
            file: relative.to_path_buf(),
            line: None,
            title: t!("http.env.error.file", file = name).into_owned(),
            detail: t!("http.env.error.json_shape").into_owned(),
        });
        return;
    };
    for (environment, variables) in environments {
        let Json::Object(variables) = variables else {
            problems.push(Problem {
                file: relative.to_path_buf(),
                line: None,
                title: t!("http.env.error.file", file = name).into_owned(),
                detail: t!("http.env.error.json_environment", name = environment).into_owned(),
            });
            continue;
        };
        let mut flat = BTreeMap::new();
        flatten("", &variables, &mut flat);
        let slot = into.entry(environment).or_default();
        for (key, text) in flat {
            slot.insert(key, Value::new(text, source(relative.to_path_buf())));
        }
    }
}

/// The environment a `.env.<name>` file belongs to; `local` and sample files belong to none.
fn dotenv_environment(file: &str) -> Option<&str> {
    let name = file.strip_prefix(".env.")?;
    let name = name.strip_suffix(".local").unwrap_or(name);
    (!matches!(
        name,
        "" | "local" | "example" | "sample" | "dist" | "template"
    ))
    .then_some(name)
}

/// The `.env` files for `selected`, in the order a later one overrides an earlier one.
fn dotenv_files(selected: Option<&str>) -> Vec<String> {
    let mut files = vec![".env".to_owned(), ".env.local".to_owned()];
    if let Some(name) = selected {
        files.push(format!(".env.{name}"));
        files.push(format!(".env.{name}.local"));
    }
    files
}

impl Environment {
    /// Reads the environment files for a `.http` file in `directory`, looking in each
    /// folder up to `root`. The nearest folder wins, and `selected` names the environment
    /// of the JSON files and the suffix of the `.env` files. `project` holds the variables
    /// of the project's own environment.
    /// What tells it from the others: where it sends to, when a variable says so, and how many
    /// variables it has. Private values are left out.
    pub fn summary(&self) -> String {
        let layers = [&self.private, &self.public, &self.dotenv, &self.project];
        let names: BTreeSet<_> = layers.iter().flat_map(|layer| layer.keys()).collect();
        let count = crate::i18n::plural("http.ask.variables", names.len());
        let shown = [&self.public, &self.dotenv];
        let mut values = shown.iter().flat_map(|layer| layer.values());
        let address = values.find_map(|value| {
            let public = !value.source.is_private();
            public.then(|| address(&value.text)).flatten()
        });
        address.map_or(count.clone(), |address| format!("{address} · {count}"))
    }

    pub fn load(
        directory: &Path,
        root: &Path,
        selected: Option<&str>,
        project: &BTreeMap<String, String>,
    ) -> Self {
        let mut found = Self::default();
        let mut public = Environments::new();
        let mut private = Environments::new();
        let mut names = BTreeSet::new();
        let mut known = BTreeMap::new();
        let files = dotenv_files(selected);
        for folder in chain(directory, root) {
            let relative = |name: &str| folder.strip_prefix(root).unwrap_or(&folder).join(name);
            read_json(
                &folder.join(PUBLIC_FILE),
                &relative(PUBLIC_FILE),
                &Source::Public,
                &mut public,
                &mut found.problems,
            );
            let before = found.problems.len();
            read_json(
                &folder.join(PRIVATE_FILE),
                &relative(PRIVATE_FILE),
                &Source::Private,
                &mut private,
                &mut found.problems,
            );
            if folder.join(PRIVATE_FILE).is_file() && found.problems.len() == before {
                found.keep_private.push(relative(PRIVATE_FILE));
            }
            for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
                if let Some(name) = entry.file_name().to_str().and_then(dotenv_environment) {
                    names.insert(name.to_owned());
                }
            }
            for file in &files {
                found.read_dotenv(&folder.join(file), &relative(file), &mut known);
            }
        }
        names.extend(public.keys().chain(private.keys()).cloned());
        found.names = names.into_iter().collect();
        if let Some(name) = selected {
            found.public = public.remove(name).unwrap_or_default();
            found.private = private.remove(name).unwrap_or_default();
        }
        found.project = project
            .iter()
            .map(|(key, text)| (key.clone(), Value::new(text, Source::Project)))
            .collect();
        found
    }

    fn read_dotenv(&mut self, path: &Path, relative: &Path, known: &mut BTreeMap<String, String>) {
        let Ok(text) = fs::read_to_string(path) else {
            return;
        };
        if is_local(relative) {
            self.keep_private.push(relative.to_path_buf());
        }
        let parsed = dotenv::parse(&text, known);
        for problem in parsed.problems {
            self.problems.push(Problem {
                file: relative.to_path_buf(),
                line: Some(problem.line),
                title: t!("http.env.error.row", file = relative.display()).into_owned(),
                detail: problem.message,
            });
        }
        for (key, text) in parsed.entries {
            known.insert(key.clone(), text.clone());
            self.dotenv.insert(
                key,
                Value::new(text, Source::DotEnv(relative.to_path_buf())),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    fn write(dir: &Path, name: &str, text: &str) -> io::Result<()> {
        if let Some(parent) = dir.join(name).parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(dir.join(name), text)
    }

    fn text<'a>(variables: &'a Variables, name: &str) -> Option<&'a str> {
        variables.get(name).map(|value| value.text.as_str())
    }

    #[test]
    fn the_summary_has_a_public_address_and_no_private_value() {
        let value = |text: &str, source| Value::new(text, source);
        let mut environment = Environment::default();
        assert_eq!(environment.summary(), "0 variables");
        let private = Source::Private(PathBuf::from("private.json"));
        let public = Source::Public(PathBuf::from("public.json"));
        let secret = value("https://inside.example.com", private);
        environment.private.insert("a".into(), secret);
        assert_eq!(environment.summary(), "1 variable");
        let address = value("https://me:pass@api.example.com/v1?key=1", public);
        environment.public.insert("b".into(), address);
        assert_eq!(
            environment.summary(),
            "https://api.example.com · 2 variables"
        );
    }

    #[test]
    fn the_nearest_json_file_wins_and_nested_values_get_dotted_names() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        write(
            root,
            PUBLIC_FILE,
            r#"{"dev": {"host": "far", "id": 12345, "on": true, "client": {"host": {"url": "u"}}}, "prod": {"host": "p"}}"#,
        )?;
        write(
            root,
            "api/http-client.env.json",
            r#"{"dev": {"host": "near"}}"#,
        )?;
        write(root, "api/v1/x.http", "")?;
        let environment =
            Environment::load(&root.join("api/v1"), root, Some("dev"), &BTreeMap::new());
        assert_eq!(environment.names, ["dev", "prod"]);
        assert_eq!(text(&environment.public, "host"), Some("near"));
        assert_eq!(text(&environment.public, "id"), Some("12345"));
        assert_eq!(text(&environment.public, "on"), Some("true"));
        assert_eq!(text(&environment.public, "client.host.url"), Some("u"));
        assert_eq!(
            environment.public["host"].source,
            Source::Public("api/http-client.env.json".into())
        );
        assert_eq!(
            environment.public["id"].source,
            Source::Public(PUBLIC_FILE.into())
        );
        let none = Environment::load(&root.join("api"), root, None, &BTreeMap::new());
        assert!(none.public.is_empty());
        let prod = Environment::load(&root.join("api"), root, Some("prod"), &BTreeMap::new());
        assert_eq!(text(&prod.public, "host"), Some("p"));
        Ok(())
    }

    #[test]
    fn private_values_are_separate_and_listed_as_files_to_keep_out_of_git() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        write(
            root,
            PUBLIC_FILE,
            r#"{"dev": {"host": "h", "password": "public"}}"#,
        )?;
        write(
            root,
            PRIVATE_FILE,
            r#"{"dev": {"password": "secret"}, "qa": {}}"#,
        )?;
        let environment = Environment::load(root, root, Some("dev"), &BTreeMap::new());
        assert_eq!(text(&environment.private, "password"), Some("secret"));
        assert_eq!(text(&environment.public, "password"), Some("public"));
        assert!(environment.private["password"].source.is_private());
        assert!(!environment.public["host"].source.is_private());
        assert_eq!(environment.names, ["dev", "qa"]);
        assert_eq!(environment.keep_private, [PathBuf::from(PRIVATE_FILE)]);
        Ok(())
    }

    #[test]
    fn a_broken_json_file_is_reported_and_skipped() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        write(root, PUBLIC_FILE, "{ nope")?;
        write(root, PRIVATE_FILE, r#"{"dev": 5, "ok": {"a": "1"}}"#)?;
        let environment = Environment::load(root, root, Some("ok"), &BTreeMap::new());
        assert_eq!(environment.problems.len(), 2, "{:?}", environment.problems);
        assert_eq!(environment.problems[0].file, Path::new(PUBLIC_FILE));
        assert_eq!(text(&environment.private, "a"), Some("1"));
        Ok(())
    }

    fn dotenv_project() -> io::Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        write(root, ".env", "WHO=base\nBASE=b\nURL=http://${WHO}.test\n")?;
        write(root, ".env.local", "WHO=local\n")?;
        write(root, ".env.dev", "WHO=dev\nONLY_DEV=1\n")?;
        write(root, ".env.dev.local", "WHO=\"dev local\"\n")?;
        write(root, ".env.example", "WHO=example\n")?;
        Ok(dir)
    }

    #[test]
    fn dotenv_files_override_each_other_in_the_documented_order() -> io::Result<()> {
        let dir = dotenv_project()?;
        let root = dir.path();
        let none = Environment::load(root, root, None, &BTreeMap::new());
        assert_eq!(text(&none.dotenv, "WHO"), Some("local"));
        assert_eq!(text(&none.dotenv, "ONLY_DEV"), None);
        assert_eq!(text(&none.dotenv, "URL"), Some("http://base.test"));
        let dev = Environment::load(root, root, Some("dev"), &BTreeMap::new());
        assert_eq!(text(&dev.dotenv, "WHO"), Some("dev local"));
        assert_eq!(text(&dev.dotenv, "ONLY_DEV"), Some("1"));
        assert_eq!(text(&dev.dotenv, "BASE"), Some("b"));
        assert_eq!(
            dev.dotenv["WHO"].source,
            Source::DotEnv(".env.dev.local".into())
        );
        assert_eq!(
            dev.dotenv["ONLY_DEV"].source,
            Source::DotEnv(".env.dev".into())
        );
        assert_eq!(dev.names, ["dev"]);
        assert_eq!(
            dev.keep_private,
            [PathBuf::from(".env.local"), PathBuf::from(".env.dev.local")]
        );
        assert!(dev.dotenv["WHO"].source.is_private());
        assert!(!dev.dotenv["BASE"].source.is_private());
        Ok(())
    }

    #[test]
    fn a_dotenv_file_nearer_to_the_request_file_wins_and_bad_lines_are_named() -> io::Result<()> {
        let dir = dotenv_project()?;
        let root = dir.path();
        write(root, "api/.env", "WHO=api\nbroken line\n")?;
        let environment = Environment::load(&root.join("api"), root, None, &BTreeMap::new());
        assert_eq!(text(&environment.dotenv, "WHO"), Some("api"));
        // The root's `.env.local` was read first, so the nearer `.env` replaces it.
        assert_eq!(text(&environment.dotenv, "BASE"), Some("b"));
        assert_eq!(environment.problems.len(), 1);
        assert_eq!(environment.problems[0].file, Path::new("api").join(".env"));
        assert_eq!(environment.problems[0].line, Some(2));
        Ok(())
    }

    #[test]
    fn the_project_environment_is_kept_with_its_source() {
        let mut project = BTreeMap::new();
        project.insert("TOKEN".to_owned(), "t".to_owned());
        let environment = Environment::load(
            Path::new("/nonexistent/x"),
            Path::new("/nonexistent"),
            None,
            &project,
        );
        assert_eq!(environment.project["TOKEN"].source, Source::Project);
    }
}
