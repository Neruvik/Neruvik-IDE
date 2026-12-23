//! `import` in scripts: which local files a script needs, found before it runs so that the
//! engine itself never reads a file. Only relative paths to `.js` and `.mjs` files inside the
//! project are followed.

use regex::Regex;
use std::{collections::BTreeMap, fs, path::Path, sync::LazyLock};

/// The most files one script may pull in, and the most bytes of each.
const MAX_FILES: usize = 64;
const MAX_BYTES: u64 = 1024 * 1024;

static IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^\s*import\b\s*(?:[^'";(]*?\bfrom\s*)?['"]([^'"]+)['"]"#)
        .unwrap_or_else(|_| unreachable!("the pattern is fixed and valid"))
});
static REEXPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^\s*export\b[^'";=(]*?\bfrom\s*['"]([^'"]+)['"]"#)
        .unwrap_or_else(|_| unreachable!("the pattern is fixed and valid"))
});
static MODULE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^\s*(?:import\s*[\w{*"']|export\s)"#)
        .unwrap_or_else(|_| unreachable!("the pattern is fixed and valid"))
});

/// Whether `source` uses `import` or `export`, which makes it a module rather than plain code.
pub fn is_module(source: &str) -> bool {
    MODULE.is_match(source)
}

/// The paths the code imports, as written.
pub fn imports(source: &str) -> Vec<String> {
    IMPORT
        .captures_iter(source)
        .chain(REEXPORT.captures_iter(source))
        .map(|found| found[1].to_owned())
        .collect()
}

/// The name of the file `name` stands for, seen from the module `base`: `a/b.js` and
/// `../c` give `c.js`. Names are paths from the project's root, with `/`. Bare names such
/// as `lodash` have no file and give `None`, as does a path that leaves the project.
pub fn resolve(base: &str, name: &str) -> Option<String> {
    if !name.starts_with('.') {
        return None;
    }
    let mut parts: Vec<&str> = base.split('/').collect();
    parts.pop();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    let mut joined = parts.join("/");
    if !Path::new(&joined)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("js") || e.eq_ignore_ascii_case("mjs"))
    {
        joined.push_str(".js");
    }
    Some(joined)
}

/// Reads every file `source` imports, and what those import in turn. `entry` is the name of
/// the file `source` is in.
///
/// # Errors
///
/// Fails, saying which import, when a file is missing, leaves the project, is not a script or
/// is too large, or when there are too many.
pub fn collect(root: &Path, entry: &str, source: &str) -> Result<BTreeMap<String, String>, String> {
    let mut found = BTreeMap::new();
    let mut queue = vec![(entry.to_owned(), source.to_owned())];
    while let Some((name, text)) = queue.pop() {
        for import in imports(&text) {
            let resolved = resolve(&name, &import).ok_or_else(|| {
                t!("http.script.import.relative", name = import, file = name).into_owned()
            })?;
            if found.contains_key(&resolved) || resolved == entry {
                continue;
            }
            if found.len() >= MAX_FILES {
                return Err(t!("http.script.import.limit", max = MAX_FILES).into_owned());
            }
            let content = read(root, &resolved).map_err(|why| {
                t!("http.script.import.failed", name = import, why = why).into_owned()
            })?;
            queue.push((resolved.clone(), content.clone()));
            found.insert(resolved, content);
        }
    }
    Ok(found)
}

/// The text of the project file `name`, which must lie inside `root`.
///
/// # Errors
/// Returns an error when the script is outside the project, missing, unreadable, or too large.
pub fn read(root: &Path, name: &str) -> Result<String, String> {
    let path = root.join(name);
    let inside = dunce::canonicalize(&path)
        .ok()
        .zip(dunce::canonicalize(root).ok())
        .filter(|(path, root)| path.starts_with(root))
        .map(|(path, _)| path)
        .ok_or_else(|| t!("http.script.import.missing", path = name).into_owned())?;
    let size = fs::metadata(&inside).map_err(|e| e.to_string())?.len();
    if size > MAX_BYTES {
        return Err(t!("http.script.import.large", path = name).into_owned());
    }
    fs::read_to_string(&inside).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[test]
    fn imports_are_found_in_every_form() {
        let source = "import a from './a.js';\nimport { b,\n  c } from \"../b\";\nimport './side.js'\nexport * from './d.js';\nconst x = import('./e.js');\nexport const y = 'f.js';\n";
        assert_eq!(imports(source), ["./a.js", "../b", "./side.js", "./d.js"]);
        assert!(is_module(source));
        assert!(!is_module("client.log('import x')\nconst important = 1;"));
    }

    #[test]
    fn names_resolve_from_the_importing_file_and_stay_inside_the_project() {
        assert_eq!(resolve("a/b.http", "./c.js").as_deref(), Some("a/c.js"));
        assert_eq!(resolve("a/b.js", "../c").as_deref(), Some("c.js"));
        assert_eq!(resolve("b.js", "../c.js"), None);
        assert_eq!(resolve("b.js", "lodash"), None);
        assert_eq!(
            resolve("x/y.js", "./z/../w.mjs").as_deref(),
            Some("x/w.mjs")
        );
    }

    #[test]
    fn collecting_follows_imports_and_refuses_files_outside_the_project() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("project");
        fs::create_dir_all(root.join("lib"))?;
        fs::write(
            root.join("lib/a.js"),
            "import { b } from './b.js';\nexport const a = b;",
        )?;
        fs::write(root.join("lib/b.js"), "export const b = 1;")?;
        fs::write(dir.path().join("secret.js"), "export const s = 1;")?;
        let found = collect(&root, "api.http", "import { a } from './lib/a';").unwrap_or_default();
        assert_eq!(found.keys().collect::<Vec<_>>(), ["lib/a.js", "lib/b.js"]);
        let outside = collect(&root, "api.http", "import { s } from '../secret.js';");
        assert!(outside.is_err(), "{outside:?}");
        let missing = collect(&root, "api.http", "import './nope.js';");
        assert!(missing.is_err());
        Ok(())
    }
}
