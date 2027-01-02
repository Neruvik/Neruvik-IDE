use super::*;
use crate::plugin_ui::fields::{Edit, SecretEdit};
use crate::run_targets::Local;
use neruvik_plugin_api::ui::{Control, ControlKind, Section, View};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use std::{fs, io};

struct Harness {
    app: App,
    ctx: Context,
    directory: tempfile::TempDir,
}

const CONFIG: &str = ".neruvik/config.json";

impl Harness {
    fn new(config: &str) -> io::Result<Self> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().join("project");
        fs::create_dir_all(root.join(".neruvik"))?;
        fs::write(root.join("Cargo.toml"), "[package]\n")?;
        if !config.is_empty() {
            fs::write(root.join(CONFIG), config)?;
        }
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.target_storage =
            crate::run_targets::Storage::in_memory(directory.path().join("run-targets.json"));
        app.open_project(&root, &ctx);
        app.open_run_editor();
        Ok(Self {
            app,
            ctx,
            directory,
        })
    }

    fn save(&mut self) -> Result<(), String> {
        save(&mut self.app, &self.ctx)
    }

    fn editor(&mut self) -> &mut Editor {
        self.app.run_editor.as_mut().unwrap()
    }

    fn config(&self) -> serde_json::Value {
        let path = self.directory.path().join("project").join(CONFIG);
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn local(&self) -> String {
        let path = self.directory.path().join("run-targets.json");
        fs::read_to_string(path).unwrap_or_default()
    }

    /// Gives a target the form that its plugin would describe.
    fn describe(&mut self, id: &str, form: Form) {
        self.editor().session.look_mut(id).form = Some(form);
    }
}

/// Saves, and waits for the credential store.
fn save(app: &mut App, ctx: &Context) -> Result<(), String> {
    app.save_run_configurations(Then::Stay, ctx)?;
    settled(app, ctx)
}

fn settled(app: &mut App, ctx: &Context) -> Result<(), String> {
    let limit = Instant::now() + Duration::from_secs(8);
    let saving = |app: &App| {
        app.run_editor
            .as_ref()
            .is_some_and(|editor| editor.saving.is_some())
    };
    while saving(app) || !app.old_secrets.is_empty() {
        assert!(Instant::now() < limit, "the store does not answer");
        app.poll_run_editor(ctx);
        std::thread::yield_now();
    }
    let error = app
        .run_editor
        .as_ref()
        .and_then(|editor| editor.error.clone());
    error.map_or(Ok(()), Err)
}

const ONE: &str = r#"{"run_configurations":[{"name":"Test","program":"php","target":"t1"}],
    "run_targets":[{"id":"t1","name":"app","plugin":"acme.places","kind":"box","kind_name":"Box",
    "settings":{"image":"php:8","future":"kept"},"shape":"round"}]}"#;

fn form() -> Form {
    let text = |id: &str, initial: &str| Control {
        id: id.into(),
        kind: ControlKind::Text {
            hint: String::new(),
            rows: 1,
            initial: initial.into(),
        },
    };
    let controls = vec![
        text("image", ""),
        text("host", "first.example"),
        text("password", ""),
    ];
    Form {
        view: Some(View {
            id: "box".into(),
            revision: 1,
            sections: vec![Section {
                id: "all".into(),
                title: "All".into(),
                controls,
            }],
            outputs: vec![],
            set: BTreeMap::new(),
        }),
        stores: BTreeMap::from([
            ("host".into(), Store::Computer),
            ("password".into(), Store::Secret),
        ]),
        ..Form::default()
    }
}

#[test]
fn valid_configurations_are_saved_to_the_project() -> io::Result<()> {
    let mut harness = Harness::new("")?;
    let editor = harness.editor();
    assert_eq!(editor.drafts.len(), 1);
    editor.act(Action::Template(
        TEMPLATES.iter().position(|t| t.0 == "Make").unwrap(),
    ));
    // A new one comes before the detected ones.
    editor.drafts[0].name = String::new();
    editor.drafts[0].program = "make".into();
    editor.page = Page::Local;
    assert!(harness.save().is_err());
    assert_eq!(harness.editor().page, Page::Config(0));
    assert_eq!(
        harness.config()["run_configurations"],
        serde_json::json!([])
    );
    harness.editor().drafts[0].name = "Make test".into();
    harness.save().unwrap();
    let config = harness.config();
    // The detected one was not changed, so it stays detected.
    assert_eq!(
        config["run_configurations"].as_array().map(Vec::len),
        Some(1)
    );
    assert_eq!(config["run_configurations"][0]["name"], "Make test");
    assert!(config["run_configurations"][0].get("target").is_none());
    assert!(config.get("run_targets").is_none());
    let runs = &harness.app.workspace.as_ref().unwrap().runs;
    let names: Vec<_> = runs.iter().map(|run| run.name.as_str()).collect();
    assert_eq!(names, ["Make test", "Cargo · Tests"]);
    Ok(())
}

