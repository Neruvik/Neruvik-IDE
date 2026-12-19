use neruvik_framework::{DISCOVER, Detected, Kind, Task, identity};
use neruvik_locales::_rust_i18n_try_translate;
use neruvik_plugin_sdk::runtime::{self, Plugin, Request, error, result};
use rust_i18n::_tr as _rust_i18n_t;
use rust_i18n::t;
use serde_json::Value;
use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

struct Worker;

impl Plugin for Worker {
    fn initialize(&mut self, locale: &str) {
        rust_i18n::set_locale(locale);
    }

    fn request(&mut self, request: Request) -> io::Result<()> {
        if request.method != DISCOVER {
            return error(request.id, -32601, "Unknown framework method");
        }
        let Ok(root) = request.params::<PathBuf>() else {
            return error(request.id, -32602, "Invalid project directory");
        };
        result(request.id, &discover(&root))
    }
}

fn discover(root: &Path) -> Vec<Detected> {
    let mut matches = Vec::new();
    let composer = manifest(root, "composer.json");
    if root.join("bin/console").is_file()
        && ["require", "require-dev"].iter().any(|section| {
            composer[section]
                .as_object()
                .is_some_and(|deps| deps.keys().any(|key| key.starts_with("symfony/")))
        })
    {
        matches.push(Detected {
            kind: Kind::Symfony,
            directory: PathBuf::new(),
            tasks: vec![
                task(
                    "Symfony · Routing",
                    &["php", "bin/console", "debug:router", "--no-ansi"],
                ),
                task(
                    &t!("workspace.symfony_container"),
                    &["php", "bin/console", "debug:container", "--no-ansi"],
                ),
            ],
        });
    }
    for dir in ["", "apps/api"] {
        let directory = root.join(dir);
        let package = manifest(&directory, "package.json");
        if ["dependencies", "devDependencies"]
            .iter()
            .any(|section| package[section]["@vercube/core"].is_string())
        {
            matches.push(Detected {
                kind: Kind::Vercube,
                directory: dir.into(),
                tasks: vercube(&directory, &package),
            });
            break;
        }
    }
    matches
}

fn vercube(directory: &Path, package: &Value) -> Vec<Task> {
    let manager = ["pnpm", "yarn", "bun", "npm"]
        .into_iter()
        .find(|name| {
            package["packageManager"].as_str().is_some_and(|value| {
                value
                    .split_once('@')
                    .is_some_and(|(manager, _)| manager == *name)
            })
        })
        .unwrap_or_else(|| {
            if directory.join("pnpm-lock.yaml").is_file() {
                "pnpm"
            } else {
                "npm"
            }
        });
    ["dev", "build", "test"]
        .into_iter()
        .filter(|script| package["scripts"][script].is_string())
        .map(|script| task(&format!("Vercube · {script}"), &[manager, "run", script]))
        .collect()
}

fn task(label: &str, args: &[&str]) -> Task {
    Task {
        label: label.to_owned(),
        args: args.iter().map(|arg| (*arg).into()).collect(),
    }
}

fn manifest(root: &Path, name: &str) -> Value {
    let mut bytes = Vec::new();
    File::open(root.join(name))
        .and_then(|file| file.take(4 * 1024 * 1024).read_to_end(&mut bytes))
        .ok()
        .and_then(|_| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn main() -> io::Result<()> {
    runtime::serve(&identity(), &mut Worker)
}
