//! Real adapters: those that the plugins start, and one from the
//! settings for Ruby.

use super::live::{press, session, start, value, wait};
use super::*;
use std::fs;

const MAIN: &str = r#"package main

import "fmt"

type Cart struct{ items []int }

var rate = 2

func (c Cart) total() int {
	sum := 0
	for _, item := range c.items {
		sum += item
	}
	return sum * rate
}

func main() {
	fmt.Println(Cart{[]int{1, 2, 3, 4}}.total())
	panic("lost")
}
"#;

/// The example of the user guide.
#[test]
#[ignore = "needs Ruby with its debugger"]
fn ruby_runs_under_an_adapter_from_the_settings() {
    let guide = include_str!("../../docs/user-guide.md");
    let example = guide
        .split("```json")
        .find(|it| it.contains("\"debuggers\""));
    let example = example.and_then(|it| it.split("```").next());
    let example: serde_json::Value =
        serde_json::from_str(example.expect("an example")).expect("JSON");
    let temp = tempfile::tempdir().expect("a directory");
    let text = "total = 1\nputs 'hello'\ntotal += 2\nputs total\n";
    fs::write(temp.path().join("shop.rb"), text).expect("a file");
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.open_project(temp.path(), &ctx);
    if let Some(workspace) = &mut app.workspace {
        let debuggers = example["debuggers"].clone();
        workspace.settings.debuggers = serde_json::from_value(debuggers).expect("adapters");
    }
    let file = Path::new("shop.rb");
    app.open_tab(file);
    app.toggle_breakpoint(file, 2);
    start(&mut app, &ctx);
    let stopped = wait(&mut app, &ctx, |app| {
        app.debugger.error.is_some()
            || value(app, "total") == Some("1") && session(app).frames[0].line == 3
    });
    assert!(app.debugger.error.is_none(), "{:?}", app.debugger.error);
    let now = session(&app);
    assert!(
        stopped,
        "{:?} {} {:?}",
        now.state, now.output, now.variables
    );
    app.debug_step("continue");
    assert!(wait(&mut app, &ctx, |app| !app.debugger.active()));
    let output = &session(&app).output;
    assert!(
        output.contains("hello\n") && output.contains("3\n"),
        "{output}"
    );
}

#[test]
#[ignore = "needs Go with Delve, and the plugins in NERUVIK_QA_TARGETS_PLUGIN_DIR"]
fn go_stops_at_conditions_and_panics_under_delve() {
    let temp = tempfile::tempdir().expect("a directory");
    let root = temp.path().join("shop");
    fs::create_dir(&root).expect("a directory");
    fs::write(root.join("go.mod"), "module shop\n\ngo 1.20\n").expect("a file");
    fs::write(root.join("main.go"), MAIN).expect("a file");
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.open_project(&root, &ctx);
    let file = Path::new("main.go");
    app.open_tab(file);
    let breakpoint = Breakpoint {
        condition: "item > 1".into(),
        hits: Some(Hits::From(2)),
        ..Breakpoint::default()
    };
    app.change_breakpoint(file, 11, Some(breakpoint));
    app.debugger.watches = vec!["sum * 10".into()];
    start(&mut app, &ctx);
    assert!(app.debugger.error.is_none(), "{:?}", app.debugger.error);
    let stopped = wait(&mut app, &ctx, |app| {
        value(app, "item").is_some() && value(app, "sum * 10") == Some("30")
    });
    let now = session(&app);
    assert!(
        stopped,
        "{:?} {} {:?}",
        now.state, now.output, now.variables
    );
    assert_eq!(now.program, "main.go");
    assert_eq!(value(&app, "item"), Some("3"));
    assert_eq!(now.frames[0].line, 12);

    let debugger = &mut app.debugger;
    let now = debugger.session.as_mut().expect("a session");
    let sum = now.variables.iter().position(|row| row.name == "sum");
    now.edit(sum.expect("the sum"));
    now.edit.as_mut().expect("a value").text = "30".into();
    now.change();
    assert!(wait(&mut app, &ctx, |app| value(app, "sum") == Some("30")));
    assert!(wait(&mut app, &ctx, |app| value(app, "c").is_some()));
    press(&mut app, "c");
    assert!(wait(&mut app, &ctx, |app| value(app, "items").is_some()));

    app.change_breakpoint(file, 11, None);
    app.debug_step("continue");
    let about = |app: &App| matches!(&session(app).state, State::Stopped { about, .. } if about.contains("lost"));
    let stopped = wait(&mut app, &ctx, about);
    let now = session(&app);
    assert!(stopped, "{:?} {}", now.state, now.output);
    assert!(now.output.contains("74\n"), "{}", now.output);
    app.debug_step("continue");
    assert!(wait(&mut app, &ctx, |app| !app.debugger.active()));
    let files = fs::read_dir(&root).expect("the project").flatten();
    let mut names: Vec<_> = files.map(|file| file.file_name()).collect();
    names.retain(|name| name != ".neruvik");
    names.sort();
    assert_eq!(
        names,
        ["go.mod", "main.go"],
        "nothing is left in the project"
    );
}