#[test]
fn a_target_alone_does_not_fix_the_configurations_found_in_the_project() -> io::Result<()> {
    let mut harness = Harness::new("")?;
    let kind = Kind {
        id: "box".into(),
        name: "Box".into(),
        ..Kind::default()
    };
    let add = || Action::Add("acme.places".into(), Box::new(kind.clone()));
    harness.editor().act(add());
    harness.editor().act(add());
    harness.save().unwrap();
    let config = harness.config();
    assert_eq!(config["run_configurations"], serde_json::json!([]));
    let names = [0, 1].map(|index| config["run_targets"][index]["name"].clone());
    assert_eq!(names, ["Box", "Box 2"]);
    Ok(())
}

#[test]
fn each_value_is_kept_where_its_field_says() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    harness.describe("t1", form());
    let editor = harness.editor();
    editor.set("t1", "image", "php:9".into());
    editor.set("t1", "host", "own.example".into());
    editor.set("t1", "password", "hunter2".into());
    assert!(editor.dirty());
    harness.save().unwrap();
    assert!(!harness.editor().dirty());
    let target = harness.config()["run_targets"][0].clone();
    let settings = serde_json::json!({"image": "php:9", "future": "kept"});
    assert_eq!(target["settings"], settings);
    assert_eq!(target["shape"], "round");
    let local = harness.local();
    assert!(
        local.contains("own.example") && !local.contains("hunter2"),
        "{local}"
    );
    let root = harness.app.workspace.as_ref().unwrap().root().to_path_buf();
    let secrets = harness.app.target_storage.secrets.clone();
    let saved = harness.app.run_targets[0].saved.clone();
    assert_eq!(
        secrets.read(&root, &saved, "password").as_deref(),
        Ok("hunter2")
    );

    // The values come back with the project, and go away with the target.
    let mut again = harness.app;
    again.close_run_editor();
    again.open_project(&root, &harness.ctx);
    assert_eq!(again.run_targets[0].settings()["host"], "own.example");
    assert!(again.run_targets[0].local.secrets.contains("password"));
    again.open_run_editor();
    let editor = again.run_editor.as_mut().unwrap();
    editor.act(Action::DeleteTarget("t1".into()));
    editor.act(Action::Remove(true));
    save(&mut again, &harness.ctx).unwrap();
    assert!(secrets.read(&root, &saved, "password").is_err());
    let config = fs::read_to_string(root.join(CONFIG))?;
    assert!(!config.contains("own.example") && !config.contains("hunter2"));
    // A configuration that names the target does not become a local one.
    let run = again.workspace.as_ref().unwrap().runs[0].clone();
    assert_eq!(run.target.as_deref(), Some("t1"));
    again.launch_config(RunTarget::Configured(0), &harness.ctx);
    assert!(again.execution.runs.tabs().is_empty());
    assert_eq!(
        again.status,
        format!("Test: {}", t!("targets.error.missing"))
    );
    Ok(())
}

#[test]
fn a_value_that_should_not_be_in_the_project_leaves_it() -> io::Result<()> {
    let mut harness = Harness::new(&ONE.replace("future", "host"))?;
    harness.describe("t1", form());
    // Saving something else is no answer to it.
    harness.editor().set("t1", "image", "php:9".into());
    harness.save().unwrap();
    let settings = |harness: &Harness| harness.config()["run_targets"][0]["settings"].clone();
    let both = serde_json::json!({"image": "php:9", "host": "kept"});
    assert_eq!(settings(&harness), both);
    assert_eq!(harness.app.run_targets[0].local, Local::default());
    let (shown, proposed) = harness.editor().values("t1");
    assert!(!shown.contains_key("host"));
    let [proposed] = &proposed[..] else {
        panic!("{proposed:?}")
    };
    assert_eq!((&*proposed.label, &*proposed.value), ("host", "kept"));

    let targets = harness.editor().targets.clone();
    for (accepted, value) in [(false, ""), (true, "kept")] {
        harness.editor().targets.clone_from(&targets);
        let heard = harness.editor().answer_proposed("t1", accepted);
        assert_eq!(heard, [Trigger::Changed("host".into())]);
        let (shown, proposed) = harness.editor().values("t1");
        assert_eq!((&*shown["host"], proposed.len()), (value, 0));
    }
    harness.save().unwrap();
    assert_eq!(settings(&harness), serde_json::json!({"image": "php:9"}));
    assert_eq!(harness.app.run_targets[0].local.values["host"], "kept");
    Ok(())
}

