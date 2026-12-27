//! The scripts of `package.json` and `composer.json`. The files are only read, and what they say
//! is not trusted: no program is run to find something out.

use crate::workspace::Task;
use serde_json::Value;
use std::ffi::OsString;
use std::fs::File;
use std::io::Read as _;
use std::path::Path;

/// A larger file of the project is not read.
const LARGEST: u64 = 4 * 1024 * 1024;
/// More scripts than these from one file would bury the list.
const MOST: usize = 100;

/// Scripts that the package manager runs by itself, around `install`, `pack`, `publish` and
/// `version`.
const PACKAGE_HOOKS: [&str; 17] = [
    "preinstall",
    "install",
    "postinstall",
    "prepublish",
    "preprepare",
    "prepare",
    "postprepare",
    "prepublishOnly",
    "prepack",
    "postpack",
    "publish",
    "postpublish",
    "dependencies",
    "preversion",
    "version",
    "postversion",
    "pnpm:devPreinstall",
];

/// The events of Composer: a script with such a name is a hook, not a command.
/// <https://getcomposer.org/doc/articles/scripts.md>
const COMPOSER_EVENTS: [&str; 25] = [
    "pre-install-cmd",
    "post-install-cmd",
    "pre-update-cmd",
    "post-update-cmd",
    "pre-status-cmd",
    "post-status-cmd",
    "pre-archive-cmd",
    "post-archive-cmd",
    "pre-autoload-dump",
    "post-autoload-dump",
    "post-root-package-install",
    "post-create-project-cmd",
    "pre-operations-exec",
    "pre-package-install",
    "post-package-install",
    "pre-package-update",
    "post-package-update",
    "pre-package-uninstall",
    "post-package-uninstall",
    "init",
    "command",
    "pre-file-download",
    "post-file-download",
    "pre-command-run",
    "pre-pool-create",
];

/// The text of a file of the project, if it is a regular file that is not too large. Anything
/// else, such as a pipe that nobody writes to, would block.
pub(crate) fn read(path: &Path) -> Option<String> {
    if !path.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(LARGEST + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= LARGEST).then_some(text)
}

/// Whether a script name can be given to a program as one argument that it takes as a name.
///
/// On Windows the package managers are batch files, whose arguments `cmd.exe` reads again, so a
/// name with a character that it gives a meaning to is left out there.
fn offered(name: &str, windows: bool) -> bool {
    let read_again = windows && name.contains(['"', '%', '!', '^', '&', '|', '<', '>']);
    let as_option = name.starts_with('-') || name.chars().any(char::is_control);
    !(name.trim().is_empty() || as_option || read_again)
}

/// The names under `scripts`, in alphabetical order.
fn script_names(manifest: &Value, keep: impl Fn(&str, &Value) -> bool) -> Vec<&str> {
    let scripts = manifest.get("scripts").and_then(Value::as_object);
    scripts
        .into_iter()
        .flatten()
        .filter(|(name, value)| offered(name, cfg!(windows)) && keep(name, value))
        .map(|(name, _)| name.as_str())
        .take(MOST)
        .collect()
}

