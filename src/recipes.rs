//! Recipes: prompts kept in `.neruvik/prompts/*.md` and called from the agent's prompt as
//! `/name`, with a few built in. The team shares them through the repository.

use crate::{agent, byte_at, git, ui, workspace, App, Context, Path, PathBuf};
use std::borrow::Cow;
use std::fs;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    /// What follows the slash: the file name without `.md`.
    pub name: String,
    pub title: String,
    pub mode: agent::Mode,
    pub body: String,
    /// The file it came from; built-in recipes have none.
    pub path: Option<PathBuf>,
}

pub fn directory(root: &Path) -> PathBuf {
    root.join(".neruvik/prompts")
}

/// The title shown for a built-in recipe, by its slash id.
fn built_in_title(name: &str) -> Cow<'static, str> {
    match name {
        "tests" => t!("recipes.title.tests"),
        "review" => t!("recipes.title.review"),
        "commit" => t!("recipes.title.commit"),
        "explain" => t!("recipes.title.explain"),
        "tidy" => t!("recipes.title.tidy"),
        "docs" => t!("recipes.title.docs"),
        _ => Cow::Owned(name.to_owned()),
    }
}

/// Slash ids that built-in recipes had before they were renamed to English; they
/// still call, and still get overridden by, the recipe with the new id.
const LEGACY_NAMES: &[(&str, &str)] = &[
    ("testy", "tests"),
    ("wyjasnij", "explain"),
    ("uporzadkuj", "tidy"),
];

/// The current id of a built-in recipe that used to be called `name`.
fn current_name(name: &str) -> &str {
    LEGACY_NAMES
        .iter()
        .find(|(old, _)| *old == name)
        .map_or(name, |(_, new)| new)
}

/// The id a recipe is known by in the lists, so a legacy-named file overrides the
/// built-in recipe it replaces.
fn is_called(recipe: &Recipe, name: &str) -> bool {
    current_name(&recipe.name) == current_name(name)
}

const BUILT_IN: &[(&str, agent::Mode, &str)] = &[
    (
        "tests",
        agent::Mode::Execute,
        "Write tests for {file}. {input}\nCover the typical cases and the edge cases, follow the style of \
the existing tests in the project, run them and fix them until they pass.",
    ),
    (
        "review",
        agent::Mode::Ask,
        "Review these uncommitted changes like an experienced reviewer: bugs, edge cases, \
security, readability. Most important remarks first, each with a file and a line. \
Write your answer in {language}. {input}\n\n{diff}",
    ),
    (
        "commit",
        agent::Mode::Ask,
        "Write a commit message for these changes: a subject line in the imperative mood of up to 72 characters, a blank line, \
then briefly what and why. Write the message in {language}. Answer with the message only. {input}\n\n{diff}",
    ),
    (
        "explain",
        agent::Mode::Ask,
        "Explain what {file} does and how it fits into the rest of the project: first one sentence, then the details \
and pitfalls. Write your answer in {language}. {input}",
    ),
    (
        "tidy",
        agent::Mode::Propose,
        "Tidy up the code in {file} without changing its behavior: clearer names, shorter functions, less repetition. \
{input}\n{selection}",
    ),
    (
        "docs",
        agent::Mode::Execute,
        "Add concise documentation to the public types and functions in {file}, in the style of the project. Do not change \
the behavior of the code. {input}",
    ),
];

fn mode_named(name: &str) -> Option<agent::Mode> {
    match name.trim().to_lowercase().as_str() {
        "ask" | "zapytaj" => Some(agent::Mode::Ask),
        "plan" | "zaplanuj" => Some(agent::Mode::Plan),
        "propose" | "zaproponuj" => Some(agent::Mode::Propose),
        "execute" | "wykonaj" => Some(agent::Mode::Execute),
        _ => None,
    }
}

/// A recipe file: optional front matter with `title` and `mode`, then the prompt. Without
/// a title, a leading `# heading` gives one.
pub fn parse(name: &str, text: &str, path: Option<PathBuf>) -> Recipe {
    let mut title = None;
    let mut mode = agent::Mode::Ask;
    let mut body = text.replace("\r\n", "\n");
    if let Some(rest) = body.strip_prefix("---\n") {
        if let Some((front, after)) = rest.split_once("\n---") {
            for line in front.lines() {
                match line.split_once(':') {
                    Some(("title", value)) => title = Some(value.trim().to_owned()),
                    Some(("mode", value)) => mode = mode_named(value).unwrap_or(mode),
                    _ => {}
                }
            }
            body = after.trim_start_matches('-').to_owned();
        }
    }
    let mut body = body.trim().to_owned();
    if title.is_none() {
        if let Some(heading) = body.lines().next().and_then(|line| line.strip_prefix("# ")) {
            title = Some(heading.trim().to_owned());
            body = body
                .lines()
                .skip(1)
                .collect::<Vec<_>>()
                .join("\n")
                .trim()
                .to_owned();
        }
    }
    Recipe {
        name: name.to_owned(),
        title: title.unwrap_or_else(|| name.to_owned()),
        mode,
        body,
        path,
    }
}