#[test]
fn a_target_without_its_plugin_is_saved_as_it_was() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    let before = harness.config()["run_targets"].clone();
    harness.editor().drafts[0].args = "test".into();
    harness.save().unwrap();
    assert_eq!(harness.config()["run_targets"], before);
    let saved = &harness.app.run_targets[0].saved;
    let missing = t!("targets.error.plugin_missing", name = "Box");
    let workspace = harness.app.workspace.as_ref().unwrap();
    let launcher = harness.app.launcher(workspace);
    assert_eq!(launcher.plugins.problem(saved).as_deref(), Some(&*missing));
    Ok(())
}

#[test]
fn a_new_target_starts_with_the_values_and_paths_of_its_plugin() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    let kind = Kind {
        id: "box".into(),
        name: "Box".into(),
        ..Kind::default()
    };
    let editor = harness.editor();
    editor.act(Action::Add("acme.places".into(), Box::new(kind)));
    let Page::Target(id) = editor.page.clone() else {
        panic!("{:?}", editor.page)
    };
    editor.adopt(&id, &form());
    let pair = |target: &str, origin: &str| PathPair {
        project: ".".into(),
        target: target.into(),
        origin: origin.into(),
    };
    editor.adopt_paths(&id, String::new(), Some(vec![pair("/app", "mount")]));
    editor.adopt_paths("t1", String::new(), Some(vec![pair("/app", "mount")]));
    let target = editor.target(&id).unwrap();
    assert_eq!(target.local.values["host"], "first.example");
    assert_eq!(target.saved.paths, [pair("/app", "mount")]);
    assert!(
        editor.target("t1").unwrap().saved.paths.is_empty(),
        "only looked at"
    );

    // What was removed stays away until the plugin finds something else.
    editor.target_mut(&id).unwrap().saved.paths.clear();
    editor.adopt_paths(&id, String::new(), Some(vec![pair("/app", "mount")]));
    assert_eq!(editor.target(&id).unwrap().saved.paths, []);

    // The way to the place is lost: the pairs are still right, but not those of another place.
    let paths = |editor: &Editor| editor.target(&id).unwrap().saved.paths.clone();
    editor.adopt_paths(&id, "here".into(), Some(vec![pair("/srv", "mount")]));
    editor.adopt_paths(&id, "here".into(), Some(vec![]));
    assert_eq!(paths(editor), [pair("/srv", "mount")]);
    editor.adopt_paths(&id, "there".into(), Some(vec![]));
    assert_eq!(paths(editor), []);
    editor.adopt_paths(&id, "there".into(), Some(vec![pair("/srv", "mount")]));
    assert_eq!(paths(editor), [pair("/srv", "mount")]);

    editor.adopt_paths(&id, String::new(), Some(vec![pair("/app", "mount")]));
    editor.target_mut(&id).unwrap().saved.paths = vec![pair("/own", "")];
    editor.adopt_paths(&id, String::new(), Some(vec![pair("/srv", "mount")]));
    assert_eq!(editor.target(&id).unwrap().saved.paths, [pair("/own", "")]);
    Ok(())
}

#[test]
fn a_tab_with_unsaved_changes_asks_before_it_closes() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    harness.editor().drafts[0].args = "changed".into();
    harness.app.close_tool(tools::Tool::Runs);
    assert!(harness.editor().closing);
    // Opening the tab again does not lose what was typed.
    harness.app.open_run_editor();
    assert_eq!(harness.editor().drafts[0].args, "changed");
    harness.editor().act(Action::Discard);
    harness.app.close_tool(tools::Tool::Runs);
    assert!(harness.app.run_editor.is_none());
    assert!(!harness.app.tools.contains(&tools::Tool::Runs));
    Ok(())
}

