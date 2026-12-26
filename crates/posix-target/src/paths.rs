//! The project's directories in a place whose paths have `/`.

use neruvik_plugin_sdk::targets::{Directory, PathPair};

/// The part of `path` below `directory`: empty when they are the same.
pub fn below<'p>(path: &'p str, directory: &str) -> Option<&'p str> {
    let rest = path.strip_prefix(directory)?;
    if rest.is_empty() {
        return Some(rest);
    }
    rest.strip_prefix('/')
}

/// Joins a directory there and a path relative to it.
pub fn join(directory: &str, path: &str) -> String {
    match path.trim_matches('/') {
        "" | "." => directory.to_owned(),
        path => format!("{}/{path}", directory.trim_end_matches('/')),
    }
}

/// Where a directory of the project is, by the pair closest to it.
pub fn map(pairs: &[PathPair], path: &str) -> Option<String> {
    let path = plain(path);
    let found = pairs.iter().filter_map(|pair| {
        let project = plain(&pair.project);
        let rest = if project == "." {
            if path == "." { "" } else { path }
        } else {
            below(path, project)?
        };
        let depth = if project == "." { 0 } else { project.len() };
        Some((depth, join(&pair.target, rest)))
    });
    found.max_by_key(|(depth, _)| *depth).map(|(_, path)| path)
}

/// A relative path without what does not change it.
pub fn plain(path: &str) -> &str {
    let mut path = path.trim_end_matches('/');
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.trim_start_matches('/');
    }
    if path.is_empty() { "." } else { path }
}

/// Where a program starts. `own` is the directory of the project in the settings of the target: it
/// is that of the project, and what is below follows the pairs of paths first. Empty when no
/// directory is known or needed.
///
/// # Errors
/// Returns a directory of the project that is nowhere in the target.
pub fn directory<'p>(
    wanted: &'p Directory,
    own: &str,
    pairs: &[PathPair],
) -> Result<String, &'p str> {
    let path = match wanted {
        Directory::Any => return Ok(String::new()),
        Directory::Absolute(path) => return Ok(path.clone()),
        Directory::Project(path) => plain(path),
    };
    if path == "." && !own.is_empty() {
        return Ok(own.to_owned());
    }
    match (map(pairs, path), path, own) {
        (Some(mapped), ..) => Ok(mapped),
        (None, ".", _) => Ok(String::new()),
        (None, path, "") => Err(path),
        (None, path, own) => Ok(join(own, path)),
    }
}

/// Where a program starts for the project's directory itself, when it is known.
pub fn root(own: &str, pairs: &[PathPair]) -> Option<String> {
    let found = directory(&Directory::Project(".".into()), own, pairs).ok()?;
    found.starts_with('/').then_some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_is_mapped_by_the_closest_pair() {
        let pairs =
            [(".", "/app"), ("web/src", "/srv"), ("we", "/no")].map(|(project, target)| PathPair {
                project: project.into(),
                target: target.into(),
                ..PathPair::default()
            });
        for (path, target) in [
            (".", "/app"),
            ("", "/app"),
            ("./tests/", "/app/tests"),
            ("web", "/app/web"),
            ("web/src", "/srv"),
            ("web/src/css", "/srv/css"),
        ] {
            assert_eq!(map(&pairs, path).as_deref(), Some(target), "{path}");
        }
        assert_eq!(map(&pairs[1..], "tests"), None);
        assert_eq!(join("/", "a"), "/a");
    }

    #[test]
    fn a_program_starts_in_the_directory_of_the_target_or_below_it() {
        let pairs = [PathPair {
            project: "web".into(),
            target: "/srv/www".into(),
            ..PathPair::default()
        }];
        let project = |path: &str| Directory::Project(path.into());
        for (wanted, own, found) in [
            (Directory::Any, "/app", Ok("")),
            (Directory::Absolute("/x".into()), "/app", Ok("/x")),
            (project("."), "/app", Ok("/app")),
            (project("web/css"), "/app", Ok("/srv/www/css")),
            (project("src"), "/app", Ok("/app/src")),
            (project("."), "", Ok("")),
            (project("./src"), "", Err("src")),
        ] {
            let result = directory(&wanted, own, &pairs);
            assert_eq!(result, found.map(str::to_owned), "{wanted:?}");
        }
    }
}
