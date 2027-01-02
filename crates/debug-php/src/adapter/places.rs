//! Where the files of a program are, which can run in a container or on another computer.

use crate::exchange::Claim;
use neruvik_plugin_sdk::paths::PathMap;
use neruvik_plugin_sdk::targets::PathPair;
use serde_json::Value;
use std::net::IpAddr;
use std::path::Path;

/// The run targets of the project, which know where its files are in them. The editor says it
/// once it knows, and only the first program from another place waits for that.
#[derive(Default)]
pub(super) struct Remote {
    maps: Option<Vec<PathMap>>,
}

/// What the first file of a program is. The files have their paths in the project.
pub(super) enum Place {
    Here(String),
    There(PathMap, String),
    Unknown,
}

impl Remote {
    pub(super) fn is_known(&self) -> bool {
        self.maps.is_some()
    }

    /// Takes the pairs of paths of each run target.
    pub(super) fn learn(&mut self, root: &Path, targets: &Value) {
        let targets: Vec<Vec<PathPair>> =
            serde_json::from_value(targets.clone()).unwrap_or_default();
        let maps = targets.iter().map(|pairs| PathMap::new(root, pairs));
        self.maps = Some(maps.collect());
    }

    /// How sure it is that a program is of this project, how much of its path says so, and for a
    /// guess a file there with the text that it has here.
    pub(super) fn claim(
        &self,
        root: &Path,
        path: &str,
    ) -> (Claim, usize, Option<(String, String)>) {
        match self.find(root, path) {
            Place::Here(_) => (Claim::Here, root.as_os_str().len(), None),
            Place::Unknown => (Claim::None, 0, None),
            Place::There(map, file) => {
                let known = self.maps.iter().flatten();
                let mut known = known.filter_map(|map| map.to_project(path));
                // The end of a path is as long as the file, and the rest is of the target.
                if known.any(|one| one == file) {
                    return (Claim::Target, path.len().saturating_sub(file.len()), None);
                }
                (Claim::Guess, file.len(), proof(root, &map, &file))
            }
        }
    }

    /// Finds the file of a program. Without a run target that has it, a path with the same end
    /// tells where the project is.
    pub(super) fn find(&self, root: &Path, path: &str) -> Place {
        if let Some(inside) = here(root, path) {
            return Place::Here(inside);
        }
        for map in self.maps.iter().flatten() {
            let file = map.to_project(path);
            if let Some(file) = file.filter(|file| root.join(file).is_file()) {
                return Place::There(map.clone(), file);
            }
        }
        guess(root, path).unwrap_or(Place::Unknown)
    }
}

/// Whether the program is where the project is.
pub(super) fn is_here(root: &Path, path: &str) -> bool {
    here(root, path).is_some()
}

/// A file that tells projects apart: that of Composer, as many have the same `index.php`.
fn proof(root: &Path, map: &PathMap, file: &str) -> Option<(String, String)> {
    let first = Path::new(file).components().next();
    let inner = first.map(|first| root.join(first).join("composer.json"));
    let files = [
        Some(root.join("composer.json")),
        inner,
        Some(root.join(file)),
    ];
    files.into_iter().flatten().find_map(|file| {
        let text = std::fs::read_to_string(&file).ok()?;
        Some((map.to_target(&file)?, text))
    })
}

fn here(root: &Path, path: &str) -> Option<String> {
    let real = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let path = Path::new(path);
    let inside = path.strip_prefix(root).or_else(|_| path.strip_prefix(real));
    Some(inside.ok()?.to_string_lossy().replace('\\', "/"))
}

/// The longest end of the path that is a file of the project, or of a directory in it.
fn guess(root: &Path, path: &str) -> Option<Place> {
    let (pair, file) = pair(root, path)?;
    Some(Place::There(PathMap::new(root, &[pair]), file))
}

fn pair(root: &Path, path: &str) -> Option<(PathPair, String)> {
    let windows = !path.starts_with('/');
    let separators: &[char] = if windows { &['/', '\\'] } else { &['/'] };
    let directories = std::fs::read_dir(root).into_iter().flatten().flatten();
    let directories = directories.filter(|entry| entry.path().is_dir());
    let mut directories: Vec<String> = directories
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            !name.starts_with('.') && !matches!(name.as_str(), "vendor" | "node_modules")
        })
        .collect();
    directories.sort();
    directories.insert(0, String::new());
    for (at, _) in path.match_indices(separators) {
        let end = path[at + 1..].replace('\\', "/");
        if end.is_empty() || end.split('/').any(|part| part == "..") {
            continue;
        }
        for directory in &directories {
            if !root.join(directory).join(&end).is_file() {
                continue;
            }
            let file = Path::new(directory).join(&end);
            let target = &path[..at];
            let bare = target.is_empty() || target.ends_with(':');
            let pair = PathPair {
                project: if directory.is_empty() { "." } else { directory }.to_owned(),
                target: if bare { &path[..=at] } else { target }.to_owned(),
                ..PathPair::default()
            };
            return Some((pair, file.to_string_lossy().replace('\\', "/")));
        }
    }
    None
}