#[test]
fn unsaved_changes_are_not_lost_with_the_project_or_the_window() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    let other = harness.directory.path().join("other");
    fs::create_dir(&other)?;
    harness.app.preferences.confirm_quit = false;
    assert!(!harness.app.close_needs_asking());
    harness.editor().drafts[0].args = "changed".into();
    assert!(harness.app.close_needs_asking());
    harness.app.tool = None;
    harness.app.close_project();
    assert_eq!(harness.app.tool, Some(tools::Tool::Runs));
    assert_eq!(harness.app.status, t!("app.status.save_before_close"));
    harness.app.open_project(&other, &harness.ctx);
    assert_eq!(harness.app.status, t!("app.status.save_before_switch"));
    assert_eq!(harness.editor().drafts[0].args, "changed");

    harness.editor().act(Action::Discard);
    harness.app.open_project(&other, &harness.ctx);
    let root = harness.app.workspace.as_ref().unwrap().root().to_path_buf();
    assert_eq!(root, dunce::canonicalize(other)?);
    assert!(harness.app.run_editor.is_none());
    Ok(())
}

#[test]
fn the_header_of_a_target_has_one_height_with_and_without_its_form() -> io::Result<()> {
    use crate::RunUiQuiet as _;
    let mut harness = Harness::new(ONE)?;
    let mut heights = Vec::new();
    for described in [false, true] {
        if described {
            let mut form = form();
            form.summary.title = "A container".into();
            harness.describe("t1", form);
        }
        for name in ["app", ""] {
            harness.editor().targets[0].saved.name = name.into();
            let ctx = harness.ctx.clone();
            let editor = harness.editor();
            let _ = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let top = ui.cursor().top();
                editor.target_header(ui, "t1", false);
                heights.push(crate::chrome::whole(ui.cursor().top() - top));
            });
        }
    }
    assert_eq!(heights, [84; 4]);
    Ok(())
}

fn fields(controls: &serde_json::Value, set: &serde_json::Value) -> Form {
    let rows = controls.as_array().unwrap().iter().map(|control| {
        let id = format!("{}.row", control["id"].as_str().unwrap());
        serde_json::json!({"id": id, "title": "", "controls": [control]})
    });
    let sections: Vec<_> = rows.collect();
    let view = serde_json::json!({"id": "f", "revision": 1, "sections": sections, "set": set});
    let form: Form = serde_json::from_value(serde_json::json!({"view": view})).unwrap();
    assert!(form.is_valid());
    form
}

fn field(id: &str, input: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({"id": id, "kind": "field", "label": id, "refresh": true, "input": input})
}

/// The form of a target with a mode, a directory that depends on it, and a password.
fn dependent(set: &serde_json::Value) -> Form {
    let text = serde_json::json!({"type": "text", "initial": "first"});
    let secret = serde_json::json!({"type": "secret"});
    let controls = [
        field("mode", &text),
        field("directory", &text),
        field("password", &secret),
    ];
    fields(&controls.into(), set)
}

#[test]
fn an_answer_sets_a_dependent_field_but_nothing_newer() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    let form = dependent(&serde_json::json!({"directory": "/new"}));
    let editor = harness.editor();
    let changed = || Trigger::Changed("mode".into());
    let answer = |editor: &Editor, trigger: Trigger| Answer {
        trigger,
        settings: editor.target("t1").unwrap().settings(),
        forms: vec![form.clone()],
        done: true,
    };
    let directory = |editor: &Editor| {
        let settings = editor.target("t1").unwrap().settings();
        settings.get("directory").cloned()
    };
    editor.take_answer("t1", answer(editor, Trigger::Shown));
    assert_eq!(directory(editor), None, "it was only looked at");
    assert!(!editor.dirty());

    let late = answer(editor, changed());
    editor.set("t1", "directory", "/typed".into());
    editor.take_answer("t1", late);
    assert_eq!(directory(editor).as_deref(), Some("/typed"));

    let late = answer(editor, changed());
    editor.set("t1", "mode", "newer".into());
    editor.take_answer("t1", late);
    assert_eq!(directory(editor).as_deref(), Some("/typed"));

    editor.take_answer("t1", answer(editor, changed()));
    assert_eq!(directory(editor).as_deref(), Some("/new"));
    Ok(())
}