/// The project's recipes, then the built-in ones it does not override, by name.
pub fn load(root: &Path) -> Vec<Recipe> {
    let mut recipes: Vec<Recipe> = fs::read_dir(directory(root))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_stem()?.to_str()?.to_owned();
            if path.extension()? != "md" || name.contains(char::is_whitespace) {
                return None;
            }
            let text = fs::read_to_string(&path).ok()?;
            Some(parse(&name, &text, Some(path)))
        })
        .collect();
    for (name, mode, body) in BUILT_IN {
        if !recipes.iter().any(|recipe| is_called(recipe, name)) {
            recipes.push(Recipe {
                name: (*name).to_owned(),
                title: built_in_title(name).into_owned(),
                mode: *mode,
                body: (*body).to_owned(),
                path: None,
            });
        }
    }
    recipes.sort_by(|a, b| a.name.cmp(&b.name));
    recipes
}

/// `/name rest` as the name and the rest; anything else is not a recipe call.
pub fn call(prompt: &str) -> Option<(&str, &str)> {
    let command = prompt.trim_start().strip_prefix('/')?;
    let (name, rest) = command
        .split_once(char::is_whitespace)
        .unwrap_or((command, ""));
    (!name.is_empty()).then_some((name, rest.trim()))
}

/// What the placeholders stand for.
#[derive(Default)]
pub struct Values {
    pub file: Option<String>,
    pub selection: Option<String>,
    pub diff: Option<String>,
}

/// The recipe's prompt with `{input}`, `{file}`, `{selection}` and `{diff}` filled in.
/// Input the recipe has no place for goes at the end.
pub fn expand(recipe: &Recipe, input: &str, values: &Values) -> String {
    let mut text = recipe.body.clone();
    if !text.contains("{input}") && !input.is_empty() {
        text.push_str("\n\n{input}");
    }
    let fill = |value: &Option<String>, missing: &str| {
        value
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .map_or_else(|| missing.to_owned(), str::to_owned)
    };
    let selection = values
        .selection
        .as_deref()
        .map_or_else(String::new, |code| {
            format!("Selected code:\n```\n{code}\n```")
        });
    text.replace("{language}", crate::i18n::answer_language())
        .replace("{input}", input)
        .replace("{file}", &fill(&values.file, "(no file open)"))
        .replace("{selection}", &selection)
        .replace("{diff}", &fill(&values.diff, "(no uncommitted changes)"))
        .trim()
        .to_owned()
}

const DIFF_LIMIT: usize = 20_000;

/// Recipes are read from disk at most this often while the prompt is being typed.
const RELOAD: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Library {
    recipes: Vec<Recipe>,
    loaded: Option<Instant>,
}

impl Library {
    /// The recipes as last read, without reading the disk.
    pub fn listed(&self) -> &[Recipe] {
        &self.recipes
    }
}

impl App {
    /// The project's recipes, read again when the cached list is a few seconds old.
    pub(super) fn recipes(&mut self) -> &[Recipe] {
        let stale = self
            .recipe_library
            .loaded
            .is_none_or(|loaded| loaded.elapsed() > RELOAD);
        if stale {
            self.recipe_library.recipes = self
                .workspace
                .as_ref()
                .map_or_else(Vec::new, |workspace| load(workspace.root()));
            self.recipe_library.loaded = Some(Instant::now());
        }
        &self.recipe_library.recipes
    }

    /// Expand a `/name` prompt: the request and the mode it runs in. `None` for an
    /// ordinary prompt; an unknown name is an error.
    pub(super) fn expand_recipe(
        &mut self,
        prompt: &str,
        ctx: &Context,
    ) -> Option<Result<(String, agent::Mode), String>> {
        let (name, input) = call(prompt)?;
        let recipes = self.recipes();
        let Some(recipe) = recipes
            .iter()
            .find(|recipe| recipe.name == name)
            // A legacy slash id such as /testy runs the renamed built-in recipe.
            .or_else(|| {
                let current = current_name(name);
                recipes.iter().find(|recipe| recipe.name == current)
            })
            .cloned()
        else {
            return Some(Err(t!("recipes.unknown", name = name).into_owned()));
        };
        let values = self.recipe_values(&recipe, ctx);
        Some(Ok((expand(&recipe, input, &values), recipe.mode)))
    }

