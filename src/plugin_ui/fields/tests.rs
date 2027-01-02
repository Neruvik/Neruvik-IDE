use super::*;
use egui::Key;
use egui::accesskit::{Role as Kind, Toggled};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use serde_json::json;

/// A form with its values, as the owner of [`Rows`] would keep them.
struct State {
    view: View,
    values: BTreeMap<String, String>,
    secrets: BTreeMap<String, SecretState>,
    loading: bool,
    edits: Vec<Edit>,
}

fn section(id: &str, title: &str, controls: &serde_json::Value) -> serde_json::Value {
    json!({"id": format!("{id}.row"), "title": title, "controls": controls})
}

fn field(id: &str, label: &str, input: &serde_json::Value) -> serde_json::Value {
    json!({"id": id, "kind": "field", "label": label, "input": input})
}

fn harness(sections: &[serde_json::Value]) -> Harness<'static, State> {
    let view = json!({"id": "form", "revision": 1, "sections": sections});
    let view: View = serde_json::from_value(view).unwrap();
    assert!(view.is_valid());
    let state = State {
        view,
        values: BTreeMap::new(),
        secrets: BTreeMap::new(),
        loading: false,
        edits: Vec::new(),
    };
    Harness::builder()
        .with_size(vec2(820.0, 600.0))
        .build_ui_state(
            |ui, state: &mut State| {
                let targets = [("", "Local"), ("b1", "build · SSH")];
                let targets = targets.map(|(id, name)| Offered {
                    id: id.to_owned(),
                    label: name.to_owned(),
                    refused: None,
                });
                let rows = Rows {
                    id: egui::Id::unique("form"),
                    values: &state.values.clone(),
                    labels: &Labels::default(),
                    secrets: state.secrets.clone(),
                    targets: &targets,
                    loading: state.loading,
                    enabled: true,
                };
                for section in &state.view.sections {
                    for edit in rows.show(ui, section, |_| false) {
                        if let Edit::Value { field, value, .. } = &edit {
                            state.values.insert(field.clone(), value.clone());
                        }
                        state.edits.push(edit);
                    }
                }
            },
            state,
        )
}

#[test]
fn every_field_has_a_name_a_role_and_what_is_wrong_with_it() {
    let mut wrong = field(
        "dir",
        "Directory",
        &json!({"type": "text", "initial": "/x"}),
    );
    wrong["error"] = "There is no such directory.".into();
    wrong["description"] = "In the container.".into();
    let options = json!([{"value": "a", "label": "First"}, {"value": "b", "label": "Second"}]);
    let harness = harness(&[
        section(
            "place",
            "User and directory",
            &json!([field("user", "User", &json!({"type": "text"})), wrong]),
        ),
        section(
            "mode",
            "",
            &json!([field(
                "mode",
                "Mode",
                &json!({"type": "choice", "initial": "b", "options": options})
            )]),
        ),
        section(
            "remove",
            "",
            &json!([field(
                "remove",
                "Remove",
                &json!({"type": "switch", "initial": true})
            )]),
        ),
        section(
            "through",
            "",
            &json!([field(
                "through",
                "Through",
                &json!({"type": "target", "initial": "gone"})
            )]),
        ),
    ]);
    let named = |role: Kind, label: &'static str| harness.get_by_role_and_label(role, label);
    named(Kind::TextInput, "User");
    let directory = named(Kind::TextInput, "Directory");
    let directory = directory.accesskit_node();
    assert_eq!(directory.value().as_deref(), Some("/x"));
    let description = directory.data().description();
    assert_eq!(description, Some("There is no such directory."));
    let mode = named(Kind::RadioGroup, "Mode");
    assert_eq!(mode.accesskit_node().value().as_deref(), Some("Second"));
    let second = named(Kind::RadioButton, "Second");
    assert_eq!(second.accesskit_node().toggled(), Some(Toggled::True));
    let remove = named(Kind::Switch, "Remove");
    assert_eq!(remove.accesskit_node().toggled(), Some(Toggled::True));
    let through = named(Kind::ComboBox, "Through");
    let missing = t!("runs.where.missing");
    assert_eq!(through.accesskit_node().value().as_deref(), Some(&*missing));
    // The error is there to read, and takes the place of the description.
    assert!(
        harness
            .query_all_by_value("There is no such directory.")
            .next()
            .is_some()
    );
    assert!(harness.query_by_value("In the container.").is_none());
}