fn secret_edit(harness: &mut Harness, edit: SecretEdit) {
    let form = dependent(&serde_json::json!({}));
    let view = form.view.clone().unwrap();
    harness.describe("t1", form);
    let edit = Edit::Secret("password".into(), edit);
    let _ = harness
        .editor()
        .edited("t1", &view, edit, (Path::new(""), 0.0));
}

#[test]
fn a_store_that_refuses_keeps_the_draft_and_the_files() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    harness.app.target_storage.secrets = Secrets::Refused;
    let before = harness.config();
    secret_edit(&mut harness, SecretEdit::Typed("hunter2".into()));
    harness.editor().set("t1", "mode", "other".into());
    let refused = harness.save();
    assert_eq!(refused, Err("no store in this test".into()));
    assert!(harness.editor().dirty());
    assert_eq!(harness.config(), before);
    assert_eq!(harness.local(), "");
    let typed = format!("{:?}", harness.editor().typed);
    assert!(
        typed.contains("password") && !typed.contains("hunter2"),
        "{typed}"
    );

    harness.app.target_storage.secrets = Secrets::in_memory();
    assert_eq!(harness.save(), Ok(()));
    assert!(!harness.editor().dirty());
    let files = format!("{} {}", harness.config(), harness.local());
    assert!(
        files.contains("other") && !files.contains("hunter2"),
        "{files}"
    );
    Ok(())
}

#[test]
fn what_is_typed_while_a_secret_is_saved_stays() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    let ctx = harness.ctx.clone();
    secret_edit(&mut harness, SecretEdit::Typed("first".into()));
    harness
        .app
        .save_run_configurations(Then::Close, &ctx)
        .unwrap();
    assert!(harness.editor().saving.is_some());
    // The drafts can be others by now than what is saved, so none of them runs.
    let chosen = harness.editor().drafts[0].clone();
    harness
        .app
        .save_run_configurations(Then::Run(crate::runs::Chosen::of(&chosen)), &ctx)
        .unwrap();
    let then = harness
        .editor()
        .saving
        .as_ref()
        .map(|saving| saving.then.clone());
    assert_eq!(then, Some(Then::Close));
    // Nothing may take the project away meanwhile.
    harness.app.close_project();
    assert!(harness.app.workspace.is_some());
    harness.editor().set("t1", "mode", "later".into());
    secret_edit(&mut harness, SecretEdit::Typed("second".into()));
    settled(&mut harness.app, &ctx).unwrap();
    let editor = harness.editor();
    assert!(editor.dirty() && editor.closing, "it asks about the rest");
    assert_eq!(editor.target("t1").unwrap().settings()["mode"], "later");
    assert_eq!(editor.typed.len(), 1);
    assert!(
        harness.config()["run_targets"][0]["settings"]
            .get("mode")
            .is_none()
    );
    let root = harness.app.workspace.as_ref().unwrap().root().to_path_buf();
    let kept = |harness: &Harness| {
        let secrets = &harness.app.target_storage.secrets;
        secrets.read(&root, &harness.app.run_targets[0].saved, "password")
    };
    assert_eq!(kept(&harness).as_deref(), Ok("first"));
    harness.save().unwrap();
    assert_eq!(kept(&harness).as_deref(), Ok("second"));

    secret_edit(&mut harness, SecretEdit::Remove);
    harness
        .app
        .save_run_configurations(Then::Close, &ctx)
        .unwrap();
    settled(&mut harness.app, &ctx).unwrap();
    assert!(kept(&harness).is_err());
    assert!(harness.app.run_editor.is_none(), "closed once it was saved");
    Ok(())
}

#[test]
fn a_target_runs_through_any_that_does_not_lead_back_to_it() -> io::Result<()> {
    let target = |id: &str, through: &str| {
        serde_json::json!({"id": id, "name": id, "plugin": "acme.places", "kind": "box",
            "kind_name": "Box", "settings": {"through": through}})
    };
    let targets = [
        target("a", "b"),
        target("b", ""),
        target("c", "a"),
        target("d", "gone"),
    ];
    let config = serde_json::json!({"run_targets": targets});
    let mut harness = Harness::new(&config.to_string())?;
    let kind = Kind {
        id: "box".into(),
        name: "Box".into(),
        through_field: Some("through".into()),
        ..Kind::default()
    };
    harness.editor().session.know("acme.places", vec![kind]);
    let input = serde_json::json!({"type": "target"});
    let form = fields(
        &vec![field("through", &input)].into(),
        &serde_json::json!({}),
    );
    let view = form.view.unwrap();
    let offered = |editor: &Editor, id: &str| -> Vec<String> {
        let offered = editor.offered(id, &view).into_iter();
        offered.map(|target| target.id).collect()
    };
    let editor = harness.editor();
    assert_eq!(offered(editor, "b"), ["", "d"]);
    assert_eq!(offered(editor, "a"), ["", "b", "d"]);
    assert_eq!(offered(editor, "c"), ["", "a", "b", "d"]);
    let first = editor.offered("a", &view)[1].label.clone();
    assert_eq!(first, "b · Box");
    // A circle that is there already is shown as it is.
    editor.set("b", "through", "a".into());
    assert_eq!(offered(editor, "b"), ["", "a", "d"]);
    Ok(())
}

