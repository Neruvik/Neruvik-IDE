//! Adapters that are described and not built in: those in the settings of the project, and the one
//! for Go.

use crate::workspace;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Stands for a free port, where the adapter listens in place of its standard input.
pub(super) const PORT: &str = "${port}";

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
    /// Delve builds the package itself. It only listens on a port.
    fn go(test: bool) -> Self {
        // It would leave the program in the project when it is stopped by force.
        let output = std::env::temp_dir().join(format!("neruvik-go-{}", std::process::id()));
        let launch = json!({"mode": if test { "test" } else { "debug" },
            "program": "${fileDirname}", "output": output, "outputMode": "remote",
            "showGlobalVariables": true});
        Self {
            files: vec!["go".into()],
            command: ["dlv", "dap", "--listen=127.0.0.1:${port}"]
                .map(Into::into)
                .into(),
            launch: launch.as_object().cloned().unwrap_or_default(),
        }
    }

    /// The command, when its program is there.
    pub(super) fn command(&self) -> Result<Vec<String>, String> {
        let mut command = self.command.clone();
        if command.first().is_some_and(|program| program == "dlv")
            && workspace::locate("dlv").is_none()
        {
            let program = go_program("dlv");
            let program = program.ok_or_else(|| t!("debugger.error.no_delve").into_owned())?;
            command[0] = program.to_string_lossy().into_owned();
        }
        Ok(command)
    }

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

/// Where `go install` puts programs, which is often not in the path.
fn go_program(name: &str) -> Option<PathBuf> {
    let output = workspace::tool("go")
        .args(["env", "GOBIN", "GOPATH"])
        .output();
    let output = String::from_utf8(output.ok()?.stdout).ok()?;
    let mut lines = output.lines();
    let (bin, paths) = (lines.next()?, lines.next()?);
    let paths = std::env::split_paths(paths).map(|path| path.join("bin"));
    let bin = (!bin.is_empty()).then(|| PathBuf::from(bin));
    let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let mut programs = bin.into_iter().chain(paths).map(|bin| bin.join(&name));
    programs.find(|program| program.is_file())
}

/// The adapter for a file, from the settings or the built-in one.
pub(super) fn find(file: &Path, settings: &[Adapter]) -> Option<Adapter> {
    let ending = file.extension()?.to_str()?;
    let fits = |adapter: &&Adapter| {
        let mut endings = adapter.files.iter();
        let same = |it: &String| it.trim_start_matches('.').eq_ignore_ascii_case(ending);
        !adapter.command.is_empty() && endings.any(same)
    };
    let test = || crate::name(file).ends_with("_test.go");
    let own = settings.iter().find(fits).cloned();
    own.or_else(|| (ending == "go").then(|| Adapter::go(test())))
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
    fn the_settings_win_over_what_is_built_in() {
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
        let mode = |file: &str| find(Path::new(file), &[]).map(|it| it.launch["mode"].clone());
        assert_eq!(mode("a.go"), Some(json!("debug")));
        assert_eq!(mode("a_test.go"), Some(json!("test")));
    }
}
