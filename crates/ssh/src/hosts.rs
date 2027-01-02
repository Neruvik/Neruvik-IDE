//! The hosts that the person's own settings of SSH name, to choose from.
//!
//! What a name stands for is asked from `ssh -G`, which knows every rule of these files. Here the
//! names are only found.

use crate::client::{self, HOST};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The file, as it is shown.
pub const FILE: &str = "~/.ssh/config";

/// `ssh` gives up at the same depth.
const DEPTH: usize = 16;
/// Files that are read at most, so that patterns cannot keep the form waiting.
const FILES: usize = 256;
const SIZE: u64 = 1024 * 1024;
/// More hosts are not listed. They can still be typed.
const HOSTS: usize = 1000;
/// Longer names and addresses do not fit into an option.
const LENGTH: usize = 255;

/// A name from the file.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Entry {
    pub name: String,
    /// Where it leads, when the file says so in the same block.
    pub address: String,
}

/// The names that stand for one host each, in the order of the file. `home` is the person's home
/// directory.
#[must_use]
pub fn read(home: &Path) -> Vec<Entry> {
    let mut reader = Reader {
        home,
        files: 0,
        entries: Vec::new(),
        seen: BTreeSet::new(),
    };
    reader.file(&home.join(".ssh").join("config"), 0);
    reader.entries
}

struct Reader<'a> {
    home: &'a Path,
    files: usize,
    entries: Vec<Entry>,
    seen: BTreeSet<String>,
}

