//! Adapters that are described in the settings of the project.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

/// A program that speaks the Debug Adapter Protocol, and what it debugs.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Adapter {
    /// The endings of the files that it is for, such as `go`.
    pub files: Vec<String>,
    /// The program and its arguments.
    pub command: Vec<String>,
    /// What the adapter gets to start the program. `"request": "attach"` connects to one that
    /// runs already.
    pub launch: serde_json::Map<String, Value>,
}

impl Adapter {
    /// What starts the program of a file.
    pub(super) fn launch(&self, file: &Path, root: &Path) -> Value {
        let mut launch = json!({"name": "Neruvik", "request": "launch", "cwd": root});
        if let Some(launch) = launch.as_object_mut() {
            launch.extend(self.launch.clone());
        }
        fill(&mut launch, &|text| filled_text(text, file, root));
        launch
    }
}

/// The adapter for a file.
pub(super) fn find(file: &Path, settings: &[Adapter]) -> Option<Adapter> {
    let ending = file.extension()?.to_str()?;
    let fits = |adapter: &&Adapter| {
        let mut endings = adapter.files.iter();
        let same = |it: &String| it.trim_start_matches('.').eq_ignore_ascii_case(ending);
        !adapter.command.is_empty() && endings.any(same)
    };
    settings.iter().find(fits).cloned()
}

/// The arguments of a command with the paths of the file.
pub(super) fn filled(command: &[String], file: &Path, root: &Path) -> Vec<String> {
    let command = command.iter();
    command.map(|text| filled_text(text, file, root)).collect()
}

/// The names are those of Visual Studio Code, so that its settings can be copied.
fn filled_text(text: &str, file: &Path, root: &Path) -> String {
    let directory = file.parent().unwrap_or(root);
    text.replace("${file}", &file.to_string_lossy())
        .replace("${fileDirname}", &directory.to_string_lossy())
        .replace("${workspaceFolder}", &root.to_string_lossy())
}

fn fill(value: &mut Value, filled: &impl Fn(&str) -> String) {
    match value {
        Value::String(text) => *text = filled(text),
        Value::Array(values) => values.iter_mut().for_each(|value| fill(value, filled)),
        Value::Object(values) => values.values_mut().for_each(|value| fill(value, filled)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_one_for_the_ending_is_taken() {
        let own: Vec<Adapter> = serde_json::from_value(json!([
            {"files": [".rb", "GO"], "command": ["rdbg", "${file}"],
             "launch": {"request": "attach", "env": {"HOME": ["${fileDirname}/x"]}}},
            {"files": ["lua"]},
        ]))
        .expect("adapters");
        let root = Path::new("/p");
        let file = root.join("lib/a.rb");
        let adapter = find(&file, &own).expect("the one for Ruby");
        let command = filled(&adapter.command, &file, root);
        assert_eq!(command[1], file.to_string_lossy());
        let launch = adapter.launch(&file, root);
        assert_eq!(launch["request"], "attach");
        assert_eq!(launch["cwd"], json!(root));
        let directory = file.parent().expect("a directory").to_string_lossy();
        assert_eq!(launch["env"]["HOME"][0], format!("{directory}/x"));

        assert_eq!(find(Path::new("a.go"), &own).as_ref(), own.first());
        assert_eq!(find(Path::new("a.lua"), &own), None, "it has no command");
        assert_eq!(find(Path::new("Makefile"), &own), None);
    }
}