#[test]
fn a_target_that_cannot_run_anything_is_offered_with_the_reason() -> io::Result<()> {
    let target = |id: &str, kind: &str, through: &str| {
        serde_json::json!({"id": id, "name": id, "plugin": "acme.places", "kind": kind,
            "kind_name": "Box", "settings": {"through": through}})
    };
    let mut targets = vec![target("own", "box", ""), target("away", "off", "")];
    targets.push(target("behind", "box", "away"));
    // One after another, up to the limit.
    targets.push(target("n1", "box", ""));
    targets.extend((2..=8).map(|n| target(&format!("n{n}"), "box", &format!("n{}", n - 1))));
    let config = serde_json::json!({"run_targets": targets});
    let mut harness = Harness::new(&config.to_string())?;
    let kind = |id: &str, unavailable: Option<String>| Kind {
        id: id.into(),
        name: "Box".into(),
        through_field: Some("through".into()),
        unavailable,
        ..Kind::default()
    };
    let kinds = vec![
        kind("box", None),
        kind("off", Some("Elsewhere only".into())),
    ];
    let editor = harness.editor();
    editor.session.know("acme.places", kinds);
    let input = serde_json::json!({"type": "target"});
    let form = fields(
        &vec![field("through", &input)].into(),
        &serde_json::json!({}),
    );
    let view = form.view.unwrap();
    let refused = |id: &str, other: &str| {
        let offered = editor.offered(id, &view);
        offered
            .into_iter()
            .find(|target| target.id == other)
            .unwrap()
            .refused
    };
    assert_eq!(refused("own", ""), None);
    assert_eq!(refused("own", "away").as_deref(), Some("Elsewhere only"));
    assert_eq!(refused("own", "behind").as_deref(), Some("Elsewhere only"));
    assert_eq!(refused("behind", "away"), None, "it is chosen");
    assert_eq!(refused("own", "n7"), None);
    assert!(refused("own", "n8").is_some());
    Ok(())
}

#[test]
fn a_target_that_others_use_is_deleted_only_after_a_question() -> io::Result<()> {
    let target = |id: &str, name: &str, plugin: &str, settings: &serde_json::Value| {
        serde_json::json!({"id": id, "name": name, "plugin": plugin, "kind": "box",
            "kind_name": "Box", "settings": settings})
    };
    let json = serde_json::json!({
        "run_configurations": [
            {"name": "Tests", "program": "php", "target": "b1"},
            {"name": "Lint", "program": "php"},
        ],
        "run_targets": [
            target("b1", "build", "acme.places", &serde_json::json!({})),
            target("c1", "php", "acme.places", &serde_json::json!({"through": "b1"})),
            // Nobody says which setting of this one names a target, so it is not named.
            target("d1", "old", "acme.gone", &serde_json::json!({"by": "b1"})),
        ],
    });
    let mut harness = Harness::new(&json.to_string())?;
    let kind = Kind {
        id: "box".into(),
        name: "Box".into(),
        through_field: Some("through".into()),
        ..Kind::default()
    };
    let editor = harness.editor();
    editor.session.know("acme.places", vec![kind]);
    assert_eq!(editor.users("b1"), (vec!["php"], vec!["Tests"]));
    editor.target_mut("b1").unwrap().saved.name = "renamed".into();
    assert_eq!(editor.users("b1"), (vec!["php"], vec!["Tests"]));

    editor.act(Action::DeleteTarget("b1".into()));
    assert_eq!(editor.removing.as_deref(), Some("b1"));
    editor.act(Action::Remove(false));
    assert!(editor.removing.is_none() && editor.target("b1").is_some());
    editor.act(Action::DeleteTarget("b1".into()));
    editor.act(Action::Remove(true));
    assert!(editor.target("b1").is_none());
    // What used it still names it, and nothing runs somewhere else instead.
    assert_eq!(editor.drafts[0].target.as_deref(), Some("b1"));
    assert_eq!(editor.target("c1").unwrap().saved.settings["through"], "b1");
    // Nothing uses this one.
    editor.act(Action::DeleteTarget("c1".into()));
    assert!(editor.removing.is_none() && editor.target("c1").is_none());
    Ok(())
}