impl Reader<'_> {
    fn file(&mut self, path: &Path, depth: usize) {
        // A pipe would never end.
        let usable = fs::metadata(path).is_ok_and(|data| data.is_file() && data.len() <= SIZE);
        if depth > DEPTH || self.files >= FILES || !usable {
            return;
        }
        self.files += 1;
        let Ok(bytes) = fs::read(path) else {
            return;
        };
        // The entries of the block that the line is in.
        let mut block: Vec<usize> = Vec::new();
        for line in String::from_utf8_lossy(&bytes).lines() {
            let mut words = words(line).into_iter();
            let Some(keyword) = words.next() else {
                continue;
            };
            match keyword.to_ascii_lowercase().as_str() {
                "host" => block = self.hosts(words),
                "match" => block.clear(),
                "hostname" => {
                    let address = words.next().unwrap_or_default();
                    for index in &block {
                        self.entries[*index].lead_to(&address);
                    }
                }
                "include" => {
                    for pattern in words {
                        for path in self.included(&pattern) {
                            self.file(&path, depth + 1);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Adds the names of a `Host` line, without patterns and what cannot be a host here. The
    /// places of the new ones: the first block of a name counts.
    fn hosts(&mut self, names: impl Iterator<Item = String>) -> Vec<usize> {
        let mut block = Vec::new();
        for name in names {
            let usable = !name.is_empty()
                && name.len() <= LENGTH
                && client::wrong(HOST, &name).is_none()
                && self.entries.len() < HOSTS;
            if usable && self.seen.insert(name.clone()) {
                block.push(self.entries.len());
                self.entries.push(Entry {
                    name,
                    address: String::new(),
                });
            }
        }
        block
    }

    /// The files of an `Include`, in the order that `ssh` reads them.
    fn included(&self, pattern: &str) -> Vec<PathBuf> {
        let path = match pattern.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            // An absolute path replaces the directory.
            None => self.home.join(".ssh").join(pattern),
        };
        let mut found = vec![PathBuf::new()];
        for part in path.components() {
            let name = part.as_os_str().to_string_lossy();
            if !name.contains(['*', '?']) {
                for path in &mut found {
                    path.push(part);
                }
                continue;
            }
            found = found
                .iter()
                .flat_map(|directory| matching(directory, &name))
                .take(FILES)
                .collect();
        }
        found
    }
}

impl Entry {
    /// The first address counts, as for `ssh`.
    fn lead_to(&mut self, address: &str) {
        let address = address.replace("%h", &self.name);
        if self.address.is_empty() && address.len() <= LENGTH && !address.contains('%') {
            self.address = address;
        }
    }
}

/// What a directory has with a name like this, sorted.
fn matching(directory: &Path, pattern: &str) -> Vec<PathBuf> {
    let Ok(listed) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = listed
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            // A pattern does not find hidden files unless it says so.
            (pattern.starts_with('.') || !name.starts_with('.'))
                && client::matches(pattern.as_bytes(), name.as_bytes())
        })
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

/// The keyword of a line and its values. `=` can be between them, a value can be in quotes, and a
/// comment has no words.
fn words(line: &str) -> Vec<String> {
    let line = line.trim();
    let end = line
        .find(|letter: char| letter.is_whitespace() || letter == '=')
        .unwrap_or(line.len());
    let (keyword, rest) = line.split_at(end);
    if keyword.is_empty() || keyword.starts_with('#') {
        return Vec::new();
    }
    let rest = rest.trim_start();
    let mut rest = rest.strip_prefix('=').unwrap_or(rest).trim_start();
    let mut words = vec![keyword.to_owned()];
    while !rest.is_empty() && !rest.starts_with('#') {
        let (word, after) = match rest.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
            None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
        };
        words.push(word.to_owned());
        rest = after.trim_start();
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(files: &[(&str, &str)]) -> tempfile::TempDir {
        let home = tempfile::tempdir().expect("a home directory");
        for (name, text) in files {
            let path = home.path().join(name);
            fs::create_dir_all(path.parent().expect("its directory")).expect("a directory");
            fs::write(path, text).expect("a file");
        }
        home
    }

    fn found(files: &[(&str, &str)]) -> Vec<(String, String)> {
        let entries = read(home(files).path());
        let pair = |entry: Entry| (entry.name, entry.address);
        entries.into_iter().map(pair).collect()
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        let owned = |(name, address): &(&str, &str)| ((*name).into(), (*address).into());
        expected.iter().map(owned).collect()
    }

    #[test]
    fn only_names_of_one_host_are_listed() {
        let config = "# Host old\n\
                      HostName everywhere.example.com\n\
                      Host build\n  hostname = build.example.com\n  HostName second.example.com\n\
                      host \"one\" two *.corp !three -oProxyCommand=id a;b # four\n\
                      \tHostName %h.example.com\n\
                      Match host build\n  HostName matched.example.com\n\
                      Host build plain\nHostName late.example.com\n\
                      Host *\n  User ada\n";
        let expected = [
            ("build", "build.example.com"),
            ("one", "one.example.com"),
            ("two", "two.example.com"),
            ("plain", "late.example.com"),
        ];
        assert_eq!(found(&[(".ssh/config", config)]), pairs(&expected));
    }

    #[test]
    fn included_files_are_read_in_their_order() {
        let config = "Include conf.d/*.conf missing ~/work/ssh\nHost own\n";
        let expected = [("a", "10.0.0.1"), ("b", ""), ("work", ""), ("own", "")];
        let files = [
            (".ssh/config", config),
            (".ssh/conf.d/2.conf", "Host b\n"),
            (".ssh/conf.d/1.conf", "Host a\nHostName 10.0.0.1\n"),
            (".ssh/conf.d/.hidden.conf", "Host hidden\n"),
            (".ssh/conf.d/notes", "Host notes\n"),
            ("work/ssh", "Host work\n"),
        ];
        assert_eq!(found(&files), pairs(&expected));
    }

    #[test]
    fn a_file_that_includes_itself_ends() {
        let files = [(".ssh/config", "Include config config\nHost build\n")];
        assert_eq!(found(&files), pairs(&[("build", "")]));
    }

    #[test]
    fn no_file_has_no_hosts() {
        assert_eq!(found(&[]), pairs(&[]));
        assert_eq!(found(&[(".ssh/config/inside", "Host a\n")]), pairs(&[]));
    }
}
