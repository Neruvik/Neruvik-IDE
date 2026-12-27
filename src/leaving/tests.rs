use super::*;
use crate::workspace::{Played, RunConfig};
use egui::ViewportCommand;

/// A program that ends only when it is killed, or a while after it was asked to.
fn stubborn(name: &str) -> RunConfig {
    let (program, args) = if cfg!(windows) {
        ("cmd.exe", "/C ping -n 60 127.0.0.1")
    } else {
        ("sh", "-c 'trap \"\" TERM; echo up; sleep 60; sleep 60'")
    };
    RunConfig {
        name: name.into(),
        program: program.into(),
        args: args.into(),
        directory: ".".into(),
        ..RunConfig::default()
    }
}

fn app(names: &[&str]) -> (App, Context, tempfile::TempDir) {
    let project = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.language_servers = false;
    app.open_project(project.path(), &ctx);
    let workspace = app.workspace.as_mut().unwrap();
    let configs = names.iter().map(|name| stubborn(name)).collect();
    workspace.settings.run_configurations = configs;
    app.recompose_runs();
    for index in 0..names.len() {
        app.launch_config(crate::RunTarget::Configured(index), &ctx);
    }
    let up = |app: &App| {
        let mut going = app.execution.runs.going();
        going.all(|tab| cfg!(windows) || tab.console.log().contains("\nup"))
    };
    let limit = Instant::now() + LIMIT;
    while !up(&app) {
        assert!(Instant::now() < limit);
        app.poll(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    (app, ctx, project)
}

#[test]
fn all_programs_end_at_the_same_time_and_the_limit_is_for_all() {
    let mut leaving = Leaving::default();
    let (jobs, played): (Vec<_>, Vec<_>) = (0..3)
        .map(|_| Played::new(true))
        .map(|(played, job)| (job, played))
        .unzip();
    for job in jobs {
        leaving.add("run".into(), end(job));
    }
    assert!(played.iter().all(Played::asked_to_end), "none waits");
    played[1].write("still here\n");
    played[1].end(JobResult::MayRun);
    assert_eq!(leaving.poll(), ["run"]);
    played[0].end(JobResult::Stopped);
    assert!(leaving.poll().is_empty() && !leaving.is_empty());
    assert!(!leaving.is_over());
    // The third one never ends.
    leaving.until = Some(Instant::now());
    leaving.wait();
    assert!(!leaving.is_empty());
}

#[test]
fn the_project_is_left_after_a_question_that_names_what_runs() {
    let (mut app, ctx, project) = app(&["Server", "Worker"]);
    app.close_project();
    assert!(app.closing == Closing::Project(Way::Close));
    assert_eq!(app.going(), ["Server", "Worker"]);
    assert!(app.workspace.is_some());
    // Cancelled: everything goes on.
    app.closing = Closing::No;
    app.poll(&ctx);
    assert_eq!(app.going().len(), 2);

    // Another project that cannot be opened ends nothing.
    app.open_project(&project.path().join("missing"), &ctx);
    assert!(app.closing == Closing::No && app.going().len() == 2);

    let other = tempfile::tempdir().unwrap();
    app.open_project(other.path(), &ctx);
    let Closing::Project(way) = std::mem::replace(&mut app.closing, Closing::No) else {
        panic!("it asks")
    };
    app.go_way(way, &ctx);
    let root = dunce::canonicalize(other.path()).unwrap();
    assert_eq!(app.workspace.as_ref().unwrap().root(), root);
    assert!(app.going().is_empty() && app.has_programs());
    app.leaving.wait();
    assert!(app.leaving.is_empty());
}

#[test]
fn another_project_is_not_touched_before_the_person_agrees() {
    use std::fs;
    let (mut app, ctx, _project) = app(&["Server"]);
    let names = |root: &std::path::Path| -> Vec<String> {
        let entries = fs::read_dir(root).unwrap().map(Result::unwrap);
        let mut names: Vec<_> = entries
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    let (new, old) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let config = r#"{"run_configurations":[{"name":"Old","program":"php"}]}"#;
    fs::create_dir(old.path().join(".kern")).unwrap();
    fs::write(old.path().join(".kern/config.json"), config).unwrap();
    for (root, before) in [(new.path(), vec![]), (old.path(), vec![".kern"])] {
        app.open_project(root, &ctx);
        assert!(app.closing == Closing::Project(Way::Open(root.into())));
        app.closing = Closing::No;
        assert_eq!(names(root), before, "cancelled");
    }
    assert_eq!(names(&old.path().join(".kern")), ["config.json"]);

    // What cannot be opened says so before anything is asked, also with its old folder.
    fs::write(old.path().join(".kern/config.json"), "{").unwrap();
    app.open_project(old.path(), &ctx);
    assert!(app.closing == Closing::No && !app.status.is_empty());
    assert!(app.status.contains(".kern/config.json"), "{}", app.status);
    assert_eq!(
        (names(old.path()), app.going().len()),
        (vec![".kern".into()], 1)
    );

    fs::write(old.path().join(".kern/config.json"), config).unwrap();
    app.go_way(Way::Open(old.path().into()), &ctx);
    assert_eq!(names(old.path()), [".neruvik"]);
    assert_eq!(app.workspace.as_ref().unwrap().runs[0].name, "Old");
    assert_eq!(app.status, t!("app.status.kern_moved"));
    app.leaving.wait();
}

#[test]
fn unsaved_changes_are_asked_about_before_anything_ends() {
    let (mut app, ctx, project) = app(&["Server"]);
    std::fs::write(project.path().join("a.txt"), "a").unwrap();
    app.open_tab(std::path::Path::new("a.txt"));
    app.tabs[0].text.push('b');
    app.tabs[0].changes += 1;
    app.close_project();
    assert!(app.closing == Closing::No);
    app.go_way(Way::Close, &ctx);
    assert!(app.workspace.is_some());
    assert_eq!(app.going(), ["Server"]);
}

#[test]
fn the_window_closes_once_everything_has_ended() {
    let (mut app, ctx, _project) = app(&["Server", "Worker"]);
    app.preferences.confirm_quit = false;
    assert!(app.close_needs_asking());
    app.end_and_close(&ctx);
    assert!(app.closing == Closing::Ending);
    // Nothing starts any more.
    app.launch_config(crate::RunTarget::Configured(0), &ctx);
    assert_eq!(app.going(), [] as [String; 0]);
    let mut closed = false;
    let limit = Instant::now() + LIMIT;
    while !closed {
        assert!(Instant::now() < limit);
        let output = crate::RunUiQuiet::run_ui_quiet(&ctx, egui::RawInput::default(), |_| {
            app.background(&ctx);
        });
        let sent = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        closed = sent.contains(&ViewportCommand::Close);
        assert_eq!(closed, app.leaving.is_empty());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.closing == Closing::Allowed);
}

#[cfg(unix)]
#[test]
fn closing_leaves_no_process() {
    let (mut app, _ctx, project) = app(&["Server", "Worker"]);
    // Every program of a project starts in its directory.
    let root = dunce::canonicalize(project.path()).unwrap();
    let inside = || {
        let processes = std::fs::read_dir("/proc").into_iter().flatten().flatten();
        processes
            .filter(|entry| {
                std::fs::read_link(entry.path().join("cwd")).is_ok_and(|cwd| cwd == root)
            })
            .count()
    };
    assert!(!cfg!(target_os = "linux") || inside() >= 2);
    app.shutdown();
    assert_eq!(inside(), 0);
}