#[test]
fn pairs_of_a_place_that_could_not_be_looked_at_change_nothing_when_it_is_back() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    let editor = harness.editor();
    let pair = PathPair {
        project: ".".into(),
        target: "/app".into(),
        origin: "mount".into(),
    };
    let found = || Some(vec![pair.clone()]);
    // The host did not answer when the target was opened, and does now.
    editor.adopt_paths("t1", "here".into(), None);
    editor.adopt_paths("t1", "here".into(), found());
    assert!(!editor.dirty(), "it was only looked at");
    editor.adopt_paths("t1", "here".into(), None);
    editor.adopt_paths("t1", "here".into(), found());
    assert!(!editor.dirty());
    // Other settings bring their pairs, also when the place answers only later.
    editor.adopt_paths("t1", "there".into(), None);
    editor.adopt_paths("t1", "there".into(), found());
    assert_eq!(editor.target("t1").unwrap().saved.paths, found().unwrap());
    editor.adopt_paths("t1", "elsewhere".into(), None);
    assert_eq!(editor.target("t1").unwrap().saved.paths, []);

    // A target without a mount was looked at: another container brings its pair.
    let mut harness = Harness::new(ONE)?;
    let editor = harness.editor();
    editor.adopt_paths("t1", "one".into(), Some(vec![]));
    editor.adopt_paths("t1", "two".into(), found());
    assert_eq!(editor.target("t1").unwrap().saved.paths, [pair]);
    Ok(())
}

#[test]
fn settings_changed_before_the_first_answer_bring_their_pairs() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    let editor = harness.editor();
    let pair = PathPair {
        project: ".".into(),
        target: "/app".into(),
        origin: "mount".into(),
    };
    editor.session.look_mut("t1").about = "first".into();
    editor.note_first_settings();
    // The person changes a field, so the first question is never answered.
    editor.session.look_mut("t1").about = "second".into();
    editor.note_first_settings();
    editor.adopt_paths("t1", "second".into(), Some(vec![pair.clone()]));
    let paths = &editor.target("t1").unwrap().saved.paths;
    assert_eq!(paths, std::slice::from_ref(&pair));

    // An answer about the settings that were saved changes nothing.
    let mut harness = Harness::new(ONE)?;
    let editor = harness.editor();
    editor.session.look_mut("t1").about = "first".into();
    editor.note_first_settings();
    editor.adopt_paths("t1", "first".into(), Some(vec![pair]));
    assert!(!editor.dirty(), "it was only looked at");
    Ok(())
}

#[test]
fn saving_on_a_branch_without_a_target_keeps_what_this_computer_knows_about_it() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    harness.describe("t1", form());
    harness.editor().set("t1", "host", "own.example".into());
    harness.editor().set("t1", "password", "hunter2".into());
    harness.save().unwrap();
    let root = harness.app.workspace.as_ref().unwrap().root().to_path_buf();
    let with = fs::read_to_string(root.join(CONFIG))?;
    let open = |harness: &mut Harness| {
        harness.app.close_run_editor();
        harness.app.open_project(&root, &harness.ctx);
        harness.app.open_run_editor();
    };
    let without = r#"{"run_configurations":[{"name":"Test","program":"php"}]}"#;
    fs::write(root.join(CONFIG), without)?;
    open(&mut harness);
    harness.editor().drafts[0].args = "-v".into();
    harness.save().unwrap();
    fs::write(root.join(CONFIG), with)?;
    open(&mut harness);
    let local = &harness.app.run_targets[0].local;
    assert_eq!(local.values["host"], "own.example");
    assert!(local.secrets.contains("password"));
    Ok(())
}

