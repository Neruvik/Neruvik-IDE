//! The project's directories inside a container.

use neruvik_plugin_sdk::targets::{Os, PathPair};
use serde::Deserialize;

/// More pairs than anyone reads. Neruvik takes 64.
const MOST: usize = 32;

/// A mount as `docker inspect` lists it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Mount {
    #[serde(rename = "Type")]
    pub kind: String,
    pub source: String,
    pub destination: String,
}

/// A path of the place where `docker` runs, to compare with others there: with `/` between its
/// parts and without one at the end. Docker Desktop shows directories of the computer below a
/// directory of its virtual machine.
fn comparable(path: &str, os: Option<Os>) -> String {
    let mut path = path.to_owned();
    let drive = |path: &str| {
        let bytes = path.as_bytes();
        bytes.first().is_some_and(u8::is_ascii_alphabetic) && matches!(bytes.get(1), Some(b':'))
    };
    if os == Some(Os::Windows) || drive(&path) {
        path = path.replace('\\', "/");
        for machine in ["/run/desktop/mnt/host/", "/host_mnt/"] {
            if let Some(rest) = path.strip_prefix(machine) {
                path = format!("/{rest}");
            }
        }
        // `/c/work` is `c:/work`.
        let bytes = path.as_bytes();
        if bytes.first() == Some(&b'/')
            && bytes.get(1).is_some_and(u8::is_ascii_alphabetic)
            && matches!(bytes.get(2), None | Some(b'/'))
        {
            path = format!("{}:{}", &path[1..2], &path[2..]);
        }
    } else if os == Some(Os::Macos)
        && let Some(rest) = path.strip_prefix("/host_mnt/")
    {
        path = format!("/{rest}");
    }
    path.trim_end_matches('/').to_owned()
}

/// The part of `path` below `directory`: empty when they are the same.
fn below<'p>(path: &'p str, directory: &str) -> Option<&'p str> {
    let rest = path.strip_prefix(directory)?;
    if rest.is_empty() {
        return Some(rest);
    }
    rest.strip_prefix('/')
}

/// The same for paths of a computer. Windows does not tell capital letters from small ones.
fn below_there<'p>(path: &'p str, directory: &str) -> Option<&'p str> {
    let windows = path.as_bytes().get(1) == Some(&b':');
    let start = path.get(..directory.len())?;
    if windows && start.eq_ignore_ascii_case(directory) {
        return below(path, start);
    }
    below(path, directory)
}

/// Joins a directory in a container and a path relative to it.
pub fn join(directory: &str, path: &str) -> String {
    match path.trim_matches('/') {
        "" | "." => directory.to_owned(),
        path => format!("{}/{path}", directory.trim_end_matches('/')),
    }
}

/// The directories of the project that the mounts show in the container.
pub fn from_mounts(mounts: &[Mount], root: &str, os: Option<Os>, origin: &str) -> Vec<PathPair> {
    let root = comparable(root, os);
    let mut pairs: Vec<PathPair> = Vec::new();
    for mount in mounts.iter().filter(|mount| mount.kind == "bind") {
        let source = comparable(&mount.source, os);
        let (project, inside) = if let Some(rest) = below_there(&root, &source) {
            (".", rest)
        } else if let Some(rest) = below_there(&source, &root) {
            (rest, "")
        } else {
            continue;
        };
        let target = join(&mount.destination, inside);
        // Another mount over a part of this one hides what is below it.
        let hidden = mounts.iter().any(|other| {
            other.destination.len() > mount.destination.len()
                && below(&target, other.destination.trim_end_matches('/')).is_some()
        });
        if !hidden && target.starts_with('/') && !pairs.iter().any(|pair| pair.project == project) {
            pairs.push(PathPair {
                project: project.to_owned(),
                target,
                origin: origin.to_owned(),
            });
        }
    }
    pairs.sort_by(|a, b| (a.project != ".", &a.project).cmp(&(b.project != ".", &b.project)));
    pairs.truncate(MOST);
    pairs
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

#[cfg(test)]
mod tests {
    use super::*;

    fn bind(source: &str, destination: &str) -> Mount {
        Mount {
            kind: "bind".into(),
            source: source.into(),
            destination: destination.into(),
        }
    }

    fn found(mounts: &[Mount], root: &str, os: Option<Os>) -> Vec<(String, String)> {
        let pairs = from_mounts(mounts, root, os, "from a mount");
        pairs
            .into_iter()
            .map(|pair| (pair.project, pair.target))
            .collect()
    }

    fn pair(project: &str, target: &str) -> (String, String) {
        (project.into(), target.into())
    }

    #[test]
    fn only_mounts_of_the_project_are_pairs() {
        let root = "/home/ada/shop";
        let linux = Some(Os::Linux);
        let cases = [
            (vec![bind(root, "/app")], vec![pair(".", "/app")]),
            (
                vec![bind("/home/ada", "/work/")],
                vec![pair(".", "/work/shop")],
            ),
            (
                vec![bind("/", "/host")],
                vec![pair(".", "/host/home/ada/shop")],
            ),
            (vec![bind(root, "/")], vec![pair(".", "/")]),
            (
                vec![
                    bind("/home/ada/shop/web/src", "/srv"),
                    bind("/home/ada/shop", "/app"),
                ],
                vec![pair(".", "/app"), pair("web/src", "/srv")],
            ),
            // A neighbour with a similar name, and another place.
            (
                vec![bind("/home/ada/shop-old", "/app"), bind("/etc", "/etc")],
                vec![],
            ),
            // The volume hides the project below the mount of its parent.
            (
                vec![
                    bind("/home/ada", "/work"),
                    Mount {
                        kind: "volume".into(),
                        source: "/var/lib/docker/volumes/x/_data".into(),
                        destination: "/work/shop".into(),
                    },
                ],
                vec![],
            ),
        ];
        for (mounts, expected) in cases {
            assert_eq!(found(&mounts, root, linux), expected, "{mounts:?}");
            assert_eq!(found(&mounts, root, None), expected, "{mounts:?}");
        }
    }

    #[test]
    fn windows_paths_are_compared_as_windows_does() {
        for source in [
            r"C:\Users\Ada\Shop",
            "c:/users/ada/shop/",
            "/run/desktop/mnt/host/c/Users/Ada/Shop",
            "/host_mnt/c/Users/Ada/Shop",
            "/c/Users/Ada/Shop",
        ] {
            let mounts = [bind(source, "/app")];
            let pairs = found(&mounts, r"C:\Users\ada\shop", Some(Os::Windows));
            assert_eq!(pairs, [pair(".", "/app")], "{source}");
        }
        let mounts = [bind("/host_mnt/Users/ada/shop", "/app")];
        assert_eq!(
            found(&mounts, "/Users/ada/shop", Some(Os::Macos)),
            [pair(".", "/app")]
        );
    }

    #[test]
    fn names_keep_their_letters() {
        let windows = Some(Os::Windows);
        let root = r"C:\Work\Shop";
        let above = found(&[bind("c:/work", "/w")], root, windows);
        assert_eq!(above, [pair(".", "/w/Shop")]);
        let inside = found(&[bind(r"c:\work\shop\Web", "/web")], root, windows);
        assert_eq!(inside, [pair("Web", "/web")]);
    }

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
}