#[test]
fn a_chosen_value_stays_while_its_options_are_read_or_are_gone() {
    let select = json!({"type": "select", "initial": "app", "state": "loading"});
    let mut harness = harness(&[section(
        "list",
        "",
        &json!([field("list", "Container", &select)]),
    )]);
    let value = |harness: &Harness<'_, State>| {
        let list = harness.get_by_role_and_label(Kind::ComboBox, "Container");
        let node = list.accesskit_node();
        (node.value(), node.data().description().map(str::to_owned))
    };
    harness.state_mut().loading = true;
    harness.step();
    let loading = t!("fields.loading").into_owned();
    assert_eq!(value(&harness), (Some("app".into()), Some(loading)));
    // Nobody reads them any more: it does not turn for ever.
    harness.state_mut().loading = false;
    harness.step();
    let kept = t!("fields.unavailable.kept").into_owned();
    assert_eq!(value(&harness), (Some("app".into()), Some(kept.clone())));
    assert!(harness.query_all_by_value(&kept).next().is_some());

    let failed = json!({"type": "select", "initial": "app", "state": {"failed": "No answer."}});
    let failed = section("list", "", &json!([field("list", "Container", &failed)]));
    harness.state_mut().view.sections[0] = serde_json::from_value(failed).unwrap();
    harness.step();
    let reason = Some("No answer.".into());
    assert_eq!(value(&harness), (Some("app".into()), reason));
}

#[test]
fn a_field_keeps_the_focus_when_the_form_changes_around_it() {
    let text = |id: &str| section(id, "", &json!([field(id, id, &json!({"type": "text"}))]));
    let mut harness = harness(&[text("name")]);
    harness
        .get_by_role_and_label(Kind::TextInput, "name")
        .focus();
    harness.step();
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("ab".into()));
    harness.step();
    let above: Section = serde_json::from_value(text("above")).unwrap();
    harness.state_mut().view.sections.insert(0, above);
    harness.step();
    harness.key_press(Key::ArrowLeft);
    harness.step();
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("c".into()));
    harness.step();
    assert_eq!(harness.state().values["name"], "acb");
}

#[test]
fn a_kept_secret_is_never_shown_and_emptying_the_field_does_not_remove_it() {
    let mut harness = harness(&[section(
        "token",
        "",
        &json!([field("token", "Token", &json!({"type": "secret"}))]),
    )]);
    let state = |text: &str| SecretState::Typed {
        text: text.into(),
        kept: true,
    };
    harness
        .state_mut()
        .secrets
        .insert("token".into(), state("x"));
    harness.step();
    harness
        .get_by_role_and_label(Kind::PasswordInput, "Token")
        .focus();
    harness.step();
    harness.key_press(Key::Backspace);
    harness.step();
    let last = harness.state().edits.last();
    assert!(matches!(last, Some(Edit::Secret(_, SecretEdit::Keep))));
    harness
        .state_mut()
        .secrets
        .insert("token".into(), SecretState::Set);
    harness.step();
    let token = harness.get_by_role_and_label(Kind::PasswordInput, "Token");
    assert_eq!(token.accesskit_node().value().as_deref(), Some(""));
    harness
        .get_by_label(&t!("targets.secret.clear", field = "Token"))
        .click();
    harness.run_steps(2);
    let removed = |edit: &Edit| matches!(edit, Edit::Secret(_, SecretEdit::Remove));
    assert!(harness.state().edits.iter().any(removed));
}

#[test]
fn paths_in_the_project_are_relative_to_it() {
    let directory = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(directory.path()).unwrap();
    std::fs::create_dir(root.join("docker")).unwrap();
    let file = root.join("docker").join("compose.yaml");
    std::fs::write(&file, "").unwrap();
    assert_eq!(relative(&root, &file), "docker/compose.yaml");
    assert_eq!(relative(&root, &root), ".");
    assert_eq!(relative(Path::new(""), &file), file.to_string_lossy());
    let outside = root.parent().unwrap();
    assert_eq!(relative(&root, outside), outside.to_string_lossy());
}