/// The path in a URI of Xdebug, as the computer of the program writes it.
pub(crate) fn remote_path(uri: &str) -> Option<String> {
    let uri = url::Url::parse(uri)
        .ok()
        .filter(|uri| uri.scheme() == "file")?;
    let path = percent_encoding::percent_decode_str(uri.path());
    let path = path.decode_utf8_lossy().into_owned();
    let bytes = path.as_bytes();
    if bytes.get(2) == Some(&b':') && bytes[1].is_ascii_alphabetic() {
        return Some(path[1..].replace('/', "\\"));
    }
    Some(match uri.host_str().filter(|host| *host != "localhost") {
        Some(host) => format!(r"\\{host}{}", path.replace('/', "\\")),
        None => path,
    })
}

/// The URI of a path on the computer of the program.
pub(super) fn remote_uri(path: &str) -> Option<url::Url> {
    let mut uri = url::Url::parse("file:///").ok()?;
    if path.starts_with('/') {
        uri.set_path(&path.replace('%', "%25"));
    } else {
        uri.set_path(&format!("/{}", path.replace('%', "%25").replace('\\', "/")));
    }
    Some(uri)
}

/// Xdebug can be on this computer, in a container or a virtual machine. Nobody from the internet
/// has a program to debug here.
pub(crate) fn is_near(from: IpAddr) -> bool {
    match from {
        IpAddr::V4(from) => from.is_loopback() || from.is_private() || from.is_link_local(),
        IpAddr::V6(from) => from.is_loopback(),
    }
}

/// The last name in a path of any system.
pub(super) fn last_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Whether an expression is a variable or a part of one, such as `$cart->items["a"]`, and has
/// nothing to calculate.
pub(super) fn is_path(expression: &str) -> bool {
    let word = |letter: char| letter.is_alphanumeric() || letter == '_';
    let Some(mut rest) = expression.strip_prefix('$') else {
        return false;
    };
    loop {
        let after = rest.trim_start_matches(word);
        if after.len() == rest.len() {
            return false;
        }
        rest = after;
        while let Some(inner) = rest.strip_prefix('[') {
            let Some((key, after)) = inner.split_once(']') else {
                return false;
            };
            let digits = !key.is_empty() && key.chars().all(|letter| letter.is_ascii_digit());
            let quoted = ['"', '\''].into_iter().any(|mark| {
                let key = key
                    .strip_prefix(mark)
                    .and_then(|key| key.strip_suffix(mark));
                key.is_some_and(|key| !key.contains(['"', '\'', '\\', '$']))
            });
            if !digits && !quoted {
                return false;
            }
            rest = after;
        }
        if rest.is_empty() {
            return true;
        }
        let Some(after) = rest.strip_prefix("->") else {
            return false;
        };
        rest = after;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_a_path_tells_where_the_project_is() {
        let temp = tempfile::tempdir().expect("a directory");
        let root = temp.path();
        for file in ["public/index.php", "index.php", "api/src/Cart.php"] {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().expect("a directory")).expect("a directory");
            std::fs::write(file, "").expect("a file");
        }
        let found = |path: &str| {
            let found = pair(root, path);
            found.map(|(pair, file)| [pair.project, pair.target, file].join(" "))
        };
        let same = |path: &str, wanted: &str| assert_eq!(found(path).as_deref(), Some(wanted));
        same(
            "/var/www/html/public/index.php",
            ". /var/www/html public/index.php",
        );
        same("/srv/index.php", ". /srv index.php");
        same("/index.php", ". / index.php");
        same("/app/src/Cart.php", "api /app api/src/Cart.php");
        same(r"C:\web\public\index.php", r". C:\web public/index.php");
        assert_eq!(found("/usr/share/other.php"), None);

        let remote = Remote::default();
        let here = root.join("index.php");
        let place = remote.find(root, here.to_str().expect("a path"));
        assert!(matches!(place, Place::Here(file) if file == "index.php"));
        let place = remote.find(root, "/var/www/html/public/index.php");
        let Place::There(map, _) = place else {
            panic!("the container is found");
        };
        let file = root.join("api/src/Cart.php");
        assert_eq!(
            map.to_target(&file).as_deref(),
            Some("/var/www/html/api/src/Cart.php")
        );
    }

    #[test]
    fn paths_become_uris_and_come_back() {
        for (path, uri) in [
            ("/my shop/50%.php", "file:///my%20shop/50%25.php"),
            (r"C:\web\a.php", "file:///C:/web/a.php"),
        ] {
            assert_eq!(remote_uri(path).expect("a URI").as_str(), uri);
            assert_eq!(remote_path(uri).as_deref(), Some(path));
        }
        assert_eq!(remote_path("dbgp://1"), None);
    }

    #[test]
    fn a_path_in_memory_has_nothing_to_calculate() {
        for path in ["$a", "$this->items", "$a[0]['b c'][\"d\"]->e_1"] {
            assert!(is_path(path), "{path}");
        }
        for other in [
            "a",
            "$",
            "$a + 1",
            "$a->b()",
            "$a[$b]",
            "$a['x$y']",
            "$a->",
            "$a[]",
            "$$a",
        ] {
            assert!(!is_path(other), "{other}");
        }
    }
}
