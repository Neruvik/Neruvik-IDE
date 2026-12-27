//! Where a path of Windows is in a distribution.
//!
//! Paths are texts that every system reads the same way: `std::path` would read them as those of
//! the system that runs this.

use crate::distributions;

/// A path as Windows, or a distribution, writes it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Location {
    /// On a drive of Windows, which the distribution mounts. The parts have `/`.
    Drive { letter: char, rest: String },
    /// Inside a distribution, seen from Windows as `\\wsl.localhost\Name\...`.
    Distribution { name: String, path: String },
    /// Already a path of Linux.
    Linux(String),
}

/// Why a path is nowhere in a distribution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Refused {
    /// On another computer.
    Network,
    /// Inside another distribution.
    Distribution(String),
    /// Not a whole path.
    Relative,
}

/// Where a program starts in a distribution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum There {
    Linux(String),
    /// A path of Windows, which `wslpath` in the distribution translates: the drives can be mounted
    /// elsewhere than in `/mnt`.
    Windows(String),
}

fn parts(path: &str) -> String {
    let parts = path.split(['\\', '/']).filter(|part| !part.is_empty());
    parts.collect::<Vec<_>>().join("/")
}

impl Location {
    /// Reads a path.
    ///
    /// # Errors
    /// Returns why no distribution has it.
    pub fn read(path: &str) -> Result<Self, Refused> {
        if path.starts_with('/') && !path.starts_with("//") {
            return Ok(Self::Linux(path.to_owned()));
        }
        let path = path.replace('/', "\\");
        let unc = |rest: &str| {
            let mut names = rest.splitn(3, '\\');
            let host = names.next().unwrap_or_default().to_ascii_lowercase();
            let name = names.next().unwrap_or_default();
            if !matches!(host.as_str(), "wsl.localhost" | "wsl$") || name.is_empty() {
                return Err(Refused::Network);
            }
            Ok(Self::Distribution {
                name: name.to_owned(),
                path: format!("/{}", parts(names.next().unwrap_or_default())),
            })
        };
        // The long forms of Windows: `\\?\C:\...` and `\\?\UNC\host\...`.
        let path = match path.strip_prefix(r"\\?\") {
            Some(long) => match long.get(..4) {
                Some(start) if start.eq_ignore_ascii_case(r"UNC\") => return unc(&long[4..]),
                _ => long,
            },
            None => match path.strip_prefix(r"\\") {
                Some(rest) => return unc(rest),
                None => &path,
            },
        };
        let mut letters = path.chars();
        match (letters.next(), letters.next(), letters.next()) {
            (Some(letter), Some(':'), None | Some('\\')) if letter.is_ascii_alphabetic() => {
                Ok(Self::Drive {
                    letter: letter.to_ascii_uppercase(),
                    rest: parts(&path[2..]),
                })
            }
            _ => Err(Refused::Relative),
        }
    }

    /// The path below this one. `relative` has `/` and is `.` for this one.
    #[must_use]
    pub fn join(&self, relative: &str) -> Self {
        let relative = parts(relative);
        let relative = relative.trim_start_matches("./");
        if relative.is_empty() || relative == "." {
            return self.clone();
        }
        let below = |path: &str| match path.trim_end_matches('/') {
            "" => format!("/{relative}"),
            path => format!("{path}/{relative}"),
        };
        match self {
            Self::Drive { letter, rest } => Self::Drive {
                letter: *letter,
                rest: below(rest).trim_start_matches('/').to_owned(),
            },
            Self::Distribution { name, path } => Self::Distribution {
                name: name.clone(),
                path: below(path),
            },
            Self::Linux(path) => Self::Linux(below(path)),
        }
    }

    /// Where it is in the distribution with this name.
    ///
    /// # Errors
    /// Returns the other distribution that it is inside of.
    pub fn there(&self, distribution: &str) -> Result<There, Refused> {
        Ok(match self {
            Self::Drive { letter, rest } => {
                There::Windows(format!("{letter}:\\{}", rest.replace('/', "\\")))
            }
            Self::Distribution { name, path } if distributions::same(name, distribution) => {
                There::Linux(path.clone())
            }
            Self::Distribution { name, .. } => return Err(Refused::Distribution(name.clone())),
            Self::Linux(path) => There::Linux(path.clone()),
        })
    }

    /// The path of Linux that it has when the drives are mounted where they are by default.
    #[must_use]
    pub fn guess(&self) -> String {
        match self {
            Self::Drive { letter, rest } => {
                let drive = format!("/mnt/{}", letter.to_ascii_lowercase());
                if rest.is_empty() {
                    drive
                } else {
                    format!("{drive}/{rest}")
                }
            }
            Self::Distribution { path, .. } | Self::Linux(path) => path.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drive_is_under_mnt() {
        for (path, there) in [
            (r"C:\a b\ż", "/mnt/c/a b/ż"),
            (r"d:\", "/mnt/d"),
            ("D:", "/mnt/d"),
            ("C:/Projekty/Neruvik/", "/mnt/c/Projekty/Neruvik"),
            (r"\\?\C:\Projekty", "/mnt/c/Projekty"),
            (r"C:\it's $HOME", "/mnt/c/it's $HOME"),
        ] {
            let location = Location::read(path).expect(path);
            assert_eq!(location.guess(), there, "{path}");
        }
        let location = Location::read(r"C:\a b").unwrap().join("./web/ż");
        assert_eq!(
            location.there("Ubuntu"),
            Ok(There::Windows(r"C:\a b\web\ż".into()))
        );
        assert_eq!(location.guess(), "/mnt/c/a b/web/ż");
        let root = Location::read(r"C:\").unwrap();
        assert_eq!(root.join(".").there("x"), Ok(There::Windows(r"C:\".into())));
        assert_eq!(root.join("web").guess(), "/mnt/c/web");
    }

    #[test]
    fn a_path_inside_a_distribution_is_only_in_that_one() {
        for path in [
            r"\\wsl.localhost\Ubuntu\home\ala ma\x",
            r"\\wsl$\ubuntu\home\ala ma\x",
            "//wsl.localhost/UBUNTU/home/ala ma/x",
            r"\\?\UNC\wsl.localhost\Ubuntu\home\ala ma\x",
            r"\\WSL.LOCALHOST\Ubuntu\home\\ala ma\x\",
        ] {
            let location = Location::read(path).expect(path);
            assert_eq!(
                location.there("Ubuntu"),
                Ok(There::Linux("/home/ala ma/x".into()))
            );
            assert!(matches!(
                location.there("Debian"),
                Err(Refused::Distribution(_))
            ));
        }
        let root = Location::read(r"\\wsl$\Ubuntu").unwrap();
        assert_eq!(root.guess(), "/");
        assert_eq!(root.join("a").guess(), "/a");
    }

    #[test]
    fn other_computers_and_parts_of_paths_are_refused() {
        for path in [
            r"\\server\share\x",
            r"\\?\UNC\server\share",
            "//server/x",
            r"\\wsl$",
        ] {
            assert_eq!(Location::read(path), Err(Refused::Network), "{path}");
        }
        for path in ["", "a", r"C:a", r"\Windows", r"\\?\Volume{1}\x"] {
            assert_eq!(Location::read(path), Err(Refused::Relative), "{path}");
        }
        assert_eq!(
            Location::read("/srv/a"),
            Ok(Location::Linux("/srv/a".into()))
        );
    }
}
