use super::*;
use serde_json::json;

/// What `neruvik.ui.v1` sent before there were fields, byte for byte.
#[test]
fn the_first_version_is_written_as_before() {
    let view = concat!(
        r#"{"id":"rest","revision":3,"sections":[{"id":"request","title":"Request","controls":["#,
        r#"{"id":"region","kind":"region","source":"body"},"#,
        r#"{"id":"body","kind":"text","hint":"Query","rows":5,"initial":"{}"},"#,
        r#"{"id":"method","kind":"select","options":["GET","POST"],"initial":"GET"},"#,
        r#"{"id":"send","kind":"button","label":"Send"},"#,
        r#"{"id":"tabs","kind":"tabs","tabs":[{"id":"a","label":"A"}]}]}],"#,
        r#""outputs":[{"id":"out","label":"Body","source":"body"}]}"#
    );
    let event =
        r#"{"view":"rest","revision":3,"action":"send","fields":{"body":"{}","method":"GET"}}"#;
    let patch = r#"{"view":"rest","base_revision":3,"replacement":null,"action":null}"#;
    let read: View = serde_json::from_str(view).unwrap();
    assert!(read.is_valid());
    assert_eq!(serde_json::to_string(&read).unwrap(), view);
    let read: Event = serde_json::from_str(event).unwrap();
    assert_eq!(serde_json::to_string(&read).unwrap(), event);
    let read: Patch = serde_json::from_str(patch).unwrap();
    assert_eq!(serde_json::to_string(&read).unwrap(), patch);
    assert!(
        serde_json::from_value::<View>(
            json!({"id": "x", "revision": 1, "sections": [], "more": 1})
        )
        .is_err()
    );
}

fn view(controls: &serde_json::Value) -> View {
    let section = json!({"id": "row", "title": "", "controls": controls});
    serde_json::from_value(json!({"id": "form", "revision": 1, "sections": [section]})).unwrap()
}

#[test]
fn fields_have_the_documented_form() {
    let controls = json!([
        {"id": "container", "kind": "field", "label": "Container", "description": "From the engine.",
         "refresh": true, "input": {"type": "select", "initial": "old", "options": [
            {"value": "1f", "label": "app"}, {"value": "db"}], "state": {"failed": "No answer."},
            "editable": true}},
        {"id": "remove", "kind": "field", "label": "Remove", "input": {"type": "switch", "initial": true}},
        {"id": "start", "kind": "field", "label": "Start", "input": {"type": "button", "text": "Start"}},
    ]);
    let view = view(&controls);
    assert!(view.is_valid(), "a value that is no option stays");
    let written = serde_json::to_value(&view).unwrap();
    assert_eq!(written["sections"][0]["controls"], controls);
    assert_eq!(view.button_label("start"), Some("Start"));
    assert!(view.accepts_action("start") && view.accepts_action("container"));
    assert!(
        !view.accepts_action("remove"),
        "it does not ask for the form"
    );
    let initial: Vec<_> = view.controls().map(Control::initial).collect();
    assert_eq!(initial, [Some("old".into()), Some("true".into()), None]);
    let unknown = json!({"id": "a", "kind": "field", "label": "A", "input": {"type": "color"}});
    assert!(serde_json::from_value::<Control>(unknown).is_err());
}

#[test]
fn fields_out_of_bounds_are_refused() {
    let field = |input: serde_json::Value| json!({"id": "a", "kind": "field", "label": "A", "input": input});
    let options = |count: usize| {
        let option = |index: usize| json!({"value": index.to_string()});
        (0..count).map(option).collect::<Vec<_>>()
    };
    for (input, valid) in [
        (json!({"type": "text"}), true),
        (json!({"type": "text", "rows": 0}), false),
        (json!({"type": "select", "options": options(65)}), true),
        (
            json!({"type": "select", "options": options(MAX_CHOICES + 1)}),
            false,
        ),
        (
            json!({"type": "select", "options": [{"value": "a"}, {"value": "a"}]}),
            false,
        ),
        (json!({"type": "select", "state": {"failed": " "}}), false),
        (
            json!({"type": "choice", "initial": "0", "options": options(2)}),
            true,
        ),
        (
            json!({"type": "choice", "initial": "9", "options": options(2)}),
            false,
        ),
        (
            json!({"type": "choice", "initial": "0", "options": options(7)}),
            false,
        ),
        (json!({"type": "path", "pick": "directory"}), true),
        (json!({"type": "target", "initial": "not an id"}), false),
        (json!({"type": "button", "text": ""}), false),
    ] {
        assert_eq!(
            view(&json!([field(input.clone())])).is_valid(),
            valid,
            "{input}"
        );
    }
    let text =
        |id: &str| json!({"id": id, "kind": "field", "label": id, "input": {"type": "text"}});
    assert!(view(&json!([text("a"), text("b")])).is_valid());
    assert!(!view(&json!([text("a"), text("b"), text("c")])).is_valid());
}

#[test]
fn a_view_sets_only_values_its_fields_can_have() {
    let form = view(&json!([
        {"id": "remove", "kind": "field", "label": "Remove", "input": {"type": "switch", "initial": true}},
        {"id": "token", "kind": "field", "label": "Token", "input": {"type": "secret"}},
    ]));
    for (field, value, valid) in [
        ("remove", "false", true),
        ("remove", "maybe", false),
        ("token", "text", false),
        ("other", "", false),
    ] {
        let mut form = form.clone();
        form.set.insert(field.into(), value.into());
        assert_eq!(form.is_valid(), valid, "{field}: {value}");
    }
}

#[test]
fn a_panel_with_fields_needs_the_capability() {
    let text =
        view(&json!([{"id": "a", "kind": "field", "label": "A", "input": {"type": "text"}}]));
    let secret =
        view(&json!([{"id": "a", "kind": "field", "label": "A", "input": {"type": "secret"}}]));
    let old = [CAPABILITY.to_owned()];
    let new = [CAPABILITY.to_owned(), FIELDS_CAPABILITY.to_owned()];
    assert!(!text.fits_panel(&old) && text.fits_panel(&new));
    assert!(!secret.fits_panel(&new));
    assert!(view(&json!([{"id": "a", "kind": "button", "label": "A"}])).fits_panel(&old));
}