    fn recipe_values(&self, recipe: &Recipe, ctx: &Context) -> Values {
        let root = self.workspace.as_ref().map(|w| w.root().to_path_buf());
        let tab = self.active.map(|index| &self.tabs[index]);
        let selection = self
            .attachment
            .as_ref()
            .map(|attachment| attachment.text.clone())
            .or_else(|| {
                let tab = tab?;
                let id = ui::editor::editor_id(root.as_deref(), &tab.relative);
                let range = crate::text_edit::TextEditState::load(ctx, id)?
                    .cursor
                    .char_range()?;
                let [start, end] = range.sorted();
                (start.index != end.index).then(|| {
                    tab.text[byte_at(&tab.text, start.index)..byte_at(&tab.text, end.index)]
                        .chars()
                        .take(12_000)
                        .collect()
                })
            });
        let diff = (recipe.body.contains("{diff}"))
            .then(|| root.as_deref().and_then(|root| git::head_patch(root).ok()))
            .flatten()
            .map(|patch| patch.chars().take(DIFF_LIMIT).collect());
        Values {
            file: tab.map(|tab| tab.relative.display().to_string()),
            selection,
            diff,
        }
    }

    /// Write a recipe template to `.neruvik/prompts` and open it.
    pub(super) fn new_recipe(&mut self) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let directory = directory(&root);
        let base = t!("recipes.file_name");
        let name = (1..100)
            .map(|n| {
                if n == 1 {
                    base.to_string()
                } else {
                    format!("{base}-{n}")
                }
            })
            .find(|name| !directory.join(format!("{name}.md")).exists())
            .unwrap_or_else(|| format!("{base}-new"));
        let path = directory.join(format!("{name}.md"));
        let written = fs::create_dir_all(&directory)
            .and_then(|()| workspace::write_atomic(&path, t!("recipes.template").as_bytes()));
        match written {
            Ok(()) => {
                self.recipe_library.loaded = None;
                self.open_tab(&Path::new(".neruvik/prompts").join(format!("{name}.md")));
                self.status = t!("recipes.created", name = name).into_owned();
            }
            Err(error) => self.status = t!("recipes.new_failed", error = error).into_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_or_a_heading_gives_the_title_and_mode() {
        let recipe = parse(
            "migracja",
            "---\ntitle: Nowa migracja\nmode: wykonaj\n---\nDodaj migrację {input}.\n",
            None,
        );
        assert_eq!(recipe.title, "Nowa migracja");
        assert_eq!(recipe.mode, agent::Mode::Execute);
        assert_eq!(recipe.body, "Dodaj migrację {input}.");
        let plain = parse("api", "# Endpoint\n\nDodaj endpoint.", None);
        assert_eq!(
            (plain.title.as_str(), plain.mode, plain.body.as_str()),
            ("Endpoint", agent::Mode::Ask, "Dodaj endpoint.")
        );
    }

    #[test]
    fn calls_and_placeholders() {
        assert_eq!(
            call("/tests src/a.rs edge cases"),
            Some(("tests", "src/a.rs edge cases"))
        );
        assert_eq!(call("  /review"), Some(("review", "")));
        assert_eq!(call("why / how"), None);
        assert_eq!(call("/"), None);
        let recipe = parse("x", "Test {file}.\n{selection}\n{diff}", None);
        let values = Values {
            file: Some("src/a.rs".into()),
            selection: Some("fn a() {}".into()),
            diff: None,
        };
        let text = expand(&recipe, "fast", &values);
        assert!(
            text.starts_with("Test src/a.rs.\nSelected code:\n```\nfn a() {}\n```"),
            "{text}"
        );
        assert!(text.contains("(no uncommitted changes)"), "{text}");
        assert!(text.ends_with("fast"), "{text}");
    }

    #[test]
    fn project_recipes_override_built_in_ones() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(directory(temp.path())).unwrap();
        fs::write(
            directory(temp.path()).join("testy.md"),
            "# Testy PHPUnit\nNapisz testy PHPUnit.",
        )
        .unwrap();
        fs::write(directory(temp.path()).join("notes.txt"), "not a recipe").unwrap();
        let recipes = load(temp.path());
        let tests: Vec<_> = recipes
            .iter()
            .filter(|recipe| recipe.name == "testy")
            .collect();
        assert_eq!(tests.len(), 1);
        assert_eq!(tests[0].title, "Testy PHPUnit");
        assert!(tests[0].path.is_some());
        assert!(recipes
            .iter()
            .any(|recipe| recipe.name == "review" && recipe.path.is_none()));
        assert!(!recipes.iter().any(|recipe| recipe.name == "notes"));
        assert!(!recipes.iter().any(|recipe| recipe.name == "tests"));
    }

    #[test]
    fn legacy_slash_ids_map_to_the_english_ones() {
        assert_eq!(current_name("testy"), "tests");
        assert_eq!(current_name("wyjasnij"), "explain");
        assert_eq!(current_name("uporzadkuj"), "tidy");
        assert_eq!(current_name("review"), "review");
        assert_eq!(mode_named("zapytaj"), Some(agent::Mode::Ask));
        assert_eq!(mode_named("Execute"), Some(agent::Mode::Execute));
    }
}