#[test]
fn another_plugin_of_a_target_gets_nothing_that_was_entered_for_the_first() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    harness.describe("t1", form());
    harness.editor().set("t1", "host", "own.example".into());
    harness.editor().set("t1", "password", "hunter2".into());
    harness.save().unwrap();
    let root = harness.app.workspace.as_ref().unwrap().root().to_path_buf();
    let first = fs::read_to_string(root.join(CONFIG))?;
    let mut open = |config: &str| {
        fs::write(root.join(CONFIG), config).unwrap();
        harness.app.close_run_editor();
        harness.app.open_project(&root, &harness.ctx);
        harness.app.open_run_editor();
        let secrets = &harness.app.target_storage.secrets;
        let target = harness.app.run_targets[0].clone();
        let secret = secrets.read(&root, &target.saved, "password").ok();
        // Saved again with what it has now, which must not reach what the first one has.
        harness.editor().targets[0].local.values = BTreeMap::from([("port".into(), "1".into())]);
        harness.save().unwrap();
        (target.local, secret)
    };
    for (from, to) in [("acme.places", "other.places"), ("\"box\"", "\"crate\"")] {
        let changed = first.replace(from, to);
        assert_ne!(changed, first);
        assert_eq!(open(&changed), (Local::default(), None));
    }
    let (local, secret) = open(&first);
    assert_eq!(local.values["host"], "own.example");
    assert_eq!(secret.as_deref(), Some("hunter2"));
    Ok(())
}

#[test]
fn an_edited_pair_is_the_one_that_was_opened_wherever_it_is_now() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    let pair = |project: &str, target: &str, origin: &str| PathPair {
        project: project.into(),
        target: target.into(),
        origin: origin.into(),
    };
    let editor = harness.editor();
    let found = pair(".", "/app", "mount");
    let own = pair("web", "/srv/www", "");
    editor.targets[0].saved.paths = vec![found.clone(), own.clone()];
    // The form comes while the second one is being edited, and moves it.
    editor.replace_paths("t1", vec![found.clone()]);
    assert_eq!(editor.targets[0].saved.paths, [own.clone(), found.clone()]);
    let new = pair("web", "/srv/web", "");
    editor.write_pair("t1", Some(&own), new.clone());
    assert_eq!(editor.targets[0].saved.paths, [new.clone(), found]);
    // The one that was opened can be gone.
    editor.replace_paths("t1", vec![]);
    editor.write_pair("t1", Some(&own), pair("api", "/api", ""));
    assert_eq!(
        editor.targets[0].saved.paths,
        [new, pair("api", "/api", "")]
    );
    Ok(())
}

#[test]
fn without_its_plugin_a_target_is_not_said_to_run_through_anything() -> io::Result<()> {
    // Its host is called like the target itself, and another target like the user.
    let target = |id: &str, settings: serde_json::Value| {
        serde_json::json!({"id": id, "name": id, "plugin": "acme.places", "kind": "box",
            "kind_name": "Box", "settings": settings})
    };
    let build = target("build", serde_json::json!({"host": "build", "user": "app"}));
    let app = target("app", serde_json::json!({"through": "build"}));
    let config = serde_json::json!({"run_targets": [build, app]});
    let mut harness = Harness::new(&config.to_string())?;
    let editor = harness.editor();
    let through = |editor: &Editor| -> Vec<Option<String>> {
        let targets = editor.targets.iter();
        let named = targets.map(|target| editor.through(target).map(|it| it.saved.id.clone()));
        named.collect()
    };
    assert_eq!(through(editor), [None, None]);
    let kind = Kind {
        id: "box".into(),
        through_field: Some("through".into()),
        ..Kind::default()
    };
    editor.session.know("acme.places", vec![kind]);
    assert_eq!(through(editor), [None, Some("build".into())]);
    Ok(())
}

#[test]
fn a_wrong_value_in_the_projects_file_is_told_with_its_place() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    let other = harness.directory.path().join("other");
    fs::create_dir_all(other.join(".neruvik"))?;
    let text = "{\n  \"run_configurations\": [\n    {\"name\": 5}]}";
    fs::write(other.join(CONFIG), text)?;
    harness.app.open_project(&other, &harness.ctx);
    let status = &harness.app.status;
    let reason = "invalid type: integer `5`, expected a string";
    let place = t!(
        "app.error.file_place",
        file = CONFIG,
        line = 3,
        column = 14,
        reason = reason
    );
    assert_eq!(*status, t!("app.status.open_failed", error = place));
    assert_eq!(fs::read_to_string(other.join(CONFIG))?, text);
    Ok(())
}