fn manifest(root: &Path, name: &str) -> Value {
    read(&root.join(name))
        .and_then(|text| serde_json::from_str(text.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

/// Whether `name` runs before or after another script of the package.
fn around(name: &str, scripts: &Value) -> bool {
    ["pre", "post"].into_iter().any(|prefix| {
        name.strip_prefix(prefix).is_some_and(|other| {
            scripts
                .get("scripts")
                .and_then(|all| all.get(other))
                .is_some()
        })
    })
}

fn task(file: &str, name: &str, label: String, root: &Path, args: &[&str]) -> Task {
    Task {
        id: format!("{file}:.:{name}"),
        label,
        directory: root.into(),
        args: args.iter().map(OsString::from).collect(),
    }
}

/// The scripts of the project that a person would start.
pub(crate) fn scripts(root: &Path) -> Vec<Task> {
    let package = manifest(root, "package.json");
    let declared = package.get("packageManager").and_then(Value::as_str);
    let manager = neruvik_framework::package_manager(declared, root);
    let names = script_names(&package, |name, value| {
        value.is_string() && !PACKAGE_HOOKS.contains(&name) && !around(name, &package)
    });
    let mut tasks: Vec<_> = names
        .into_iter()
        .map(|name| {
            let label = format!("{manager} run {name}");
            task("package.json", name, label, root, &[manager, "run", name])
        })
        .collect();
    let composer = manifest(root, "composer.json");
    let names = script_names(&composer, |name, value| {
        (value.is_string() || value.is_array()) && !COMPOSER_EVENTS.contains(&name)
    });
    // `run-script` also starts a script whose name is a command of Composer, such as `install`.
    tasks.extend(names.into_iter().map(|name| {
        let label = format!("composer {name}");
        let args = ["composer", "run-script", name];
        task("composer.json", name, label, root, &args)
    }));
    tasks
}

/// Whether a change of this file, relative to the project, can change what is detected.
pub(crate) fn describes_project(path: &Path) -> bool {
    let directory = path.parent().unwrap_or(Path::new(""));
    if directory != Path::new("") && directory != Path::new("apps/api") {
        return path == Path::new("bin/console");
    }
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            matches!(
                name,
                "package.json"
                    | "composer.json"
                    | "Makefile"
                    | "Cargo.toml"
                    | "go.mod"
                    | "package-lock.json"
                    | "npm-shrinkwrap.json"
                    | "pnpm-lock.yaml"
                    | "yarn.lock"
                    | "bun.lock"
                    | "bun.lockb"
                    | "composer.lock"
            )
        })
}

/// Whether a change of this path can change the tasks that the frameworks offer. A directory that
/// came or went can be told as one change, without the files in it.
pub(crate) fn describes_frameworks(path: &Path) -> bool {
    let directory = ["bin", "apps", "apps/api"];
    let manifest = describes_project(path)
        && path.file_name().is_some_and(|name| {
            !matches!(name.to_str(), Some("Makefile" | "Cargo.toml" | "go.mod"))
        });
    manifest || directory.iter().any(|other| path == Path::new(other))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn found(root: &Path) -> Vec<(String, Vec<String>)> {
        scripts(root)
            .into_iter()
            .map(|task| {
                let args = task.args.iter();
                let args = args.map(|arg| arg.to_string_lossy().into_owned());
                (task.id, args.collect())
            })
            .collect()
    }

    fn ids(root: &Path) -> Vec<String> {
        found(root).into_iter().map(|(id, _)| id).collect()
    }

    #[test]
    fn hooks_and_names_that_would_be_read_as_something_else_are_not_offered() -> std::io::Result<()>
    {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"build":"x","prebuild":"x","postbuild":"x","prettier":"x",
                "install":"x","prepare":"x","-r":"x","two\nlines":"x","  ":"x",
                "obj":{},"a b;$(c) 'd'":"x","start":"x"}}"#,
        )?;
        fs::write(
            root.join("composer.json"),
            r#"{"scripts":{"post-install-cmd":"x","test":["a","b"],"install":"x",
                "--help":"x","pre-autoload-dump":"x","cs":"x","bad":1}}"#,
        )?;
        assert_eq!(
            ids(root),
            [
                "package.json:.:a b;$(c) 'd'",
                "package.json:.:build",
                "package.json:.:prettier",
                "package.json:.:start",
                "composer.json:.:cs",
                "composer.json:.:install",
                "composer.json:.:test",
            ]
        );
        assert_eq!(found(root)[0].1, ["npm", "run", "a b;$(c) 'd'"]);
        assert_eq!(found(root)[6].1, ["composer", "run-script", "test"]);
        assert!(offered("a&b", false));
        for name in ["a&b", "%PATH%", "a\"b"] {
            assert!(!offered(name, true), "{name}");
        }
        Ok(())
    }

    #[test]
    fn the_package_manager_is_the_declared_one_then_the_one_of_the_lock_file() -> std::io::Result<()>
    {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let manager = |package: &str| -> std::io::Result<String> {
            fs::write(root.join("package.json"), package)?;
            Ok(found(root)[0].1[0].clone())
        };
        let plain = r#"{"scripts":{"a":"x"}}"#;
        assert_eq!(manager(plain)?, "npm");
        for (lock, expected) in [
            ("package-lock.json", "npm"),
            ("bun.lockb", "bun"),
            ("yarn.lock", "yarn"),
            ("pnpm-lock.yaml", "pnpm"),
        ] {
            fs::write(root.join(lock), "")?;
            assert_eq!(manager(plain)?, expected, "{lock}");
        }
        for declared in ["npm@10.1.0", "yarn@4", "bun"] {
            let package = format!(r#"{{"packageManager":"{declared}","scripts":{{"a":"x"}}}}"#);
            assert!(declared.starts_with(&manager(&package)?), "{declared}");
        }
        // An unknown one counts as none.
        let unknown = r#"{"packageManager":"deno@2","scripts":{"a":"x"}}"#;
        assert_eq!(manager(unknown)?, "pnpm");
        Ok(())
    }

    #[test]
    fn broken_large_and_unreadable_files_give_nothing() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("package.json"), r#"{"scripts":{"a":"x""#)?;
        fs::create_dir(root.join("composer.json"))?;
        assert!(scripts(root).is_empty());
        let mut large = String::from(r#"{"scripts":{"a":"x"},"pad":""#);
        large.push_str(&" ".repeat(usize::try_from(LARGEST).unwrap_or(0)));
        large.push_str("\"}");
        fs::write(root.join("package.json"), large)?;
        assert!(scripts(root).is_empty());
        fs::write(
            root.join("package.json"),
            "\u{feff}{\"scripts\":{\"a\":\"x\"}}",
        )?;
        assert_eq!(ids(root), ["package.json:.:a"]);
        for odd in [r#"{"scripts":[]}"#, "[1]", "null"] {
            fs::write(root.join("package.json"), odd)?;
            assert!(scripts(root).is_empty(), "{odd}");
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_in_the_place_of_a_manifest_does_not_block() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let pipe = temp.path().join("package.json");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status()?;
        assert!(made.success());
        assert!(scripts(temp.path()).is_empty());
        Ok(())
    }
}