#[test]
#[ignore = "needs Python with debugpy, and the plugins in NERUVIK_QA_TARGETS_PLUGIN_DIR"]
fn python_runs_in_the_environment_of_the_project() {
    let temp = tempfile::tempdir().expect("a directory");
    let root = temp.path();
    // It has no debugpy.
    let made = std::process::Command::new("python3")
        .args(["-m", "venv", "--without-pip", ".venv"])
        .current_dir(root)
        .status();
    assert!(made.is_ok_and(|status| status.success()));
    let text = "import sys\nprint(sys.prefix)\nfor item in range(1, 9):\n    total = item * 10\n\
                raise ValueError('lost')\n";
    fs::write(root.join("app.py"), text).expect("a file");
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.open_project(root, &ctx);
    let file = Path::new("app.py");
    app.open_tab(file);
    let breakpoint = Breakpoint {
        condition: "item > 2".into(),
        hits: Some(Hits::Every(3)),
        ..Breakpoint::default()
    };
    app.change_breakpoint(file, 3, Some(breakpoint));
    start(&mut app, &ctx);
    // Each third one of those above 2, and nothing else.
    for item in ["5", "8"] {
        let stopped = wait(&mut app, &ctx, |app| value(app, "item") == Some(item));
        let now = session(&app);
        assert!(stopped, "{item} {:?} {}", now.state, now.output);
        app.debug_step("continue");
    }
    let lost = |app: &App| matches!(&session(app).state, State::Stopped { about, .. } if about.contains("lost"));
    let stopped = wait(&mut app, &ctx, lost);
    let now = session(&app);
    assert!(stopped, "{:?} {}", now.state, now.output);
    assert!(now.output.contains(".venv"), "{}", now.output);
    app.debug_step("continue");
    assert!(wait(&mut app, &ctx, |app| !app.debugger.active()));
}

const SHOP: &str = "fn main() {
    let mut total = 0;
    for item in 1..=6 {
        total += item * 10;
        println!(\"{total}\");
    }
}
";

/// Stops from the third time on that a condition is true, calculates, and sees the program end.
fn debug_rust(adapter: &[&str]) {
    let temp = tempfile::tempdir().expect("a directory");
    let root = temp.path();
    fs::create_dir_all(root.join("src/bin")).expect("directories");
    let manifest = "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    fs::write(root.join("Cargo.toml"), manifest).expect("a file");
    fs::write(root.join("src/main.rs"), SHOP).expect("a file");
    fs::write(root.join("src/bin/zero.rs"), "fn main() {}\n").expect("a file");
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.open_project(root, &ctx);
    if let Some(workspace) = &mut app.workspace {
        let adapter = adapter.iter().map(|part| (*part).to_owned());
        workspace.settings.debug_adapter = adapter.collect();
    }
    let file = Path::new("src/main.rs");
    app.open_tab(file);
    let breakpoint = Breakpoint {
        condition: "item > 1".into(),
        hits: Some(Hits::From(3)),
        ..Breakpoint::default()
    };
    app.change_breakpoint(file, 3, Some(breakpoint));
    start(&mut app, &ctx);
    assert!(app.debugger.error.is_none(), "{:?}", app.debugger.error);
    for item in ["4", "5"] {
        let stopped = wait(&mut app, &ctx, |app| value(app, "item") == Some(item));
        let now = session(&app);
        assert!(stopped, "{item} {:?} {}", now.state, now.output);
        assert_eq!(now.program.trim_end_matches(".exe"), "shop");
        if item == "4" {
            app.debugger.session.as_mut().expect("one").ask("total + 1");
            let answered = wait(&mut app, &ctx, |app| session(app).output.contains("61"));
            assert!(answered, "{}", session(&app).output);
        }
        app.debug_step("continue");
    }
    app.change_breakpoint(file, 3, None);
    let ended = wait(&mut app, &ctx, |app| {
        let session = app.debugger.session.as_ref();
        if session.is_some_and(|it| matches!(it.state, State::Stopped { .. })) {
            return true;
        }
        !app.debugger.active()
    });
    assert!(ended, "{:?}", session(&app).state);
    app.debug_step("continue");
    assert!(wait(&mut app, &ctx, |app| !app.debugger.active()));
}

#[test]
#[ignore = "needs Cargo, lldb-dap, and the plugins in NERUVIK_QA_TARGETS_PLUGIN_DIR"]
fn a_rust_project_is_built_and_runs_under_lldb() {
    debug_rust(&[]);
}

#[test]
#[ignore = "needs Cargo, gdb, and the plugins in NERUVIK_QA_TARGETS_PLUGIN_DIR"]
fn a_rust_project_is_built_and_runs_under_gdb() {
    debug_rust(&["gdb", "-i", "dap"]);
}

#[cfg(unix)]
#[test]
#[ignore = "needs PHP with Xdebug 3, and the plugins in NERUVIK_QA_TARGETS_PLUGIN_DIR"]
fn no_program_is_left_without_its_session() {
    let temp = tempfile::tempdir().expect("a directory");
    let text = "<?php\nfile_put_contents('pid', getmypid());\nwhile (true) { usleep(1000); }\n";
    fs::write(temp.path().join("loop.php"), text).expect("a file");
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.open_project(temp.path(), &ctx);
    app.open_tab(Path::new("loop.php"));
    start(&mut app, &ctx);
    assert!(app.debugger.error.is_none(), "{:?}", app.debugger.error);
    let number = || fs::read_to_string(temp.path().join("pid")).unwrap_or_default();
    assert!(wait(&mut app, &ctx, |_| !number().is_empty()));
    let runs = || {
        let asked = std::process::Command::new("kill")
            .args(["-0", &number()])
            .stderr(std::process::Stdio::null())
            .status();
        asked.is_ok_and(|status| status.success())
    };
    assert!(runs());
    app.debugger.session = None;
    assert!(wait(&mut app, &ctx, |_| !runs()));
}
