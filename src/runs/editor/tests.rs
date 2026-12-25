use super::*;
use neruvik_plugin_api::ui::{Control, ControlKind, Section, View};
use std::collections::BTreeMap;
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
    editor.act(Action::Template(7));
    editor.drafts[1].name = String::new();
    editor.drafts[1].program = "make".into();
    editor.page = Page::Local;
    assert!(harness.app.save_run_configurations().is_err());
    assert_eq!(harness.editor().page, Page::Config(1));
    assert_eq!(
        harness.config()["run_configurations"],
        serde_json::json!([])
    );
    harness.editor().drafts[1].name = "Make test".into();
    harness.app.save_run_configurations().unwrap();
    let config = harness.config();
    let names = [0, 1].map(|index| config["run_configurations"][index]["name"].clone());
    assert_eq!(names, ["Cargo · Tests", "Make test"]);
    assert!(config["run_configurations"][0].get("target").is_none());
    assert!(config.get("run_targets").is_none());
    assert_eq!(harness.app.workspace.as_ref().unwrap().runs.len(), 2);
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
    harness.app.save_run_configurations().unwrap();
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
    harness.app.save_run_configurations().unwrap();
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
    assert_eq!(
        secrets.read(&root, "t1", "password").as_deref(),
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
    again.save_run_configurations().unwrap();
    assert!(secrets.read(&root, "t1", "password").is_err());
    let config = fs::read_to_string(root.join(CONFIG))?;
    assert!(!config.contains("own.example") && !config.contains("hunter2"));
    // A configuration that names the target does not become a local one.
    let run = again.workspace.as_ref().unwrap().runs[0].clone();
    assert_eq!(run.target.as_deref(), Some("t1"));
    again.launch_config(RunTarget::Configured(0), &harness.ctx);
    assert!(again.execution.active.is_none());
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
    harness.editor().set("t1", "image", "php:9".into());
    harness.app.save_run_configurations().unwrap();
    let settings = harness.config()["run_targets"][0]["settings"].clone();
    assert_eq!(settings, serde_json::json!({"image": "php:9"}));
    assert_eq!(harness.app.run_targets[0].settings()["host"], "kept");
    Ok(())
}

#[test]
fn a_target_without_its_plugin_is_saved_as_it_was() -> io::Result<()> {
    let mut harness = Harness::new(ONE)?;
    let before = harness.config()["run_targets"].clone();
    harness.editor().drafts[0].args = "test".into();
    harness.app.save_run_configurations().unwrap();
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
    editor.adopt_paths(&id, vec![pair("/app", "mount")]);
    editor.adopt_paths("t1", vec![pair("/app", "mount")]);
    let target = editor.target(&id).unwrap();
    assert_eq!(target.local.values["host"], "first.example");
    assert_eq!(target.saved.paths, [pair("/app", "mount")]);
    assert!(
        editor.target("t1").unwrap().saved.paths.is_empty(),
        "only looked at"
    );

    // What was removed stays away until the plugin finds something else.
    editor.target_mut(&id).unwrap().saved.paths.clear();
    editor.adopt_paths(&id, vec![pair("/app", "mount")]);
    assert_eq!(editor.target(&id).unwrap().saved.paths, []);
    editor.target_mut(&id).unwrap().saved.paths = vec![pair("/own", "")];
    editor.adopt_paths(&id, vec![pair("/srv", "mount")]);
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
